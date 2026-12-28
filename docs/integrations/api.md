# API and tokens

Everything délire does with lists and items is available over a REST API, in JSON, under `/api/v1`.

## Get a token

Create one under Settings, Connections, or [on the server](cli.md#delire-token). It starts with `tsk_` and is shown once.

A token acts as you, with your permissions on each list, except that it cannot create tokens, change your account or administer the instance.

## A first request

```sh
export DELIRE_URL=https://read.example.com
export DELIRE_TOKEN=tsk_…

curl -H "Authorization: Bearer $DELIRE_TOKEN" "$DELIRE_URL/api/v1/lists"
```

## Add an item

Only `url` is required: what you leave out is read from the page.

```sh
curl -H "Authorization: Bearer $DELIRE_TOKEN" -H "Content-Type: application/json" \
  -d '{"url": "https://example.org/post", "importance": "high", "why": "Follows up on last week", "tags": ["nlp"]}' \
  "$DELIRE_URL/api/v1/lists/$LIST_ID/items"
```

The answer is the item, with status 201, or 200 if the list already had it: it is then returned unchanged.

## Read a paper's details

`GET /api/v1/items/$ITEM_ID` gives an item of type `paper` a `paper` object, which lists leave out:

```json
{
  "state": "found",
  "doi": "10.1038/nature14539",
  "venue": "Nature",
  "archive": false,
  "authors": ["Yann LeCun", "Yoshua Bengio", "Geoffrey Hinton"],
  "year": 2015,
  "retracted": false,
  "bibtex": "@article{lecun2015deep, …}",
  "looked_up_at": "2027-01-02T08:00:00Z"
}
```

[It comes from OpenAlex](../using/items.md#papers), soon after the item is added: `state` is then `waiting`. Unless it is `found`, `retracted` is `null`, which does not mean that the paper is sound. `archive` is `true` when the venue is an archive such as arXiv: the paper may also have been published elsewhere. The other states are `not_found`, `failed`, `no_id` (no arXiv id or DOI in the address) and `never` (not looked up yet). `POST /api/v1/items/$ITEM_ID/refresh` looks it up again. `authors` has the first 100. The abstract is the item's `summary`, unless somebody wrote one.

## Search items

`q` takes the same [filters](../using/search.md#filters) as the search box:

```sh
curl -G -H "Authorization: Bearer $DELIRE_TOKEN" \
  --data-urlencode "q=is:unread tag:nlp" "$DELIRE_URL/api/v1/lists/$LIST_ID/items"
```

| Parameter | Does |
|---|---|
| `q` | Searches; empty for every item, archived ones included |
| `sort` | `score` (the default), `importance`, `date`, `archived` or `expires` (soonest first) |
| `include=states` | Adds every member's status, favourite and note |
| `updated_since` | Only what changed since then |

To follow a list, keep the `X-As-Of` header of each answer and pass it as `updated_since` the next time. An item may come back twice; none is missed.

## Statistics of a list

What became of its items since a moment, by importance, for [all its members together](../using/statistics.md#a-lists-statistics):

```sh
curl -H "Authorization: Bearer $DELIRE_TOKEN" \
  "$DELIRE_URL/api/v1/lists/$LIST_ID/stats?since=2027-01-01T00:00:00Z"
```

```json
[
  {"importance": "must", "read": 3, "not_interesting": 0, "expired": 0, "favourite": 1},
  {"importance": "high", "read": 2, "not_interesting": 0, "expired": 2, "favourite": 0},
  {"importance": "normal", "read": 4, "not_interesting": 1, "expired": 3, "favourite": 1},
  {"importance": "low", "read": 5, "not_interesting": 1, "expired": 9, "favourite": 3}
]
```

Without `since`, everything counts.

## Set a focus

An owner can say [what to look for in a list](../using/lists.md#focus) for a while:

```sh
curl -H "Authorization: Bearer $DELIRE_TOKEN" -H "Content-Type: application/json" \
  -d '{"text": "Mostly prompt injection in email", "last_day": "2027-01-10"}' \
  "$DELIRE_URL/api/v1/lists/$LIST_ID/focuses"
```

`last_day` is a day in your account's time zone, from today to 365 days from now. The answer has the focus's `id`, and `ends_at`, the moment it ends for everyone.

Each list comes with its `focuses`, next to its `description`, the first to end first. Those that are over are left out. To change the text or the last day, `PATCH …/focuses/$FOCUS_ID`: sending back the `last_day` you were given does not move the end. To end it now, `DELETE` it.

## Archive an item

```sh
curl -X PUT -H "Authorization: Bearer $DELIRE_TOKEN" -H "Content-Type: application/json" \
  -d '{"status": "archived", "reason": "read"}' "$DELIRE_URL/api/v1/items/$ITEM_ID/status"
```

The other reason is `not_interesting`. `{"status": "unread"}` unarchives, or snoozes an unread item. A snooze that would add less than an hour changes nothing, so a retried snooze is safe. A retried unarchive is too, unless the instance's snooze is longer than the item's time to live: it then counts as a snooze. An item's `snoozes` says how many times you snoozed it.

This changes that item only, and so does `PUT …/favourite`. On the web pages, a button acts on [every list of yours that has the link](../using/items.md#a-link-in-several-lists): to do the same, find the item in each list by its `canonical_url`, and set each.

## Take a break

While you are away, your items wait instead of expiring:

```sh
curl -X PUT -H "Authorization: Bearer $DELIRE_TOKEN" -H "Content-Type: application/json" \
  -d '{"back_on": "2027-01-11"}' "$DELIRE_URL/api/v1/break"
```

`back_on` is a day in your account's time zone, from tomorrow to 365 days from now. Send another to change it. `GET` returns the break, or `null` when none is on, and `DELETE` ends it now.

Starting, changing or ending a break moves the `deadline` of your items, but puts nothing in `updated_since`: if you keep deadlines, read the lists again after it. An item whose importance is lowered can still expire during a break, since its new time counts from the day it was added.

An item's `deadline` counts your breaks; its `expires_at`, the same for every member, does not.

## Import a file

Send a délire export, or a browser's bookmarks, as the body:

```sh
curl -X POST -H "Authorization: Bearer $DELIRE_TOKEN" \
  --data-binary @bookmarks.html "$DELIRE_URL/api/v1/import?list_id=$LIST_ID&importance=low"
```

`list_id` and `importance` are for bookmarks only: [an export](../administration/backup.md#move-to-another-instance) brings its own. The answer says, for each list, how many items were `added`, were already `known` or are `invalid`, and how many feeds (`sources`) were added.

## Every endpoint

Your instance describes its whole API, with every field, in an OpenAPI document at `/api/v1/openapi.json`. Open it with any OpenAPI viewer.

## Errors and limits

| Status | Means |
|---|---|
| 401 | No token, or one that is wrong, expired or revoked |
| 403 | Your permission on the list does not allow it, or a token cannot do this |
| 404 | It does not exist, or you cannot see it |
| 409 | It conflicts with what is there, such as moving an item to a list that has the link |
| 413 | The file is over 20 MB |
| 422 | A value is not valid, such as an unknown filter |
| 429 | Over 60 writes in a minute with one token |
