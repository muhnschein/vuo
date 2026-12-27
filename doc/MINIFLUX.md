# Miniflux behaviour Vuo relies on

Read from Miniflux's source, not its docs. New endpoint or semantics → add here. `crates/vuo-core/tests/live_miniflux.rs` checks the assumptions against a real server.

## Pull

```
GET /v1/entries
    ?changed_after=<cursor>        # left out on first sync
    &order=id&direction=asc
    &limit=250
    &after_entry_id=<last id>      # left out on first page
```

- Never `offset`: `ORDER BY` has one column, no tiebreaker. Mark-all-as-read stamps thousands of rows with one `changed_at`; paging over them skips some, repeats others. `after_entry_id` = keyset on primary key, no ties.
- Stop on page shorter than `limit`. Not on `total`: counts only rows still ahead, shrinks every page.
- Entry changed during pull: id ahead → this pull sees it; id behind → its `changed_at` is past the cursor, next pull does.
- Cursor = `Date` header of pull's **first** page minus 60 s. Server's clock, because server compares; phone's may be hours out. Later page's `Date` skips changes made in between.
- Cursor saved only after whole pull. Unfinished pull goes on next time: each page's transaction stores its last id and first page's `Date` (`sync_state.pull_reached_entry_id`, `pull_started_at`).

| Parameter | Trap |
| --- | --- |
| `limit` | `0` = unlimited on 2.2.x; > 1000 = 400 from 2.3. `EntriesQuery` clamps to 1..=1000. |
| `direction` | Lowercase only, else 400. |
| `changed_after` | Epoch seconds; `0` = unset. No cursor → leave out. |
| `status` | Repeat key for several. Never `removed`: 400 from 2.3. |
| `starred` | `true`, `false`; `/v1/entries/ids` answers 400 to anything else. |

Feed refresh that rewrites an article doesn't bump `changed_at`, so pull never brings the new text. Vuo fetches `GET /v1/entries/{id}` when article is opened, after showing stored copy; also renews proxy URLs. "Only sync on Wi-Fi" doesn't hold it back. Text from `fetch-content` is kept.

## Deletions

Never show in a pull. Before 2.3 status `removed`, which `/v1/entries` leaves out; from 2.3 a real `DELETE`. Cheapest first:

1. Feed missing in `GET /v1/feeds` → unsubscribed, its articles go.
2. `GET /v1/feeds/counters`: reads + unreads per feed against local count. Same → skip feed.
3. `GET /v1/entries/ids` (2.3.2+): on difference, or daily.

`/v1/entries/ids` pages by `offset`, so an id can slip through while server writes. Ids collected ≠ `total` of first page → abort, delete nothing. Stale copy beats lost data.

## Writes

| Endpoint | Replay-safe? |
| --- | --- |
| `PUT /v1/entries` `{entry_ids, status?, starred?}` | **Yes**, absolute set. Vuo uses only this. `starred` from 2.3.2. |
| `PUT /v1/entries/{id}/star`, `/bookmark` | **No**: `SET starred = NOT starred`. Retry flips it back. Never called; a test holds that. |
| `PUT /v1/feeds/{id}/mark-all-as-read`, `/v1/users/{id}/…` | Not queueable: server cuts off at request time, so late replay marks articles user never saw. Vuo expands to unread ids at tap. |

- So outbox holds desired states, one row per `(entry_id, field)`: star, unstar, star offline = one row.
- Before 2.3.2, `starred` alone = 400: Vuo keeps stars queued, sends none. "Test connection" says so.
- Unknown ids ignored without error: 204 doesn't mean all existed. Empty `entry_ids` = 400.
- Every write bumps `changed_at`: Vuo's own writes come back in next pull. Rule per field makes that a no-op.

## Media proxy

- Proxy URL = `/proxy/{HMAC}/{url}`, key only on server, new at every start unless `MEDIA_PROXY_PRIVATE_KEY` is set. Client can't make one; it uses what server rewrote.
- API rewrites article text and enclosure URLs on read. `PUT /v1/entries/{id}` answers **without** rewriting: never store its text.
- `MEDIA_PROXY_MODE` defaults to `http-only`: `https` images, so most, arrive as third-party URLs. Fix is server's `MEDIA_PROXY_MODE=all`; settings screen names it.
- So three settings: never load; ask, consent per origin (default); always load.
- Trusted = parsed **origin**, never `/proxy/` in path: any host can serve that. `MEDIA_PROXY_CUSTOM_URL` → user adds trusted origin.
- `/proxy/` is public: no token to it.

## Icons

`GET /v1/feeds/{id}/icon` answers JSON; `data` = `image/png;base64,…`, not a `data:` URI. Needs token, no proxy. Stored in SQLite by server's icon id, up to 32 per sync so first sync doesn't stampede. Size limits read from header before decoding: 65535×65535 PNG is bytes on wire, 17 GB decoded.

## Adding a feed

`POST /v1/feeds` wants feed's exact address: site's address = 500, already subscribed = 400. So `POST /v1/discover` `{"url": …}` first; `url` needs scheme, Vuo adds `https://`.

- 200, one result → subscribe to its `url`. Several → reader picks.
- 404 → no feed there. 500 with `error_message` → site unreachable or unreadable, shown as is.

## Formulas

Sanitiser keeps MathML elements and `annotation`, strips every attribute but `xmlns`: binomial looks like fraction in brackets. `span`, `svg` go, their text stays: KaTeX's second copy is bare text right after `</math>`.

## Versions

`GET /v1/version`, once per sync.

| Version | Means |
| --- | --- |
| ≥ 2.3.2 | `/v1/entries/ids` exists, `PUT /v1/entries` takes `starred`. |
| ≥ 2.3.0 | Hard deletes, `limit` > 1000 = 400, no `removed`. |
| < 2.3.0 | Soft deletes, `limit=0` = unlimited. |

Unreadable (`dev`, commit hash) → oldest assumed: guessing high calls endpoints that 404. `2.3.x-dev` = newest patch of its series.
