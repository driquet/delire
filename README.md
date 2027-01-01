# délire

**A self-hosted reading list that forgets, so you don't have to feel guilty.**

You save more links than you will ever read. In délire, each one has an importance and a time to live. What matters stays at the top, and what you never get to leaves your queue on its own. Nothing is deleted: it waits in your archive.

![The queue: unread items from two lists, the most important first](docs/images/queue.png)

## Try it

```sh
docker run --rm -p 127.0.0.1:8080:8080 -e DELIRE_PUBLIC_URL=http://127.0.0.1:8080 ghcr.io/driquet/delire:0.4
```

Open <http://127.0.0.1:8080> and create the first account. Everything is forgotten when you stop it with Ctrl+C. For an instance to keep, install it [with Docker](https://driquet.github.io/delire/installation/docker/) or as a [binary](https://driquet.github.io/delire/installation/binary/).

délire is an alpha: young, and likely to change. Back up before each update, and see the [changelog](CHANGELOG.md).

## What it does

- **Keeps the queue short.** By default, an unread link expires after 5, 14 or 30 days, depending on its importance. A *Must* never does.
- **Fits the time you have.** Say you have 20 minutes, and it picks what you can read in them.
- **Waits while you are away.** Take a reading break, and your deadlines move with it.
- **Shares lists.** Each member has their own queue, favourites and notes.
- **Takes links from anywhere**: a bookmarklet, Android's share sheet, RSS feeds, a bookmarks file, a REST API.
- **Works with agents, never needs one.** There is no AI in délire itself.
- **Is easy to host**: one binary or one container, and one SQLite file. In English and French.

## Let an agent do the searching

I built délire for myself first, and this is how I mean to use it: agents look for things worth reading, and I teach them what was worth it.

1. **You say what a list is for** in its description: the topic, where to look, what to leave out.
2. **An agent adds links** over MCP, each with an importance and a reason.
3. **You react**: done, not for me, a star, or a note such as "less hype, more numbers".
4. **The agent reads your reactions** on its next run, and adjusts what it adds.

To steer the agent for a while, give the list a **focus**, such as "mostly prompt injection", and its last day. It ends on its own.

An agent is an ordinary user, with the permissions you give it on each list. What it learns stays with the agent: délire only stores the links and what you did with them. [Curate with an agent](https://driquet.github.io/delire/using/agents/) follows an example, with prompts to copy. To set one up, see [agents over MCP](https://driquet.github.io/delire/integrations/agents/).

## How it compares

Most tools in this space help you keep things. délire helps you let go of them.

| | délire | [Karakeep](https://karakeep.app) | [Readeck](https://readeck.org) | [wallabag](https://wallabag.org) |
|---|---|---|---|---|
| **Best for** | Deciding what to read next | Keeping and finding everything | Reading and highlighting saved pages | Reading saved articles |
| **Links you never read** | Expire to your archive | Stay | Stay | Stay |
| **Copy of the page** | No, only the link | Full page | Article text and images | Article text |
| **Built-in AI** | No | Tagging and summaries, optional | No | No |

Choose one of the others if you want a reader view, offline reading, highlights, or a copy that outlives the original page. délire does none of that: a link opens the original. The two also work side by side, délire for what to read next and another for what to keep.

## About the name

« Délire » is French for a frenzy; « dé-lire » would be to un-read.

## Documentation

- **Install**: [Docker](https://driquet.github.io/delire/installation/docker/), [binary](https://driquet.github.io/delire/installation/binary/), [reverse proxy](https://driquet.github.io/delire/installation/reverse-proxy/)
- **Configure**: [every setting](https://driquet.github.io/delire/configuration/reference/), [single sign-on](https://driquet.github.io/delire/configuration/sso/)
- **Use**: [lists and sharing](https://driquet.github.io/delire/using/lists/), [items and expiry](https://driquet.github.io/delire/using/items/), [adding links](https://driquet.github.io/delire/using/adding/), [search](https://driquet.github.io/delire/using/search/), [feeds](https://driquet.github.io/delire/using/feeds/), [curating with an agent](https://driquet.github.io/delire/using/agents/)
- **Integrate**: [REST API](https://driquet.github.io/delire/integrations/api/), [agents over MCP](https://driquet.github.io/delire/integrations/agents/), [command line](https://driquet.github.io/delire/integrations/cli/)
- **Administer**: [users and settings](https://driquet.github.io/delire/administration/users/), [backup and upgrade](https://driquet.github.io/delire/administration/backup/), [logs](https://driquet.github.io/delire/administration/logs/), [security](https://driquet.github.io/delire/administration/security/), [troubleshooting](https://driquet.github.io/delire/administration/troubleshooting/)

It is all on [driquet.github.io/delire](https://driquet.github.io/delire/). What délire does and why is in the [specification](design/spec.md). To read the documentation from a checkout, run `make docs-serve` (it needs [uv](https://docs.astral.sh/uv/)) and open <http://127.0.0.1:8000>.

## Build from source

```sh
cargo build --release
DELIRE_PUBLIC_URL=http://127.0.0.1:8080 ./target/release/delire serve
```

Open <http://127.0.0.1:8080> and create the first account. Data goes to `./data`.

## Built with AI

AI wrote most of délire's code, and I'm comfortable saying so. I had two reasons:

- **I wanted to see for myself** how far I could take a project without being too involved in the coding, except for the critical parts.
- **It's a side project.** My days are already full, and they only have 24 hours. Without AI, délire would probably still be an idea.

If that matters to you, take it into account before you host délire. The code, the [design decisions](design/adr/) and the tests are all here to read, and [issues](https://github.com/driquet/delire/issues) are welcome.

## Licence

[AGPL-3.0-or-later](LICENSE), with the attribution terms in [NOTICE](NOTICE). See [TRADEMARKS.md](TRADEMARKS.md) before naming a fork.
