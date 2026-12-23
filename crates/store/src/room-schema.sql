CREATE TABLE rooms (
    place TEXT PRIMARY KEY, owner TEXT NOT NULL, origin TEXT NOT NULL,
    closed INTEGER NOT NULL DEFAULT 0 CHECK (closed IN (0, 1))
) STRICT;
CREATE UNIQUE INDEX open_rooms ON rooms (owner) WHERE closed = 0;
