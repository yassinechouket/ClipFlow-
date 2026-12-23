"use client";

import { useState } from "react";

import type { Video, VideoStatus } from "@/lib/videos";

import { formatBytes, formatDuration } from "./format";

const STATUS: Record<VideoStatus, { text: string; color: string }> = {
  PENDING_UPLOAD: { text: "Not uploaded", color: "text-amber-700 dark:text-amber-400" },
  UPLOADED: { text: "Waiting for processing…", color: "text-neutral-600 dark:text-neutral-400" },
  PROCESSING: { text: "Processing…", color: "text-neutral-600 dark:text-neutral-400" },
  READY: { text: "Ready", color: "text-emerald-700 dark:text-emerald-400" },
  FAILED: { text: "Processing failed", color: "text-red-600 dark:text-red-400" },
};

type Props = {
  video: Video;
  /** Both return what went wrong, or null. */
  onDelete: (video: Video) => Promise<string | null>;
  onCheck: (video: Video) => Promise<string | null>;
};

export function VideoCard({ video, onDelete, onCheck }: Props) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function run(action: (video: Video) => Promise<string | null>) {
    setBusy(true);
    setError(await action(video));
    setBusy(false);
  }

  const status = video.deleting
    ? { text: "Deleting…", color: "text-neutral-600 dark:text-neutral-400" }
    : STATUS[video.status];

  return (
    <li className="flex flex-col overflow-hidden rounded-lg border border-neutral-300 dark:border-neutral-700">
      <div className="relative flex aspect-video items-center justify-center bg-neutral-100 dark:bg-neutral-900">
        {video.thumbnail_url ? (
          // The link is signed and expires: Next.js must not fetch, resize or cache it.
          // eslint-disable-next-line @next/next/no-img-element
          <img
            src={video.thumbnail_url}
            alt={`First moments of ${video.original_filename}`}
            className="absolute inset-0 h-full w-full object-contain"
          />
        ) : (
          <span className="text-sm text-neutral-500">No preview</span>
        )}
      </div>
      <div className="flex flex-1 flex-col gap-2 p-4 text-sm">
        <h3 className="truncate font-medium" title={video.original_filename}>
          {video.original_filename}
        </h3>
        <p role="status" className={status.color}>
          {status.text}
        </p>
        {video.failure_reason && <p>{video.failure_reason}</p>}
        <p className="text-neutral-600 dark:text-neutral-400">
          {video.duration_seconds !== null && `${formatDuration(video.duration_seconds)} · `}
          {video.width !== null && `${video.width}×${video.height} · `}
          {formatBytes(video.file_size)}
        </p>
        {error && (
          <p role="alert" className="text-red-600 dark:text-red-400">
            That did not work: {error}.
          </p>
        )}
        {!video.deleting && (
          <div className="mt-auto flex gap-4 pt-2">
            {video.status === "PENDING_UPLOAD" && (
              <button type="button" className="underline" disabled={busy} onClick={() => run(onCheck)}>
                Check again
              </button>
            )}
            <button
              type="button"
              className="text-red-600 underline disabled:opacity-50 dark:text-red-400"
              disabled={busy}
              onClick={() => {
                if (window.confirm(`Delete ${video.original_filename}? This cannot be undone.`)) {
                  void run(onDelete);
                }
              }}
            >
              Delete
            </button>
          </div>
        )}
      </div>
    </li>
  );
}
