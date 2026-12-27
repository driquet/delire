-- What to look for in a list for a while, on top of its description. Over once `ends_at` has
-- passed: then no longer shown, and deleted when another one is set on the list.
CREATE TABLE focuses (
    id      TEXT PRIMARY KEY NOT NULL,
    list_id TEXT NOT NULL REFERENCES lists (id) ON DELETE CASCADE,
    -- Plain text.
    text    TEXT NOT NULL,
    -- The end of its last day in the timezone of the owner who set it: the same moment for everyone.
    ends_at TEXT NOT NULL
) STRICT;

CREATE INDEX focuses_list ON focuses (list_id);
