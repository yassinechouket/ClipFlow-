# ClipFlow

Upload a short video once and publish it to several social platforms (first: YouTube
channels and Facebook Pages Reels).

This repository is at **Milestone 3: video upload and processing**. People can register, log
in, upload videos straight to a private Supabase Storage bucket, watch them being processed, and
delete them. There are no social accounts or publishing yet.

## Prerequisites

| Tool | Version | Used for |
| --- | --- | --- |
| [Rust](https://rustup.rs) (stable, via rustup) | 1.94 or newer | the API |
| [Node.js](https://nodejs.org) | 20.19+, 22.13+ or 24+ (tested on 22) | the frontend |
| [Docker](https://docs.docker.com/get-docker/) with Compose v2 | Docker Desktop on Windows/macOS | PostgreSQL and Redis |
| [FFmpeg](https://ffmpeg.org/download.html), which includes FFprobe | a recent version (tested on 9.0) | checking videos and making thumbnails |
| A [Supabase](https://supabase.com) project | the Free plan is enough | storing the files |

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
│       ├── api/             router and HTTP handlers (health, auth, videos)
│       ├── middleware/      CurrentUser extractor and the request origin check
│       ├── domain/          User, Email, Video, its status and the accepted formats
│       ├── security/        password hashing, session tokens and their cookie
│       ├── storage/         Storage: everything that knows about Supabase
│       ├── videos/          the background processor, FFmpeg and FFprobe, deletion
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

Edit `.env` and replace both placeholder passwords. The Supabase values come in step 3. `DATABASE_URL` and `REDIS_URL` must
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

### 3. Set up Supabase Storage

1. Create a project at https://supabase.com/dashboard. Its database is not used.
2. Under **Storage**, create a bucket named `videos`. Leave **Public bucket** off: the API
   refuses to start with a public one. No policies are needed, because only the API has access.
   As a second barrier you can restrict the bucket to `video/mp4`, `video/quicktime`,
   `video/webm` and `image/jpeg` (the thumbnails).
3. Under **Settings > API Keys**, create or copy a **secret key** (`sb_secret_...`). The legacy
   `service_role` key works too, but Supabase is
   [retiring it in early 2027](https://supabase.com/docs/guides/getting-started/migrating-to-new-api-keys).
4. Put the project URL and the key into `.env` as `SUPABASE_URL` and
   `SUPABASE_SERVICE_ROLE_KEY`.

The key opens every file and table of the project. It belongs in the API's environment only:
never in the frontend, in a `NEXT_PUBLIC_` variable or in Git.

To check the whole connection, run this in `backend/`. It uploads, reads and deletes two tiny
files:

```powershell
cargo test real_supabase -- --ignored
```

### 4. Install FFmpeg

- Windows: `winget install Gyan.FFmpeg.Essentials`, then open a new terminal
- macOS: `brew install ffmpeg`
- Debian/Ubuntu: `sudo apt install ffmpeg`

`ffmpeg -version` and `ffprobe -version` must both work. If they are not on the `PATH`, set
`FFMPEG_PATH` and `FFPROBE_PATH` in `.env`.

### 5. Run the API

```powershell
cd backend
cargo run
```

The API reads `.env` from the repository root (it searches parent folders), connects to
PostgreSQL and Redis, applies pending database migrations, checks the storage bucket and
FFmpeg, and refuses to start if any of that fails. (If Supabase is only unreachable, it warns
and starts.) Videos are processed in the same process. When it is ready it
logs `ClipFlow API listening address=127.0.0.1:8080`. It then logs one line per request, with
the path but not the query string. Stop it with Ctrl+C.

### 6. Run the frontend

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

### Upload a test video

If you have no short video at hand, make one:

```powershell
ffmpeg -f lavfi -i testsrc2=s=1280x720:d=5 -f lavfi -i sine=d=5 -pix_fmt yuv420p test.mp4
```

1. Log in and open http://localhost:3000/dashboard, choose the file and click **Upload**.
2. The video goes through **Waiting for processing** and **Processing** to **Ready**, and shows
   its thumbnail, duration and resolution.
3. In the Supabase dashboard, the bucket has a folder per user with a folder per video, which
   holds `original.mp4` and `thumbnail.jpg`. The API log has a `video inspected` and a
   `video processed` line.
4. Rename a text file to `fake.mp4` and upload it: it ends as **Processing failed**, with the
   reason.
5. **Delete** removes both files from the bucket.

### Automated checks

Backend checks. The tests need PostgreSQL to be running and FFmpeg to be installed, but not
Supabase: they use a local stand-in for it. Each test that needs a database creates its own
temporary one on the server in `DATABASE_URL`. The `clipflow` database only gets a `_sqlx_test`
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

## Video API

All of it needs a session, and only ever reaches the user's own videos. Another user's video
gets the same `404 video_not_found` as one that does not exist.

| Endpoint | Success | Errors |
| --- | --- | --- |
| `POST /api/v1/videos/upload-intents` | `201`, permission to upload one file | `422 validation_failed` with `fields`, `503 storage_unavailable` |
| `POST /api/v1/videos/{id}/complete` | `200` and the video. Safe to repeat | `409 upload_missing`, `409 upload_size_mismatch`, `503 storage_unavailable` |
| `GET /api/v1/videos?limit=20&offset=0` | `200`, `{"videos", "total", "limit", "offset"}`, newest first, at most 100 | `400 invalid_query` |
| `GET /api/v1/videos/{id}` | `200` and the video | |
| `DELETE /api/v1/videos/{id}` | `204` when it is gone, `202` and the video when storage failed and the API keeps trying | |

An upload takes three requests:

1. Announce the file: `{"filename": "clip.mp4", "mime_type": "video/mp4", "file_size": 25000000}`.
   The answer is
   `{"video_id", "upload_method": "PUT", "upload_url", "upload_headers": {"content-type": "video/mp4"}, "expires_at"}`.
2. Send the file to `upload_url` with that method and those headers. This goes straight to
   Supabase and needs no other credentials.
3. Call `complete`. The API asks Supabase whether the file is there and has the announced size,
   and queues it for processing.

A video is `{"id", "original_filename", "mime_type", "file_size", "duration_seconds", "width",
"height", "status", "failure_reason", "deleting", "thumbnail_url", "created_at", "updated_at"}`.
Its status goes `PENDING_UPLOAD`, `UPLOADED`, `PROCESSING`, then `READY` or `FAILED`.
`thumbnail_url` works for an hour.

Accepted are MP4 (H.264, HEVC, AV1, VP9, MPEG-4), MOV (H.264, HEVC, ProRes, MPEG-4) and WebM
(VP8, VP9, AV1), up to 8192 pixels per side.

### Upload limits

- **Per file: `VIDEO_MAX_UPLOAD_BYTES`, 50 MB by default.** That is the most a Free Supabase
  project accepts. On a paid plan, raise the
  [global file size limit](https://supabase.com/docs/guides/storage/uploads/file-limits) in the
  Storage settings and then this value, up to 5 GB: the most one upload request can carry.
- **An interrupted upload starts over.** The file is sent in one request, which Supabase
  recommends for up to 6 MB and which gets less reliable as files grow. See
  [the architecture notes](docs/architecture.md#videos) for the resumable alternative.
- **An upload link works for 2 hours.** Supabase fixes that; it cannot be shortened per link.
- **Storage is limited too**: check the current allowance of your plan on
  https://supabase.com/pricing.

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
| `SUPABASE_URL` | API | yes | | `https://PROJECT.supabase.co`, without a path |
| `SUPABASE_SERVICE_ROLE_KEY` | API | yes | | secret key (`sb_secret_...`) or legacy `service_role` key. Backend only |
| `SUPABASE_STORAGE_BUCKET` | API | no | `videos` | an existing, private bucket |
| `VIDEO_MAX_UPLOAD_BYTES` | API | no | `52428800` | largest file, at most 5000000000 |
| `VIDEO_MAX_DURATION_SECONDS` | API | no | `600` | longest video |
| `VIDEO_PROCESSING_TIMEOUT_SECONDS` | API | no | `300` | limit for processing one video, download included |
| `FFMPEG_PATH`, `FFPROBE_PATH` | API | no | `ffmpeg`, `ffprobe` | where the programs are, if not on the `PATH` |
| `RUST_LOG` | API | no | `clipflow_api=info,tower_http=info,warn` | log filter ([syntax](https://docs.rs/tracing-subscriber/latest/tracing_subscriber/filter/struct.EnvFilter.html)); an invalid value is reported and the default is used |

The frontend has one optional variable, set in `frontend/.env.local` (template:
`frontend/.env.example`):

| Variable | Default | Meaning |
| --- | --- | --- |
| `BACKEND_URL` | `http://127.0.0.1:8080` | where the Next.js server proxies `/api/*`. Server-side only: it is not sent to the browser. Read when `npm run dev` starts, or baked in at `npm run build`. |

Database and Redis credentials are only ever read by Docker Compose and the API, and the
Supabase key only by the API. The frontend never sees them.

Variables already set in the shell take precedence over `.env`, so in production the API
can be configured from the environment alone, without a `.env` file.

## Troubleshooting

- **`environment variable FRONTEND_ORIGIN` or `SUPABASE_URL is required but not set`**: your
  `.env` is from an earlier milestone. Copy the missing lines from `.env.example`.
- **`SUPABASE_URL, SUPABASE_SERVICE_ROLE_KEY or SUPABASE_STORAGE_BUCKET is not usable`**: the
  message ends with the cause: a wrong key, a missing bucket, or a public one.
- **`FFmpeg and FFprobe are required`**: install FFmpeg, or set `FFMPEG_PATH` and
  `FFPROBE_PATH`. After installing, open a new terminal so that it sees the new `PATH`.
- **`migration ... was previously applied but is missing`**: another branch with newer
  migrations used the same database. Give each branch its own: run
  `docker compose exec postgres createdb -U clipflow clipflow_mybranch` and change the name at
  the end of `DATABASE_URL`.
- **"the file is larger than the video storage allows"**: the limit of the Supabase project or
  bucket is lower than `VIDEO_MAX_UPLOAD_BYTES`.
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
