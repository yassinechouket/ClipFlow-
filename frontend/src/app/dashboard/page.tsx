import type { Metadata } from "next";

import { Dashboard } from "./dashboard";

export const metadata: Metadata = { title: "Dashboard · ClipFlow" };

export default function DashboardPage() {
  return (
    <main className="flex flex-1 flex-col items-center justify-center gap-6 px-6 py-16">
      <h1 className="text-2xl font-bold tracking-tight">Dashboard</h1>
      <Dashboard />
    </main>
  );
}
