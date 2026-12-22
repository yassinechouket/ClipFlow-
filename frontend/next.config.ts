import path from "node:path";

import type { NextConfig } from "next";

// Server-side only (no NEXT_PUBLIC_ prefix): the browser never sees the backend
// address, it calls /api/* on this app and Next.js proxies the request.
// Read when the server starts (`next dev`) or at build time (`next build`).
// A trailing slash is dropped: the API would see //health and answer 404.
const backendUrl = (process.env.BACKEND_URL ?? "http://127.0.0.1:8080").replace(/\/+$/, "");

const nextConfig: NextConfig = {
  cacheComponents: true,
  partialPrefetching: true,
  turbopack: {
    // Pin the root to this folder so a lockfile higher up the tree is never picked.
    root: path.join(__dirname),
    rules: {
      "*.css": {
        loaders: ["@tailwindcss/turbopack"],
        as: "*.css",
      },
    },
  },
  async rewrites() {
    return [
      { source: "/api/health", destination: `${backendUrl}/health` },
      { source: "/api/v1/:path*", destination: `${backendUrl}/api/v1/:path*` },
    ];
  },
};

export default nextConfig;
