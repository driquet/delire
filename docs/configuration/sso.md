# Single sign-on

délire can log users in through an OpenID Connect provider, next to local accounts or instead of them.

## Set it up

1. Register délire with the provider as a confidential client, with the redirect URL `https://read.example.com/login/oidc/callback`.
2. Give délire the client's details:

    ```toml
    public_url = "https://read.example.com"

    [auth.oidc]
    issuer = "https://auth.example.com"
    client_id = "delire"
    client_secret_file = "/run/secrets/delire_oidc"
    ```

3. Restart délire. The login page now has a "Log in with SSO" button.

## Settings

All of them go under `[auth.oidc]`, except `auth.local`. Their environment variables are in the [reference](reference.md#single-sign-on).

| Key | Default | Description |
|---|---|---|
| `issuer` | required | The provider's address exactly as it spells it, trailing slash included |
| `client_id` | required | |
| `client_secret` | | The secret, or use `client_secret_file`, not both |
| `client_secret_file` | | A file that holds the secret, such as a Docker secret |
| `scopes` | `["openid", "profile", "email", "groups"]` | Drop `groups` if the provider refuses it |
| `allowed_groups` | `[]` | Only members of these groups can log in; empty: everyone |
| `admin_groups` | `[]` | Members of these groups are administrators and nobody else is; empty: roles are left alone |
| `auto_create_users` | `true` | `false`: only accounts that already logged in this way |
| `auth.local` | `true` | `false`: no password login at all |

## Accounts and groups

- The first account on a new instance is an administrator, and is created even with `auto_create_users` off.
- Groups are read at each login, from a `groups` claim. Someone removed from a group keeps their role and access until their next login. The only active administrator is never demoted.
- A first login needs an email address from the provider.
- Single sign-on never takes over a local account: if another account has the email, the login is refused.

## Example: Authelia

The matching client for [Authelia](https://www.authelia.com):

```yaml
identity_providers:
  oidc:
    clients:
      - client_id: delire
        client_name: délire
        client_secret: '$pbkdf2-sha512$…'  # the hash of the secret given to délire
        redirect_uris:
          - https://read.example.com/login/oidc/callback
        scopes: [openid, profile, email, groups]
        require_pkce: true
        pkce_challenge_method: S256
        token_endpoint_auth_method: client_secret_basic
        authorization_policy: two_factor
```
