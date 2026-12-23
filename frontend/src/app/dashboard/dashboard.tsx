"use client";

import { useRouter } from "next/navigation";
import { useLayoutEffect, useState } from "react";

import { currentSession, logout, type User } from "@/lib/auth";

import { VideoLibrary } from "./video-library";

type State =
  | { phase: "checking" }
  | { phase: "ready"; user: User; loggingOut: boolean; error?: string }
  | { phase: "failed"; message: string };

const CHECKING: State = { phase: "checking" };

const BUTTON =
  "rounded-md bg-neutral-900 px-4 py-2 text-sm font-medium text-white hover:bg-neutral-700 disabled:opacity-50 dark:bg-neutral-100 dark:text-neutral-900 dark:hover:bg-neutral-300";

/**
 * Shows nothing about the user until the backend confirms the session. The redirect is a
 * convenience: what protects the data is that the API refuses requests without a session.
 */
export function Dashboard() {
  const router = useRouter();
  const [state, setState] = useState<State>(CHECKING);
  const [attempt, setAttempt] = useState(0);

  useLayoutEffect(() => {
    let current = true;
    currentSession().then((session) => {
      if (!current) return;
      if (session.kind === "authenticated") {
        setState({ phase: "ready", user: session.user, loggingOut: false });
      } else if (session.kind === "anonymous") {
        router.replace("/login");
      } else {
        setState({ phase: "failed", message: session.message });
      }
    });
    return () => {
      // Next.js keeps this page mounted but hidden after leaving it. Forget the user, so the
      // next one to log in never sees them, and check again when the page is shown.
      current = false;
      setState(CHECKING);
    };
  }, [router, attempt]);

  if (state.phase === "checking") {
    return <p role="status">Checking your session…</p>;
  }

  if (state.phase === "failed") {
    return (
      <>
        <p role="alert">Could not check your session: {state.message}.</p>
        <button type="button" className={BUTTON} onClick={() => setAttempt(attempt + 1)}>
          Try again
        </button>
      </>
    );
  }

  const { user, loggingOut, error } = state;

  async function handleLogout() {
    setState({ phase: "ready", user, loggingOut: true });
    const result = await logout();
    if (result.kind === "ok") {
      router.replace("/login");
    } else {
      setState({ phase: "ready", user, loggingOut: false, error: result.message });
    }
  }

  return (
    <>
      <p>
        Logged in as <strong>{user.email}</strong>
      </p>
      {error && (
        <p role="alert" className="text-sm text-red-600 dark:text-red-400">
          You are still logged in: {error}.
        </p>
      )}
      <button type="button" className={BUTTON} onClick={handleLogout} disabled={loggingOut}>
        {loggingOut ? "Logging out…" : "Log out"}
      </button>
      <VideoLibrary />
    </>
  );
}
