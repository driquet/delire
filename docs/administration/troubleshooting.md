# Troubleshooting

Start with the server's log, `docker compose logs delire` or `journalctl -u delire`. [Logs](logs.md) explains how to get more of it.

## Logging in brings me back to the login page

The browser refuses the session cookie, which only works over https unless `public_url` starts with `http://`. Set `public_url` to the address you use, including `http://` for a trial without https.

## "Too many attempts. Try again later."

Wait 15 minutes. If this happens to people who made no mistake, délire probably takes everyone for one client: set `trust_proxy` [behind a proxy](../installation/reverse-proxy.md#settings).

## The server stops as it starts

- **`unable to open database file`**, or a permission error: the server's user cannot write to the data directory. In Docker that is [user 65532](../installation/docker.md#optional-use-a-directory-of-the-host).
- **A panic about certificates**: install the system's `ca-certificates` package.

## Single sign-on fails

The log has a line with the reason. Usual ones:

- `issuer` is not exactly what the provider says, down to the trailing slash.
- The redirect URL registered with the provider is not `public_url` followed by `/login/oidc/callback`.
- The provider refuses the `groups` scope: remove it from `scopes`.
- "Another account already has your email": that person has a local account, which single sign-on does not take over.

## The title is the link, and there is no summary

The page could not be read: it was too slow, over 1 MB, asks for a login, or is on a private network, which délire refuses to visit. Try **Refresh** on the item's page, or fill it in with **Edit**.

## The lookup of a paper fails

The log has a line `paper lookup failed` with the reason:

- **`http_401` or `http_403`**: OpenAlex refuses the [API key](users.md#papers). Replace it or remove it.
- **`http_429`**: too many requests from your network. Set a key. Papers just added wait, and délire tries again every minute.
- **`unreachable`**: the server cannot reach `api.openalex.org`, or got no answer within 5 seconds.

Then press **Refresh** on the item's page: délire does not try a failed lookup again by itself.

## délire is not in my phone's share sheet

It has to be installed from Chrome on Android, from an https address: see [Adding links](../using/adding.md#from-your-phone).

## An agent gets an error

- **401**: the token is wrong, expired or revoked, or the user is disabled.
- **403**: the account is a viewer on that list. Make it an editor to let it add items.
- **`set DELIRE_TOKEN to an API token`**: `delire mcp` reads the token from that variable, not from its arguments.
- **It cannot connect** over stdio: `--url` has to be the final address. Redirects, such as from http to https, are not followed.
