# délire

A self-hosted reading queue that cleans itself: items are ranked by importance and age, and anything left unread past its time to live is archived on its own. What members do with items tells whoever curates a list, a person or an agent, what landed and what didn't.

## People and lists

**User**:
Anyone with an account, human or agent. délire makes no distinction: an agent is a user that others share lists with. An **email** address identifies the account; the **display name** is what others see, and two users can have the same.
_Avoid_: Agent account, bot, service account, username

**List**:
A named collection of items on one topic, owned by one or more users and shared with others. A user can have many.
In the UI, **My lists** are the ones I own and **Shared lists** the ones where I am viewer or editor.
_Avoid_: Board, collection, folder

**Member**:
A user who has access to a list, at one permission level: viewer, editor or owner. A list always has at least one owner. Every member has a queue for the list.
_Avoid_: Collaborator, subscriber, reader

**Alert**:
A one-time message to a user, such as "Alice added you to *ML papers*", shown on their next page and then gone.
_Avoid_: Notification, notice, inbox

**Guide**:
The short introduction to délire, one idea per **screen**, that a user's first login opens. In the account menu afterwards.
_Avoid_: Onboarding, tutorial, tour, wizard

**Feed address**:
A secret address at which one member's feed reader reads one list, without logging in. It works as long as they are a member, and can be replaced or removed.
_Avoid_: Feed token, feed URL, subscription

**Source**:
A remote feed (RSS, Atom or JSON Feed) that délire reads into a list, added and seen by its owners. The opposite direction from a feed address. Its items carry the feed's name in their own `source` field, which says where any item comes from.
_Avoid_: Subscription, feed (alone), incoming feed

**Entry**:
What a feed holds. An entry of a source becomes an item once, or is skipped for good.
_Avoid_: Item (until it is one), post, article

**Outcome**:
What became of an item for the list as a whole: read, not interesting, expired, or still unread. Read by one member is read. Shown per source, over its last 30 items to leave the queue, and counted by importance in the list's statistics.
_Avoid_: Score, rating, performance

**Description**:
What a list is for, written by its owners. Agents read it with the list, so it also holds instructions to curators, such as where to look.
_Avoid_: Brief, prompt

**Focus**:
What to look for in a list for a while, on top of its description: a short text with a last day, set by an owner and seen by every member. It ends on its own, at the same moment for everyone. A list can have several at once, and all of them apply.
_Avoid_: Request, goal, theme, campaign

## Items

**Item**:
One thing worth reading (web page, paper, post, video, feed entry) in exactly one list, identified within that list by its canonical URL. Its content and importance are shared by all members.
_Avoid_: Link, entry (that is in a feed), bookmark, pick

**Copy**:
An item seen next to another one with the same canonical URL, in another of the member's lists. The pages show the copies of a link as one card, and answer them together; each keeps its own status, note and importance.
_Avoid_: Duplicate, twin, instance

**Length**:
How many minutes an item takes: a reading time, or how long a video lasts. Given by whoever adds or edits the item, else read from its page; a video whose length is unknown has none.
_Avoid_: Duration (alone), reading time (for a video), word count

**Paper details**:
What OpenAlex says of an item of type paper: its authors and year, its venue (where it was published), whether it was retracted, and its BibTeX entry. The same for every member. Finding them is a **lookup**, by the arXiv id or DOI in the item's address.
_Avoid_: Metadata, citation, enrichment

**Refresh**:
An editor having délire read an item's web page again, to fill in only what is missing. It never overwrites, but may find that an untyped item without a length is a video. It also looks a paper up again.
_Avoid_: Update, sync, re-fetch

**Importance**:
How much an item matters, one of must, high, normal or low. It sets the item's time to live and its weight in the ranking.
_Avoid_: Priority, score

**Status**:
Where one member stands with one item: unread or archived. Each member has their own status for each item.
_Avoid_: State, progress

**Archived**:
The status of an item that left a member's queue, with a reason: read (they marked it done), not interesting (they marked it "not for me") or expired (their deadline passed). A member's archived items form their Archive. Items are never deleted automatically, only by an editor.
_Avoid_: Dismissed, purged, trash

**Queue**:
A member's unread items in a list, ranked for them; they can still expire. Shown on the Unread page.
_Avoid_: Pile, backlog, reading list

**Deadline**:
The moment an item expires for one member. It starts as the item's expiry and is reset when they unarchive or snooze it, and moves by the length of their reading breaks. Internal: the UI only says when the item expires.
_Avoid_: Due date, TTL (the TTL is the duration, the deadline is the moment)

**Unarchive**:
A member putting an archived item back in their own queue with a fresh deadline. Undo, after a misclick, is not one: the item goes back as it was.
_Avoid_: Rescue, restore

**Snooze**:
A member keeping an unread item in their queue with a fresh deadline: the instance's snooze duration from now if one is set, else a full time to live. It never brings the deadline closer, and does nothing when it would add less than an hour. Each member's snoozes of an item are counted.
_Avoid_: Postpone, remind

**Reading break**:
A time away that a member announces by the day they are back. Their times to live wait meanwhile, instead of running out, and new items start their time at the return; nobody else's deadlines move.
_Avoid_: Pause, vacation mode, snooze all

**Last call**:
The items of a member's queue that expire in less than 3 days, on one page where they snooze each or archive it as not interesting, or all at once.
_Avoid_: Expiring soon, triage, inbox

**One at a time**:
A mode that goes through the unread items of a search, each alone on its page; answering one, or skipping it, brings the next. Not a layout.
_Avoid_: Focus (another feature), triage, reader

**Favourite**:
A member's star on an item, whatever its status: worth keeping, more than merely read. Visible to every member.
_Avoid_: Like, bookmark, rating

**Note**:
One member's free text on one item, which they can edit. Visible to every member, so it also speaks to the list's curators.
_Avoid_: Comment, annotation, feedback

**Filter**:
A word in the search box that narrows the items, such as `tag:nlp`, `is:fav` or `by:alice`. People and agents use the same filters. `fits:20` is the one that looks at items together: it picks what to read in 20 minutes.
_Avoid_: Qualifier, operator, query
