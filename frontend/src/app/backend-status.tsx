"use client";

import { useCallback, useEffect, useState } from "react";

import { type BackendStatus, checkBackendHealth } from "@/lib/backend-health";

type State = { phase: "checking" } | { phase: "done"; result: BackendStatus; checkedAt: Date };

const LABELS: Record<BackendStatus["kind"], { text: string; dot: string }> = {
  online: { text: "API reachable", dot: "bg-emerald-500" },
  degraded: { text: "API reachable, a dependency is down", dot: "bg-amber-500" },
  unreachable: { text: "API not reachable", dot: "bg-red-500" },
};

export function BackendStatusPanel() {
  const [state, setState] = useState<State>({ phase: "checking" });

  const check = useCallback(async () => {
    setState({ phase: "checking" });
    const result = await checkBackendHealth();
    setState({ phase: "done", result, checkedAt: new Date() });
  }, []);

  useEffect(() => {
    // Initial check on page load; state is set only after the request resolves.
    let cancelled = false;
    checkBackendHealth().then((result) => {
      if (!cancelled) setState({ phase: "done", result, checkedAt: new Date() });
    });
    return () => {
      cancelled = true;
    };
  }, []);

  const label = state.phase === "done" ? LABELS[state.result.kind] : null;

  return (
    <section className="w-full max-w-md rounded-lg border border-neutral-300 p-6 dark:border-neutral-700">
      <h2 className="text-sm font-medium uppercase tracking-wide text-neutral-500">
        Backend connection
      </h2>

      <p className="mt-3 flex items-center gap-2 text-lg" role="status" aria-live="polite">
        <span
          className={`inline-block h-3 w-3 rounded-full ${label?.dot ?? "animate-pulse bg-neutral-400"}`}
        />
        {label?.text ?? "Checking…"}
      </p>

      {state.phase === "done" && state.result.kind !== "unreachable" && (
        <dl className="mt-3 grid grid-cols-2 gap-x-4 gap-y-1 text-sm text-neutral-600 dark:text-neutral-400">
          <dt>PostgreSQL</dt>
          <dd>{state.result.report.dependencies.postgres}</dd>
          <dt>Redis</dt>
          <dd>{state.result.report.dependencies.redis}</dd>
          <dt>API version</dt>
          <dd>{state.result.report.version}</dd>
        </dl>
      )}
      {state.phase === "done" && state.result.kind === "unreachable" && (
        <p className="mt-3 text-sm text-neutral-600 dark:text-neutral-400">
          {state.result.reason}
        </p>
      )}
      {state.phase === "done" && (
        <p className="mt-3 text-xs text-neutral-500">
          Last checked {state.checkedAt.toLocaleTimeString()}
        </p>
      )}

      <button
        type="button"
        onClick={check}
        disabled={state.phase === "checking"}
        className="mt-5 rounded-md bg-neutral-900 px-4 py-2 text-sm font-medium text-white hover:bg-neutral-700 disabled:opacity-50 dark:bg-neutral-100 dark:text-neutral-900 dark:hover:bg-neutral-300"
      >
        {state.phase === "checking" ? "Checking…" : "Check backend health"}
      </button>
    </section>
  );
}
