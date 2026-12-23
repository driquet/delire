# Command line

`delire` is both the server and the tool to manage it. Except for `mcp`, commands work on the database directly, whether the server runs or not, so run them on the server, as its user and with its [configuration](../configuration/reference.md).

With Docker, put `docker compose exec delire` in front:

```sh
docker compose exec delire delire token list --user alice@example.com
```

Every command takes `--config <file>`, or `DELIRE_CONFIG`, and `--help`. `delire --version` prints the version.

## `delire serve`

Runs the server, after bringing the database up to date.

## `delire admin`

Manages users, such as when no administrator can log in.

| Command | Does |
|---|---|
| `delire admin create-user <email>` | Creates a user. The first one on an instance is an administrator. |
| `delire admin reset-password <email>` | Gives a user a new password, prints it, and ends their sessions. |
| `delire admin disable-user <email>` | Disables a user: their sessions and tokens stop at once. |

Options of `create-user`:

| Option | Does |
|---|---|
| `--admin` | Makes them an administrator. |
| `--password` | Generates a password and prints it. Without it they have none, which suits an agent. |

## `delire token`

Manages a user's API tokens. `--user` is their email address.

| Command | Does |
|---|---|
| `delire token create --user <email> --name <name>` | Creates a token and prints it. Add `--expires-in-days <days>` for one that stops working. |
| `delire token list --user <email>` | Lists tokens that are not revoked, each with its id, name, first characters and dates. |
| `delire token revoke --user <email> <id>` | Revokes a token, which stops working at once. |

## `delire backup`

`delire backup <file>` writes a copy of the database, even while the server runs. `--force` replaces the file if it exists. See [Backup and upgrade](../administration/backup.md).

## `delire mcp`

Serves [MCP](agents.md) on standard input and output, as a client of a running instance. It can run on another machine than the server.

| Setting | Default | Description |
|---|---|---|
| `--url <url>` | `http://127.0.0.1:8080` | The instance's address |
| `DELIRE_TOKEN` | required | The API token to act with |
