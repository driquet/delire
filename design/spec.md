# délire — specification

What délire does and why, for those who work on it; the documentation for users is in [docs/](../docs/index.md). Vocabulary follows [CONTEXT.md](CONTEXT.md); key decisions are recorded in [adr/](adr/).

## 1. Overview

délire is a self-hosted, multi-user reading queue. Users add items to lists, each list ranks its items by importance and age, and anything left unread past its time to live is archived on its own. Lists can be shared, and each member has their own status, favourites and notes on each item.

Anyone can feed a list: a person through the web UI, the bookmarklet or the phone's share sheet, or an agent through the REST API or MCP. A list can also read remote feeds by itself (§2.9). An agent is an ordinary user ([ADR 0001](adr/0001-agents-are-ordinary-users.md)) and délire works the same without one. What members do with items (done, not for me, expired untouched, favourite, note) is readable by every member, so whoever curates a list, a person or an agent, can see what landed and adjust ([ADR 0005](adr/0005-feedback-is-what-members-do.md)). All curation logic lives with the curator, not in délire ([ADR 0002](adr/0002-no-curation-logic-on-the-server.md)).

The name is a French pun: « dé-lire », un-reading. délire is the cure for a pile of unread links: the pile cleans itself, without you reading it.

### Goals

- One place for everything worth reading: web pages, papers, blog posts, feed entries
- A short queue rather than an endless backlog: unread items expire
- Lists per topic, shared with different sets of people, each member with their own queue
- Adding and archiving take one tap on a phone
- Agents plug in as ordinary users through the REST API or MCP; nobody needs one
- Easy to self-host: one static binary or one Docker image, one SQLite file
- English and French from day one
- Keep it simple

### Non-goals

- Storing article text, a reader view or offline reading: items link out to the original (the text is only read once to estimate the reading time, §2.2)
- An RSS reader UI: délire reads feeds into a list ([ADR 0007](adr/0007-reading-feeds-is-not-curation.md)), where their entries are items like any other
- Curation logic on the server: no unread cap, no taste profile, no learning, no AI
- End-to-end encryption of items
- Speech-to-text (users rely on their device's dictation)
- Items without a URL (notes, uploaded PDFs or images): the canonical URL is an item's identity
- Rules and bulk tools: tagging rules, a rule engine, smart or nested lists, bulk editing (expiry is the bulk action)

## 2. Core concepts

### 2.1 Users, lists, members

- A user can own and belong to any number of lists. A default list ("Reading" / « À lire ») is created on a user's first login.
- A **member** has one permission level on a list:

| Permission | Allows |
|---|---|
| `viewer` | See items and every member's status, favourite and note; set **own** status, favourite and note |
| `editor` | Also add, edit, move and delete items |
| `owner` | Also manage members, sources, list settings, and delete the list |

- A list can have several owners and always keeps at least one.
- Every member has a queue for the list, an agent included.
- An owner adds a member directly by their whole email address, without an invitation; an address nobody has is said to be unknown, so that a typo shows. Owners see the members' addresses. The others see display names only, which need not be unique. The new member sees a one-time alert on their next visit ("Alice added you to *ML papers*") linking to the list, where they can leave.
- A list's **description** says what the list is for. Agents read it with the list, so it is also where instructions to curators go, such as the sites to look at. Up to 5000 characters. The feeds délire reads itself are its sources (§2.9).
- A list's **focuses** say what to look for in it for a while, on top of the description: "Mostly prompt injection in email. Prefer papers with code." A focus has a text (1 to 500 characters) and a last day.
  - Only owners set, change or end one. Every member sees it.
  - A list can have several. All of them apply; the first to end comes first, then the first set.
  - The last day is from today to 365 days ahead, in the timezone of the owner who gives it. The focus ends with that day there: one moment, stored, the same for everyone. Each member is told the day it falls on in their own timezone. It does not move when the owner changes timezone, nor when another owner sends back the day they were shown, on the page or in the API.
  - It ends on its own, with no job: once over, it is no longer returned or shown, and it is deleted when the next one is set on the list. Ending it early deletes it.
  - délire stores and shows focuses, nothing more ([ADR 0002](adr/0002-no-curation-logic-on-the-server.md)): ranking and expiry do not change.
- A list can have an **icon**, one of 50 or none, chosen by its owners and shown to all its members.
- Rules:
  - Only an owner can delete a list; that deletes its items and every member's status, favourite and note on them.
  - Any member can leave a list, except its last owner. Leaving deletes the member's statuses, favourites and notes on that list.
  - Moving an item needs `editor` on both lists. If the target list already holds the same canonical URL, the move is refused (409). A move keeps the item's dates and every member's status, favourite and note; members of the target list who are not members of the source see it as unread, or expired if its expiry has passed. Members of the source who are not on the target no longer see it; their status, favourite and note are kept but shown to nobody, and are back if the item returns or they join the target. The source forgets the URL: adding it there again makes a new item.

### 2.2 Items

- An item belongs to exactly one list. Content and importance are shared by all members.
- **Dedup**: the canonical URL is unique per list. Canonicalisation: lowercase scheme and host, drop the fragment, drop tracking parameters (`utm_*`, `fbclid`, `gclid`, `mc_cid`, `mc_eid`), sort the remaining query parameters. A few sites give one page several addresses, which become one: an arXiv paper in any format or version (its `/abs/` page, also for its DOI), a YouTube video (`youtu.be`, mobile, short, live and embedded, at any time or in any playlist), a DOI (`dx.doi.org`, any case) and Wikipedia's mobile pages. Open still leads to the URL as submitted. The same URL may exist in different lists: its items there are **copies** of one link, which the pages show and answer once (§2.10).
- The URL is the identity of an item: it never changes once the item is added. The other fields given when adding can be edited, except `image_url`.
- Adding a URL already in the list returns the existing item unchanged (200) with every member's status, favourite and note; the web form shows the existing item with "Already in *list*". A known URL is never revived: since items are kept (§2.5), a URL enters a list once. The caller edits it if needed (for example, raises its importance).
- **Two ways to add**, one endpoint:
  - URL only: the server fetches the page and fills `title` (`og:title` or `<title>`), `source` (`og:site_name` or domain), `summary` (`og:description`, else `<meta name="description">`, else the first paragraphs of the article, main content or body, up to 500 characters), `image_url` (`og:image`) and `read_minutes` (the item's length: words of the visible text at 230 per minute, rounded up; the text is not kept). Fetch failure falls back to the URL as title.
  - Full item: fields given by the adder are stored as is and never overwritten by the fetch; the fetch only fills what is missing.
- **Length of a video**: `read_minutes` is then how long it lasts: délire does not count its words (videos that 0.1.0 added from sites other than YouTube keep the time they have). A video is an item of type video, or whose canonical URL is a YouTube video's, whatever its type. A page whose `og:type` starts with `video` makes an item of type `other` or `rss` a `video`, when it is read (it is not if every other field is given); any other type stays. Such a page gives the length, rounded up: the `duration` of its schema.org `VideoObject` (JSON-LD; the first one, on its own or in a list or `@graph`, not inside something else), else its `itemprop="duration"` (YouTube). A missing (live streams, Vimeo), malformed or zero one, or one over 10000 minutes, leaves it empty. No other site is known by name. An item that becomes a video by a change of type loses its `read_minutes`, which was most likely counted from words, unless the same edit gives one; nothing tells a count from a length given by hand, so that one goes too.
- **Refresh**: an editor can have the page read again, for instance after a failed fetch. It fills only what is missing: an empty source, summary, length or image URL, the thumbnail, and the title if it is still the URL as submitted. It overwrites nothing, including what someone fills in while the page is being read; only an `other` or `rss` item without a length becomes a `video` if its page is one. The page is not read when nothing is missing, but a paper is always looked up again (§2.12). It says what it filled in, and whether the page or the image could not be read.
- Fields: `url`, `title`, `type` (article, paper, post, video, rss, other), `source`, `importance`, `why` (the one-line reason to read it), `summary`, `tags`, `read_minutes`, `image_url`. Everything except `url` is optional; `importance` defaults to `normal`.
- **Thumbnail**: from `image_url`, the server downloads the image within the fetch limits (§10), resizes it to a thumbnail of at most 640px each way (never enlarged; one size for every layout), and stores it in the database, so backups stay one file and pages never load third-party images. No image, or a failed download, means no thumbnail. An item's `thumbnail` field says whether it has one.

### 2.3 Importance, TTL, ranking

| Importance | Meaning | Default TTL | Weight |
|---|---|---|---|
| `must` | Read this, it matters | never expires | 8 |
| `high` | Clearly relevant | 30 days | 4 |
| `normal` | Probably interesting | 14 days | 2 |
| `low` | Nice to have | 5 days | 1 |

- TTLs are instance defaults (admin settings), overridable per list by its owners. A TTL change applies to items added afterwards.
- An item's expiry is `created_at + TTL(importance)`, or none for `must`. Changing an item's importance recomputes it.
- Weights are fixed.
- **Ranking** of a member's queue:

  ```
  score = weight × clamp((deadline − now) / TTL, 0, 1)
  ```

  `must` items use a freshness of 1. Ties break on newest first. Other sorts: by importance (`must` first, then by score), by date added, by date archived.

### 2.4 Status (per member)

| Status | Reason | Becomes this when | In my queue? |
|---|---|---|---|
| `unread` | | The item is added, or I become a member before its expiry, or I unarchive or snooze it | yes |
| `archived` | `read` | I mark it done | no |
| `archived` | `not_interesting` | I mark it "not for me" | no |
| `archived` | `expired` | My deadline passes while it is `unread` | no |

- **Deadline**, per member: the item's expiry by default; reset to `now + TTL(importance)` when I unarchive, and by a snooze as below; pushed back by my reading breaks. `must` items have no deadline. It is not a concept in the UI, which only says "expires in N days" or "expires on *date*".
- **Unarchive**: from Archive or Browse, an archived item goes back to `unread` with a fresh deadline. It only affects me.
- **Undo**: after Done or Not for me, the card offers Undo for a few seconds; the item goes back as it was, with the same deadline, or a fresh one if it has passed since. A second click does nothing.
- **Snooze**: like Unarchive, on an item still `unread`: it stays, with a fresh deadline, of the instance's snooze duration if set, else the TTL. One that would push the deadline by less than an hour, or bring it closer, changes nothing and is not offered: it is a second click or a retry. It is how a member keeps an item they cannot read yet. Not offered on `must` items.
- **Snooze count**, per member and item: up by one at each snooze that pushes the deadline. Unarchive and Undo do not count, and nothing resets it: archiving, unarchiving and moving the item keep it. It is the member's own: the others do not see it.
- **Reading break**: a member says which day they are back, and their times to live wait from now until that day starts in their timezone. Nothing of theirs expires meanwhile, but for the exception below, and each deadline moves by the length of the break.
  - From tomorrow to 365 days ahead. Starting a break while one is on changes its last day. Ending it early moves the deadlines only by the time it lasted. It ends on its own, with no job. Two breaks add up.
  - What is added, snoozed or unarchived during the break has its whole time to live from the return. What expired before the break stays expired.
  - It is one rule: a time to live does not run during its member's breaks. The breaks are stored, and the deadline is worked out from them when it is read (`effective` in `src/items.rs`, the only place that does); nothing is written on the items. So it also holds for a change of importance, a move, and the older items of a list joined during or after a break.
  - The exception: an editor who lowers an item's importance can make it expire at once, during a break as at any time. The new time to live counts from the day the item was added, and may have been over before the break.
  - The day of return stays the same when the member changes timezone: the break then ends as that day starts in the new one, or at once if it has started there.
  - A break taken, changed or ended moves the member's deadlines but is not a change for `updated_since` (§2.6), which would show every item to the curators. A client that keeps its own deadlines reads the list again.
  - The ranking counts the time left from the return, so the queue keeps its order. Countdowns, `expires:` and Last call tell the real time left, the rest of the break included.
  - Other members' deadlines do not move. They see the items as `unread`, and nothing tells them that the member is away.
- Statuses are independent: Alice archiving an item does not touch Bob's status.
- A member joining a list sees existing items as `unread` if their expiry has not passed, `archived` (`expired`) otherwise.
- `expired` is derived from the deadline at read time; no job writes it. For `updated_since` queries, an expiry counts as a change at the deadline moment.

### 2.5 Retention

Items are kept until an editor hard-deletes them; nothing is deleted automatically ([ADR 0004](adr/0004-keep-every-item.md)). An expired item nobody touched is a signal for a curator, weaker than one marked not interesting (it may only mean a busy week), and the item is the list's memory of the URL (§2.2).

### 2.6 Favourites and notes

- **Favourite**: a member stars an item, whatever its status. It means "this one is worth keeping", which is more than "I read it".
- **Note**: one free-text note per member and item, which the member can edit or clear. It is for the member ("check the appendix") and for the list's curators ("more like this, less hype").
- Both are visible to every member of the list, agents included ([ADR 0005](adr/0005-feedback-is-what-members-do.md)).
- What a curator learns from: archived as read or as not interesting, expired untouched, favourites and notes. It reads them through `GET /lists/{id}/items?updated_since=…&include=states` (§4): any change to an item, to a member's status, favourite or note, or an expiry, moves the item into `updated_since`. Each response carries the next `updated_since` in its `X-As-Of` header (the server's time less one second, so a change may repeat but none is missed). That timestamp is the curator's cursor; the server stores none.

### 2.7 Visibility

Every member of a list sees every member's status, favourite and note on that list. Admins do not see lists they are not members of.

### 2.8 Feed out

- Any member can follow a list in a feed reader, at a **feed address** of their own: `/feeds/<secret>`, 32 random bytes shown once and stored as SHA-256. One address per member and list; making another replaces it.
- The address needs no login, and opens that feed only: it is neither a session nor an API token, and neither is needed to read it.
- It stops working at once when it is replaced or removed, when the member leaves or is removed (coming back does not revive it), when the list or the account is deleted, and while the account is disabled. Every address that does not work gets the same empty 404.
- The feed is Atom: the 50 items added last, whatever the member's status, each with its title, URL, source, why, summary, tags and dates. It holds no status, favourite, note or email. Reading it changes nothing.
- Entry ids come from item ids, so they survive a change of public URL or address. An edited item keeps its id and gets a new `updated`.

### 2.9 Sources: feeds in

- An owner adds a **source** to a list: the address of a feed (RSS, Atom or JSON Feed), or of a page that names one (`<link rel="alternate">`, the first). Only owners see a list's sources, whose address may hold a secret. At most 100 per list, each address once.
- Each source has an importance (`low` at first) and optional tags, which its next items get.
- **Entries become items** of type `rss` (`video` if their page is one, §2.2; `paper` for an arXiv link, §2.12), with the entry's title and the feed's title as `source`; the page fetch fills the rest, as for any item (§2.2). An entry whose canonical URL the list already has changes nothing. Entries without an http or https link are ignored. Markup is taken out of titles.
- The first check, or the first that finds entries, adds the 5 newest, a later one at most 20; the others are skipped for good. Newest is by date; a date to come counts as now, and an entry without a date goes with the one above it in the feed.
- An entry is remembered by its id and by its canonical URL, so it is never added twice, even once its item is deleted or moved. A source always remembers what its feed still has, and at least its last 5,000 entries.
- Checks run every hour (§9). A check that fails (no answer, an error status, over 1 MiB, not a feed) shows on the list's page and is tried again an hour later. Nobody gets an alert, and other sources go on.
- Items are added by whoever added the source. A source belongs to the list: when that person leaves, is disabled or is deleted, it goes on, and its items are added by the owner who joined first and is active. While every member is disabled, it waits.
- Removing a source keeps its items and drops the entries not added yet.
- **What became of its items.** An item remembers the source that brought it. The Sources tab counts, for each source, the outcome of its last 30 items to leave the queue. What is still unread is left out: a busy feed would show little else.
  - Each item counts once, for the whole list: read if any member read it, else not for me if any member said so, else expired once it is for everyone. Until then it is unread, and not counted. It leaves when the last member so far archives it or lets it expire. Favourites are counted apart: starred by any member, whatever the outcome.
  - "Nobody has read any of these items" shows when there are at least 10, none was read and none is a favourite. It is a fact, not a fault: in the same colour as the rest.
  - Shown as a shelf with one book per item, the last to leave on the right, whose height and colour both tell the outcome and whose tooltip gives the title. The counts are below it in text, without the outcomes that no item has; the shelf itself is hidden from screen readers.
  - An item counts only while it is in the source's list. One moved away no longer does, nor does a deleted one. One the list already had when the feed brought it is not the source's.
  - Items added before 0.4.0, or brought back by an import, have no source and are not counted. A feed removed and added again starts afresh.
  - These are facts: délire never removes a source or changes its importance by itself ([ADR 0002](adr/0002-no-curation-logic-on-the-server.md)).

### 2.10 One link in several lists

An item belongs to one list, so a link in three of my lists is three items, with a status, a star and a note each. Its **copies** are those with the same canonical URL in lists I am on now; the others are neither shown, named nor touched. They are grouped when read, and nothing is stored about it.

- **Over all lists** (Unread, Favourites, Archive, Last call, Browse, Random), a link is there once.
  - It is found when one copy matches the whole search. The copy that comes first in the sort stands for it, with its title, length (so also in `fits:`), importance and why, and gives it its place: in the ranking, the one with the best score, so the most important when their ages are alike. An unread copy is shown rather than an archived one.
  - The card names every list of mine that has the link, whether or not that copy matches.
  - Two things are the link's, not the copy's, for the card and for filters: it is a favourite if a copy is; and it leaves my queue with the last of its unread copies, never while one is `must`. So `expires:<7d` and the countdown tell when I would really lose it.
  - It counts once in the summary line, in `fits:`, in the alerts of Last call and on the Tags page.
- **On one list**, its own items, with their own rank, star and deadline, as every member of the list has them. The card says "also in *lists*". The sidebar's counts are of each list's queue, so together they can exceed that of Unread.
- **A button acts on the link**, on one list and on the item's page as over all lists. Otherwise a link archived on one list would come back in the queue over all of them. In one transaction:
  - Done, Not for me and Snooze: every copy that is unread. One archived or expired before stays as it was, and a `must` one has nothing to snooze.
  - Undo and Unarchive: the copies archived by the same click (same moment, same reason), Undo with the deadline each had, Unarchive with a fresh one. For an expired item, every expired copy.
  - ★: every copy, whatever its status.
  - A note stays on its item. So do Move, Refresh, Edit and Delete.
- Members of each of these lists see my status and star there, as if I had set them one by one.
- A copy added after I archived the link is unread, like any new item.
- **The API, MCP, Atom feeds and the export work with items**: they do not group, and a status or star set through the API is that of one item.

### 2.11 Statistics

What came in and what became of it, worked out from the dates and statuses already stored. These are facts: délire decides nothing from them ([ADR 0002](adr/0002-no-curation-logic-on-the-server.md)).

- **An item counts by where it stands now**, on the day of its last change: archived as read or not interesting at `archived_at`, expired at the member's deadline, snoozes and breaks counted (§2.4). One unarchived since is neither read nor expired; past statuses are not kept.
- **A star has no date**: a favourite counts when its item is otherwise counted in the period, as in or out.
- An item counts in the list it is in now. One deleted, or on a list I left, counts nowhere.
- **Mine** (`/stats`): for whole days in my timezone, the month up to today by default. What came in and what I read, in items and in minutes; not interesting, expired, favourites. Over all my lists, then for each list that has any.
  - An item came in when it was added, or when I joined the list if later. One that had expired by then was never in my queue and does not count. On a list I made, older items were imported or moved in, and keep their own dates.
  - Over all lists, a link counts once (§2.10): read if a copy is, else not interesting if a copy is, else expired with its last copy. A list counts its own items, so together they can exceed the total.
  - Items without a length are left out of the hours; the page says how many.
  - "At least 3 times as many came in as I read" shows on a list from 10 items in.
- **A list's** (its General tab, for every member; `GET /lists/{id}/stats`): by importance, what became of its items for all its members, over the last month on the page and from `since` in the API. Each item has one **outcome**, whatever the number of members: read if any member read it, else not interesting if any said so, else expired once it is for all. It counts if a member read it (or said so) in the period, or if the last member's deadline is in it. Favourites are counted apart: starred by any member, among these items and those added in the period.

### 2.12 Papers

For an item of type `paper`, délire asks [OpenAlex](https://openalex.org) for its **authors** and year, its **venue**, whether it was **retracted**, what makes its **BibTeX** entry, and its **abstract**. They are stored with the item, and every member sees them.

- **When**: every paper is looked up once it is added, by whatever way (page, API, MCP, import), and when an item becomes a paper by an edit. Adding never waits for it, nor fails because of it. There is no setting to turn it off: OpenAlex is told of every paper, which the documentation says plainly. Papers added before 0.4.0 are not looked up by themselves.
- **An arXiv link is a paper**: a new item of type `other` or `rss`, or without one, whose canonical URL is an arXiv paper's gets the type `paper`, whether its page can be read or not; any other type stays. Not a DOI, which can be a book's or a dataset's. An edit, a Refresh or the import of a délire export does not do it, so `other` can still be chosen afterwards.
- **By what**: the arXiv id or DOI in the canonical URL, doi.org's or a publisher's (`…/doi/10.1145/…`). The arXiv id X is the DOI `10.48550/arXiv.X`. Never by title: that costs money there, and could bring another paper. No other site's ids are known.
- **How it went** is always said: no id in the address, never looked up, waiting, found, not found (a 404, nothing else), or failed (no answer in time, another status, an answer délire cannot use). When OpenAlex has too many requests (429), papers that wait go on waiting, and délire tries again after a minute. Any other failure is not tried again by itself, and leaves what an earlier lookup found; a 404 does not.
- **Refresh** (§2.2) also looks a paper up again, at once, even when nothing is missing from the item.
- **Abstract**: it becomes the item's summary if that is empty, or is still what the web page gave when the item was added. One that somebody wrote or changed stays. This does change `updated_at`. OpenAlex gives the places of each word, which délire puts back in order, on one paragraph.
- **Authors**: 100 are kept. The page names three, then "et al.", and the year.
- **Retracted** is a warning in words under the title. An answer that does not say whether the paper was retracted counts as failed. Nothing is checked again later without a Refresh.
- **BibTeX** is written by délire from the answer: `@article` for a journal, `@inproceedings` for a conference, `@incollection` for a chapter, else `@misc`, with authors (100 at most, then "others"), title, venue, year, volume, number, pages, DOI and, from the address, the arXiv id. What OpenAlex does not know is left out. The key is the first author's last name, the year and a word of the title. Special characters are escaped.
- OpenAlex often joins a preprint and its published version: an arXiv link can have a journal's venue and DOI. It does not always: when the venue is an archive (a `repository` there), the page says that the paper is on it and may also have been published elsewhere, never that it was published there. The other places OpenAlex lists are not used: some are wrong.
- The details go with the item when it moves, and go away when its type changes to another. They do not change `updated_at`, but for the abstract. An export leaves them out, like thumbnails; an import has its papers looked up again.
- **API key**: optional, one for the instance, set by an admin; used when set. It is a secret: sent in a header, never logged, nor returned by the API, which only says whether there is one. The settings page shows its last four characters after asterisks, or asterisks alone if it has fewer than 12, and can test it: the key typed, else the one stored.

## 3. Data model

SQLite, WAL mode. IDs are ULIDs (text) unless noted. Timestamps are UTC, RFC 3339 text. Schema changes ship as embedded migrations run on start. The SQL stays plain enough to port to another database later (§10).

**users**

| Column | Type | Notes |
|---|---|---|
| id | TEXT | PK |
| email | TEXT UNIQUE | Identifies the account; in lowercase, never verified |
| display_name | TEXT | What other members see; starts as what comes before the `@`, or the name the identity provider gives |
| password_hash | TEXT NULL | argon2id; NULL for OIDC-only or token-only users |
| oidc_subject | TEXT NULL UNIQUE | `issuer#sub` |
| role | TEXT | `admin` or `user` |
| language | TEXT | `en`, `fr` |
| layout | TEXT | `cards`, `dense`, `grid` |
| theme | TEXT | `system`, `light`, `dark` |
| palette | TEXT | `delire`, `catppuccin`, `everforest`, `gruvbox`, `rosepine`, `solarized` |
| timezone | TEXT | IANA name |
| last_seen_at | TEXT NULL | |
| previous_visit_at | TEXT NULL | End of the previous visit, for "new since last visit" |
| disabled_at | TEXT NULL | |
| created_at | TEXT | |

**lists**: `id`, `name`, `description` NULL, `ttl_high_days` NULL, `ttl_normal_days` NULL, `ttl_low_days` NULL (NULL = instance default), `created_at`, `icon` NULL (a name in `assets/list-icons.svg`, checked by the server).

**focuses**: `id`, `list_id` (deleted with the list), `text`, `ends_at` (the end of its last day in the timezone of the owner who set it).

**memberships**: `list_id`, `user_id` (PK together), `permission` (`viewer`, `editor`, `owner`), `created_at`.

**alerts**: one-time messages to a user, shown on their next page and then deleted. `id`, `user_id`, `message` (plain text, written in the user's language), `url` NULL (where it leads), `created_at`. Removing a member, or deleting a list, deletes the alerts leading to that list.

**items**

| Column | Type | Notes |
|---|---|---|
| id | TEXT | PK |
| list_id | TEXT | |
| url | TEXT | As submitted |
| canonical_url | TEXT | UNIQUE with list_id |
| title | TEXT | |
| type | TEXT | article, paper, post, video, rss, other |
| source | TEXT NULL | Where it comes from, as text |
| source_id | TEXT NULL | The source that brought it (§2.9); NULL for any other item, and once that source is removed |
| importance | TEXT | must, high, normal, low |
| why | TEXT NULL | Plain text |
| summary | TEXT NULL | Plain text |
| tags | TEXT | JSON array |
| read_minutes | INTEGER NULL | The length: given, a video's own, or estimated from the page text (§2.2) |
| image_url | TEXT NULL | Given, or `og:image`; source of the thumbnail |
| added_by | TEXT NULL | User id; NULL once that user is deleted |
| expires_at | TEXT NULL | NULL for must |
| created_at | TEXT | |
| updated_at | TEXT | Item fields only |

**statuses**: one row per member and item, created on the member's first action. No row means `unread` (or `archived`/`expired` past the item's expiry).

| Column | Type | Notes |
|---|---|---|
| item_id | TEXT | PK with user_id |
| user_id | TEXT | |
| status | TEXT | `unread`, `archived` (`expired` is derived, never stored) |
| reason | TEXT NULL | `read` or `not_interesting` when archived |
| archived_at | TEXT NULL | |
| deadline | TEXT NULL | Overrides the item's expiry once set, reading breaks not counted; NULL for must |
| reset_at | TEXT NULL | When `deadline` was set: earlier breaks do not move it. NULL for what 0.1.0 stored, then the item's `created_at` counts |
| favourite | INTEGER | 0/1 |
| note | TEXT NULL | Plain text |
| snoozes | INTEGER | How many times I snoozed it (§2.4); 0 for what 0.1.0 stored, which did not count |
| changed_at | TEXT | Any change to this row (the `updated_since` source) |

**breaks**: a member's reading breaks (§2.4), kept once over, since they still count in the deadlines. `user_id` and `started_at` (PK together), `ends_at` (the return, or when it was ended early). Those of one member never overlap.

**thumbnails**: `item_id` (PK), `mime`, `bytes` (BLOB, some tens of KiB), `created_at`. Deleted with the item.

**papers**: `item_id` (PK, deleted with the item), `state` (`waiting`, `found`, `not_found`, `failed`), `venue` NULL, `archive` NULL (whether the venue is one), `authors` NULL (JSON), `year` NULL, `retracted` NULL, `bibtex` NULL, `looked_up_at` NULL, `page_summary` NULL (what the item got from its page, which the abstract replaces). No row for a paper never looked up, or without an id (§2.12).

**api_tokens**: `id`, `user_id`, `name`, `prefix` (first 8 chars), `hash` (SHA-256), `expires_at` NULL, `last_used_at` NULL, `revoked_at` NULL, `created_at`.

**feed_addresses**: `list_id`, `user_id` (PK together, deleted with the membership), `hash` (SHA-256, unique), `created_at`.

**sources**: `id`, `list_id`, `url` (the feed's; unique with `list_id`), `name` (the feed's title when added), `importance`, `tags` (JSON array), `added_by` NULL, `etag` NULL, `last_modified` NULL, `checked_at`, `error` NULL (`unreachable`, `http_<status>`, `too_large`, `not_a_feed`), `created_at`.

**source_entries**: what a source has had. `source_id` and `key` (PK together; SHA-256 of the entry's id, or of its canonical URL: a row for each), `url` and `title` (only while the entry waits to become an item), `last_seen_at`.

**sessions**: SQLite store. **settings**: instance key/value (name, sign-up, default TTLs, snooze and session durations, OpenAlex API key).

Indexes: `items(list_id, canonical_url)` unique, `items(list_id, expires_at)`, `items(list_id, updated_at)`, `statuses(user_id, status)`, `statuses(item_id)`, `statuses(user_id, favourite)`, `items(source_id)`, `api_tokens(hash)`.

## 4. REST API

Under `/api/v1`, JSON. Accepts a bearer token or a web session (with CSRF). A token acts as its user, with that user's permissions. OpenAPI at `/api/v1/openapi.json`.

| Method | Path | Permission | Purpose |
|---|---|---|---|
| GET / POST | `/lists` | — | My lists (with my permission, description, focuses and icon); create a list (I become owner) |
| GET / PATCH / DELETE | `/lists/{id}` | viewer / owner / owner | One list; rename, description, icon, TTLs; delete. `icon` is one of the names in the OpenAPI document, or null; another is refused (422) |
| POST | `/lists/{id}/focuses` | owner | Set a focus (§2.1) by `{"text", "last_day": "2027-01-10"}`, a day in my timezone (422 out of range). Lists come with their `focuses`, each with its `id`, `text`, `last_day` in my timezone and `ends_at`; those that are over are left out |
| PATCH / DELETE | `/lists/{id}/focuses/{focus_id}` | owner | Its text and last day; end it now. 404 once it is over |
| GET / POST | `/lists/{id}/members` | viewer / owner | Members and permissions; add by `{"email", "permission"}` (default `viewer`). Each has a `user_id`, and an `email` that is null unless I own the list |
| PATCH / DELETE | `/lists/{id}/members/{user_id}` | owner (DELETE self: any member) | Change a permission; remove, or leave for my own id. The last owner can be neither demoted nor removed (409) |
| GET | `/lists/{id}/stats` | viewer | What became of the items, by importance, for all members (§2.11): `read`, `not_interesting`, `expired`, `favourite`; `since` (RFC 3339) for what happened from then on |
| GET / POST | `/lists/{id}/sources` | owner | Feeds délire reads into the list (§2.9); add one by `{"url", "importance", "tags"}`. 409 if the list has it, 422 if no feed is found there |
| PATCH / DELETE | `/lists/{id}/sources/{source_id}` | owner | Importance and tags of its next items; remove, keeping its items |
| GET | `/lists/{id}/items` | viewer | `q` (search syntax, §6), `updated_since`, `sort=score\|importance\|date\|archived\|expires`; `include=states` adds every member's status, favourite and note |
| POST | `/lists/{id}/items` | editor | Add; 201, or 200 with the existing item and every member's state for a known canonical URL |
| GET | `/items/{id}` | viewer | Item with every member's status, favourite and note, and a paper's details as `paper` (§2.12) |
| GET | `/items/{id}/thumbnail` | viewer | The thumbnail (JPEG, cached for a year); 404 when there is none |
| PATCH | `/items/{id}` | editor | Title, importance, tags, summary, why, type, source, `read_minutes` (null clears it); `list_id` to move |
| DELETE | `/items/{id}` | editor | Hard delete |
| POST | `/items/{id}/refresh` | editor | Read the page again to fill in what is missing (§2.2); the item, with `filled` (field names) and `failed` (`page`, `image`, `paper`), 200 even when the page cannot be read |
| PUT | `/items/{id}/status` | viewer | My status: `{"status":"archived","reason":"read"\|"not_interesting"}`, or `{"status":"unread"}` to unarchive or snooze (which does nothing when it would add less than an hour). This item only, not its copies (§2.10) |
| PUT | `/items/{id}/favourite` | viewer | `{"favourite": true\|false}`, for this item only |
| PUT | `/items/{id}/note` | viewer | `{"note": "…"}`; empty clears it |
| GET / PUT / DELETE | `/break` | — | My reading break (§2.4), null when none is on; take one or change its last day by `{"back_on": "2027-01-11"}`, a day in my timezone (422 out of range); end it now, which does nothing without one |
| GET | `/export` | — | My data as one JSON file (§8) |
| POST | `/import` | editor | A délire export, or bookmarks with `?list_id=…&importance=…`; the file is the body (§8) |
| GET / PATCH | `/me` | session | Account and preferences |
| GET / POST / DELETE | `/tokens` | session | My tokens; the secret is shown once |
| * | `/admin/*` | admin, session | Users, sessions, instance settings |

Outside the API, `GET /feeds/{secret}` serves a list as an Atom feed (§2.8). Feed addresses are made and removed on the list's page only, so a leaked token cannot make one.

`session` means a logged-in browser only, never a token, so a leaked token cannot mint tokens or change the account. `/break` is open to tokens: like a status, it is about my queue, and does what snoozing every item would. As with statuses, no MCP tool sets it: those curate lists.

Example add:

```json
POST /api/v1/lists/01JF.../items
{
  "url": "https://example.org/post",
  "title": "Distilling small classifiers",
  "type": "post",
  "source": "example.org RSS",
  "importance": "high",
  "why": "Follows up on last week's post with a distillation angle",
  "summary": "Shows how a 150M encoder matches a 7B LLM after distillation.",
  "tags": ["nlp", "distillation"],
  "read_minutes": 12
}
```

Example: what changed since the curator's last look:

```
GET /api/v1/lists/01JF.../items?updated_since=2026-12-19T08:00:00Z&include=states
```

## 5. MCP server

Same binary, two transports, both authenticated with the user's API token:

- `delire mcp`: stdio, for an agent on the same host. It is a thin client of the REST API (`--url`, token from `DELIRE_TOKEN`), so the server stays the only writer and it works when the server runs in a container.
- Streamable HTTP at `/mcp`, bearer token.

| Tool | Wraps | Use |
|---|---|---|
| `list_lists` | GET /lists | Lists the agent is a member of, each with its description and focuses |
| `add_item` | POST /lists/{id}/items | Add an item (URL only or full); returns `created` and `item` |
| `list_items` | GET /lists/{id}/items | Search with the §6 syntax, avoid duplicates, see what members did (`updated_since`, `include_states`); returns `items` and `as_of`, the next `updated_since` |
| `get_item` | GET /items/{id} | One item with every member's status, favourite and note, and a paper's details |
| `update_item` | PATCH /items/{id} | Change importance, tags, title, summary; move |
| `set_note` | PUT /items/{id}/note | Set the agent's own note, or clear it with an empty one |

The `add_item` description says `created: false` (the API's 200) means the URL is already known and must not be retried. A tool call is a REST request made with the caller's token, so permissions, validation and the write limit are the API's own; `/mcp` takes tokens only, never a browser session. No tool sets a focus: an agent reads it here, and an owner sets it on the page or over the REST API. The documentation carries an agent skill, `skills/delire/SKILL.md`, which covers curating a list in two routines, each of which first learns from what members did: **Review** gives the items that came in by themselves a why, an importance and a better summary, and **Scout** looks for new ones. What was learned stays in the agent's memory ([ADR 0002](adr/0002-no-curation-logic-on-the-server.md)).

## 6. Web UI

Server-rendered HTML (Askama) with htmx, mobile-first, installable as a PWA. All assets embedded, no build step, no CDN. Light and dark themes following the system. English and French via Fluent files; language from the user's setting, else `Accept-Language`.

**Navigation**: a sidebar on wide screens: Unread, Favourites, Archive, Browse; then **My lists** (those I own) with a link to manage lists, and **Shared lists** (I am viewer or editor; hidden when there are none), each list with its icon, if it has one (once a list has one, the others leave its place empty, so names line up), and its unread count (a click shows Unread for that list, titled with the list's name); then Tags and My statistics. On phones, a top bar with the page title and a menu button that opens the same sidebar (a `<details>` element, no script). **Account menu**: in the top right corner, on phones too, a round button with the initial of my display name opens a menu (a popover, no script): my display name and email, Settings, Admin (admins) and Log out.

**The logo's pile**: in the sidebar, the logo's cat sleeps on one book up to 10 unread links over all my lists, two up to 30, three above; a link in several lists counts once. During a reading break the cat is gone and the books stay. The logo keeps its size, so nothing moves. The favicon, the app's icons, About and the pages seen before logging in keep one book.

**Search**: one box, on the one viewing screen `/` and in the API's `q` ([ADR 0006](adr/0006-one-search-box.md)). Words combine with AND; a `-` before a word or filter excludes it; quotes keep a phrase; other words match the title, URL, source or tags. A button next to the box opens the options: list, sort, and the filters explained. An unknown filter is named under the box and ignored; the API refuses it (422).

| Filter | Matches |
|---|---|
| `is:unread`, `is:archived` | My status |
| `is:fav` | My favourites |
| `has:note` | Has a note of mine |
| `has:why` | Has a why, the same for every member |
| `is:new` | Added by others since my previous visit |
| `reason:read`, `reason:not_interesting`, `reason:expired` | Why it left my queue |
| `importance:must` (`high`, `normal`, `low`) | Importance |
| `type:paper` (`article`, `post`, `video`, `rss`, `other`) | Type |
| `tag:nlp` | Tag |
| `is:tagged` | Has at least one tag |
| `title:rust` | Title contains |
| `url:github.com` | URL, as submitted, contains |
| `source:arxiv` | Source contains |
| `by:alice` | Added by someone whose display name contains it |
| `age:<7d`, `age:>2w` | Added less, or more, than that long ago; a whole number of `h` (hours), `d` (days) or `w` (weeks) |
| `expires:<7d`, `expires:>2w` | Unread, and my deadline is in less, or more, than that; same units. `must` and archived items match neither |
| `length:<20`, `length:>20` | Takes less, or more, than that many minutes (§2.2); an item without a length matches neither |
| `fits:20` | What to read in that many minutes, a whole number from 1 |

**Fitting a time**: `fits:20` looks at the items together, unlike the other filters. Among all those the rest of the search finds, it goes down the ranking (§2.3), whatever the sort, and takes each item that fits in the time left, skipping those that do not. Items without a length are left out; one of 0 minutes always fits. It cannot be excluded with `-`; given twice, the smallest counts. Nothing is stored: after Done, the other cards stay until the page is loaded again, which picks anew, for the whole time, from what is left. A link in several of my lists counts once (§2.10).

The options have a list select (all my lists, or one, by its id) and a sort select: score, importance, date added, date archived, expires first (what does not expire last). A change of either applies at once. The URL keeps the search (`/?q=tag:nlp+is:fav&list=<id>`), so a search can be bookmarked or shared.

**One viewing screen**: Unread, Favourites, Archive and Browse are `/` with a search. The search box takes the place of a title, which the sidebar (the top bar on phones) already gives; with one list picked, a button beside it opens that list's page. The box always shows the whole search, so people see it and can edit it. The page is named after the search, and its default sort comes from it:

| Page | Search | Default sort |
|---|---|---|
| Unread (no `q`) | `is:unread` | score |
| Favourites | `is:fav` | date added |
| Archive | `is:archived` | date archived |
| Last call | `expires:<3d` | expires first |
| Browse | anything else, empty for every item | score |

`fits:` beside one of these searches does not change the page.

`/favourites`, `/archive` and `/browse` redirect to `/` with their search. The add panel is on top of every search. It asks for the URL, the list, the importance (each with how long an unread item stays on that list) and why; the rest is folded, since the page fills it. Tags complete with those of my lists, from the first character. Once added, a one-time alert names the item and links to it.

**Unread** (home): a dice button next to the search box opens **Pick for me**, a popover with what helps me choose. "Surprise me" opens a random unread item, on Unread only. "I have 5, 10, 20 or 40 min": links that add `fits:` to the search, keeping its words, list and sort. The button shows on any search with `is:unread` that finds something, or with `fits:`, whatever its number, and is then marked. Items added since my last visit are marked New. By the search box, a summary line, which counts a link once: "12 unread · 4 expire soon · 7 read this week"; with `fits:`, "17 of 20 min · 3 items without a length left out · No limit", whose link takes `fits:` out, and "Nothing fits in 20 minutes" when the rest of the search finds something. Before my first item ever, a short welcome line and an "Add a link" button that opens the add panel.

**Reading break**: taken, changed and ended in Settings. While it is on, the summary line of Unread and Last call ends with "On a break until *date*", which leads there.

**Last call**: what of my queue expires in the next 3 days, when cards start to offer Snooze, to snooze or archive. "4 expire soon", in the summary line of Unread, leads there with the same list; it counts by the page's own search, so the two agree. No sidebar entry. Each card says its time left, whatever it is, and offers Snooze, after which the card goes, and Not for me, in the place of Done, which archives it as `not_interesting` and offers Undo, after which the card is as before. Snooze is only there when it would push the deadline, and Snooze all when a card has Snooze. Where a snooze or a TTL is under 3 days, a snoozed item is back at the next load. Under two cards or more, Snooze all and Archive all; the second asks first, in a popover that needs no script. They act on the links the page showed, as long as they are still on it: what was added since, or snoozed or archived elsewhere, is left alone, as is a link that another copy now keeps in my queue for longer. On one list, that list's deadlines count. All of it in one transaction, then an alert says how many. With `fits:` typed in, the page and its buttons are about what fits. The API has no bulk call: an agent sets each status.

**One at a time**: a mode, not a layout. A button by the search box, there when the search finds something unread, opens `/one-at-a-time` with the same `q`, `list` and `sort`: the first unread item alone on a page without the sidebar, with what the item page says of it (importance, source and length, why, summary, tags, then who added it, when, lists and deadline), "12 left", and Open, ★ and Snooze when it would push the deadline, then my note, then Skip, Not for me and Done. The title leads to the item page. "Back to the queue" leaves for the search.
- Each answer is the ordinary form of §2.4, for every copy (§2.10), and leads to the next item in the order of the sort; no script is needed. The title gets the focus on each page, and is described by what became of the item before.
- The note saves as I type, as on the item page; Done, Not for me and Skip also save it, with or without a script.
- Skip is there because a `must` item, or one just added, cannot be snoozed, and would otherwise block the way. What was skipped or snoozed does not come again: a snoozed item would, first in the ranking.
- Above the item: "Archived: *title*" with Undo, which takes the answer back and shows that item again, or, after Skip or Snooze, "Still unread: *title*" with Go back, which only shows it again (a snooze is not undone). Go back can be repeated up to the first item, and Skip then goes forward through the same items again. It passes over those answered, deleted or no longer found by the search: only the last answer can be undone there. When nothing is left to go back to, there is no link.
- With `fits:`, it goes through what was picked at the start. Picking anew after each answer, for the whole time, would never end.
- Nothing is stored: the address holds the ids of what was skipped or picked, by link. New items take their place in the order; one deleted, or answered elsewhere, is passed over.
- Alerts wait for the next ordinary page.

**Archive**: Unarchive on each card.

**Card**: thumbnail when there is one, title (opens the item page), importance unless it is normal, source, length ("12 min", or "12 min video"), the why or, without one, the start of the summary (about 140 characters), and up to 3 tags plus "+N" (each opens `/?q=tag:…`). In the last 3 days before my deadline, while snoozing would push it (less time left than a snooze gives), "expires in N days" (or hours under a day) in red with a Snooze button; from 3 snoozes, followed by "snoozed 3 times". Buttons Done and ★. After Done, the card becomes "Archived · Undo", or "Archived in 2 lists · Undo". After the length come the names of the lists that have the link or, on one list, "also in *lists*" (§2.10); long ones may be cut, in the dense list first, and the item page tells them all.

**Dense list**: a layout for a long queue: the same content as Cards in rows on one surface. A row has the title (two lines at most), then importance, source, length and the why on one line (the why goes below on phones), a 36px thumbnail on the left (none on the narrowest phones; without one its place stays empty, so titles line up), ★ and Done or Unarchive as icons, and tags on wide screens. Importance, unless normal, also colours the row's left edge. On wide screens, the item page has feedback, members, Move, Refresh, Edit and Delete in a column on the right. Lists, Settings, Administration, Add and Edit are one narrower column, centred beside the sidebar. Members, users, sessions and tokens take a line each. Controls are smaller with a mouse, 44px on a touch screen. Pages seen before logging in use Cards.

**Grid**: a layout led by images, the same content as Cards in one column on phones and up to four on wide screens. A card has the image across its top (at most 13rem high, 10 on phones), New as a label on the image's corner, the title, the why or the summary, tags, the time left with Snooze, then source and length beside ★ and Done or Unarchive as icons. Importance is not shown (screen readers still get it): the order says it. Without an image, the text takes the room. Cards keep their own height and are dealt to the columns in turn, in rank order (1 2 3 4 1 2 3 4); a card that leaves only moves those under it. Without JavaScript they line up in rows of equal height. On wide screens the title, the search and Add share a line, and the item page has its right column as in Dense list. The other pages are those of Cards.

**Palettes**: délire (the default), Catppuccin, Everforest, Gruvbox, Rosé Pine and Solarized. A setting of its own: every palette has a light and a dark side and works with every layout. Published palettes keep their hues, with shades made darker or lighter where text would miss WCAG AA. Pages seen before logging in use délire.

**Item page**: first what the item is: importance, source and length as on the card, title and thumbnail; then an Open button (the original, in a new tab), ★, and a countdown with Snooze whenever snoozing would push my deadline; then the why, the summary, tags, a paper's details (§2.12: the authors and year, the venue or how the lookup went, the BibTeX entry, folded, and a button to copy it; a retraction is said under the title) and "More from *source*" (Browse on `source:`); last, one quiet line under a rule: "Added by *adder* 3 days ago" (the exact time on hover), its list, "also in" with a link to each copy in my other lists (then a hint under the feedback says that the buttons count there too), "expires on *date*" and, from 3, "snoozed 3 times". On a phone, Open, ★, the countdown and Snooze share a row, and wrap when they do not fit. Below, my feedback: my note, Not for me and Done, or Unarchive. The note saves as I type, a moment after the last key, and says "Saving…", "Note saved." or "Not saved"; one request at a time, so an older text never replaces a newer one, and leaving with unsaved text asks first. Without JavaScript, Save note does it. Done and Not for me also save the note. Clicking Open scrolls to it, so coming back from the article lands there. Then every member's status, ★ and note when the list has several members, and, for editors, Move, Refresh, Edit and Delete. Refresh (§2.2) updates the item in place and says how it went under the button, leaving the note as it is being typed; without JavaScript it saves the note and comes back with an alert. Move takes one of the lists I can edit (hidden when there is only one), says who will see the item, saves the note along and comes back to the page with an alert: moved, or not because that list already has the link, leading to the item there. Deleting asks first.

**Keyboard shortcuts** (with JavaScript): `j`/`k` go to the next or previous card, `o` opens it (on the item page, the original), `d` presses Done, Not for me, Undo or Unarchive, `s` Snooze, `f` ★, `/` goes to the page's search box, `?` lists them, as does "Keyboard shortcuts" at the bottom of the page once logged in (not on a phone, nor on About). They press the page's own buttons, so they do nothing where there is no such button: on a list, `o`, `d`, `s` and `f` need a card with visible focus. They are off while typing in a field, with Ctrl, Alt or Cmd, and while a dialog or menu is open. Keys are read as typed, so they work on AZERTY. After Done, focus goes to the next card, and `k` then `d` undoes; when an archived card goes away with the focus on it, focus goes to its neighbour. In One at a time, `j` is Skip, `k` is Undo or Go back, up to the first item, and `o` opens the original. There is none for Not for me elsewhere, Move, Refresh, Edit or Delete.

**Capture**:
- PWA share target ("Share → délire" on Android): opens the quick-add page `/add`, the add panel's form with the link filled in (importance `normal` by default). Opening it adds nothing, the Add button does. Logged out, the login comes back to it. No service worker: there is no offline reading
- Shortcuts on the icon of the installed app (a long press on Android): Add, Surprise me and Last call, named in the browser's language. No badge on the icon: without a service worker, it would only change while délire is open, and be missing or out of date the rest of the time
- Bookmarklet for desktop: opens the same page with the current page's URL
- Any agent through the API or MCP
- A known URL opens the existing item with "Already in *list*"

**Lists page**: My lists and Shared lists, as in the sidebar; create, rename, set TTLs, edit the description (hint: what the list is for, instructions for curators), choose the icon (a button before the name opens a grid of pictures, or None; saved with the form; it takes the place of the initial on this page, and comes before the name on the list's own page), manage members (add by email, for owners only; permission), leave, delete. A list opens its own page, which links to its queue and has four tabs, each with its own address: **General** (name, description, icon, expiry, focuses, statistics (§2.11), Delete), **Members**, **Sources** (owners only) and **Follow**. Members who do not own it read its description, expiry, focuses and statistics in General; a long description is folded after 5 lines. **Focus** comes below the settings: each with its text and last day; for owners, Change, End, which asks first, and a form to set one. A changed permission applies at once. Removing a member or leaving asks first: their statuses, favourites and notes on the list are deleted. **Sources**: each feed with its address, importance, tags, last check and what went wrong, if anything, and what became of its last 30 items to leave the queue (§2.9); Change (importance and tags) and Remove, which asks first; and a form to add one, which reads the feed at once. Its first entries follow within moments: the page says how many are about to be added. A "!" on the tab says that the last check of a source failed. **Follow**: "Follow this list in a feed reader" makes my feed address (§2.8), shown once; Replace and Remove ask first. A member added by someone else sees a one-time alert on their next visit, linking to the list.

**Log in, sign-up and setup**: the logo, the instance's name and a line on what délire is, above one panel. With both login modes on, SSO comes first, then the password form. Choosing a password there, or in Settings, takes typing it twice. After an error, the email is kept and the focus goes to the field to correct.

**Guide**: one idea per screen, each with a picture, a title and a sentence or two: expiry, add, feedback, lists, sharing, feeds. Each has its own address, `/guide/<name>`, and `/guide` goes to the first. Back, Next and Skip, which goes to Unread; the last one ends with "Add a link", which opens `/add`. A user's first login opens it, however the account was created, unless the login was on its way to another page, such as a shared link; nothing is stored, so that user only has the menu. **Guide** in the account menu opens it again. The times shown are the instance's. No sidebar, and my alerts wait for the next page. The pictures are HTML and CSS, so they follow the theme, palette and language. It needs no JavaScript. Logged out, the login comes back to the screen.

**Tags page**: every tag on items in my lists, in alphabetical order under its first letter, with how many items have it (archived included, a link in several lists once); a click opens Browse on `tag:`. From 20 tags, the 8 most used (on two items at least) come first, and a box narrows the tags while typing (with JavaScript).

**My statistics page**: it says that it is only about me (§2.11). Last month, Last quarter and Last year are one click away, each up to today; the first and last days are in a form folded behind the period. Then what I read and what came in, in large, and a table: all lists, then each list with something to count, in the sidebar's order. Under each name, a bar for what came in and one for what left my queue, split into read, not interesting and expired, all on one scale. How items count is folded below. On phones and small tablets, a list's name goes above its numbers. Days that are not valid are refused, and stay as typed.

**Settings**: three tabs. Preferences: display name, layout (Cards, Dense list or Grid), theme, palette (each shown in its own colours), language, timezone (each with its current UTC offset); reading break (the day I am back; once on, until when, Change and End the break); and a button to download my data (§8). Security: active sessions (named by browser and system, mine first), password (local accounts). Connections: API tokens (name, expiry; secret shown once, with a ready-to-paste MCP configuration and links to the documentation on agents; revoking asks first), bookmarklet. Here and in Administration, times are told from now ("2 hours ago"), exact on hover, and a save is confirmed.

**About page**: what délire is, its version, links to the source code and the licence, and the author attribution required by the licence (§11).

## 7. Users, authentication, administration

### Login modes (v1)

| Mode | How it works |
|---|---|
| Local accounts | Email and password (argon2id). Login rate-limited per IP and per account. |
| OIDC | Authorization code with PKCE, discovery. Config maps IdP groups to admin and can restrict login to listed groups. |

Trusted-header (forward auth) mode is planned for later (§12). API tokens work the same in every mode.

### Account rules

- The first account becomes admin: on a fresh instance the first visit goes to `/setup` (local) or to the first OIDC login.
- `auth.oidc.auto_create_users` (default `true`): OIDC users are created on first login, subject to the group restriction. The first account is created even when it is off.
- An OIDC user is recognised by issuer and subject only. A first login needs an email from the provider; if a local or other account has it, the login is refused: linking by email would let the provider's users take over local accounts.
- With `auth.oidc.admin_groups` set, the role follows the groups at each login, but the only active admin is never demoted. Without it, OIDC logins leave roles alone.
- `auth.local` (default `true`): turns password login off when OIDC is the only way in.
- `signup` (default `false`): shows a public sign-up form for local accounts. Otherwise users come from OIDC auto-creation or are created by an admin.
- An agent's account is an ordinary user created by an admin, usually without a password; its tokens are minted with `delire token create --user <email>`. Its address can be made up.
- An email address identifies an account, whatever its case. Only its form is checked: délire sends no mail, so it never proves that the address is the user's. With public sign-up, anyone can take any free address; owners adding a member should know that. A user cannot change their address.
- Sessions are server-side, in an HttpOnly, Secure, SameSite=Lax cookie, CSRF tokens on forms, lifetime set in the instance settings, else in the configuration (default 30 days).
- API tokens: 32 random bytes with a `tsk_` prefix, shown once, stored as SHA-256, optional expiry.
- A disabled user's sessions and tokens stop working immediately.

### Administration (`/admin`)

Two tabs: General (the instance settings) and Users.

- Users: list with role, login method, last activity, list and item counts; create local user (password optional), change role, disable, re-enable, delete.
- Deleting a user deletes their memberships, statuses, favourites, notes, tokens and sessions. Items they added to other lists stay, attributed to a deleted user. For each list they alone own:
  - If nobody else is on it, it is deleted with its items.
  - Otherwise another member becomes its owner and gets an alert: active users first, then editors before viewers, then whoever joined earliest.
  - Before confirming, the page says how many lists each case covers, without naming them.
- The last active admin can be neither demoted, disabled nor deleted (409).
- Sessions: a user's page says how many they have and ends them all ("Log out everywhere"); their API tokens keep working. The API lists every session and can end a single one.
- Instance settings: instance name (shown in page titles and next to the logo), sign-up on or off, default TTLs, snooze duration (blank: the TTL), session duration (blank: the configuration's; applies to later logins), OpenAlex API key (only its end is shown back; blank keeps it, buttons test and remove it).
- CLI fallback: `delire admin create-user | reset-password | disable-user` (passwords are generated and printed once), `delire token create | list | revoke --user`.

## 8. Backup, export, import

- **Backup** (v1): `delire backup <file>` writes a consistent SQLite snapshot while the server runs, readable by its owner only. It refuses a file that exists unless `--force`, which replaces it only once the new copy is complete, and always refuses the live database's own files.
- **Export** (v1): `GET /api/v1/export`, or the button in Settings, gives one JSON file, `delire-<date>.json`: `version` (1; it goes up when a field changes meaning or goes away, not when one is added), `delire_version` (for information), `exported_at` and `lists`. Each list I am a member of has its settings, my permission, its `focuses` (text and end), its `sources` if I own it (address, name, importance, tags; null otherwise) and all its `items`, archived and expired ones included; each item has its fields and my status, reason, deadline, favourite, note and snoozes, named as in the API. The file never says what another member did or who added an item, and holds no account detail, email, password, token or feed address. A source's address is there as given, even if it holds a secret. Thumbnails are left out: `image_url` is there to make them again. So are the details of papers.
- **Import** (v1): `POST /api/v1/import`, or `/settings/import`, takes a file of at most 20 MB, tells its format from its content and stores it in one transaction. No page is fetched, but papers are looked up afterwards (§2.12). A link the list already has is skipped and left as it is; what is not valid is counted, not fatal. The form asks for the source (Bookmarks at first, or délire), then the list and importance unless it is délire, then the file, and refuses a file of the other source, naming the right one. Two formats:
  - *A délire export.* Each list goes into the one with the same id if I am a member (skipped if only a viewer), else into one of the same name that I can edit, else into a new one that I own, with its settings and the focuses that are not over, which end when they would have; one that ends later than a focus can is not valid. A list already there keeps its own. Items keep their creation date, expiry and importance; my status, archive date, favourite, note, snoozes and own deadline come back, and only breaks after the import push that deadline further. Sources come back on lists I own, without being read: their next check counts as the first (5 entries, §2.9). A higher `version` is refused, naming the `delire_version` that wrote the file.
  - *Bookmarks* (Netscape HTML). Into one list I can edit, with one importance, added as of now. Address, title and `TAGS` are kept.

## 9. Background jobs

| Job | Schedule | Does |
|---|---|---|
| Session cleanup | Daily, 03:00 server time | Drops expired sessions |
| Source checks | Each source hourly; looks for due ones every minute, and when one is added | Reads the feed, asking only for changes (`ETag`, `Last-Modified`), records its new entries, then adds them one by one (§2.9) |
| Paper lookups | When a paper is added, and at start | Asks OpenAlex about the papers that wait, one at a time, with a short pause (§2.12) |

Eight reads at a time over all sources, and one per source, so a slow feed leaves room for the others. New entries are recorded in one transaction and each becomes an item in its own, so a stop at any point loses none and adds none twice.

Expiry needs no job (derived at read time). Nothing deletes items (§2.5). Page metadata, length and the thumbnail are fetched inline when adding or refreshing, and by the source checks, within the fetch limits (§10).

## 10. Tech stack, packaging, security

Rust, one async binary on Tokio, SQLite, no runtime dependencies. Other databases (Postgres, a Rust SQLite) may come later; until then there is no database abstraction, only SQL kept plain.

| Concern | Crate |
|---|---|
| HTTP | axum + tower-http (compression, response headers) |
| Database | sqlx (SQLite, queries checked by the tests, embedded migrations, WAL) |
| Templates | askama + htmx |
| Embedded assets | rust-embed |
| MCP | rmcp (stdio and streamable HTTP) |
| Passwords | argon2 (argon2id) |
| OIDC | openidconnect |
| Rate limiting | none: counters in memory |
| Page fetching | reqwest (rustls) |
| HTML parsing | scraper (page head, visible text for the word count) |
| Feed parsing | feed-rs |
| Thumbnails | image (decode, resize, re-encode) |
| i18n | fluent-templates |
| CLI | clap: `serve`, `mcp`, `admin`, `token`, `backup` |
| Config | figment: TOML file plus `DELIRE_*` env vars |
| Logs | tracing (JSON or pretty), on stdout: one line per request and per change |
| IDs | ulid |
| API docs | utoipa (OpenAPI generated from handler annotations, from the first endpoint on) |

Testing: mostly one seam, the HTTP app. REST, MCP and HTML views are tested through requests to the axum router on in-memory SQLite, with an injectable clock (deadlines, expiry, snooze) and a stub page fetcher (metadata). Unit tests only for pure functions (URL canonicalisation, scoring, search parsing). A few functional tests run the real binary, from the shell to MCP over stdio. CI runs `cargo fmt --check`, `cargo clippy`, `cargo test` and `cargo deny`, which also checks the RustSec advisories.

**Packaging**: static musl binaries for linux/amd64 and linux/arm64 on each GitHub release with checksums, which take CA certificates and timezone data from the host; multi-arch image on ghcr.io (distroless, which has both; non-root, one volume at `/data`); example `compose.yaml`, Caddy and Traefik snippets; `delire serve` runs migrations; `/healthz` and `/readyz`; semantic versioning and a changelog, `0.X.0` being alphas, and the image tag `latest` starting at `1.0.0`; release builds from GitHub Actions.

**Security defaults**:
- Listens on 127.0.0.1 by default, meant to sit behind a TLS reverse proxy
- CSP without inline scripts, HSTS when the public URL is https, `X-Frame-Options: deny`
- Rate limits: 60 writes per minute per token; login attempts per IP and per account
- All user and agent text (titles, why, summaries, notes) escaped, rendered as plain text; URLs must be http or https
- The page fetcher refuses private and loopback addresses, caps size (1 MiB) and time (5 s), follows at most 3 redirects; the same rules apply to feeds and the feed addresses pages name, and to thumbnail images, which are decoded and re-encoded server-side, never served as fetched. OpenAlex is asked under the same rules, but for 8 MiB: a paper with thousands of authors is over 2
- Logs name users, lists and items by id: no email, name, title, note, token or API key. Requests are logged without their query, which holds searches, shared links and the OIDC login code. The `debug` level may show the addresses of pages that could not be read
- Feed addresses are secrets in a URL: request logs leave them out at every level, responses are `Cache-Control: no-store`, and the feed does not repeat its own address. A reverse proxy's access log still has them
- Secrets (OIDC client secret) can be read from files, for Docker secrets

## 11. Licence

AGPL-3.0-or-later. Under section 7(b), the about page must keep the author attribution ("délire by Damien Riquet", with a link). No CLA or DCO: contributions come in under the project licence. A short trademark note asks forks to rename.

## 12. Releases

**v1**
- Local and OIDC login, first-run setup, admin users/sessions/settings, CLI admin and token commands
- Lists, members, permissions (viewer, editor, owner)
- Items: add by URL or full, metadata, length and thumbnail fetch, dedup, refresh, edit, move, delete
- A link in several lists shown and answered once
- Per-member status (unread, archived with a reason), deadlines, unarchive, undo, snooze, ranking
- Favourites and notes
- Sidebar navigation; Unread, Favourites, Archive, Browse with search filters, Tags; PWA with share target, bookmarklet, keyboard shortcuts
- REST API with OpenAPI, MCP over stdio and HTTP, API tokens
- Atom feed per list, at a secret address per member
- Papers: venue, retraction and BibTeX, from OpenAlex
- Statistics: my reading over a period, and what became of a list's items by importance
- Sources: remote feeds read into a list every hour, with what became of their items
- `delire backup`, JSON export and import, bookmarks import
- English and French
- Binary, Docker image, docs

**Later**
- Import from wallabag and Karakeep JSON
- Browser extension (Firefox, Chromium) to add the current page
- MCP OAuth so remote clients connect without a pasted token
- Command-line client for users (`delire add`, `delire list`)
- Trusted-header (forward auth) login, TOTP for local accounts
- Email verification, and changing my email address
- Webhooks
- SQLite FTS5 search
- Tag management page (rename, merge)
- Public read-only list page, opt-in per list
- Paste several URLs at once in the add form
