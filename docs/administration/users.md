# Users and settings

Administrators have an **Admin** entry in the account menu. They manage accounts and the instance, but do not see lists they are not on.

## Add users

- **Create them** under Admin, Users, or with [`delire admin create-user`](../integrations/cli.md#delire-admin). Without a password, a user has no password login: that suits an agent, which uses tokens.
- **Let them sign up**: turn on Open sign-up under Admin, General. Anyone who can reach the login page can then create an account.
- **Use single sign-on**: accounts are created [at the first login](../configuration/sso.md).

However the account was created, its first login opens a short guide to délire.

An email address identifies an account and cannot be changed. délire sends no mail and never checks that an address belongs to its user. With open sign-up, keep that in mind before you share a list with an address.

## Disable or delete a user

- **Disable** ends their sessions and stops their tokens at once. Everything is kept, and you can re-enable them.
- **Delete** cannot be undone. It deletes their statuses, favourites, notes and tokens. Items they added to shared lists stay. Lists that they alone own pass to another member, or are deleted if nobody else is on them.
- **Log out everywhere** ends their sessions; their tokens keep working.

The only active administrator can be neither disabled, demoted nor deleted.

## When nobody can log in

On the server, give yourself a new password:

```sh
delire admin reset-password alice@example.com
```

Or create another administrator:

```sh
delire admin create-user bob@example.com --admin --password
```

With Docker, put `docker compose exec delire` in front.

## Instance settings

Under Admin, General:

| Setting | Does |
|---|---|
| Instance name | Shown in page titles and next to the logo |
| Open sign-up | Lets anyone create an account from the login page |
| Expiry | How long unread items stay, by importance, on lists that do not set their own |
| Snooze | How long a snoozed item stays. Blank gives it a fresh time to live, by importance |
| Stay logged in for | How long a login lasts. Blank uses `session_days` from the [configuration](../configuration/reference.md#login) |
| OpenAlex API key | Optional: see below |

### Papers

délire asks [OpenAlex](https://openalex.org) about [every paper added](../using/items.md#papers), one at a time. This is free and works without an API key, but the limits are then shared with everyone on your network. If lookups often fail, create a free account there, copy its key and paste it under Admin, General.

Once saved, only the end of the key is shown, to recognise it. **Test the key** asks OpenAlex whether it accepts it; if you have typed another, that one is tested, before you save it. Leave the field blank to keep the key, type another to replace it, or press **Remove the key**, which takes effect at once. It is in the database, and so in your backups.
