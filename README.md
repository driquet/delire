# délire

A self-hosted reading queue that cleans itself. Add links to lists, on your own or with others; each list ranks its items by importance and age, and anything left unread past its time to live is archived on its own. The name is a French pun: « dé-lire », un-reading.

![The queue: unread items from two lists, the most important first](docs/images/queue.png)

délire is an alpha: usable every day, and likely to change. Get it from the [releases](https://github.com/driquet/delire/releases) or as a Docker image, and see the [changelog](CHANGELOG.md). What it does and why is in the [specification](design/spec.md).

## Try it from source

```sh
cargo build --release
DELIRE_PUBLIC_URL=http://127.0.0.1:8080 ./target/release/delire serve
```

Open <http://127.0.0.1:8080> and create the first account. Data goes to `./data`.

## Documentation

- **Install**: [Docker](docs/installation/docker.md), [binary](docs/installation/binary.md), [reverse proxy](docs/installation/reverse-proxy.md)
- **Configure**: [every setting](docs/configuration/reference.md), [single sign-on](docs/configuration/sso.md)
- **Use**: [lists and sharing](docs/using/lists.md), [items and expiry](docs/using/items.md), [adding links](docs/using/adding.md), [search](docs/using/search.md), [feeds](docs/using/feeds.md)
- **Integrate**: [REST API](docs/integrations/api.md), [agents over MCP](docs/integrations/agents.md), [command line](docs/integrations/cli.md)
- **Administer**: [users and settings](docs/administration/users.md), [backup and upgrade](docs/administration/backup.md), [logs](docs/administration/logs.md), [security](docs/administration/security.md), [troubleshooting](docs/administration/troubleshooting.md)

The same pages are on [driquet.github.io/delire](https://driquet.github.io/delire/). To read them as a site from a checkout, run `make docs-serve` (it needs [uv](https://docs.astral.sh/uv/)) and open <http://127.0.0.1:8000>.

## Licence

[AGPL-3.0-or-later](LICENSE), with the attribution terms in [NOTICE](NOTICE). See [TRADEMARKS.md](TRADEMARKS.md) before naming a fork.
