# Architecture notes

ClipFlow is a modular monolith: one Rust codebase that will later run as two processes
(the HTTP API and a background publishing worker), one PostgreSQL database, one Redis.

## Diagrams

The project at a glance, as built today (Milestone 2). The sections below explain why.
Update these diagrams in the same change as the code they describe.

### The whole system

```mermaid
flowchart LR
    browser["Browser"]
    next["Next.js frontend<br/>localhost:3000"]
    api["Rust API (Axum)<br/>127.0.0.1:8080"]
    pg[("PostgreSQL<br/>users, sessions")]
    redis[("Redis<br/>health check only for now")]

    browser -->|"pages and /api/*"| next
    next -->|"proxies /api/health and /api/v1/*"| api
    api -->|SQL| pg
    api -->|PING| redis
```

### Pages and endpoints

```mermaid
flowchart LR
    subgraph pages["Frontend pages"]
        home["/"]
        register["/register"]
        login["/login"]
        dashboard["/dashboard"]
    end
    subgraph endpoints["API endpoints"]
        health["GET /health"]
        reg["POST /api/v1/auth/register"]
        log["POST /api/v1/auth/login"]
        me["GET /api/v1/auth/me"]
        out["POST /api/v1/auth/logout"]
    end

    home --> health
    register --> reg
    register --> log
    login --> log
    dashboard --> me
    dashboard --> out
```

### Backend modules

An arrow means "uses". `config`, `logging` and `error` are left out to keep it readable.

```mermaid
flowchart TD
    main["main.rs<br/>start, serve, shut down"]
    api["api<br/>routes and handlers"]
    middleware["middleware<br/>current user, origin check"]
    security["security<br/>passwords, session tokens"]
    database["database<br/>all SQL"]
    domain["domain<br/>User, Email"]

    main --> api
    main --> database
    api --> middleware
    api --> security
    api --> database
    api --> domain
    middleware --> security
    middleware --> database
    database --> domain
```

### Logging in, then opening the dashboard

```mermaid
sequenceDiagram
    participant B as Browser
    participant A as API (through the Next.js proxy)
    participant D as PostgreSQL

    B->>A: POST /api/v1/auth/login (email, password)
    A->>A: check Origin
    A->>D: find user by email
    D-->>A: user and Argon2id hash
    A->>A: verify password, make random token
    A->>D: store SHA-256 of the token
    A-->>B: 200 and HttpOnly session cookie

    B->>A: GET /api/v1/auth/me (cookie)
    A->>D: find unexpired session by token hash
    alt session found
        A-->>B: 200 and the user
    else no session
        A-->>B: 401, the page goes to /login
    end
```

### Database

```mermaid
erDiagram
    users ||--o{ user_sessions : has
    users {
        uuid id PK
        text email UK
        text password_hash
        timestamptz created_at
        timestamptz updated_at
    }
    user_sessions {
        uuid id PK
        uuid user_id FK
        bytea session_token_hash UK
        timestamptz expires_at
        timestamptz created_at
    }
```

## Backend modules

Each module hides as much as it can behind a small interface.

| Module | Interface | What it hides |
| --- | --- | --- |
| `config` | `load_dotenv()`, `Config::from_env() -> Result<Config, ConfigError>` | variable names, defaults, parsing and validation |
| `logging` | `init()` | log format, default filter, handling of an invalid `RUST_LOG` |
| `database` | `DataStores`: `connect(&Config)`, `migrate()`, `health()`, and one method per query | pool settings, Redis reconnects, timeouts, SQL |
| `domain` | `User`, `Email::parse` | what counts as a valid address, and its stored form |
| `security` | `password::{weakness, hash, verify}`, `SessionToken`, `SessionCookie` | Argon2 parameters and threads, token format, cookie name and attributes |
| `middleware` | `CurrentUser` extractor, `require_frontend_origin` | how a request is matched to a session |
| `api` | `router(AppState) -> Router` | routes, handlers, request and response shapes |
| `error` | `ServerError`, `ApiError` | how fatal errors are grouped, and how client errors become JSON responses |

`main.rs` wires these together: startup order, serving, and graceful shutdown.

### Decisions

- **One `DataStores` value for PostgreSQL and Redis.** Callers need "connected stores
  I can ask for health", not two clients to manage. Queries are methods on it, in
  `users.rs` and `sessions.rs`, so no other module sees the pool or writes SQL.
- **No traits or mocks at the data-store seam yet.** There is one real implementation of
  each store and nothing varies; a trait would be a seam with a single adapter. Add one when
  a second implementation exists (for example an in-memory fake for tests).
- **Fail fast at startup, degrade at runtime.** The API refuses to start if a store is
  unreachable or misconfigured, so a bad `.env` is caught immediately. Once running, a store
  that goes down is reported by `/health` (503, `degraded`) instead of crashing the process,
  and connections recover on their own.
- **Startup checks use one plain connection per store.** The PostgreSQL pool and the Redis
  auto-reconnecting connection both retry failures, which hides the cause (a refused
  connection was reported as a timeout). They are only opened once the plain check succeeds.
- **Logs leave out values that can be secret.** Request logs leave out the query string, which will carry
  OAuth codes, and `.env` errors do not quote the offending line.
- **`/health` reports dependencies.** It returns the same JSON body on 200 and 503 so
  clients (the frontend, a load balancer, an uptime check) parse one shape. Probe errors are
  logged on the server, never returned to the client.
- **`config` reads from a lookup function.** `from_env` passes `std::env::var`; tests pass
  a map. No test touches the process environment.
- **The API applies migrations when it starts.** They are embedded in the binary, so code and
  schema cannot be out of step and nobody has to install `sqlx-cli`. SQLx takes a database
  lock, so several instances can start together. `.gitattributes` keeps migration files in LF:
  SQLx compares checksums, and Windows checkouts would otherwise differ from Linux ones.
- **SQL is checked by tests, not at compile time.** The `query!` macros would need a live
  database, or generated files kept up to date, for every build.
- **Folders only where there are several files.** `config.rs`, `logging.rs` and `error.rs` are single
  files; the others are folders because they have submodules.

## Authentication

A login creates a random 256-bit token. The browser keeps it in a cookie, PostgreSQL keeps its
SHA-256. A protected handler takes a `CurrentUser` argument: the extractor hashes the cookie's
token, finds a session that has not expired, and answers 401 otherwise.

- **Sessions in PostgreSQL, not JWTs.** Logging out takes effect at once, because every request
  checks the row. The cost is one indexed query per request.
- **SHA-256 for tokens, Argon2id for passwords.** A random token cannot be guessed, so a slow
  hash would only slow down every request. Passwords can be, so theirs is slow: 19 MiB and 2
  passes, the OWASP recommendation. It runs outside the async threads, at most one per core.
- **Sessions last 7 days, and activity does not extend them.** The database clock decides.
  A user's expired sessions are deleted at their next login, so no cleanup job is needed.
- **Every login makes a new token** and ends the session the browser had. A token planted
  before login (session fixation) is therefore useless afterwards.
- **CSRF: `SameSite=Lax` plus an `Origin` check.** Every request under `/api/v1` that is not
  `GET`, `HEAD`, `OPTIONS` or `TRACE` must carry the frontend's `Origin`. Browsers set that header and
  pages cannot change it, so no CSRF token has to be handed out. A missing header is refused
  too. The rule this relies on: `GET` handlers never change anything.
- **`Lax` rather than `Strict`**, because OAuth providers will redirect people back here from
  another site, and they must arrive logged in.
- **The scheme of `FRONTEND_ORIGIN` decides whether cookies are `Secure`.** The API refuses
  `http` for anything but localhost, so there is no separate switch to forget in production.
  Over HTTPS the cookie also has the `__Host-` prefix, which stops other subdomains setting it.
- **CORS allows exactly `FRONTEND_ORIGIN`, with credentials.** The frontend itself goes through
  the Next.js proxy and does not need it; it is for pages that call the API directly.
- **Login does not reveal who is registered, registration does.** Login gives one answer, after
  the same work, for an unknown email and a wrong password. Registration has to refuse a
  duplicate; hiding that needs a confirmation email, which ClipFlow cannot send yet.

## Frontend

- **The browser calls `/api/health` and `/api/v1/*` on the Next.js server, which proxies to the
  API** (`rewrites` in `next.config.ts`). The API address (`BACKEND_URL`) stays server-side and
  the session cookie is same-origin.
- **`checkBackendHealth()` never throws.** It returns `online`, `degraded` or
  `unreachable` with a reason, so the UI only renders states. `lib/auth.ts` works the same way.
- **The dashboard asks `/me` in the browser and redirects on 401.** That is a convenience; the
  protection is the API refusing the request.
- **Pages reset themselves when hidden.** Next.js keeps recently visited pages mounted, so the
  login form clears the password and the dashboard forgets the user when you leave them.

## Infrastructure

- PostgreSQL 17 and Redis 7.4 run in Docker Compose on a named network (`clipflow`),
  published on `127.0.0.1` only.
- Both have health checks and named volumes. Redis uses append-only persistence, because
  it will hold queued publishing jobs, and requires a password.
- The `infrastructure/` folder from the brief is left out: Compose lives at the root so
  `docker compose up` works from the repository root, and nothing else needs a home yet.
