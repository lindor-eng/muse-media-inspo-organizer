CREATE TABLE IF NOT EXISTS sync_rows (
    tbl      TEXT NOT NULL,
    row_key  TEXT NOT NULL,
    version  INTEGER NOT NULL,
    origin   TEXT NOT NULL,
    seq      INTEGER NOT NULL,
    deleted  INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (tbl, row_key)
);
CREATE INDEX IF NOT EXISTS idx_sync_rows_seq ON sync_rows(seq);

-- Images that first arrived from another Mac. That Mac describes them; see ai/caption-sweep.ts.
CREATE TABLE IF NOT EXISTS sync_received (
    image_id TEXT PRIMARY KEY
);

CREATE TABLE IF NOT EXISTS sync_state (
    id        INTEGER PRIMARY KEY CHECK (id = 1),
    applying  INTEGER NOT NULL DEFAULT 0
);
INSERT OR IGNORE INTO sync_state (id, applying) VALUES (1, 0);
