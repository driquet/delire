# Reading feeds is not curation

délire can read remote feeds into a list: an owner adds a source, and its new entries become ordinary items. This does not reopen [ADR 0002](0002-no-curation-logic-on-the-server.md). The owner picks the feed, the importance and the tags its entries get; the server copies entries, and never scores, filters or learns. A person without an agent gets a list that fills itself, and expiry cleans up what nobody opens, which is why a source starts at low importance. An agent can still read feeds itself and add only its picks.

The limits are fixed numbers, not rules to configure: the 5 newest entries at first, at most 20 per hourly check, the rest skipped for good. A source remembers the entries it has had, so an item deleted or moved never comes back. There is no reader UI, keyword filter, schedule per feed or full text. The cost: a noisy feed can only be made less important or removed, and a busy one loses entries beyond 20 an hour.
