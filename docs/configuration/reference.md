# Configuration reference

Every setting is optional. délire reads, each one overriding the one before:

1. its defaults;
2. a TOML file, named by `DELIRE_CONFIG` or `--config`;
3. `DELIRE_*` environment variables.

In a variable's name, two underscores separate a section from its key: `auth.oidc.issuer` is `DELIRE_AUTH__OIDC__ISSUER`. A list is written with brackets, such as `["admins", "family"]`.

Prefer `DELIRE_CONFIG` to `--config`: set once in the environment, it also holds for the [other commands](../integrations/cli.md), which need the same settings as the server.

## Server

| Key | Variable | Default | Description |
|---|---|---|---|
| `listen` | `DELIRE_LISTEN` | `127.0.0.1:8080` | Address and port to listen on. `0.0.0.0:8080` in the Docker image. |
| `data_dir` | `DELIRE_DATA_DIR` | `data` | Directory of the database, created if missing. `/data` in the Docker image. |
| `public_url` | `DELIRE_PUBLIC_URL` | none | Address people use. With https, délire sends HSTS; with http, cookies also work without https. Required for single sign-on. |
| `trust_proxy` | `DELIRE_TRUST_PROXY` | `false` | Take the client's address from the last `X-Forwarded-For` entry. Only behind a [proxy](../installation/reverse-proxy.md) that clients cannot go around. |

## Login

| Key | Variable | Default | Description |
|---|---|---|---|
| `session_days` | `DELIRE_SESSION_DAYS` | `30` | How long a login lasts, in days. The duration set under Admin, if any, wins. |
| `auth.local` | `DELIRE_AUTH__LOCAL` | `true` | Log in with an email and a password. It can only be off with single sign-on configured. |

## Single sign-on

These have [a page of their own](sso.md). Setting any of them turns single sign-on on; the issuer, the client id and one of the two secrets are then required.

| Key | Variable | Default |
|---|---|---|
| `auth.oidc.issuer` | `DELIRE_AUTH__OIDC__ISSUER` | |
| `auth.oidc.client_id` | `DELIRE_AUTH__OIDC__CLIENT_ID` | |
| `auth.oidc.client_secret` | `DELIRE_AUTH__OIDC__CLIENT_SECRET` | |
| `auth.oidc.client_secret_file` | `DELIRE_AUTH__OIDC__CLIENT_SECRET_FILE` | |
| `auth.oidc.scopes` | `DELIRE_AUTH__OIDC__SCOPES` | `["openid", "profile", "email", "groups"]` |
| `auth.oidc.allowed_groups` | `DELIRE_AUTH__OIDC__ALLOWED_GROUPS` | `[]` |
| `auth.oidc.admin_groups` | `DELIRE_AUTH__OIDC__ADMIN_GROUPS` | `[]` |
| `auth.oidc.auto_create_users` | `DELIRE_AUTH__OIDC__AUTO_CREATE_USERS` | `true` |

## Logs

| Key | Variable | Default | Description |
|---|---|---|---|
| `log_format` | `DELIRE_LOG_FORMAT` | `pretty` | `pretty`, or `json` for one JSON object per line. |
| | `RUST_LOG` | `info,rmcp=warn` | What is logged: see [Logs](../administration/logs.md). |

## Example

```toml
listen = "127.0.0.1:8080"
data_dir = "/var/lib/delire"
public_url = "https://read.example.com"
trust_proxy = true
log_format = "json"
```

## Set in the browser

The instance's name, open sign-up, default times to live, snooze duration, session duration and OpenAlex API key are not in this file: administrators change them [under Admin](../administration/users.md#instance-settings).
