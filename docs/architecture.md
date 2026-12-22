# Architecture notes: Milestone 1

ClipFlow is a modular monolith: one Rust codebase that will later run as two processes
(the HTTP API and a background publishing worker), one PostgreSQL database, one Redis.

## Backend modules

Each module hides as much as it can behind a small interface.

| Module | Interface | What it hides |
| --- | --- | --- |
| `config` | `load_dotenv()`, `Config::from_env() -> Result<Config, ConfigError>` | variable names, defaults, parsing and validation |
| `logging` | `init()` | log format, default filter, handling of an invalid `RUST_LOG` |
| `database` | `DataStores::connect(&Config)`, `DataStores::health()` | pool settings, Redis reconnects, timeouts, probe queries |
| `api` | `router(DataStores) -> Router` | routes, middleware, handlers, response shapes |
| `error` | `ServerError`, `ApiError` | how fatal errors are grouped, and how client errors become JSON responses |

`main.rs` wires these together: startup order, serving, and graceful shutdown.

### Decisions

- **One `DataStores` value for PostgreSQL and Redis.** Callers need "connected stores
  I can ask for health", not two clients to manage. Repositories (Milestone 2+) will be
  added to this module and read the pool from inside it.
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
- **No migrations run at startup.** `backend/migrations/` exists for `sqlx-cli`, but the
  milestone creates no tables, including SQLx's own bookkeeping table.
- **Folders only where there are several files.** `config.rs`, `logging.rs` and `error.rs` are single
  files; `api/` and `database/` are folders because they have submodules. The `domain/`
  folder from the milestone brief is left out until the first domain type exists (an empty
  module would only add noise).

## Frontend

- **The browser calls `/api/*` on the Next.js server, which proxies to the API**
  (`rewrites` in `next.config.ts`). There is no CORS configuration to maintain, and the
  API address (`BACKEND_URL`) stays server-side. Future auth cookies will be same-origin.
- **`checkBackendHealth()` never throws.** It returns `online`, `degraded` or
  `unreachable` with a reason, so the UI only renders states.

## Infrastructure

- PostgreSQL 17 and Redis 7.4 run in Docker Compose on a named network (`clipflow`),
  published on `127.0.0.1` only.
- Both have health checks and named volumes. Redis uses append-only persistence, because
  it will hold queued publishing jobs, and requires a password.
- The `infrastructure/` folder from the brief is left out: Compose lives at the root so
  `docker compose up` works from the repository root, and nothing else needs a home yet.
