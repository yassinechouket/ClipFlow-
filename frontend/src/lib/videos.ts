// Client for the backend's /api/v1/videos endpoints, and for the one request that does not go
// to the backend: the upload itself, straight to Supabase Storage.

import { type Answer, type Failure, send, toFailure } from "./api";

export type VideoStatus = "PENDING_UPLOAD" | "UPLOADED" | "PROCESSING" | "READY" | "FAILED";

export type Video = {
  id: string;
  original_filename: string;
  mime_type: string;
  file_size: number;
  duration_seconds: number | null;
  width: number | null;
  height: number | null;
  status: VideoStatus;
  failure_reason: string | null;
  /** Deleted by the user, but its files are not gone from storage yet. */
  deleting: boolean;
  /** Works for an hour. */
  thumbnail_url: string | null;
  created_at: string;
};

export type VideoPage = { videos: Video[]; total: number };

export type UploadIntent = {
  video_id: string;
  upload_method: string;
  upload_url: string;
  upload_headers: Record<string, string>;
};

export type Result<T> = { kind: "ok"; value: T } | Failure;

/** Everything the backend accepts, for the file picker. */
export const ACCEPTED_TYPES = "video/mp4,video/quicktime,video/webm";

export async function listVideos(limit: number, offset: number): Promise<Result<VideoPage>> {
  return toResult(await send("GET", `videos?limit=${limit}&offset=${offset}`));
}

export async function getVideo(id: string): Promise<Result<Video>> {
  return toResult(await send("GET", `videos/${id}`));
}

export async function createUploadIntent(file: File): Promise<Result<UploadIntent>> {
  return toResult(
    await send("POST", "videos/upload-intents", {
      filename: file.name,
      mime_type: file.type,
      file_size: file.size,
    }),
  );
}

/** Tells the backend to check the upload and start processing. Safe to repeat. */
export async function completeUpload(id: string): Promise<Result<Video>> {
  return toResult(await send("POST", `videos/${id}/complete`));
}

/** The value is null when the video is gone, and the video when its deletion is still going on. */
export async function deleteVideo(id: string): Promise<Result<Video | null>> {
  return toResult(await send("DELETE", `videos/${id}`));
}

/**
 * Uploads the file to storage exactly as the backend said. Uses XMLHttpRequest because `fetch`
 * cannot report upload progress.
 */
export function uploadFile(
  intent: UploadIntent,
  file: File,
  onProgress: (fraction: number) => void,
  signal: AbortSignal,
): Promise<Result<null>> {
  return new Promise((resolve) => {
    const request = new XMLHttpRequest();
    const fail = (message: string) => resolve({ kind: "failed", message });
    if (signal.aborted) return fail("the upload was cancelled");

    request.upload.onprogress = (event) => {
      if (event.lengthComputable) onProgress(event.loaded / event.total);
    };
    request.onload = () => {
      if (request.status >= 200 && request.status < 300) resolve({ kind: "ok", value: null });
      else fail(explainRefusal(request.status, request.responseText));
    };
    request.onerror = () => fail("the connection to the video storage was lost");
    request.onabort = () => fail("the upload was cancelled");
    signal.addEventListener("abort", () => request.abort(), { once: true });

    request.open(intent.upload_method, intent.upload_url);
    for (const [name, value] of Object.entries(intent.upload_headers)) {
      request.setRequestHeader(name, value);
    }
    request.send(file);
  });
}

/** Supabase answers most errors with status 400 and the real status in the body. */
function explainRefusal(httpStatus: number, body: string): string {
  let status = String(httpStatus);
  let code = "";
  try {
    const error = JSON.parse(body) as { statusCode?: string; code?: string; error?: string };
    status = error.statusCode ?? status;
    code = error.code ?? error.error ?? "";
  } catch {
    // Not from Supabase itself: the HTTP status has to do.
  }
  if (status === "413") return "the file is larger than the video storage allows";
  if (status === "415" || code === "InvalidMimeType") {
    return "the video storage does not allow this type of file";
  }
  if (status === "429") return "the video storage is busy, try again in a minute";
  if (code === "InvalidJWT" || code === "ExpiredToken") {
    return "the permission to upload has expired, try again";
  }
  return `the video storage refused the file (${status})`;
}

function toResult<T>(answer: Answer | null): Result<T> {
  // The backend and this file change together: its answers are not checked field by field.
  return answer?.ok ? { kind: "ok", value: answer.body as T } : toFailure(answer);
}
