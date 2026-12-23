"use client";

import { useCallback, useEffect, useRef, useState } from "react";

import {
  ACCEPTED_TYPES,
  completeUpload,
  createUploadIntent,
  deleteVideo,
  getVideo,
  listVideos,
  uploadFile,
  type Video,
} from "@/lib/videos";

import { formatBytes } from "./format";
import { UploadForm, type UploadState } from "./upload-form";
import { VideoCard } from "./video-card";

const PAGE_SIZE = 12;
const POLL_INTERVAL_MS = 2000;

type Library =
  | { phase: "loading" }
  | { phase: "failed"; message: string }
  | { phase: "ready"; videos: Video[]; total: number };

/** Whether the backend is still working on the video, so that asking again makes sense. */
function isChanging(video: Video): boolean {
  return video.deleting || video.status === "UPLOADED" || video.status === "PROCESSING";
}

export function VideoLibrary() {
  const [library, setLibrary] = useState<Library>({ phase: "loading" });
  const [offset, setOffset] = useState(0);
  /** Increased to load the page again. */
  const [version, setVersion] = useState(0);
  const [upload, setUpload] = useState<UploadState>({ phase: "idle" });
  const uploading = useRef<AbortController | null>(null);

  useEffect(() => {
    let current = true;
    listVideos(PAGE_SIZE, offset).then((page) => {
      if (!current) return;
      if (page.kind === "failed") {
        setLibrary({ phase: "failed", message: page.message });
      } else if (page.value.videos.length === 0 && offset > 0) {
        // The last video of the last page was deleted.
        setOffset(offset - PAGE_SIZE);
      } else {
        setLibrary({ phase: "ready", ...page.value });
      }
    });
    return () => {
      current = false;
    };
  }, [offset, version]);

  // An upload cannot continue without the page that shows it.
  useEffect(() => () => uploading.current?.abort(), []);

  const reload = useCallback(() => setVersion((version) => version + 1), []);

  const replace = useCallback((video: Video) => {
    setLibrary((library) =>
      library.phase === "ready"
        ? { ...library, videos: library.videos.map((old) => (old.id === video.id ? video : old)) }
        : library,
    );
  }, []);

  // Asks about changing videos only, so finished ones keep their thumbnail links.
  const changingIds =
    library.phase === "ready"
      ? library.videos.filter(isChanging).map((video) => video.id).join(",")
      : "";
  useEffect(() => {
    if (!changingIds) return;
    let timer: ReturnType<typeof setTimeout>;
    let current = true;
    const poll = async () => {
      const ids = changingIds.split(",");
      const answers = await Promise.all(ids.map(getVideo));
      if (!current) return;
      for (const answer of answers) if (answer.kind === "ok") replace(answer.value);
      if (answers.some((answer) => answer.kind === "failed" && answer.code === "video_not_found")) {
        reload();
      }
      timer = setTimeout(poll, POLL_INTERVAL_MS);
    };
    timer = setTimeout(poll, POLL_INTERVAL_MS);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [changingIds, reload, replace]);

  /** Returns whether the file arrived. */
  async function handleUpload(file: File): Promise<boolean> {
    const controller = new AbortController();
    uploading.current = controller;
    setUpload({ phase: "uploading", progress: 0 });

    const intent = await createUploadIntent(file);
    if (intent.kind === "failed") {
      setUpload({ phase: "failed", message: explain(intent) });
      return false;
    }
    const id = intent.value.video_id;
    const uploaded = await uploadFile(
      intent.value,
      file,
      (progress) => setUpload({ phase: "uploading", progress }),
      controller.signal,
    );
    if (uploaded.kind === "failed") {
      // Nothing arrived, so there is nothing worth keeping in the library.
      await deleteVideo(id);
      setUpload({ phase: "failed", message: uploaded.message });
      return false;
    }
    setUpload({ phase: "checking" });
    const completed = await completeUpload(id);
    // When this failed the video is listed as not uploaded, with a button to check again.
    setUpload(
      completed.kind === "ok"
        ? { phase: "idle" }
        : { phase: "failed", message: `the upload could not be confirmed: ${completed.message}` },
    );
    // Where the new video is.
    setOffset(0);
    reload();
    return true;
  }

  async function handleDelete(video: Video): Promise<string | null> {
    const deleted = await deleteVideo(video.id);
    if (deleted.kind === "failed" && deleted.code !== "video_not_found") return deleted.message;
    if (deleted.kind === "ok" && deleted.value) replace(deleted.value);
    else reload();
    return null;
  }

  async function handleCheck(video: Video): Promise<string | null> {
    const completed = await completeUpload(video.id);
    if (completed.kind === "failed") return completed.message;
    replace(completed.value);
    return null;
  }

  return (
    <section className="flex w-full max-w-4xl flex-col gap-6">
      <UploadForm
        accept={ACCEPTED_TYPES}
        state={upload}
        onUpload={handleUpload}
        onCancel={() => uploading.current?.abort()}
      />

      <h2 className="text-lg font-semibold">Your videos</h2>
      {library.phase === "loading" && <p role="status">Loading your videos…</p>}
      {library.phase === "failed" && (
        <p role="alert" className="text-sm text-red-600 dark:text-red-400">
          Could not load your videos: {library.message}.{" "}
          <button type="button" className="underline" onClick={reload}>
            Try again
          </button>
        </p>
      )}
      {library.phase === "ready" && library.total === 0 && (
        <p className="text-neutral-600 dark:text-neutral-400">
          No videos yet. Upload your first one above.
        </p>
      )}
      {library.phase === "ready" && library.total > 0 && (
        <>
          <ul className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
            {library.videos.map((video) => (
              <VideoCard key={video.id} video={video} onDelete={handleDelete} onCheck={handleCheck} />
            ))}
          </ul>
          {library.total > PAGE_SIZE && (
            <nav aria-label="Pages" className="flex items-center justify-center gap-4 text-sm">
              <button
                type="button"
                className="underline disabled:opacity-40"
                disabled={offset === 0}
                onClick={() => setOffset(offset - PAGE_SIZE)}
              >
                Newer
              </button>
              <span>
                {offset + 1}–{offset + library.videos.length} of {library.total}
              </span>
              <button
                type="button"
                className="underline disabled:opacity-40"
                disabled={offset + PAGE_SIZE >= library.total}
                onClick={() => setOffset(offset + PAGE_SIZE)}
              >
                Older
              </button>
            </nav>
          )}
        </>
      )}
    </section>
  );
}

/** Says what is wrong with the file rather than that "some fields" are not valid. */
function explain(failure: { message: string; fields?: Record<string, string> }): string {
  const { mime_type, file_size, filename } = failure.fields ?? {};
  if (mime_type) return "only MP4, MOV and WebM videos can be uploaded";
  if (file_size) {
    const limit = /at most (\d+) bytes/.exec(file_size)?.[1];
    return limit ? `the file is too large, the limit is ${formatBytes(Number(limit))}` : "the file is empty";
  }
  if (filename) return "the file has an unusual name, rename it and try again";
  return failure.message;
}
