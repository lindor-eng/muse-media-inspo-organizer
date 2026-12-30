INSERT OR IGNORE INTO sync_rows (tbl, row_key, version, origin, seq, deleted)
SELECT 'folders', id, COALESCE(CAST((julianday(updated_at) - 2440587.5) * 86400000.0 AS INTEGER), 0),
       (SELECT value FROM settings WHERE key = 'sync_device_id'),
       (SELECT COALESCE(MAX(seq), 0) FROM sync_rows) + ROW_NUMBER() OVER (ORDER BY created_at), 0
FROM folders WHERE true;

INSERT OR IGNORE INTO sync_rows (tbl, row_key, version, origin, seq, deleted)
SELECT 'images', id, COALESCE(CAST((julianday(updated_at) - 2440587.5) * 86400000.0 AS INTEGER), 0),
       (SELECT value FROM settings WHERE key = 'sync_device_id'),
       (SELECT COALESCE(MAX(seq), 0) FROM sync_rows) + ROW_NUMBER() OVER (ORDER BY imported_at), 0
FROM images WHERE true;

INSERT OR IGNORE INTO sync_rows (tbl, row_key, version, origin, seq, deleted)
SELECT 'image_tags', it.image_id || '|' || t.name, 0,
       (SELECT value FROM settings WHERE key = 'sync_device_id'),
       (SELECT COALESCE(MAX(seq), 0) FROM sync_rows) + ROW_NUMBER() OVER (), 0
FROM image_tags it JOIN tags t ON t.id = it.tag_id WHERE true;
