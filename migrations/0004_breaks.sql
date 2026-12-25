-- A member's reading breaks, during which no time to live of theirs runs. Deadlines are stored
-- without them and shifted when read, so past breaks are kept. Those of one member never overlap.
CREATE TABLE breaks (
    user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    started_at TEXT NOT NULL,
    -- The return planned, in the future while the break is on, or when it was ended early.
    ends_at    TEXT NOT NULL,
    PRIMARY KEY (user_id, started_at),
    CHECK (ends_at >= started_at)
) STRICT;

-- When `deadline` was set: only later breaks shift it. NULL for those set before this version, when
-- there were no breaks: the item's creation does as well.
ALTER TABLE statuses ADD COLUMN reset_at TEXT;
