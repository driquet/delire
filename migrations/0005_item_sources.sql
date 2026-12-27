-- The source that brought the item, for what became of each source's items. NULL for any other item,
-- for those added before this version, and once the source is removed: its items stay.
ALTER TABLE items ADD COLUMN source_id TEXT REFERENCES sources (id) ON DELETE SET NULL;

CREATE INDEX items_source ON items (source_id);
