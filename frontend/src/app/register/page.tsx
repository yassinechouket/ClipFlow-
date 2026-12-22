import type { Metadata } from "next";
import Link from "next/link";

import { CredentialsForm } from "../credentials-form";

export const metadata: Metadata = { title: "Create an account · ClipFlow" };

export default function RegisterPage() {
  return (
    <main className="flex flex-1 flex-col items-center justify-center gap-6 px-6 py-16">
      <h1 className="text-2xl font-bold tracking-tight">Create an account</h1>
      <CredentialsForm mode="register" />
      <p className="text-sm text-neutral-600 dark:text-neutral-400">
        Already registered?{" "}
        <Link href="/login" className="font-medium underline underline-offset-4">
          Log in
        </Link>
      </p>
    </main>
  );
}
