# Security

## Before you open it to the internet

- Create the first account: until then, `/setup` lets anyone become the administrator.
- Serve it over https, behind a [reverse proxy](../installation/reverse-proxy.md), with `public_url` set to that address.
- Set `trust_proxy` if, and only if, clients cannot reach délire without the proxy.
- Leave open sign-up off, unless you want anyone to join.
- Set up [backups](backup.md).

## What délire does

- **Passwords** have at least 8 characters and are stored as argon2id hashes.
- **Login attempts** that fail are limited to 10 per account and 30 per client address in 15 minutes.
- **Tokens and feed addresses** are shown once and stored as hashes. A token can write 60 times a minute, and cannot create tokens, change the account or administer the instance.
- **Pages** load nothing from other sites: scripts, styles and thumbnails come from your instance.
- **Fetching** a link, feed or image refuses private network addresses, follows at most 3 redirects, and stops after 5 seconds or 1 MB.
- **OpenAlex** is told the arXiv id or DOI of [every paper added](../using/items.md#papers), and nothing about who added it.

## What to keep secret

| What | If it leaks |
|---|---|
| An API token | Revoke it under Settings, Connections, or with `delire token revoke` |
| A feed address | Replace it on the list's Follow tab |
| The OpenAlex API key | Rotate it on openalex.org, then replace it under Admin, General |
| A backup | It holds password hashes, the OpenAlex API key and everyone's data: reset passwords, revoke tokens and rotate the key |
