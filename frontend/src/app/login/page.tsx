import type { Metadata } from "next";
import Link from "next/link";

import { CredentialsForm } from "../credentials-form";

export const metadata: Metadata = { title: "Log in · ClipFlow" };

export default function LoginPage() {
  return (
    <main className="flex flex-1 flex-col items-center justify-center gap-6 px-6 py-16">
      <h1 className="text-2xl font-bold tracking-tight">Log in</h1>
      <CredentialsForm mode="login" />
      <p className="text-sm text-neutral-600 dark:text-neutral-400">
        No account yet?{" "}
        <Link href="/register" className="font-medium underline underline-offset-4">
          Create one
        </Link>
      </p>
    </main>
  );
}
