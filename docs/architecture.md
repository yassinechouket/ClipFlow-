# Architecture notes

ClipFlow is a modular monolith: one Rust codebase that will later run as two processes
(the HTTP API and a background publishing worker), one PostgreSQL database, one Redis.

## Diagrams

The project at a glance, as built today (Milestone 3). The sections below explain why.
Update these diagrams in the same change as the code they describe.

### The whole system

```mermaid
flowchart LR
    browser["Browser"]
    next["Next.js frontend<br/>localhost:3000"]
    api["Rust API (Axum)<br/>127.0.0.1:8080"]
    pg[("PostgreSQL<br/>users, sessions, videos")]
    redis[("Redis<br/>health check only for now")]
    supabase[("Supabase Storage<br/>private bucket: videos, thumbnails")]
    ffmpeg["FFprobe and FFmpeg<br/>child processes"]

    browser -->|"pages and /api/*"| next
    next -->|"proxies /api/health and /api/v1/*"| api
    api -->|SQL| pg
    api -->|PING| redis
    api -->|"sign links, check, download, delete"| supabase
    api -->|"check the file, make a thumbnail"| ffmpeg
    browser -->|"video files and thumbnails, by signed link"| supabase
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
        intent["POST /api/v1/videos/upload-intents"]
        complete["POST /api/v1/videos/{id}/complete"]
        list["GET /api/v1/videos"]
        show["GET /api/v1/videos/{id}"]
        delete["DELETE /api/v1/videos/{id}"]
    end

    home --> health
    register --> reg
    register --> log
    login --> log
    dashboard --> me
    dashboard --> out
    dashboard --> intent
    dashboard --> complete
    dashboard --> list
    dashboard --> show
    dashboard --> delete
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
    domain["domain<br/>User, Email, Video"]
    videos["videos<br/>processor, FFmpeg, deletion"]
    storage["storage<br/>Supabase Storage client"]

    main --> api
    main --> database
    main --> videos
    main --> storage
    api --> videos
    api --> storage
    videos --> storage
    videos --> database
    videos --> domain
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

### Uploading a video

```mermaid
sequenceDiagram
    participant B as Browser
    participant A as API
    participant D as PostgreSQL
    participant S as Supabase Storage
    participant P as Video processor (in the API process)

    B->>A: POST /videos/upload-intents (name, type, size)
    A->>A: check session, type and size, choose id and path
    A->>S: sign an upload for this path (service key)
    S-->>A: link with a token, valid 2 hours
    A->>D: insert video, PENDING_UPLOAD
    A-->>B: 201, link, method and headers

    B->>S: PUT the file to the link
    S-->>B: 200

    B->>A: POST /videos/{id}/complete
    A->>S: does the object exist, how large is it?
    S-->>A: size
    A->>D: PENDING_UPLOAD to UPLOADED, if still pending
    A-)P: wake up
    A-->>B: 200, the video

    P->>D: claim: UPLOADED to PROCESSING
    P->>S: download to a temporary folder
    P->>P: FFprobe checks it, FFmpeg makes a thumbnail
    P->>S: store the thumbnail
    P->>D: READY with metadata, or FAILED with a reason
    loop every 2 seconds until READY or FAILED
        B->>A: GET /videos/{id}
    end
```

### The life of a video

```mermaid
stateDiagram-v2
    [*] --> PENDING_UPLOAD: upload authorized
    PENDING_UPLOAD --> UPLOADED: file is in storage with the announced size
    UPLOADED --> PROCESSING: claimed by a processor
    PROCESSING --> READY: valid, thumbnail stored
    PROCESSING --> FAILED: invalid, error, timeout, or the process died
    PROCESSING --> UPLOADED: the API was shut down
```

A deletion can start in any state. It sets `deletion_requested_at` and ends with the row gone.

### Database

```mermaid
erDiagram
    users ||--o{ user_sessions : has
    users ||--o{ videos : owns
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
    videos {
        uuid id PK
        uuid user_id FK
        text storage_key UK
        text thumbnail_key UK
        text original_filename
        text mime_type
        bigint file_size
        float8 duration_seconds
        int width
        int height
        text status
        text failure_reason
        timestamptz deletion_requested_at
        timestamptz created_at
        timestamptz updated_at
    }
```

## Backend modules

Each module hides as much as it can behind a small interface.

| Module | Interface | What it hides |
| --- | --- | --- |
| `config` | `load_dotenv()`, `Config::from_env() -> Result<Config, ConfigError>` | variable names, defaults, parsing and validation |
| `logging` | `init()` | log format, default filter, handling of an invalid `RUST_LOG` |
| `database` | `DataStores`: `connect(&Config)`, `migrate()`, `health()`, and one method per query | pool settings, Redis reconnects, timeouts, SQL |
| `domain` | `User`, `Email::parse`, `Video`, `VideoStatus`, `VideoFormat` | what counts as a valid address, and its stored form; which formats and codecs are accepted; where a video's files are |
| `storage` | `Storage`: authorize an upload, look up, download, upload, delete, sign links | everything about Supabase: paths, headers, key types, and its error format |
| `videos` | `VideoProcessor::{new, run}`, `ProcessingSignal`, `deletion::finish` | the queue, retries, timeouts, temporary files, FFmpeg arguments, what makes a video valid |
| `security` | `password::{weakness, hash, verify}`, `SessionToken`, `SessionCookie` | Argon2 parameters and threads, token format, cookie name and attributes |
| `middleware` | `CurrentUser` extractor, `require_frontend_origin` | how a request is matched to a session |
| `api` | `router(AppState) -> Router` | routes, handlers, request and response shapes |
| `error` | `ServerError`, `ApiError` | how fatal errors are grouped, and how client errors become JSON responses |

`main.rs` wires these together: startup order, serving, and graceful shutdown.

### Decisions

- **One `DataStores` value for PostgreSQL and Redis.** Callers need "connected stores
  I can ask for health", not two clients to manage. Queries are methods on it, in
  `users.rs`, `sessions.rs` and `videos.rs`, so no other module sees the pool or writes SQL.
- **No traits or mocks at the data-store and storage seams yet.** There is one real
  implementation of each and nothing varies; a trait would be a seam with a single adapter.
  Tests replace Supabase at the HTTP level instead, so the client itself is tested too. Add one when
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

## Videos

### Uploading

The browser announces a file, gets a signed link, and sends the file straight to Supabase with
one `PUT`. The API never touches the bytes on their way in.

- **The link is the only permission the browser gets.** It is valid for one path, for 2 hours,
  and cannot replace an object that exists: Supabase puts all three into the signed token. The
  path contains the user's id and a random video id, both chosen by the API.
- **Nothing the browser says is believed.** `complete` asks Supabase for the size, and FFprobe
  decides what the file is. A file of the wrong size is deleted, so the same link can be used
  again. The name is only displayed, never part of a path or a command.
- **The link is signed before the row is inserted.** If Supabase refuses, there is nothing to
  clean up.
- **One request rather than a resumable upload.** ClipFlow is for short videos, 50 MB at most by
  default, and a browser can send one request without a library. The price: an interrupted upload
  starts over, and 5 GB is the ceiling. For large files, Supabase also accepts the same signed
  token in the `x-signature` header of its resumable (TUS) endpoint. Only
  `Storage::authorize_upload` and `uploadFile()` in the frontend would change.
- **Both kinds of Supabase key work.** A new secret key goes into the `apikey` header only,
  because Supabase tries to read `Authorization` as a JWT. The legacy key is a JWT and goes into
  both.

### Processing

- **PostgreSQL is the queue.** `UPLOADED` means waiting. Claiming a video is one
  `UPDATE ... FOR UPDATE SKIP LOCKED`, so repeated `complete` calls or several processors never
  process a video twice, and a restart loses nothing.
- **The processor is a task in the API process, one video at a time.** `complete` wakes it, and
  it looks every 30 seconds by itself. It uses `DataStores` and `Storage` only, so moving it to
  its own process means calling `VideoProcessor::run` from another `main`.
- **A video cannot hang.** Everything done to one video shares one deadline, after which FFmpeg
  is killed. A video that is `PROCESSING` for twice as long belongs to a process that died, and
  becomes `FAILED`. It is not retried: it may be what killed the process. A normal shutdown puts
  the video back in the queue instead.
- **Uploaded files are treated as hostile.** FFmpeg and FFprobe run without a shell, with a fixed
  file name, may open local files only, and only as MP4, MOV, MKV or WebM. Otherwise a playlist
  named `.mp4` could make them fetch internal addresses.
- **The database refuses a `READY` video without its metadata and thumbnail**, and a `FAILED` one
  without a reason.
- **Thumbnails are never overwritten.** Each has one path, written by the processor only.

### Deleting

Storage and PostgreSQL cannot share a transaction, so the row is the record of what is left to do:

1. Mark the row. Nothing processes the video from now on.
2. Delete the original and the thumbnail in one request. Files that are already gone are fine.
3. Delete the row.

If step 2 or 3 fails, the user sees the video as "Deleting…" and the processor repeats both
steps until they work. The opposite order would lose track of files nobody could find again. For
the same reason, a user with videos cannot be deleted (no `ON DELETE CASCADE`).

### Known gaps

- A link stays valid after its video is deleted. Until it expires, its owner can upload to it
  again and leave a file without a row.
- Videos that were announced but never uploaded stay in the list until their owner deletes them.
  There is no limit on how many a user can have.

## Frontend

- **The browser calls `/api/health` and `/api/v1/*` on the Next.js server, which proxies to the
  API** (`rewrites` in `next.config.ts`). The API address (`BACKEND_URL`) stays server-side and
  the session cookie is same-origin.
- **`checkBackendHealth()` never throws.** It returns `online`, `degraded` or
  `unreachable` with a reason, so the UI only renders states. `lib/auth.ts` and
  `lib/videos.ts` work the same way.
- **The dashboard asks `/me` in the browser and redirects on 401.** That is a convenience; the
  protection is the API refusing the request.
- **The upload uses `XMLHttpRequest`**, because `fetch` cannot report upload progress.
- **Only videos that are still changing are polled**, one by one. Finished ones keep their
  thumbnail link, so the browser does not load the pictures again.
- **Pages reset themselves when hidden.** Next.js keeps recently visited pages mounted, so the
  login form clears the password and the dashboard forgets the user when you leave them.

## Infrastructure

- PostgreSQL 17 and Redis 7.4 run in Docker Compose on a named network (`clipflow`),
  published on `127.0.0.1` only.
- Both have health checks and named volumes. Redis uses append-only persistence, because
  it will hold queued publishing jobs, and requires a password.
- The `infrastructure/` folder from the brief is left out: Compose lives at the root so
  `docker compose up` works from the repository root, and nothing else needs a home yet.
