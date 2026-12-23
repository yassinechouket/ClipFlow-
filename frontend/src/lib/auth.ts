// Client for the backend's /api/v1/auth endpoints, reached through the proxy configured in
// next.config.ts. The session lives in an HttpOnly cookie: this code never sees the token.

import { type Answer, type Failure as ApiFailure, send as sendTo, toFailure } from "./api";

export type User = { id: string; email: string; created_at: string };

export type Credentials = { email: string; password: string };

/** What is wrong with each field, worded to follow the field's name. */
export type FieldErrors = { email?: string; password?: string };

export type Failure = ApiFailure & { fields?: FieldErrors };

export type AuthResult = { kind: "ok" } | Failure;

export type SessionResult = { kind: "authenticated"; user: User } | { kind: "anonymous" } | Failure;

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

function send(method: "GET" | "POST", endpoint: string, body?: Credentials) {
  return sendTo(method, `auth/${endpoint}`, body);
}

function toResult(answer: Answer | null): AuthResult {
  return answer?.ok ? { kind: "ok" } : toFailure(answer);
}

function isUser(value: unknown): value is User {
  return typeof value === "object" && value !== null && "id" in value && "email" in value &&
    typeof value.id === "string" && typeof value.email === "string";
}
