-- What OpenAlex says of an item of type paper. No row for a paper never looked up: those added
-- before this version, or whose address has no arXiv id or DOI.
CREATE TABLE papers (
    item_id      TEXT PRIMARY KEY NOT NULL REFERENCES items (id) ON DELETE CASCADE,
    state        TEXT NOT NULL CHECK (state IN ('waiting', 'found', 'not_found', 'failed')),
    -- The rest is NULL unless found, and what OpenAlex does not say stays so.
    venue        TEXT,
    -- Whether the venue is an archive such as arXiv.
    archive      INTEGER,
    -- The first 100, a JSON array.
    authors      TEXT,
    year         INTEGER,
    retracted    INTEGER,
    bibtex       TEXT,
    -- When OpenAlex gave this answer, or failed to.
    looked_up_at TEXT,
    -- The summary that the item got from its page, which the abstract replaces.
    page_summary TEXT
) STRICT;
