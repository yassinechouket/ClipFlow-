// How the typed clients in this folder talk to the backend: through the proxy configured in
// next.config.ts, with the session cookie, and without ever throwing.

/** `code` is the backend's name for the problem; it is missing when there was no answer. */
export type Failure = {
  kind: "failed";
  message: string;
  code?: string;
  fields?: Record<string, string>;
};

export type Answer = { ok: boolean; status: number; body: unknown };

const TIMEOUT_MS = 20_000;

/** `path` follows /api/v1/. Returns null when the server did not answer. */
export async function send(
  method: "GET" | "POST" | "DELETE",
  path: string,
  body?: object,
): Promise<Answer | null> {
  try {
    const response = await fetch(`/api/v1/${path}`, {
      method,
      credentials: "include",
      cache: "no-store",
      headers: body && { "Content-Type": "application/json" },
      body: body && JSON.stringify(body),
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
    // Some answers (204) have no body, and the proxy's own errors are not JSON.
    const json: unknown = await response.json().catch(() => null);
    return { ok: response.ok, status: response.status, body: json };
  } catch {
    return null;
  }
}

export function toFailure(answer: Answer | null): Failure {
  if (isApiError(answer?.body)) {
    const { message, error, fields } = answer.body;
    return { kind: "failed", message, code: error, fields };
  }
  return { kind: "failed", message: "ClipFlow is not reachable right now, try again later" };
}

function isApiError(
  value: unknown,
): value is { message: string; error?: string; fields?: Record<string, string> } {
  return typeof value === "object" && value !== null && "message" in value &&
    typeof value.message === "string";
}
