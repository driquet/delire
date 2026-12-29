# Search

One search box finds everything, and the pages in the sidebar are searches too: Unread is `is:unread`, Favourites is `is:fav`, Archive is `is:archived`, and Browse is an empty search, for every item.

- Words match the title, address, source or tags. All of them must match.
- Quotes keep a phrase together: `"small models"`.
- A `-` before a word or filter excludes what it matches: `-tag:video`.

A link that [several of your lists](items.md#a-link-in-several-lists) have shows once, if it matches in one of them. The API searches one list at a time.

The search is in the page's address, so you can bookmark it.

## Filters

| Filter | Matches |
|---|---|
| `is:unread`, `is:archived` | My status |
| `is:fav` | My favourites |
| `has:note` | Has a note of mine |
| `has:why` | Has a why, the same for every member |
| `is:new` | Added by others since my previous visit |
| `reason:read`, `reason:not_interesting`, `reason:expired` | Why it left my queue |
| `importance:must`, or `high`, `normal`, `low` | Importance |
| `type:paper`, or `article`, `post`, `video`, `rss`, `other` | Type; `rss` is a feed entry, unless it is a video or an arXiv paper |
| `tag:nlp` | Has this tag |
| `is:tagged` | Has at least one tag |
| `title:rust` | Title contains |
| `url:github.com` | Address contains |
| `source:arxiv` | Source contains |
| `by:alice` | Display name of who added it contains |
| `age:<7d`, `age:>2w` | Added less, or more, than that long ago, in hours (`h`), days (`d`) or weeks (`w`) |
| `expires:<7d`, `expires:>2w` | Unread, and leaves my queue in less, or more, than that, in the same units |
| `length:<20`, `length:>20` | Takes less, or more, than that many minutes |
| `fits:20` | [What to read in 20 minutes](items.md#i-have-20-minutes) |

A filter délire does not know is named under the box and ignored. An item without a length matches neither `length:<20` nor `length:>20`, and one that never expires, or is archived, neither `expires:<7d` nor `expires:>2w`.

## Examples

| Search | Finds |
|---|---|
| `is:unread type:video` | Videos to watch |
| `expires:<2d importance:high` | What matters and is about to go |
| `reason:expired importance:high` | What mattered and slipped away |
| `is:fav tag:nlp age:<4w` | Recent favourites on a topic |
| `is:unread tag:nlp fits:30` | Half an hour on a topic |
| `source:"example lab" -is:archived` | What is left to read from one source |
