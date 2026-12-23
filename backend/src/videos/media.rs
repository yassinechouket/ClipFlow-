//! Runs FFprobe and FFmpeg on a local file.
//!
//! The file comes from a user and is assumed to be hostile. Both programs are started directly,
//! without a shell, with arguments that contain nothing the user chose. They may only open
//! local files, and only as the formats ClipFlow accepts: some formats, such as playlists, can
//! make FFmpeg fetch URLs.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
};

use serde::Deserialize;
use thiserror::Error;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    time::{Instant, timeout_at},
};

use crate::{config::VideoConfig, domain::VideoFormat};

/// 8K. Decoding anything larger takes too much memory.
const MAX_DIMENSION: i32 = 8192;
const THUMBNAIL_WIDTH: u32 = 640;
/// Both programs print a few lines at most. A broken file can make them print far more.
const MAX_OUTPUT_BYTES: u64 = 256 * 1024;

#[derive(Debug, Error)]
pub enum MediaError {
    /// The file is the problem. The text is for its owner.
    #[error("{0}")]
    Rejected(String),
    #[error("could not run {program}: {source}")]
    Unavailable {
        program: String,
        source: std::io::Error,
    },
    #[error("processing took too long")]
    TimedOut,
}

/// What a file really is, according to FFprobe.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoInfo {
    pub duration_seconds: f64,
    /// As displayed: a phone held upright records a rotated landscape picture.
    pub width: i32,
    pub height: i32,
    pub video_codec: String,
    pub audio_codec: Option<String>,
    stream_index: u32,
}

#[derive(Clone)]
pub struct MediaTools {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    max_duration_seconds: f64,
}

#[derive(Deserialize)]
struct Probe {
    #[serde(default)]
    streams: Vec<Stream>,
    format: Container,
}

#[derive(Deserialize)]
struct Container {
    format_name: String,
    /// Left out when the file does not say.
    duration: Option<String>,
}

#[derive(Deserialize)]
struct Stream {
    index: u32,
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<i32>,
    height: Option<i32>,
    #[serde(default)]
    disposition: Disposition,
    #[serde(default)]
    side_data_list: Vec<SideData>,
}

#[derive(Default, Deserialize)]
struct Disposition {
    /// 1 for a cover image, which FFprobe lists as a video stream.
    #[serde(default)]
    attached_pic: u8,
}

#[derive(Deserialize)]
struct SideData {
    rotation: Option<f64>,
}

impl MediaTools {
    pub fn new(config: &VideoConfig) -> Self {
        Self {
            ffmpeg: config.ffmpeg.clone(),
            ffprobe: config.ffprobe.clone(),
            max_duration_seconds: config.max_duration.as_secs_f64(),
        }
    }

    /// Proves that both programs can be started.
    pub async fn check(&self, deadline: Instant) -> Result<(), MediaError> {
        for program in [&self.ffprobe, &self.ffmpeg] {
            run(program, &["-version"], deadline).await?;
        }
        Ok(())
    }

    /// Reads what the file contains, and refuses it unless it is a video ClipFlow supports in
    /// the format it was uploaded as.
    pub async fn inspect(
        &self,
        file: &Path,
        format: VideoFormat,
        deadline: Instant,
    ) -> Result<VideoInfo, MediaError> {
        let formats = [VideoFormat::Mp4.container(), VideoFormat::WebM.container()].join(",");
        let args: [&OsStr; 11] = [
            "-v".as_ref(),
            "error".as_ref(),
            "-protocol_whitelist".as_ref(),
            "file".as_ref(),
            "-format_whitelist".as_ref(),
            formats.as_ref(),
            "-show_entries".as_ref(),
            "format=format_name,duration\
             :stream=index,codec_type,codec_name,width,height\
             :stream_disposition=attached_pic\
             :stream_side_data=rotation"
                .as_ref(),
            "-of".as_ref(),
            "json".as_ref(),
            file.as_ref(),
        ];
        let output = run(&self.ffprobe, &args, deadline).await?;
        if !output.status.success() {
            tracing::info!(ffprobe = %output.stderr, "FFprobe refused the file");
            return Err(rejected("The file is not a video, or it is damaged."));
        }
        let probe: Probe = serde_json::from_slice(&output.stdout).map_err(|err| {
            tracing::warn!(error = %err, "FFprobe's output was not understood");
            rejected("The file is not a video, or it is damaged.")
        })?;
        self.validate(probe, format)
    }

    fn validate(&self, probe: Probe, format: VideoFormat) -> Result<VideoInfo, MediaError> {
        if probe.format.format_name != format.container() {
            return Err(rejected(format!(
                "The file was uploaded as {} but is something else.",
                format.name()
            )));
        }
        let of_type = |kind: &'static str| {
            move |stream: &&Stream| {
                stream.codec_type.as_deref() == Some(kind) && stream.disposition.attached_pic == 0
            }
        };
        let video = probe
            .streams
            .iter()
            .find(of_type("video"))
            .ok_or_else(|| rejected("The file has no video in it."))?;
        let codec = video.codec_name.as_deref().unwrap_or("unknown");
        if !format.codecs().contains(&codec) {
            return Err(rejected(format!(
                "The video codec {codec} is not supported in {} files.",
                format.name()
            )));
        }

        let duration_seconds = probe
            .format
            .duration
            .and_then(|seconds| seconds.parse::<f64>().ok())
            .filter(|seconds| seconds.is_finite() && *seconds > 0.0)
            .ok_or_else(|| rejected("The file does not say how long the video is."))?;
        if duration_seconds > self.max_duration_seconds {
            return Err(rejected(format!(
                "The video is {duration_seconds:.0} seconds long. The limit is {:.0} seconds.",
                self.max_duration_seconds
            )));
        }

        let valid = |size: Option<i32>| size.filter(|size| (1..=MAX_DIMENSION).contains(size));
        let (Some(coded_width), Some(coded_height)) = (valid(video.width), valid(video.height))
        else {
            return Err(rejected(format!(
                "The picture size is not valid. The limit is {MAX_DIMENSION} pixels per side."
            )));
        };
        let quarter_turned = video
            .side_data_list
            .iter()
            .filter_map(|data| data.rotation)
            .any(|degrees| (degrees.abs() % 180.0 - 90.0).abs() < 1.0);
        let (width, height) = if quarter_turned {
            (coded_height, coded_width)
        } else {
            (coded_width, coded_height)
        };

        Ok(VideoInfo {
            duration_seconds,
            width,
            height,
            video_codec: codec.to_owned(),
            audio_codec: probe
                .streams
                .iter()
                .find(of_type("audio"))
                .and_then(|stream| stream.codec_name.clone()),
            stream_index: video.index,
        })
    }

    /// Saves a frame from the start of the video as a JPEG and returns its content. `to` must
    /// not exist.
    pub async fn thumbnail(
        &self,
        file: &Path,
        info: &VideoInfo,
        to: &Path,
        deadline: Instant,
    ) -> Result<Vec<u8>, MediaError> {
        // The very first frame is often black.
        let position = format!("{:.3}", (info.duration_seconds / 2.0).min(1.0));
        let stream = format!("0:{}", info.stream_index);
        // The height follows the width, rounded to an even number.
        let scale = format!("scale='min({THUMBNAIL_WIDTH},iw)':-2");
        let args: [&OsStr; 23] = [
            "-nostdin".as_ref(),
            "-v".as_ref(),
            "error".as_ref(),
            // Fail rather than overwrite.
            "-n".as_ref(),
            "-protocol_whitelist".as_ref(),
            "file".as_ref(),
            "-ss".as_ref(),
            position.as_ref(),
            "-i".as_ref(),
            file.as_ref(),
            "-map".as_ref(),
            stream.as_ref(),
            "-frames:v".as_ref(),
            "1".as_ref(),
            "-vf".as_ref(),
            scale.as_ref(),
            "-pix_fmt".as_ref(),
            "yuvj420p".as_ref(),
            "-f".as_ref(),
            "image2".as_ref(),
            "-update".as_ref(),
            "1".as_ref(),
            to.as_ref(),
        ];
        let output = run(&self.ffmpeg, &args, deadline).await?;
        // FFmpeg also succeeds when it found no frame to save.
        let image = tokio::fs::read(to).await.unwrap_or_default();
        if !output.status.success() || image.is_empty() {
            tracing::info!(ffmpeg = %output.stderr, "FFmpeg could not make a thumbnail");
            return Err(rejected("No picture could be read from the video."));
        }
        Ok(image)
    }
}

fn rejected(reason: impl Into<String>) -> MediaError {
    MediaError::Rejected(reason.into())
}

struct Output {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: String,
}

/// Runs a program to its end, or kills it at the deadline and waits until it is gone, so that
/// its files can be deleted.
async fn run(
    program: &Path,
    args: &[impl AsRef<OsStr>],
    deadline: Instant,
) -> Result<Output, MediaError> {
    let unavailable = |source| MediaError::Unavailable {
        program: program.display().to_string(),
        source,
    };
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(unavailable)?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");

    let finished = async { tokio::try_join!(read(stdout), read(stderr), child.wait()) };
    let Ok(result) = timeout_at(deadline, finished).await else {
        child.kill().await.map_err(unavailable)?;
        return Err(MediaError::TimedOut);
    };
    let (stdout, stderr, status) = result.map_err(unavailable)?;
    Ok(Output {
        status,
        stdout,
        stderr: String::from_utf8_lossy(&stderr).trim().to_owned(),
    })
}

/// Keeps the first part of the output and discards the rest: a program whose output nobody
/// reads would stop.
async fn read(mut pipe: impl AsyncRead + Unpin) -> std::io::Result<Vec<u8>> {
    let mut kept = Vec::new();
    (&mut pipe)
        .take(MAX_OUTPUT_BYTES)
        .read_to_end(&mut kept)
        .await?;
    tokio::io::copy(&mut pipe, &mut tokio::io::sink()).await?;
    Ok(kept)
}
