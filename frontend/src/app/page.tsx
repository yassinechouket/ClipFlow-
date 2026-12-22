import Link from "next/link";

import { BackendStatusPanel } from "./backend-status";

export default function Home() {
  return (
    <main className="flex flex-1 flex-col items-center justify-center gap-8 px-6 py-16">
      <header className="text-center">
        <h1 className="text-4xl font-bold tracking-tight">ClipFlow</h1>
        <p className="mt-3 text-lg text-neutral-600 dark:text-neutral-400">
          One upload. Multiple platforms. One dashboard.
        </p>
      </header>
      <nav className="flex gap-6 text-sm font-medium underline underline-offset-4">
        <Link href="/login">Log in</Link>
        <Link href="/register">Create an account</Link>
        <Link href="/dashboard">Dashboard</Link>
      </nav>
      <BackendStatusPanel />
    </main>
  );
}
