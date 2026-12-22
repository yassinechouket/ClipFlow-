CREATE TABLE users (
    id            UUID        PRIMARY KEY DEFAULT gen_random_uuid(),
    -- The API stores addresses in lower case. The check keeps any other writer from
    -- creating a second account that differs only in case.
    email         TEXT        NOT NULL UNIQUE CHECK (email = lower(email)),
    -- Argon2id PHC string: algorithm, parameters, salt and hash.
    password_hash TEXT        NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
