# Introduction

délire is a self-hosted reading queue that cleans itself. Add links to lists, on your own or with others; each list ranks its items by importance and age, and anything left unread past its time to live is archived on its own.

![The queue: unread items from two lists, the most important first](images/queue.png)

!!! note "Alpha"

    délire is young, and likely to change. The [changelog](https://github.com/driquet/delire/blob/main/CHANGELOG.md) says what each version brings. Back up before each update.

## Features

- **A queue that stays short**: unread items [expire](using/items.md#importance-and-expiry), the least important ones first. Nothing is deleted: they wait in your archive.
- **Lists by topic**, [shared](using/lists.md) with whoever you like. Each member has their own queue, favourites and notes.
- **Add from anywhere**: the page, a [bookmarklet, or your phone's share sheet](using/adding.md). Title, summary, length and image are read from the page.
- **Feeds in and out**: délire [reads RSS, Atom and JSON feeds](using/feeds.md) into a list, and any list can be followed in a feed reader.
- **One search box**, with [filters](using/search.md) for tags, sources, status, age and more.
- **Agents welcome, never needed**: an [agent](integrations/agents.md) is an ordinary user that adds items over MCP or the [REST API](integrations/api.md), and sees what members did with them. See [what it can do for a list](using/agents.md).
- **Easy to host**: one binary or one container, one SQLite file, [backed up](administration/backup.md) with one command.
- **Single sign-on** with any [OpenID Connect](configuration/sso.md) provider, next to local accounts or instead of them.
- English and French, light and dark, three layouts, six palettes, keyboard shortcuts.

délire keeps links, not pages: there is no reader view and no offline copy of articles.

## Get started

1. Install délire [with Docker](installation/docker.md) or as a [binary](installation/binary.md).
2. Put it behind a [reverse proxy](installation/reverse-proxy.md) with https.
3. [Add your first links](using/adding.md). A short guide opens at your first login; **Guide**, in the account menu, shows it again.

## About the name

The name is a French pun: « délire » is a frenzy, « dé-lire » is to un-read. It is the cure for a pile of unread links: the pile cleans itself, without you reading it.

## Licence

délire is free software under the AGPL-3.0-or-later, with attribution terms in [NOTICE](https://github.com/driquet/delire/blob/main/NOTICE). See [TRADEMARKS.md](https://github.com/driquet/delire/blob/main/TRADEMARKS.md) before naming a fork.
