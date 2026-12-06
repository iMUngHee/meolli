CREATE TABLE relay_peer (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    local_store TEXT NOT NULL, pager_store TEXT NOT NULL, link TEXT NOT NULL,
    last_sequence INTEGER NOT NULL DEFAULT 0 CHECK (last_sequence >= 0)
) STRICT;
CREATE TABLE relay_outgoing (
    origin TEXT PRIMARY KEY, sequence INTEGER NOT NULL UNIQUE CHECK (sequence > 0),
    packet TEXT NOT NULL, terminal TEXT
) STRICT;
CREATE TABLE relay_incoming (
    source_store TEXT NOT NULL, origin INTEGER NOT NULL CHECK (origin > 0),
    fingerprint TEXT NOT NULL, result TEXT,
    PRIMARY KEY (source_store, origin)
) STRICT;
CREATE TABLE relay_positions (
    link TEXT NOT NULL, sequence INTEGER NOT NULL CHECK (sequence > 0),
    source_store TEXT NOT NULL, origin INTEGER NOT NULL,
    PRIMARY KEY (link, sequence),
    FOREIGN KEY (source_store, origin) REFERENCES relay_incoming (source_store, origin)
) STRICT;
CREATE TABLE relay_parts (
    source_store TEXT NOT NULL, origin INTEGER NOT NULL, part INTEGER NOT NULL,
    PRIMARY KEY (source_store, origin, part),
    FOREIGN KEY (source_store, origin) REFERENCES relay_incoming (source_store, origin)
) STRICT;
CREATE TABLE thread_bindings (
    place TEXT PRIMARY KEY, receiver TEXT NOT NULL
) STRICT;
