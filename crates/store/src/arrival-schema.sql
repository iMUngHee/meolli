ALTER TABLE records ADD COLUMN verified INTEGER NOT NULL DEFAULT 1 CHECK (verified IN (0, 1));
ALTER TABLE relay_outgoing ADD COLUMN fallback TEXT;
ALTER TABLE sends ADD COLUMN attempted_ms INTEGER;
UPDATE sends SET attempted_ms = created_ms WHERE body IS NOT NULL;
CREATE TABLE floors (
    home TEXT PRIMARY KEY, message TEXT NOT NULL
) STRICT;
CREATE TABLE notices (
    origin TEXT PRIMARY KEY, place TEXT NOT NULL, text TEXT NOT NULL,
    posted INTEGER NOT NULL DEFAULT 0 CHECK (posted IN (0, 1))
) STRICT;
