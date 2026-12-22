// Client for the backend's /api/v1/auth endpoints, reached through the proxy configured in
// next.config.ts. The session lives in an HttpOnly cookie: this code never sees the token.

export type User = { id: string; email: string; created_at: string };

export type Credentials = { email: string; password: string };

/** What is wrong with each field, worded to follow the field's name. */
export type FieldErrors = { email?: string; password?: string };

export type Failure = { kind: "failed"; message: string; fields?: FieldErrors };

export type AuthResult = { kind: "ok" } | Failure;

export type SessionResult = { kind: "authenticated"; user: User } | { kind: "anonymous" } | Failure;

const TIMEOUT_MS = 10_000;

/** Never throws, like every function here. Does not log in. */
export async function register(credentials: Credentials): Promise<AuthResult> {
  return toResult(await send("POST", "register", credentials));
}

export async function login(credentials: Credentials): Promise<AuthResult> {
  return toResult(await send("POST", "login", credentials));
}

export async function logout(): Promise<AuthResult> {
  return toResult(await send("POST", "logout"));
}

/** Who is logged in, according to the backend. */
export async function currentSession(): Promise<SessionResult> {
  const answer = await send("GET", "me");
  if (answer?.status === 401) return { kind: "anonymous" };
  if (answer?.ok && isUser(answer.body)) return { kind: "authenticated", user: answer.body };
  return toFailure(answer);
}

type Answer = { ok: boolean; status: number; body: unknown };

/** Returns null when the server did not answer. */
async function send(
  method: "GET" | "POST",
  endpoint: string,
  body?: Credentials,
): Promise<Answer | null> {
  try {
    const response = await fetch(`/api/v1/auth/${endpoint}`, {
      method,
      credentials: "include",
      cache: "no-store",
      headers: body && { "Content-Type": "application/json" },
      body: body && JSON.stringify(body),
      signal: AbortSignal.timeout(TIMEOUT_MS),
    });
    // Logout answers 204 without a body, and the proxy's own errors are not JSON.
    const json: unknown = await response.json().catch(() => null);
    return { ok: response.ok, status: response.status, body: json };
  } catch {
    return null;
  }
}

function toResult(answer: Answer | null): AuthResult {
  return answer?.ok ? { kind: "ok" } : toFailure(answer);
}

function toFailure(answer: Answer | null): Failure {
  if (isApiError(answer?.body)) {
    return { kind: "failed", message: answer.body.message, fields: answer.body.fields };
  }
  return { kind: "failed", message: "ClipFlow is not reachable right now, try again later" };
}

function isApiError(value: unknown): value is { message: string; fields?: FieldErrors } {
  return typeof value === "object" && value !== null && "message" in value &&
    typeof value.message === "string";
}

function isUser(value: unknown): value is User {
  return typeof value === "object" && value !== null && "id" in value && "email" in value &&
    typeof value.id === "string" && typeof value.email === "string";
}
