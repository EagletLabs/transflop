# The API

JSON over HTTP; the exact shapes are in [crates/shared/src/api.rs](../crates/shared/src/api.rs). Sizes are bytes, times
seconds (moments: since 1970). Every route under `/api/` is a `POST`, except `/api/config`, `/api/maintenance` and `/api/me`.

- Each `POST` needs the header `X-Transfer-Request: 1`: a page of another site can't send it. The body is JSON (`null` when
  nothing is asked), but for `/api/piece`, which takes a file's bytes.
- Who is signed in has a cookie, `__Host-transfer` (`transfer` over http), of 12 hours at most. It only comes from
  signing in with a browser: there are no keys for programs. Without it a program can open and download what is for
  anyone, answer a request for files, and send files when `/api/config` reports `anonymous_uploads: true`.
- What belongs to an upload needs the header `X-Transfer-Token`, with the word its draft gave.

An error is `{"why": "…"}`:

| Status | `why` |
| --- | --- |
| 400 | `bad` |
| 401 | `sign_in`, `password_needed`, `wrong_password` |
| 403 | `not_for_you`: signed in, but not one of the people it is for |
| 404 | `gone`: it isn't there, no longer, or isn't yours |
| 409 | `busy`: try again in a moment |
| 413 | `file_too_big`, `transfer_too_big` |
| 429 | `too_many_tries`: ten wrong passwords by one visitor for one transfer within a minute, or 200 by all together; or more than 100 addresses mailed within an hour |
| 500 | `failed` |
| 507 | `no_room` (the disk), `over_quota` (what one person may keep) |

## An example

On a server for trying ([README](../README.md#trying-it)), where everyone is signed in:

```sh
at=http://127.0.0.1:8080
ask() { curl -fsS -H 'X-Transfer-Request: 1' "$@"; }

ask -d '{"request": null, "password": ""}' $at/api/draft
# {"id":"…","token":"…"}
id=…; token=…

ask -H "X-Transfer-Token: $token" "$at/api/files?id=$id" \
  -d '[{"name": "a.txt", "path": "", "size": 5, "kind": "text/plain", "comment": ""}]'
# ["…"]
key=…

printf hallo | ask -H "X-Transfer-Token: $token" --data-binary @- "$at/api/piece?id=$id&key=$key&at=0"
# {"have":5}

ask -H "X-Transfer-Token: $token" "$at/api/finish?id=$id" \
  -d '{"terms": {"title": "", "message": "", "keep": 3600, "limit": null, "who": "anyone", "password": ""}, "comments": []}'
# {"id":"…","expires":…}

curl -fsS "$at/d/$id/$key"
# hallo
```

## Sending files

1. `/api/draft` `{"request": null, "password": ""}` gives `{"id", "token"}`. Sign in unless anonymous uploads are enabled.
   Use `/api/draft?personal=1` to require sign-in even then. To answer a file request, supply its id and password.
2. `/api/files?id=` a list of `{"name", "path", "size", "kind", "comment"}` gives a list of keys, one for each. `path`: the
   folders it is in (`Photos/2026`), or empty. Can be asked again for more files; 1000 in one transfer at most.
3. `/api/piece?id=&key=&at=` with the bytes from `at` on gives `{"have"}`: all it has of that file. A piece is a whole
   number of blocks of 65536 bytes, but for a file's last, and 32,000,000 at most (the page sends 5,242,880). When `at`
   isn't where its part ends nothing is added: go on from `have`. An empty file needs none.
4. `/api/finish?id=` `{"terms": …, "comments": [["<key>", "a note"]]}` once every file is whole gives `{"id", "expires"}`.
   From then on `https://…/<id>` works. For an answer to a request `terms` is `null`: who asked decided.

After a broken connection `/api/have?id=&key=` (`null`) says how much there is. `/api/remove-file?id=&key=` (`null`) takes a
file out again. A personal upload without a link expires after six hours without an uploaded piece or file-list change.
Reading progress or listing drafts does not extend that deadline. Unfinished replies and additions to
existing links retain their prior cleanup rules.

When `/api/config` includes `max_anonymous_session` (bytes), retain the cookie from
`/api/draft` across anonymous drafts. It identifies the upload allowance only. The draft
token still controls access. `/api/files` returns HTTP 413 with `anonymous_session_too_big`
if the batch exceeds the remaining allowance. See [session limits](CONFIGURATION.md#anonymous-file-uploads).

For anonymous uploads use `"who": "anyone"`. Send `POST /api/heartbeat?id=` with the draft token
and `null` every 30 seconds while the form is open. Ten minutes without heartbeat or upload activity
expires the draft. No anonymous listing or recovery endpoint exists.

**Terms**: `{"title", "message", "keep", "limit", "who", "password"}`.

- `keep`: one of the `keeps` of `/api/config`.
- `limit`: how many times each file can be downloaded, or `null`. After the last time it is deleted.
- `who`: `"anyone"`, or `{"named": ["sam@example.com", "noor"]}` (e-mail addresses, login names, or full names such as `"Noor Bakker"`: everyone with exactly that name).
  If you enable LDAP display names, a full name on an older transfer cannot grant access by itself.
  With [verified email linking](CONFIGURATION.md#linking-logins-by-verified-email), a typed email resolves to
  the eligible directory IDs sharing the address. Any linked sign-in matching a selected ID can open the transfer.
  With a directory one of them can also be `{"id", "name", "mail", "department"}` as `/api/people` gave it; only the
  `id` counts, and a name that is typed is taken when the directory has exactly one person like that. `"signed_in"` is only
  still there for what was sent that way before: it can't be chosen any more.
- `password`: `""` for none. When changing something, `null` leaves it as it was.

**People**: `/api/people` `{"text"}`, 3 letters or more, for who is signed in: `{"people": […], "more"}`, six at most.
Only there with a [directory](CONFIGURATION.md#the-directory) (`directory` in `/api/me`). `not_known`: nobody or more
than one is called that; `no_directory`: it can't be asked now.

The `name` in `GET /api/me` comes from the sign-in provider by default. With
[`TRANSFER_LDAP_USE_DISPLAY_NAME=true`](CONFIGURATION.md#the-directory), it uses the configured LDAP name
when a single matching entry has one. Optional profile lookups can supply a name if the recipient lookup
finds no unique identity. The field is for display and can change at the next sign-in.

## Texts, and asking for files

- `/api/text` `{"terms", "text"}` gives `{"id", "expires"}`. It can be read once.
- `/api/ask` with terms gives the same; its page is `https://…/ask/<id>`. What comes in is only for who asked.
- `/api/asked` `{"id", "password"}` gives what such a page says: `{"title", "message", "from", "expires"}`.

## Opening and downloading

- `/api/open` `{"id", "password"}` gives `{"what", "title", "message", "from", "expires", "limit", "files", "mine"}`. With
  the right password also cookies, which the downloads ask for.
- `GET /d/<id>/<key>` is a file, `GET /d/<id>/all.zip` and `GET /d/<id>/all.tar.gz` everything. Parts too, with `Range`,
  of a file without a limit. Who may not have it is led to its page (303).
- `/api/read-text` `{"id", "password"}` gives the text, once.
- `/api/ticket` `{"id", "keys", "how"}` gets a download ready and gives `{"ticket", "name", "password", "left_out"}`
  (`left_out`: how many files aren't in it, because their last downloads are on their way to others). `GET /t/<ticket>` is
  then the download, once, within a minute, with the cookie that came with it. `keys`: which files, or `null` for all.
  `how`: `"plain"` (one file as it is, several as a zip), `"tar_gz"`, or a zip with a password (AES-256):
  `{"locked": "mine"}` the fixed one of who is signed in, `{"locked": "make"}` one the server makes and gives here,
  `{"locked": {"typed": "…"}}` of 8 to 200 letters. File names stay readable in such a zip.

## Someone's own (signed in)

| Route | Takes | Gives |
| --- | --- | --- |
| `GET /api/maintenance` (anyone) | | Server time `now`, seconds until `refresh`, and active `notice` or `null` |
| `GET /api/config` (anyone) | | What can be chosen, and the limits |
| `GET /api/me` | | Who is signed in, their settings, what they use and may use, and in `room` how much more can be asked for and what was asked |
| `/api/mine` | `null` | `{"transfers": […], "drafts": […]}`, newest first |
| `/api/publish-draft` | `{"id", "keys", "terms"}` | `Link` for a complete outgoing draft. Send the exact sequence of file keys reviewed by its owner. |
| `/api/discard-draft` | `{"id"}` | `true`, removes an unpublished outgoing draft only |
| `/api/change` | `{"id", "terms"}` | `true` |
| `/api/more?id=` | `null` | `{"id", "token"}`: add files as to a draft, and finish again (`terms` may be `null`) |
| `/api/longer` | `{"id", "keep", "reason"}` | `true`: asks an admin; `keep` is one of the `longer` of `/api/config` |
| `/api/more-room` | `{"times", "most", "reason"}` | `true`: asks for more storage, 2 or 4 `times` what everyone has, or with `times` 0 `most` bytes in all (more than they have now). 2 times can go by itself after a while (`double_after`), the rest is up to an admin |
| `/api/stop` | `{"id"}` | `true`: it is deleted |
| `/api/mail` | `{"id", "to": ["sam@example.com"]}`, 20 at most | `[{"to", "how"}]`, one for each address: `"sent"`, `"not_allowed"` (its domain), `"no_address"`, `"failed"`. `gone` when the server doesn't mail |
| `/api/settings` | `{"keep", "lock", "mail"}`; `lock`: `"never"`, `"zips"`, `"always"`; `mail`: whether they get notices, `null` leaves it as it was | `true` |
| `/api/zip-password` | `"…"` or `null` | `true` |
| `/api/new-key` | `null` | `true`: a new key for this person ([ENCRYPTION.md](ENCRYPTION.md#replacing-a-persons-key)) |
| `/api/automatic-sign-in` (anonymous uploads enabled) | `null` to begin, then the state string after the worker finishes or while the passive frame is open | `[authorization_url, state]` for the worker, `[url, state, "passive"]` for the configured ADFS frame, `"pending"` while awaiting its callback, `true` for a new session or `false` to leave the session unchanged |
| `/api/sign-in-test` (anonymous uploads and passive ADFS enabled) | `null` to begin, then the state string | Passive frame instruction, `"pending"`, a fixed failure label, or `{name, email, admin}` without a session change |
| `/api/sign-out` | `null` | `true` |

`GET /sign-in?to=/path` starts signing in and comes back to that path.

### Recovering an upload

After a reload, the signed-in owner can find unpublished file uploads in `drafts` on
`/api/mine`. Each entry contains `id`, `files`, the number of bytes received in `arrived`,
and the Unix deadline `delete_at`. The upload token stays private. Review the files and
choose sharing settings again. All files must be complete before publishing. The normal
link lifetime starts at publication. This also works for verified linked owner accounts.

## For admins

In the overview, `people` contains one row per verified linked profile group. Its `id` is the primary
profile used to edit the quota. `usernames` lists the short directory logins. `transfers` and `used`
include transfers on earlier linked profiles. Subtract `legacy_used` from `used` to compare against
the primary quota. Older servers omit both new fields.

The optional `signed_in` count groups unexpired server sessions by linked profile, including
multiple devices. It does not indicate who is currently interacting with the page.
The optional `activity` object gives server time `at`, the window in `days` (up to 30,
limited by log retention), and nonempty `hours` as pairs of Unix hour start and counts.
`sign_ins` counts sign-in events, `shares` counts sends, requests and replies, and `reads`
counts downloads and text views. These totals include recorded guest activity. The browser
groups the hours by local weekday and hour, including the current partial day.

Monitoring refreshes every 30 seconds while visible. Only Data requests the transfer list,
and only the log tab requests individual audit events.

Admins see names, sizes and dates, never what is in a file or a text.

| Route | Takes | Gives |
| --- | --- | --- |
| `/api/admin/maintenance` | `{"action":"get"}`, `{"action":"set","message":"…","start":…,"end":…}` or `{"action":"clear"}` | Server time `now` and active or scheduled `notice` or `null`. Start is inclusive, end exclusive. Use Unix seconds. |
| `/api/admin/overview` | `null` | What is used, day by day and per person, who asks for longer or for more storage, and the limits |
| `/api/admin/unread` | `null` | `{"damaged", "old"}`: how many transfers on the disk can't be read, and how many version 1 left |
| `/api/admin/transfers` | `null` | Every transfer, with an `id` for `decide` and `delete` only: it opens nothing |
| `/api/admin/decide` | `{"id", "allow"}` | `true`: on a wish for longer |
| `/api/admin/decide-room` | `{"id", "allow"}` | `true`: on a wish for more storage; `id`: the person's, from the overview |
| `/api/admin/room` | `{"id", "most"}` | `true`: what one person may keep, in bytes; `null`: what everyone may |
| `/api/admin/delete` | `{"id"}` | `true` |
| `/api/admin/limits` | `{"longest", "per_person", "warn_at", "remove_old", "double_after"}` | `true`; `warn_at`: percent of the disk; `remove_old`: what version 1 left goes when its time is over; `double_after`: after so many seconds (60 to 2592000) twice the storage is allowed by itself, `null`: never |
| `/api/admin/mail` | `{"on", "domains": ["example.com"]}` | `true`: whether there is e-mail, and where it may go; no domains: everywhere |
| `/api/admin/log` | `{"before", "most"}` | Who did what, newest first; `before`: a `number` of an event, or `null` |

## Webhooks

A `POST` with JSON to an address of the settings. Moments here are in milliseconds, as PsiTransfer sent them.

- Sent, one for each file: `{"metadata": {"sid", "retention", "name", "comment", "type", "key", "createdAt"}, "date"}`.
  `retention` is `"one-time"` when it can be downloaded once.
- Downloaded: `{"fid": "<id>", "file": "<name>", "date"}`; for everything at once the name is `<id>.zip` or `<id>.tar.gz`.
