# SQLx migrations

The API embeds these files and applies the pending ones when it starts, before it serves
requests. SQLx records each applied migration, with a checksum, in `_sqlx_migrations`.

To add one, create `YYYYMMDDHHMMSS_<name>.sql` here (or run `sqlx migrate add <name>` with
`sqlx-cli`). Never edit a migration that has been applied anywhere: the checksum no longer
matches and the API refuses to start. Add a new one instead.
