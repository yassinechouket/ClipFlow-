# ClipFlow

Upload a short video once and publish it to several social platforms (first: YouTube
channels and Facebook Pages Reels).

This repository is at **Milestone 2: authentication and database foundation**. On top of the
development environment (a Rust API, a Next.js frontend, and PostgreSQL and Redis in Docker
Compose), people can register, log in, see a protected dashboard and log out. There are no
social accounts, uploads or publishing yet.

## Prerequisites

| Tool | Version | Used for |
| --- | --- | --- |
| [Rust](https://rustup.rs) (stable, via rustup) | 1.94 or newer | the API |
| [Node.js](https://nodejs.org) | 20.19+, 22.13+ or 24+ (tested on 22) | the frontend |
| [Docker](https://docs.docker.com/get-docker/) with Compose v2 | Docker Desktop on Windows/macOS | PostgreSQL and Redis |

## Project structure

```
.
├── backend/                 Rust API (Axum, Tokio, SQLx, redis)
│   ├── Cargo.toml
│   ├── migrations/          SQLx migrations, applied when the API starts
│   └── src/
│       ├── main.rs          startup order, serving and graceful shutdown
│       ├── config.rs        loads .env and reads environment variables into Config
│       ├── logging.rs       log format and RUST_LOG filter
│       ├── error.rs         ServerError (fatal) and ApiError (JSON error responses)
│       ├── api/             router and HTTP handlers (health, auth)
│       ├── middleware/      CurrentUser extractor and the request origin check
│       ├── domain/          User and Email
│       ├── security/        password hashing, session tokens and their cookie
│       └── database/        DataStores: connections, health probes and every SQL query
├── frontend/                Next.js (App Router), TypeScript, Tailwind CSS
│   ├── next.config.ts       proxies /api/* to the Rust API
│   └── src/
│       ├── app/             homepage, login, register and dashboard pages
│       └── lib/             typed clients for the API
├── docs/
│   └── architecture.md      design decisions
├── docker-compose.yml       PostgreSQL and Redis for development
├── .env.example             Compose and API variables, with placeholder values
└── README.md
```

## Setup

### 1. Configure environment variables

```powershell
Copy-Item .env.example .env
```

On macOS/Linux: `cp .env.example .env`.

Edit `.env` and replace both placeholder passwords. `DATABASE_URL` and `REDIS_URL` must
use the same passwords as `POSTGRES_PASSWORD` and `REDIS_PASSWORD`. Passwords made of
letters and digits are simplest: other characters must be percent-encoded in the URLs.

`.env` is git-ignored. Never commit it.

### 2. Start PostgreSQL and Redis

```powershell
docker compose up -d
```

Wait until both are `healthy` (takes a few seconds) before starting the API:

```powershell
docker compose ps
```

Both listen on `127.0.0.1` only. Data persists in the Docker volumes
`clipflow_postgres-data` and `clipflow_redis-data` across restarts. `docker compose down`
keeps the data; `docker compose down -v` deletes it.

### 3. Run the API

```powershell
cd backend
cargo run
```

The API reads `.env` from the repository root (it searches parent folders), connects to
PostgreSQL and Redis, applies pending database migrations, and refuses to start if any of
that fails. When it is ready it
logs `ClipFlow API listening address=127.0.0.1:8080`. It then logs one line per request, with
the path but not the query string. Stop it with Ctrl+C.

### 4. Run the frontend

In a second terminal:

```powershell
cd frontend
npm install
npm run dev
```

Open http://localhost:3000.

## Verify that everything works

1. `docker compose ps` shows `postgres` and `redis` as `healthy`.
2. The API answers:

   ```powershell
   curl.exe -i http://127.0.0.1:8080/health
   ```

   Expected: `HTTP/1.1 200 OK` and

   ```json
   {"status":"ok","service":"clipflow-api","version":"0.1.0","dependencies":{"postgres":"up","redis":"up"}}
   ```

3. The frontend proxy reaches the API: `curl.exe http://localhost:3000/api/health` returns
   the same JSON.
4. http://localhost:3000 shows a green **API reachable** status with PostgreSQL and
   Redis `up`. **Check backend health** runs the check again.

What the failure cases look like:

| Situation | `GET /health` | Homepage |
| --- | --- | --- |
| Everything up | `200`, `"status":"ok"` | green: API reachable |
| PostgreSQL or Redis down while the API runs | `503`, `"status":"degraded"`, that store `"down"` | amber: a dependency is down |
| API not running | no answer | red: API not reachable |

The API recovers by itself when a store comes back.

Backend checks. The auth tests need PostgreSQL to be running: each creates its own temporary
database on the server in `DATABASE_URL`. The `clipflow` database only gets a `_sqlx_test`
schema, where SQLx keeps track of them; its tables are not touched.
A failed test leaves its `_sqlx_test_*` database behind so you can inspect it; the next run
cleans it up.

```powershell
cd backend
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

Frontend checks:

```powershell
cd frontend
npm run lint
npm run build
```

## Authentication API

| Endpoint | Success | Errors |
| --- | --- | --- |
| `POST /api/v1/auth/register` | `201` and the user | `409 email_taken`, `422 validation_failed` with `fields` |
| `POST /api/v1/auth/login` | `200`, the user, and the session cookie | `401 invalid_credentials` |
| `GET /api/v1/auth/me` | `200` and the user | `401 unauthenticated` |
| `POST /api/v1/auth/logout` | `204`, clears the cookie | |

Register and login take `{"email": "...", "password": "..."}`. A user is
`{"id", "email", "created_at"}`. Passwords need 12 to 128 characters, at least 5 of them
different. `POST` requests must carry the frontend's `Origin` header, which browsers add by
themselves; otherwise the answer is `403 forbidden_origin`. To try it from PowerShell:

```powershell
$auth = "http://localhost:3000/api/v1/auth"
$options = @{ Headers = @{ Origin = "http://localhost:3000" }; ContentType = "application/json"; SessionVariable = "browser" }
$body = '{"email":"user@example.com","password":"strong-password"}'
Invoke-RestMethod "$auth/register" -Method Post -Body $body @options
Invoke-RestMethod "$auth/login" -Method Post -Body $body @options
Invoke-RestMethod "$auth/me" -WebSession $browser
```

## Environment variables

Compose and the API read these from the root `.env` (template: `.env.example`).

| Variable | Read by | Required | Default | Meaning |
| --- | --- | --- | --- | --- |
| `POSTGRES_USER` | Compose | yes | | PostgreSQL user created on first start |
| `POSTGRES_PASSWORD` | Compose | yes | | its password |
| `POSTGRES_DB` | Compose | yes | | database created on first start |
| `POSTGRES_PORT` | Compose | no | `5432` | host port for PostgreSQL |
| `REDIS_PASSWORD` | Compose | yes | | Redis password (`requirepass`) |
| `REDIS_PORT` | Compose | no | `6379` | host port for Redis |
| `API_HOST` | API | no | `127.0.0.1` | address the API binds to |
| `API_PORT` | API | no | `8080` | port the API listens on |
| `DATABASE_URL` | API | yes | | `postgres://USER:PASSWORD@127.0.0.1:5432/DB` |
| `REDIS_URL` | API | yes | | `redis://:PASSWORD@127.0.0.1:6379` |
| `FRONTEND_ORIGIN` | API | yes | | address of the frontend, such as `http://localhost:3000`. Only its pages may log in or change anything. `https` makes session cookies `Secure`; `http` is accepted for localhost only |
| `RUST_LOG` | API | no | `clipflow_api=info,tower_http=info,warn` | log filter ([syntax](https://docs.rs/tracing-subscriber/latest/tracing_subscriber/filter/struct.EnvFilter.html)); an invalid value is reported and the default is used |

The frontend has one optional variable, set in `frontend/.env.local` (template:
`frontend/.env.example`):

| Variable | Default | Meaning |
| --- | --- | --- |
| `BACKEND_URL` | `http://127.0.0.1:8080` | where the Next.js server proxies `/api/*`. Server-side only: it is not sent to the browser. Read when `npm run dev` starts, or baked in at `npm run build`. |

Database and Redis credentials are only ever read by Docker Compose and the API. The
frontend never sees them.

Variables already set in the shell take precedence over `.env`, so in production the API
can be configured from the environment alone, without a `.env` file.

## Troubleshooting

- **`environment variable FRONTEND_ORIGIN is required but not set`**: your `.env` is from
  Milestone 1. Copy the `FRONTEND_ORIGIN` line from `.env.example`.
- **`this request did not come from the ClipFlow frontend`**: open the frontend at the exact
  address in `FRONTEND_ORIGIN`. `localhost` and `127.0.0.1` count as different.
- **`could not migrate the database: migration ... was previously applied but has been
  modified`**: an applied migration file was edited. Undo the edit and add a new migration.
- **`environment variable DATABASE_URL is required but not set`**: there is no `.env` in
  the repository root (or in `backend/`), or the variable is missing from it.
- **`could not read .env file: a line is not valid NAME=value syntax`**: put quotes around
  values that contain spaces. The line itself is not shown, because it may hold a password.
- **`could not connect to PostgreSQL` / `could not connect to Redis`**: the message ends with
  the cause, such as a refused connection or a wrong password. Run
  `docker compose ps`; check that the passwords in the URLs match the ones Compose uses.
  PostgreSQL only applies `POSTGRES_*` on the very first start: if you change them later,
  either change the user in PostgreSQL or reset with `docker compose down -v`.
- **Port already in use**: change `API_PORT`, `POSTGRES_PORT` or `REDIS_PORT` in `.env`
  (and the port in the matching URL). After changing `API_PORT`, also set `BACKEND_URL` in
  `frontend/.env.local` and restart the frontend, or the homepage shows the API as not
  reachable.
