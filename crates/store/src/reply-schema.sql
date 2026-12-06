CREATE TABLE relay_replies (
    origin TEXT PRIMARY KEY REFERENCES records (origin),
    state TEXT NOT NULL CHECK (state IN ('sent', 'rejected', 'active')),
    since INTEGER NOT NULL,
    reason TEXT,
    shown TEXT,
    retry_at INTEGER NOT NULL DEFAULT 0
) STRICT;
