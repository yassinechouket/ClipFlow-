"use client";

import { type SubmitEvent, useRef, useState } from "react";

import { formatBytes } from "./format";

export type UploadState =
  | { phase: "idle" }
  | { phase: "uploading"; progress: number }
  | { phase: "checking" }
  | { phase: "failed"; message: string };

type Props = {
  accept: string;
  state: UploadState;
  /** Returns whether the file arrived. If not, it stays selected for another try. */
  onUpload: (file: File) => Promise<boolean>;
  onCancel: () => void;
};

export function UploadForm({ accept, state, onUpload, onCancel }: Props) {
  const [file, setFile] = useState<File | null>(null);
  const input = useRef<HTMLInputElement>(null);
  const busy = state.phase === "uploading" || state.phase === "checking";

  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!file) return;
    if (!(await onUpload(file))) return;
    setFile(null);
    if (input.current) input.current.value = "";
  }

  const percent = state.phase === "uploading" ? Math.round(state.progress * 100) : 100;

  return (
    <form
      onSubmit={submit}
      className="flex flex-col gap-4 rounded-lg border border-neutral-300 p-6 dark:border-neutral-700"
    >
      <label htmlFor="video-file" className="text-lg font-semibold">
        Upload a video
      </label>
      <input
        ref={input}
        id="video-file"
        type="file"
        accept={accept}
        disabled={busy}
        onChange={(event) => setFile(event.target.files?.[0] ?? null)}
        className="text-sm file:mr-4 file:rounded-md file:border-0 file:bg-neutral-200 file:px-4 file:py-2 file:text-sm file:font-medium dark:file:bg-neutral-800 dark:file:text-neutral-100"
      />
      {file && (
        <p className="text-sm break-all text-neutral-600 dark:text-neutral-400">
          {file.name} · {formatBytes(file.size)}
        </p>
      )}
      {busy && (
        <div className="flex flex-col gap-1">
          <progress
            aria-label="Upload progress"
            className="h-2 w-full accent-emerald-600"
            max={100}
            value={percent}
          />
          <p role="status" className="text-sm">
            {state.phase === "checking" ? "Checking the upload…" : `Uploading… ${percent}%`}
          </p>
        </div>
      )}
      {state.phase === "failed" && (
        <p role="alert" className="text-sm text-red-600 dark:text-red-400">
          Upload failed: {state.message}.
        </p>
      )}
      <div className="flex gap-3">
        <button
          type="submit"
          disabled={!file || busy}
          className="rounded-md bg-neutral-900 px-4 py-2 text-sm font-medium text-white hover:bg-neutral-700 disabled:opacity-50 dark:bg-neutral-100 dark:text-neutral-900 dark:hover:bg-neutral-300"
        >
          {busy ? "Uploading…" : "Upload"}
        </button>
        {state.phase === "uploading" && (
          <button type="button" onClick={onCancel} className="text-sm underline">
            Cancel
          </button>
        )}
      </div>
    </form>
  );
}
