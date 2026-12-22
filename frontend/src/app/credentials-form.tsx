"use client";

import { useRouter } from "next/navigation";
import { type SubmitEvent, useLayoutEffect, useState } from "react";

import { type Failure, login, register } from "@/lib/auth";

type State = { phase: "editing"; failure: Failure | null } | { phase: "submitting" };

const EMPTY: State = { phase: "editing", failure: null };

const TEXT = {
  login: { submit: "Log in", submitting: "Logging in…", autoComplete: "current-password" },
  register: { submit: "Create account", submitting: "Creating…", autoComplete: "new-password" },
};

/** Next.js keeps visited pages mounted but hidden: do not leave a typed password in them. */
function resetOnHide(form: HTMLFormElement | null) {
  return () => form?.reset();
}

export function CredentialsForm({ mode }: { mode: "login" | "register" }) {
  const router = useRouter();
  const [state, setState] = useState<State>(EMPTY);

  // Runs when the page is hidden, for the same reason: drops old errors.
  useLayoutEffect(() => () => setState(EMPTY), []);

  async function submit(event: SubmitEvent<HTMLFormElement>) {
    event.preventDefault();
    const form = new FormData(event.currentTarget);
    const credentials = {
      email: String(form.get("email")),
      password: String(form.get("password")),
    };
    setState({ phase: "submitting" });

    if (mode === "register") {
      const registered = await register(credentials);
      if (registered.kind === "failed") {
        setState({ phase: "editing", failure: registered });
        return;
      }
    }
    const loggedIn = await login(credentials);
    if (loggedIn.kind === "ok") {
      router.replace("/dashboard");
    } else if (mode === "register") {
      // The account exists now, so submitting this form again could not work.
      router.replace("/login");
    } else {
      setState({ phase: "editing", failure: loggedIn });
    }
  }

  const text = TEXT[mode];
  const failure = state.phase === "editing" ? state.failure : null;
  const submitting = state.phase === "submitting";

  return (
    // method="post": submitted before the script loads, a form defaults to GET, which would
    // put the password in the URL.
    <form
      ref={resetOnHide}
      method="post"
      onSubmit={submit}
      className="flex w-full max-w-sm flex-col gap-4"
    >
      <Field name="email" label="Email" type="email" autoComplete="email" error={failure?.fields?.email} />
      <Field
        name="password"
        label="Password"
        type="password"
        autoComplete={text.autoComplete}
        hint={mode === "register" ? "At least 12 characters." : undefined}
        error={failure?.fields?.password}
      />
      {failure && !failure.fields && (
        <p role="alert" className="text-sm text-red-600 dark:text-red-400">
          {sentence(failure.message)}
        </p>
      )}
      <button
        type="submit"
        disabled={submitting}
        className="rounded-md bg-neutral-900 px-4 py-2 text-sm font-medium text-white hover:bg-neutral-700 disabled:opacity-50 dark:bg-neutral-100 dark:text-neutral-900 dark:hover:bg-neutral-300"
      >
        {submitting ? text.submitting : text.submit}
      </button>
    </form>
  );
}

type FieldProps = {
  name: string;
  label: string;
  type: string;
  autoComplete: string;
  hint?: string;
  error?: string;
};

function Field({ name, label, type, autoComplete, hint, error }: FieldProps) {
  const note = error ? `${label} ${error}.` : hint;
  return (
    <div className="flex flex-col gap-1">
      <label htmlFor={name} className="text-sm font-medium">
        {label}
      </label>
      <input
        id={name}
        name={name}
        type={type}
        autoComplete={autoComplete}
        required
        aria-invalid={error !== undefined}
        aria-describedby={note && `${name}-note`}
        className="rounded-md border border-neutral-300 bg-transparent px-3 py-2 aria-invalid:border-red-500 dark:border-neutral-700"
      />
      {note && (
        <p
          id={`${name}-note`}
          role={error ? "alert" : undefined}
          className={`text-sm ${error ? "text-red-600 dark:text-red-400" : "text-neutral-500"}`}
        >
          {note}
        </p>
      )}
    </div>
  );
}

function sentence(message: string): string {
  return `${message.charAt(0).toUpperCase()}${message.slice(1)}.`;
}
