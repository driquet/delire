# Search

One search box finds everything, and the pages in the sidebar are searches too: Unread is `is:unread`, Favourites is `is:fav`, Archive is `is:archived`, and Browse is an empty search, for every item.

- Words match the title, address, source or tags. All of them must match.
- Quotes keep a phrase together: `"small models"`.
- A `-` before a word or filter excludes what it matches: `-tag:video`.

The search is in the page's address, so you can bookmark it.

## Filters

| Filter | Matches |
|---|---|
| `is:unread`, `is:archived` | My status |
| `is:fav` | My favourites |
| `has:note` | Has a note of mine |
| `is:new` | Added by others since my previous visit |
| `reason:read`, `reason:not_interesting`, `reason:expired` | Why it left my queue |
| `importance:must`, or `high`, `normal`, `low` | Importance |
| `type:paper`, or `article`, `post`, `video`, `rss`, `other` | Type; `rss` is a feed entry, unless its page is a video |
| `tag:nlp` | Has this tag |
| `is:tagged` | Has at least one tag |
| `title:rust` | Title contains |
| `url:github.com` | Address contains |
| `source:arxiv` | Source contains |
| `by:alice` | Display name of who added it contains |
| `age:<7d`, `age:>2w` | Added less, or more, than that long ago, in hours (`h`), days (`d`) or weeks (`w`) |

A filter délire does not know is named under the box and ignored.

## Examples

| Search | Finds |
|---|---|
| `is:unread type:video` | Videos to watch |
| `reason:expired importance:high` | What mattered and slipped away |
| `is:fav tag:nlp age:<4w` | Recent favourites on a topic |
| `source:"example lab" -is:archived` | What is left to read from one source |
