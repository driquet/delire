# Reverse proxy

délire speaks plain http and is meant to sit behind a proxy that adds https. Browsers also require https to install délire as an app on a phone.

## Settings

| Setting | Value |
|---|---|
| `DELIRE_PUBLIC_URL` | The https address people use, such as `https://read.example.com` |
| `DELIRE_TRUST_PROXY` | `true`, so that login attempts are limited per client address rather than all together |

With `trust_proxy`, délire takes the client's address from the last entry of `X-Forwarded-For`. Turn it on only when clients cannot reach délire without the proxy: they could forge the header.

## Caddy

This is `examples/Caddyfile`. Without forward auth, all you need is the site's name and the `reverse_proxy` line.

```text
--8<-- "examples/Caddyfile"
```

## Traefik

This is `examples/traefik.yaml`, for the file provider:

```yaml
--8<-- "examples/traefik.yaml"
```

## Forward auth

You can put a login such as Authelia's in front of délire. délire does not read the user it reports, so people log in twice. To log in once, use [single sign-on](../configuration/sso.md) instead.

Some paths are requested without a browser login and have to bypass forward auth, as in both examples above:

| Path | Who asks for it | What protects it |
|---|---|---|
| `/api/*`, `/mcp` | Scripts and agents | A délire token, or délire's own session |
| `/feeds/*` | Feed readers | The secret in each address |
| `/manifest.webmanifest` | Browsers, without cookies | Nothing: it holds the instance's name and icons |

## Access logs

Addresses under `/feeds/` are secrets. délire leaves them out of its own logs, but a proxy's access log would keep them: exclude that path.

## Health checks

| Path | Answers 200 when |
|---|---|
| `/healthz` | The process is up |
| `/readyz` | The database answers too; 503 otherwise |
