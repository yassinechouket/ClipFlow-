// Client for the backend's GET /health, reached through the /api proxy
// configured in next.config.ts.

export type DependencyStatus = "up" | "down";

export type HealthReport = {
  status: "ok" | "degraded";
  service: string;
  version: string;
  dependencies: { postgres: DependencyStatus; redis: DependencyStatus };
};

export type BackendStatus =
  | { kind: "online"; report: HealthReport }
  | { kind: "degraded"; report: HealthReport }
  | { kind: "unreachable"; reason: string };

const TIMEOUT_MS = 5000;

/** Never throws: every failure becomes `{ kind: "unreachable" }` with a reason. */
export async function checkBackendHealth(): Promise<BackendStatus> {
  let response: Response;
  try {
    response = await fetch("/api/health", {
      cache: "no-store",
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
  } catch (error) {
    const timedOut = error instanceof DOMException && error.name === "TimeoutError";
    return {
      kind: "unreachable",
      reason: timedOut ? `no answer within ${TIMEOUT_MS / 1000}s` : "network error",
    };
  }

  // The API answers 200 (all up) or 503 (degraded) with the same JSON body;
  // anything else, such as the proxy's own error page, means it is not reachable.
  const report = await response.json().catch(() => null);
  if (!isHealthReport(report)) {
    return { kind: "unreachable", reason: `HTTP ${response.status} from the API proxy` };
  }
  return report.status === "ok" ? { kind: "online", report } : { kind: "degraded", report };
}

function isHealthReport(value: unknown): value is HealthReport {
  if (typeof value !== "object" || value === null) return false;
  const v = value as Record<string, unknown>;
  const deps = v.dependencies as Record<string, unknown> | undefined;
  return (
    (v.status === "ok" || v.status === "degraded") &&
    typeof deps === "object" &&
    deps !== null &&
    (deps.postgres === "up" || deps.postgres === "down") &&
    (deps.redis === "up" || deps.redis === "down")
  );
}
