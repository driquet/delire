# Changelog

What changes for the people who use or run délire, newest version first. Versions follow [semantic versioning](https://semver.org); before 1.0.0, any `0.X.0` can change how things work.

## 0.2.0

- **Videos show how long they last** instead of a reading time counted from their page's words. It is read from YouTube and from any site whose pages say it in the usual way, such as TED, Arte or PeerTube; a video whose page does not say it, such as Vimeo's, has no time unless you give one. A link whose page says it is a video now gets the type Video on its own, also when it comes from a feed, unless you chose another type. An item whose type you change to Video loses its time, unless you give one with it. YouTube videos already in your lists lose the "1 min" that délire had counted for all of them: **Refresh** on an item's page reads the real length. A time of 1 minute given by hand to a YouTube video cannot be told apart, and goes too. Videos from other sites already in your lists keep their time, which may be a count of words: to clear it, empty **Length** in Edit; **Refresh** then reads the real one, if the page says it.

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
