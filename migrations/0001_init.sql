-- Instance settings; a key that is absent has its default.
CREATE TABLE settings (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) STRICT;

CREATE TABLE users (
    id            TEXT PRIMARY KEY NOT NULL,
    -- What identifies the account. Stored in lowercase, never verified.
    email         TEXT NOT NULL UNIQUE COLLATE NOCASE,
    -- What other members see. Not unique.
    display_name  TEXT NOT NULL,
    -- argon2id PHC string; NULL for OIDC-only or token-only users.
    password_hash TEXT,
    -- `issuer#sub`.
    oidc_subject  TEXT UNIQUE,
    role          TEXT NOT NULL CHECK (role IN ('admin', 'user')),
    language      TEXT NOT NULL CHECK (language IN ('en', 'fr')),
    theme         TEXT NOT NULL DEFAULT 'system' CHECK (theme IN ('system', 'light', 'dark')),
    -- No CHECK on these two: SQLite cannot alter one, so each new layout or palette would mean
    -- rebuilding the table. The `Layout` and `Palette` enums are what validates them.
    layout        TEXT NOT NULL DEFAULT 'cards',
    palette       TEXT NOT NULL DEFAULT 'delire',
    timezone      TEXT NOT NULL DEFAULT 'UTC',
    -- NULL until the first login, which creates the default list.
    last_seen_at  TEXT,
    -- When the previous visit ended: the last request before a gap of over 30 minutes.
    previous_visit_at TEXT,
    disabled_at   TEXT,
    created_at    TEXT NOT NULL
) STRICT;

CREATE TABLE sessions (
    id           TEXT PRIMARY KEY NOT NULL,
    user_id      TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    token_hash   TEXT NOT NULL UNIQUE,
    user_agent   TEXT,
    created_at   TEXT NOT NULL,
    last_seen_at TEXT NOT NULL,
    expires_at   TEXT NOT NULL
) STRICT;

CREATE INDEX sessions_user ON sessions (user_id);

CREATE TABLE api_tokens (
    id           TEXT PRIMARY KEY NOT NULL,
    user_id      TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    prefix       TEXT NOT NULL,
    hash         TEXT NOT NULL UNIQUE,
    expires_at   TEXT,
    last_used_at TEXT,
    revoked_at   TEXT,
    created_at   TEXT NOT NULL
) STRICT;

CREATE INDEX api_tokens_user ON api_tokens (user_id);

CREATE TABLE alerts (
    id         TEXT PRIMARY KEY NOT NULL,
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- Plain text, in the user's language when it was written.
    message    TEXT NOT NULL,
    -- Where the alert leads; NULL for nowhere.
    url        TEXT,
    created_at TEXT NOT NULL
) STRICT;

CREATE INDEX alerts_user ON alerts (user_id);

CREATE TABLE lists (
    id              TEXT PRIMARY KEY NOT NULL,
    name            TEXT NOT NULL,
    description     TEXT,
    -- The name of an icon in assets/list-icons.svg. No CHECK: `lists::icons` validates it.
    icon            TEXT,
    -- NULL means the instance default.
    ttl_high_days   INTEGER,
    ttl_normal_days INTEGER,
    ttl_low_days    INTEGER,
    created_at      TEXT NOT NULL
) STRICT;

CREATE TABLE memberships (
    list_id    TEXT NOT NULL REFERENCES lists (id) ON DELETE CASCADE,
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    permission TEXT NOT NULL CHECK (permission IN ('viewer', 'editor', 'owner')),
    created_at TEXT NOT NULL,
    PRIMARY KEY (list_id, user_id)
) STRICT;

CREATE INDEX memberships_user ON memberships (user_id);

-- The secret address at which a member's feed reader reads a list, one per member and list. Only
-- the SHA-256 of the secret is stored. It goes with the membership, so whoever leaves a list and
-- joins it again starts without one.
CREATE TABLE feed_addresses (
    list_id    TEXT NOT NULL,
    user_id    TEXT NOT NULL,
    hash       TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL,
    PRIMARY KEY (list_id, user_id),
    FOREIGN KEY (list_id, user_id) REFERENCES memberships (list_id, user_id) ON DELETE CASCADE
) STRICT;

CREATE TABLE items (
    id            TEXT PRIMARY KEY NOT NULL,
    list_id       TEXT NOT NULL REFERENCES lists (id) ON DELETE CASCADE,
    -- As submitted.
    url           TEXT NOT NULL,
    canonical_url TEXT NOT NULL,
    title         TEXT NOT NULL,
    type          TEXT NOT NULL CHECK (type IN ('article', 'paper', 'post', 'video', 'rss', 'other')),
    source        TEXT,
    importance    TEXT NOT NULL CHECK (importance IN ('must', 'high', 'normal', 'low')),
    why           TEXT,
    summary       TEXT,
    -- JSON array of strings.
    tags          TEXT NOT NULL DEFAULT '[]',
    read_minutes  INTEGER,
    image_url     TEXT,
    added_by      TEXT REFERENCES users (id) ON DELETE SET NULL,
    -- NULL for must.
    expires_at    TEXT,
    created_at    TEXT NOT NULL,
    -- Item fields only.
    updated_at    TEXT NOT NULL
) STRICT;

CREATE UNIQUE INDEX items_canonical ON items (list_id, canonical_url);
CREATE INDEX items_expires ON items (list_id, expires_at);
CREATE INDEX items_updated ON items (list_id, updated_at);

CREATE TABLE thumbnails (
    item_id    TEXT PRIMARY KEY NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    mime       TEXT NOT NULL,
    bytes      BLOB NOT NULL,
    created_at TEXT NOT NULL
) STRICT;

-- A member's own state on an item. Without a row, the item is unread until it expires.
CREATE TABLE statuses (
    item_id     TEXT NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    user_id     TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- `archived` with reason `expired` is derived from the deadline, never stored.
    status      TEXT NOT NULL CHECK (status IN ('unread', 'archived')),
    reason      TEXT CHECK (reason IN ('read', 'not_interesting')),
    archived_at TEXT,
    -- Overrides the item's expiry once set; NULL for must.
    deadline    TEXT,
    favourite   INTEGER NOT NULL DEFAULT 0 CHECK (favourite IN (0, 1)),
    note        TEXT,
    changed_at  TEXT NOT NULL,
    CHECK ((status = 'archived') = (reason IS NOT NULL)),
    PRIMARY KEY (item_id, user_id)
) STRICT;

CREATE INDEX statuses_user ON statuses (user_id, status);
CREATE INDEX statuses_item ON statuses (item_id);
CREATE INDEX statuses_favourite ON statuses (user_id, favourite);

-- The remote feeds délire reads into a list. They belong to the list: whoever added one may leave.
CREATE TABLE sources (
    id            TEXT PRIMARY KEY NOT NULL,
    list_id       TEXT NOT NULL REFERENCES lists (id) ON DELETE CASCADE,
    -- The feed itself, even if the address of its site was given.
    url           TEXT NOT NULL,
    -- The feed's title when it was added: the `source` of its items.
    name          TEXT NOT NULL,
    importance    TEXT NOT NULL CHECK (importance IN ('must', 'high', 'normal', 'low')),
    -- JSON array of strings.
    tags          TEXT NOT NULL DEFAULT '[]',
    added_by      TEXT REFERENCES users (id) ON DELETE SET NULL,
    -- What the feed's server gave to ask it later for changes only.
    etag          TEXT,
    last_modified TEXT,
    checked_at    TEXT NOT NULL,
    -- Why the last check failed; NULL if it went well. No CHECK: `fetch::Fault` writes it.
    error         TEXT,
    created_at    TEXT NOT NULL,
    UNIQUE (list_id, url)
) STRICT;

-- The entries a source has shown, so that none is added twice.
CREATE TABLE source_entries (
    source_id    TEXT NOT NULL REFERENCES sources (id) ON DELETE CASCADE,
    -- SHA-256 of the entry's id or of its URL: an entry has a row for each.
    key          TEXT NOT NULL,
    -- Set while the entry waits to become an item.
    url          TEXT,
    title        TEXT,
    last_seen_at TEXT NOT NULL,
    PRIMARY KEY (source_id, key)
) STRICT;

CREATE INDEX source_entries_waiting ON source_entries (source_id) WHERE url IS NOT NULL;
