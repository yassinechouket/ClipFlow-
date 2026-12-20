import path from "node:path";

import type { NextConfig } from "next";

// Server-side only (no NEXT_PUBLIC_ prefix): the browser never sees the backend
// address, it calls /api/* on this app and Next.js proxies the request.
// Read when the server starts (`next dev`) or at build time (`next build`).
const backendUrl = process.env.BACKEND_URL ?? "http://127.0.0.1:8080";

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
    return [{ source: "/api/:path*", destination: `${backendUrl}/:path*` }];
  },
};

export default nextConfig;
