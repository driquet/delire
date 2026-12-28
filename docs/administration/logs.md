# Logs

`delire serve` logs to its standard output: a line per request, with its status, duration, client address and user, and a line per change, such as a new account, a deleted list or items added from a feed. Users, lists and items appear by id only. Set `log_format = "json"` (or `DELIRE_LOG_FORMAT=json`) for one JSON object per line.

## Choose what is logged

`RUST_LOG` sets it:

| `RUST_LOG` | Logs |
|---|---|
| `info,rmcp=warn` | The default |
| `info,rmcp=warn,delire::access=warn` | Changes, without a line per request |
| `warn` | Problems only, such as failed logins, feeds that cannot be read and paper lookups that failed |
| `info,rmcp=warn,delire=debug` | Also health checks, assets, archived items, favourites, notes and every feed check |

## Other commands

The other commands log problems only, to their standard error. What they change is not in the server's logs.

## What is never logged

Email addresses, names, titles, notes, tokens, searches, feed addresses and the OpenAlex API key. At the `debug` level, the addresses of pages that could not be read may appear.
