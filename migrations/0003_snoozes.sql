-- How many times the member snoozed the item. Earlier snoozes were not recorded, so all start at 0.
ALTER TABLE statuses ADD COLUMN snoozes INTEGER NOT NULL DEFAULT 0;
