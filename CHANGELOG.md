# Changelog

What changes for the people who use or run délire, newest version first. Versions follow [semantic versioning](https://semver.org); before 1.0.0, any `0.X.0` can change how things work.

## 0.5.0

- **Search the items that have a why**: `has:why` finds them, and `-has:why` those without one. It works in the search box, in the API and over MCP.
- **Agents can write notes**: over MCP, the new `set_note` tool sets the note of the agent's account on an item, or clears it. Every member of the list sees it.
- **Longer list descriptions**: up to 5000 characters instead of 500, to leave room for instructions to whoever curates the list. On the list's page, members who do not own it see the first lines of a long one, and **Full description** shows the rest. délire 0.4.0 and older refuse an export with a description over 500 characters.
- **No name on the why**: an item's page says **Why** alone. It credited whoever added the item, but any editor can change it.
- **A better agent skill**: it now reviews what your feeds bring, scouts for more, and says how to keep what it learned between two runs, what makes a good why, how to behave on the web and what to do on errors. If you saved it, [save it again](https://driquet.github.io/delire/integrations/agents/#agent-skill).
- **Documentation**: [Curate with an agent](https://driquet.github.io/delire/using/agents/) shows who does what, with an example and prompts to copy. The site is now that of the latest release, and says which at the foot of every page.

## 0.4.0

- **Before updating**, [back up](https://driquet.github.io/delire/administration/backup/): the update changes the database, and 0.3.0 cannot open it afterwards.
- **Is a feed worth keeping?** Under each source of a list, the **Sources** tab now says what became of its last 30 items to leave the queue: read, not for me or expired, and how many are favourites. Each is a book on a small shelf, tall if it was read, short if it expired; hold the pointer over one for its title. When there are at least 10 and nobody read or starred any, it says that too. délire never removes a feed by itself. Items added before this version are not counted.
- **Focus**: say what to look for in a list for a while, such as "Mostly prompt injection in email. Prefer papers with code", with a last day. Owners set it on the list's page, under **General**; every member sees it, and agents read it with the description. It ends on its own. A list can have several. In the API, lists have their `focuses`, and `/api/v1/lists/{id}/focuses` sets, changes and ends them.
- **The agent skill** puts focuses first, and counts an item that expired untouched as a weaker sign than "not for me". If you saved it, [save it again](https://driquet.github.io/delire/integrations/agents/#agent-skill).
- **One at a time**: a button next to the search box goes through your queue, or any search, one item per page: Open, Done, Snooze, Not for me or Skip, and the next one comes. You can write your note there too. Undo goes back to the item before. It also goes through what fits in the time you have. In the mode, `j` skips and `k` goes back, as far as the first item.
- **My statistics**, in the sidebar: what came in and what you read, in items and hours, what was not for you, what expired and your favourites, over all your lists and for each. It covers the last month, quarter or year, or the days you choose, and points out lists that take in far more than you read.
- **How a list fares**: its page, under **General**, says how many items its members read, marked not for me, let expire or starred in the last month, by importance. Every member sees it. In the API, `GET /api/v1/lists/{id}/stats?since=…` does it from any moment.
- **Papers**: the page of an item of type Paper says who wrote it and when, where it was published, warns if it was retracted, and has its BibTeX entry with a button to copy it. délire finds it by the arXiv id or DOI in the address. **An arXiv link you add now gets the type Paper on its own**, from a feed too, unless you choose another. Its abstract becomes the item's summary, unless somebody wrote one. For papers added before this version, press **Refresh** on the item's page; their summary stays, unless it is empty. In the API and over MCP, a single item has it as `paper`.
- **To know: OpenAlex is told of every paper added.** The details come from [OpenAlex](https://openalex.org), a free catalogue of research, which gets the paper's arXiv id or DOI, not who added it. There is no setting to turn it off; an item of another type is not looked up. It needs no account; administrators can set an API key, under Admin, General, for higher limits.
- **Shortcuts on the app icon**: on Android, press and hold the icon of the installed app to go straight to Add, Surprise me or Last call. If they do not show, install délire again.
- **An item's page** has no hole left under a short title. Who added it, when, its list and when it expires are now one line at the end. On a phone, Open, ★ and Snooze share a row when they fit.

## 0.3.0

- **The cat's pile**: on wide screens, the logo's cat sleeps on one book, on two from 11 unread items, on three from 31. During a reading break, the cat is away too.
- **Welcome guide**: a new user's first login opens a short introduction, six screens on expiry, adding links, feedback, lists, sharing and feeds. **Guide**, in the account menu, opens it at any time. Existing users are not sent to it.
- **Import**: under Settings, délire takes back its own export, so you can move from one instance to another. Lists, items with their dates, your statuses, favourites and notes, and the feeds of lists you own come back; nothing expires later or sooner than it would have. It also reads the bookmarks file that browsers and many tools export, into the list and with the importance you choose. A link a list already has is left as it is. For scripts, `POST /api/v1/import`.
- The export now says which version of délire wrote it (`delire_version`). Exports from 0.1.0 and 0.2.0 can be imported too.

## 0.2.0

- **Before updating**, [back up](https://driquet.github.io/delire/administration/backup/): the update changes the database, and 0.1.0 cannot open it afterwards.
- **After updating**, YouTube videos already in your lists lose their "1 min", a wrong count (one you typed goes too). Press **Refresh** on an item to read its real length. Videos from other sites keep their time: to correct one, empty **Length** in Edit, then press **Refresh**.
- **Videos show how long they last** instead of a reading time, when their page says it: YouTube, TED, Arte and PeerTube do, Vimeo does not. Such a link gets the type Video on its own, unless you chose another. Changing an item's type to Video clears its time, unless you give one with it.
- **I have 20 minutes**: the dice by the search box, now **Pick for me**, offers 5, 10, 20 or 40 minutes next to a random item, and délire takes the best ranked items that fit. In a search, for people, the API and agents alike, `fits:15` does it for any time, and `length:<20` or `length:>20` filters on how long an item takes.
- **Last call**: "4 expire soon", above your queue, leads to what expires in the next 3 days, to snooze or archive one by one or all at once. In a search, `expires:<7d` filters on the time left, and the new sort "Expires first" goes by it (`sort=expires` in the API).
- **Snoozes are counted**, for you alone, from this version on: from the third, an item says "snoozed 3 times". The API and your exported data have the count, as `snoozes`. A snooze that would add less than an hour now does nothing.
- **Undo**, after Done or Not for me, puts an item back with the time it had left. It used to start its time again.
- **Reading break**: before a holiday, give the day you are back, under Settings, Preferences. Your items wait instead of expiring, and what is added meanwhile starts its time at your return. Other members are not affected, nor told. In the API: `/api/v1/break`.
- `updated_since` no longer lists an item again at its expiry date when every member had archived it.
- **One link, several lists**: over all your lists, a link that several of them have shows once, with their names. Done, Not for me, Snooze, Unarchive and ★ count in each of them, wherever you press them; notes stay on one item. In the API, a status or a star is still that of one item, and `GET /api/v1/tags` counts such a link once.

## 0.1.0

The first alpha: complete enough to use every day, and likely to change. Back up before each update.

- **Lists**, private or shared, whose members are viewers, editors or owners.
- **Items** added by URL: title, source, summary, reading time and thumbnail are read from the page. The queue ranks them by importance and age, and what stays unread expires on its own.
- **For each member**: their own archive, favourites, notes and snoozes.
- **Search** with filters, tags, and keyboard shortcuts.
- **Adding from anywhere**: a bookmarklet, the phone's share sheet once the site is installed as an app, or remote feeds read every hour. Each list can also be followed in a feed reader.
- **For agents and scripts**: a REST API, an MCP server, and a skill that teaches an agent to use them.
- **Accounts** with a password or through single sign-on (OIDC), and an administration area.
- **To run it**: one static binary or a Docker image, an SQLite database, and `delire backup`. Each user can export their data as JSON.
- In English and French.
