-- The only text on a YouTube page is its footer, which was always counted as 1 minute. Refresh
-- reads the real length. Any other time was given, and stays.
UPDATE items SET read_minutes = NULL
WHERE read_minutes = 1 AND canonical_url LIKE 'https://www.youtube.com/watch?v=%';
