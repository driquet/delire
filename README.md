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

- **Install**: [Docker](https://driquet.github.io/delire/installation/docker/), [binary](https://driquet.github.io/delire/installation/binary/), [reverse proxy](https://driquet.github.io/delire/installation/reverse-proxy/)
- **Configure**: [every setting](https://driquet.github.io/delire/configuration/reference/), [single sign-on](https://driquet.github.io/delire/configuration/sso/)
- **Use**: [lists and sharing](https://driquet.github.io/delire/using/lists/), [items and expiry](https://driquet.github.io/delire/using/items/), [adding links](https://driquet.github.io/delire/using/adding/), [search](https://driquet.github.io/delire/using/search/), [feeds](https://driquet.github.io/delire/using/feeds/)
- **Integrate**: [REST API](https://driquet.github.io/delire/integrations/api/), [agents over MCP](https://driquet.github.io/delire/integrations/agents/), [command line](https://driquet.github.io/delire/integrations/cli/)
- **Administer**: [users and settings](https://driquet.github.io/delire/administration/users/), [backup and upgrade](https://driquet.github.io/delire/administration/backup/), [logs](https://driquet.github.io/delire/administration/logs/), [security](https://driquet.github.io/delire/administration/security/), [troubleshooting](https://driquet.github.io/delire/administration/troubleshooting/)

It is all on [driquet.github.io/delire](https://driquet.github.io/delire/). To read it from a checkout, run `make docs-serve` (it needs [uv](https://docs.astral.sh/uv/)) and open <http://127.0.0.1:8000>.

## Licence

[AGPL-3.0-or-later](LICENSE), with the attribution terms in [NOTICE](NOTICE). See [TRADEMARKS.md](TRADEMARKS.md) before naming a fork.
