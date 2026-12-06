CREATE TABLE gateway (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    session TEXT NOT NULL, resume_url TEXT NOT NULL, bot TEXT NOT NULL,
    sequence INTEGER NOT NULL CHECK (sequence >= 0),
    needs_history INTEGER NOT NULL CHECK (needs_history IN (0, 1))
) STRICT;
CREATE TABLE cursors (
    place TEXT PRIMARY KEY, message TEXT NOT NULL
) STRICT;
CREATE TABLE records (
    ordinal INTEGER PRIMARY KEY AUTOINCREMENT,
    origin TEXT NOT NULL UNIQUE, place TEXT NOT NULL, body TEXT NOT NULL,
    delivered INTEGER NOT NULL DEFAULT 0 CHECK (delivered IN (0, 1))
) STRICT;
CREATE TABLE buffered_messages (
    message TEXT PRIMARY KEY, place TEXT NOT NULL, record TEXT
) STRICT;
CREATE TABLE surfaces (
    owner TEXT NOT NULL, place TEXT NOT NULL, name TEXT NOT NULL, body TEXT NOT NULL,
    PRIMARY KEY (owner, place, name)
) STRICT;
CREATE TABLE interactions (
    id TEXT PRIMARY KEY, deadline INTEGER NOT NULL,
    state INTEGER NOT NULL DEFAULT 0 CHECK (state IN (0, 1, 2, 3)),
    effect TEXT NOT NULL
) STRICT;
CREATE TABLE sends (
    marker INTEGER PRIMARY KEY AUTOINCREMENT CHECK (marker BETWEEN 1 AND 2147483647),
    origin TEXT NOT NULL UNIQUE, place TEXT NOT NULL, nonce TEXT NOT NULL,
    created_ms INTEGER NOT NULL, body TEXT, message TEXT,
    uncertain INTEGER NOT NULL DEFAULT 0 CHECK (uncertain IN (0, 1))
) STRICT;
