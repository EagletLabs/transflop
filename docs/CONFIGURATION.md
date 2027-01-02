# Settings

All from the environment. A value that can't be read stops the start and says why, and so does a setting of the version
before that no longer exists. Sizes are bytes, times seconds. An empty value is the same as none.

## Needed

The server doesn't start without a key and a way to sign in.

| Variable | What it is |
| --- | --- |
| `TRANSFER_ENCRYPTION_KEY_FILE` | A file with the master key: 32 random bytes as base64 (`openssl rand -base64 32`). **Losing it loses everything**: keep a copy elsewhere. What it does, and how to change it: [ENCRYPTION.md](ENCRYPTION.md). |
| `TRANSFER_PUBLIC_URL` | Where people reach the server, like `https://transfer.example.com`. Without a path. |
| `TRANSFER_OIDC_ISSUER` | The sign-in provider (OpenID Connect), exactly as it names itself in `<issuer>/.well-known/openid-configuration`. `https://`, or `http://` on this computer itself. |
| `TRANSFER_OIDC_CLIENT_ID` | What this server is called there. |
| `TRANSFER_OIDC_CLIENT_SECRET` | Its secret. Better in a file: `TRANSFER_OIDC_CLIENT_SECRET_FILE`. |

## Anonymous file uploads

`TRANSFER_ANONYMOUS_UPLOADS` defaults to `false`. Set it to `true` to open the upload page
without requiring sign-in. On each visit to `/`, the server checks the current session, then
tries shared login if configured. By default a browser worker then requests OIDC `prompt=none`
with the usual scopes and available cookies. It follows HTTP redirects on the authorization
origin and back to Transfer. It never displays or runs a login page. The address stays intact.
The normal session, admin group and directory checks apply on success.

The page waits up to four seconds, then opens anonymously if there is no session. Blocked
third-party cookies, unavailable providers, forms (including SAML auto-submit pages), extra
origins, or a provider requiring interaction can all prevent automatic login. Manual sign-in
remains available. Signing out suppresses automatic login for 12 hours or until manual
sign-in succeeds. Public download and file request links do not make the attempt.
The server supplies this behavior with the standard page or a separately built 0.1.19
browser bundle. No data migration is needed.

**Optional passive ADFS sign-in through Dex.** With anonymous uploads enabled,
set `TRANSFER_OIDC_PASSIVE_ADFS_URL` to the exact trusted connector endpoint
(e.g. `https://login.example.org/adfs/ls`) only if ADFS honors SAML `IsPassive`.
Leave it unset for other providers. The server recognizes Dex's single-connector
`/auth` → `/auth/saml` handoff with an unsigned POST request for that destination
and the issuer's `/callback`. It sets `IsPassive="true"` and sends the browser
a SAML HTTP-Redirect URL. Unrecognized handoffs retain the worker behavior.

A hidden sandboxed frame lets ADFS post its response back to Dex. The upload page
never redirects. Dex still validates the assertion. Transfer exchanges the OIDC code
only after the initiating browser presents its flow cookie. The browser must permit
the ADFS session cookie in that frame. A Windows login alone may be insufficient
if ADFS needs an interactive Windows authentication challenge. ADFS can answer
`NoPassive`, which Dex can log as a failed callback (HTTP 500). The visitor stays
anonymous and can still sign in manually. Test the actual browser and ADFS policies
before enabling this option. It does not configure Windows integrated authentication.

**Test a fresh ADFS sign-in.** Open `/sign-in-test` or use the link in Admin. The
test requires both anonymous uploads and the passive ADFS URL. It bypasses the
Transfer and shared sessions and local sign-out. It reports the name, email and
admin group result without signing the visitor in, signing them out, or saving
a profile. The page uses the configured language or the visitor's language cookie.
The browser checks network access to both login origins without credentials.

ADFS sends its SAML response directly to Dex. Transfer cannot see the response
or the ADFS cookies in the frame. A missing session, blocked cookie and a
provider failure without an OIDC callback can look identical. Sign in once
manually and reopen the same link. A missing Transfer test cookie is reported
separately. The app logs only fixed outcome labels. As for manual login, exclude
`/oidc-callback` query strings from reverse proxy logs.

Anonymous senders can create links for anyone with the link. Password rules, expiry and
download counts still apply. Named recipients, account management, text sharing and creating
file requests require sign-in. Public downloads and replies to file requests work with either
setting. Replies count against the requester's quota as before.

The open upload page keeps its draft token in memory and sends a heartbeat every 30 seconds.
After ten minutes without a heartbeat, new data or file-list changes, the draft expires.
The minute sweep deletes it once any in-flight piece completes. A suspended tab may miss
heartbeats. Reloading loses access to the draft. Signed-in recovery stays at six hours.
Disabling the setting stops anonymous drafting and publishing. Existing links keep their terms.

Anonymous files use a reserved encryption profile without sign-in or recovery rights.
They share the existing 32 MiB metadata allowance, with 512 KiB per transfer and up to
1,000 files per transfer. `TRANSFER_PER_PERSON` does not limit anonymous file bytes.
`TRANSFER_MAX_FILE_SIZE` and `TRANSFER_MAX_TRANSFER_SIZE` default to unlimited.

`TRANSFER_MAX_ANONYMOUS_SESSION_SIZE` limits anonymous sends to **10 GiB** by default
(10737418240 bytes, matching the page's binary size units). Set a whole number of bytes
such as `52428800` for 50 MiB, or `0` for unlimited. The setting is ignored when anonymous
uploads are off. Signed-in sends and replies to file requests are unaffected.

Each anonymous draft uses the same browser's HttpOnly cookie across tabs and reloads.
The cookie lasts 12 hours from the latest draft. The server forgets usage 12 hours after
the last accepted file list or on restart. A separate private session, clearing or blocking
cookies, or clients that omit the cookie can start fresh. This is not a per-person limit.

The server checks each file and transfer limit first, then checks the session's remaining
bytes before accepting a batch of files. Starting a new transfer resets only the transfer
limit. Accepted file sizes count immediately, even if later removed, abandoned or published.
Resuming pieces does not count twice. When enabling the cap, start a new draft to add files
if the old one was created without a session cookie.

`TRANSFER_MIN_FREE` defaults to 1 GiB. The server allows 128 concurrent requests per
address and 1,024 overall. There is no upload rate or draft creation limit per minute.
Consider size limits and ingress rate controls before enabling this on an untrusted network.
Monitoring shows anonymous counts and bytes including drafts. The transfer list labels
anonymous entries. Send events have an empty actor, so the audit log cannot identify the uploader.

## Language

Set `TRANSFER_PINNED_LANGUAGE=nl` to display Dutch and hide the language selector on every
page, including public links. Supported codes are `nl`, `en`, `de`, `fr` and `es` (case-insensitive).
The setting overrides saved language choices without erasing them. It also applies to
translated server messages, invitations and user notifications. Leave it empty or unset
to let each visitor choose a language again. The default is Dutch.
If you supply a separate web bundle via `TRANSFER_WEB`, rebuild it with the matching web sources.

## Branding

Set `TRANSFER_BRANDING_DIR` to a directory containing `branding.json` and optional assets.
See [branding and app menu](BRANDING.md) for the schema, limits and a Docker example.

## Maintenance notices

Open **Administration → Maintenance → Schedule notice**. Enter up to 500 characters of plain text.
Choose a start and end using the time zone shown in the editor. For example, choose **Today 17:00**
and **3 days after start** to finish at 17:00 three calendar days later. Choose **Now** for immediate display.
If the start has already passed, the notice appears as soon as you save.

One notice per installation can be scheduled, edited or removed. During its window everyone can see it,
including visitors with a transfer link. Keep private details out of the message. Transfers remain available.
Open pages refresh within 30 seconds and at the scheduled boundaries. Schedules survive restarts.
The admin page shows the schedule in the Maintenance tab. Only public-facing screens show the banner.
If you deploy a separate web bundle, upgrade it with the server to include the new tab.

## Signing in

| Variable | Without it | What it does |
| --- | --- | --- |
| `TRANSFER_ADMIN_GROUP` | nobody is an admin | One group, or several separated by commas: `a,b,c`. Whoever has any one of them in the claim `groups` is an admin, from their next sign-in on. Spaces around a name and empty entries are ignored. The value is split at every comma, so a group whose name contains a comma can no longer be used. |
| `TRANSFER_OIDC_LOGIN_CLAIM` | `preferred_username` | The claim with someone's login name. Transfers can be for people by that name or their e-mail address. When it isn't there, the e-mail address is used, and else the subject. |
| `TRANSFER_OIDC_TRUST_EMAIL` | `false` | An e-mail address counts only when the provider says it was checked: `email_verified` is true. `true`: also when it says nothing about it, as some providers do. **Only where people can't choose their own address.** An address the provider says wasn't checked never counts. |
| `TRANSFER_OIDC_CA_FILE` | the public CAs | The certificate (PEM) of a private CA that made the provider's certificate. Only that one is trusted then. |
| `TRANSFER_DEV_USER` | none | **Only for trying and testing.** `sam` or `sam:admin`: everyone who can reach the server is this person. Can't be there together with an issuer. Without a key file the server then makes a key itself, beside the data. |

At the provider the server is a confidential client with `<TRANSFER_PUBLIC_URL>/oidc-callback` as its redirect address.
It uses the authorization code flow with PKCE, sends its secret in the form, and asks for the scopes
`openid profile email groups`. At the first sign-in after a start it logs which claims came, by name only.

Someone stays signed in for 12 hours at most, and never longer than the provider's token says. Who is signed in is only in memory:
after a restart people go by the provider again, which mostly still knows them.

### Sign in before loading the page

Set `TRANSFER_OIDC_EARLY_LOGIN=true` to start OIDC before rendering a protected page.
This avoids loading the browser app twice on first sign-in. It defaults to `false`.
Public download links and upload request links still open without a login redirect.
This works independently of cookie sharing.

### Optional shared sign-in

By default, Transflop ignores other applications’ sessions. A deployment can opt in to
recognising a signed React Router cookie from a trusted parent domain. This is one-way.
Transflop never writes the parent cookie, signs other applications in or signs them out.
Keep normal OIDC configured for first-time visitors and fallback.

Only enable this for applications that share the same identity provider, subject identifiers
and access policy. Every trusted audience can grant entry to Transflop, including admin
access through group claims. Check that the provider authorises those tokens for this
service and supplies the same identity and group claims. Keep environments separate.
Sharing a signing secret gives each holder the ability to sign cookies for the other apps.

Example settings for a portal with a cookie named `portal_session` and an approved
access token audience of `portal` follow.

```properties
TRANSFER_SHARED_SESSION_ENABLED=true
TRANSFER_SHARED_SESSION_COOKIE=portal_session
TRANSFER_SHARED_SESSION_SECRET_FILE=/run/secrets/portal-session
TRANSFER_SHARED_SESSION_AUDIENCES=portal
```

- The cookie must already reach the Transflop host over HTTPS. Configure its domain
  and path at the parent app. Use its exact cookie signing secret, of any length.
  The file takes precedence over `TRANSFER_SHARED_SESSION_SECRET`. Keep it separate
  from both the OIDC client secret and the storage encryption key.
- List exact, comma-separated `aud` values. Wildcards are rejected. A token with several
  audiences must include an approved `azp`. When present, `azp` must always be approved.
- The server verifies the React Router HMAC-SHA256 signature and the enclosed
  `access_token` independently. It accepts RS256 JWTs with a key ID from the issuer's
  discovered JWKS. It checks issuer, subject, audience and expiry. It reads identity
  from the signed JWT and applies normal directory, linking and admin rules.
- With sharing enabled, early login is automatic. Missing, invalid, expired or
  unsupported cookies fall back to the standard OIDC flow. Opaque tokens cannot be
  used for shared sign-in. A directory or profile error still stops sign-in.
- If the parent requested only `openid profile`, its access token may lack claims
  that Transflop needs. Before creating a profile, Transflop falls back to its own
  OIDC flow with `openid profile email groups` in these cases.
  - With `TRANSFER_ADMIN_GROUP` set, `groups` is missing or is not an array of
    strings. An empty array is valid and grants no group membership.
  - With LDAP enabled, the configured join claim is missing or unusable.
    `TRANSFER_LDAP_JOIN_PROVIDER=true` requires a valid `email` and
    `email_verified=true`, even with `TRANSFER_OIDC_TRUST_EMAIL=true`.
  The fallback creates a normal OIDC session independent of the parent cookie.
- A shared session lasts at most 12 hours and ends at the earlier of the JWT expiry
  and the cookie's `jwt_expiration`, when supplied. Losing the shared cookie or
  changing its access token invalidates that local session on the next request.
  Signing out of Transflop leaves the parent cookie alone. Use the sign-in button to
  resume. Restart the server after changing the settings.

To test, sign in at the portal, then visit a protected Transflop page in the same browser.
A shared token with all required claims skips the provider's authorisation page. Check the account and
permissions. A fresh browser should still go to the provider. Never log cookie values,
tokens or signing keys.

## Sending

| Variable | Without it | What it does |
| --- | --- | --- |
| `TRANSFER_RETENTIONS` | `3600,86400,259200,604800,1209600,2419200` (1 hour, 1 day, 3 days, 1 week, 2 weeks, 4 weeks) | How long something can be kept without asking. |
| `TRANSFER_DEFAULT_RETENTION` | `259200` (3 days) if that is one of those, else the first | What is chosen at first; has to be one of those. |
| `TRANSFER_LONGER` | `5270400,7862400,31536000` (2 months, 3 months, 1 year) | What can be asked of an admin; each longer than all of `TRANSFER_RETENTIONS`. |
| `TRANSFER_MAX_FILE_SIZE` | no limit | The largest file. |
| `TRANSFER_MAX_TRANSFER_SIZE` | no limit | The most one transfer may hold. |
| `TRANSFER_PER_PERSON` | no limit | The most one person may keep, with what others sent them. Bytes. An admin changes it in the page, for everyone or for one person; who wants more asks for 2 or 4 times as much. |
| `TRANSFER_REQUIRE_PASSWORD` | `false` | Files and texts need a password. |
| `TRANSFER_MAIL_TEMPLATE` | the page writes the message, in the language it is read in | What "E-mail" on the page opens in someone's own mail program, for files and texts: a `mailto:` address; `%%URL%%` becomes the link. |
| `TRANSFER_MAX_PREVIEW_SIZE` | `2097152` (2 MB) | Larger files can't be looked at on the page. |

An admin can change the longest time that needs no asking, and what one person may keep. What they chose is kept with
the data and goes before these settings from then on.

## Mattermost admin alerts

Optional and independent of SMTP. Create an [incoming webhook](https://docs.mattermost.com/developers/integrate/webhooks/incoming)
locked to a private admin channel. Store its full URL as a secret. The URL itself authorizes posting.
Restart after changing the secret. No messages are sent without a configured webhook.

| Variable | Default | Purpose |
| --- | --- | --- |
| `TRANSFER_MATTERMOST_WEBHOOK_FILE` | none | File containing the URL. Takes precedence over `TRANSFER_MATTERMOST_WEBHOOK`. |
| `TRANSFER_MATTERMOST_WEBHOOK` | none | Secret URL. HTTPS required except for loopback tests. Redirects are disabled. |
| `TRANSFER_MATTERMOST_CA_CERT` | public roots | Optional PEM trust bundle for a private server. |
| `TRANSFER_MATTERMOST_DISK_PERCENT` | `90` | Threshold from 1 to 100 for the filesystem holding the data directory. |
| `TRANSFER_MATTERMOST_NAME` | `Transflop` | Name shown in alert text. Does not change the app name or the webhook sender. |
| `TRANSFER_MATTERMOST_ENVIRONMENT` | unset | Label shown in brackets before the name in place of the public hostname. |

Set either label independently. For example, these settings give every alert the prefix **[PROD] Transfer**.

```properties
TRANSFER_MATTERMOST_NAME=Transfer
TRANSFER_MATTERMOST_ENVIRONMENT=PROD
```

Without an environment label, the prefix includes the hostname from `TRANSFER_PUBLIC_URL`, for example
**Transfer** (files.example.org). The hostname defaults to `local`. Both labels accept up to 64 characters
using letters, numbers, spaces, dots, underscores or hyphens. Blank values use the defaults.
Restart the service after changing either setting.

- A new storage or retention request generates a post, including scheduled automatic storage approvals.
- The server checks disk usage at startup and roughly every minute. It posts once at or above the
  threshold and once on recovery. A restart resets the alert state.
- Server warnings, errors and blocked operations include a short description and the same prefix.
  The server omits log arguments, names, filenames, URLs, request reasons and credentials.
  Repeated problems are suppressed for five minutes. Routine sign-in prompts, missing resources and
  password prompts are excluded.
- Delivery runs in a separate worker with a bounded in-memory queue. Temporary network failures, HTTP 429
  and server errors get up to three attempts. Check stderr for delivery failures. Queue overflow and
  restarts can lose messages. External monitoring is still needed for outages and process termination.

## E-mail

"E-mail" on the page always opens someone's own mail program, with a message ready to send. Without `TRANSFER_SMTP_HOST`
that is all there is. With it people can also have the server send a link ("Send directly"; 20 addresses at once, 100 in
an hour), owners hear that files came in, that a transfer
was downloaded for the first time and what an admin decided, and admins that something waits for them.

| Variable | Without it | What it does |
| --- | --- | --- |
| `TRANSFER_SMTP_HOST` | no e-mail | The mail server. Needs `TRANSFER_MAIL_FROM` and `TRANSFER_PUBLIC_URL`. |
| `TRANSFER_SMTP_TLS` | `starttls` | `starttls`, `implicit` (encrypted from the first byte), or `none`. With `starttls` nothing is sent when the server can't encrypt. |
| `TRANSFER_SMTP_PORT` | `587`; `465` with `implicit`, `25` with `none` | Its port. |
| `TRANSFER_SMTP_USER`, `TRANSFER_SMTP_PASSWORD` | no login | Better in a file: `TRANSFER_SMTP_PASSWORD_FILE`. Not together with `none`. |
| `TRANSFER_SMTP_CA_FILE` | the public CAs | The certificate (PEM) of a private CA that made the mail server's. Only that one is trusted then. |
| `TRANSFER_MAIL_FROM` | | The sender: `transfer@example.com`, or `Transflop <transfer@example.com>`. |
| `TRANSFER_MAIL_DOMAINS` | every domain | **Where mail may go**: `example.com,example.org`. Exactly these: a subdomain has to be named too. Goes for every mail, notices too. |
| `TRANSFER_MAIL_ADMINS` | nobody | Addresses, with commas, that hear about requests an admin has to decide on. |

An admin can change the domains, and turn e-mail off, in the page; from then on `TRANSFER_MAIL_DOMAINS` no longer counts.
A password is never in a mail, and neither are the title and message of something that has one.

## The directory

With an LDAP directory (Active Directory, OpenLDAP) a sender chooses who can open something from a list of names, and only
that person can. Without it names are typed, and compared with what the sign-in provider says of someone.

| Variable | Without it | What it does |
| --- | --- | --- |
| `TRANSFER_LDAP_ADDRESS` | no directory | `ldaps://directory.example.com`, or `ldap://directory.example.com:389` with StartTLS. Needs `TRANSFER_LDAP_BASE`. |
| `TRANSFER_LDAP_STARTTLS` | `true` | With `ldap://`: goes on with TLS before anything else is said, or not at all. `false` only for a directory on this computer itself. |
| `TRANSFER_LDAP_CA_CERT` | the public CAs | The certificate (PEM) of a private CA that made the directory's. Only that one is trusted then. |
| `TRANSFER_LDAP_BIND_DN`, `TRANSFER_LDAP_BIND_PASSWORD` | anonymous | The account that looks people up; reading is all it needs. Better in a file: `TRANSFER_LDAP_BIND_PASSWORD_FILE`. |
| `TRANSFER_LDAP_BASE` | | Where people are: `OU=People,DC=example,DC=com`. |
| `TRANSFER_LDAP_FILTER` | `(objectClass=person)` | Who of them can be chosen. For Active Directory, without accounts that are switched off: `(&(objectCategory=person)(objectClass=user)(!(userAccountControl:1.2.840.113556.1.4.803:=2)))`. |
| `TRANSFER_LDAP_ID_ATTRIBUTE` | `entryUUID` | What never changes and is never used again. Active Directory: `objectGUID`. **Changing it later shuts out everyone who was chosen before.** |
| `TRANSFER_LDAP_AD_SEARCH` | `false` | Use prefix searches in the Active Directory recipient picker. Useful for large domains where searching inside display names times out. |
| `TRANSFER_LDAP_NAME_ATTRIBUTE` | `cn` | Display name in recipient searches. For Active Directory use `displayName`. |
| `TRANSFER_LDAP_USE_DISPLAY_NAME` | `false` | Use the configured directory name for signed-in users too. |
| `TRANSFER_LDAP_DISPLAY_NAME_LOOKUPS` | none | Optional exact profile lookups, tried in order when no unique recipient identity is found. Requires `TRANSFER_LDAP_USE_DISPLAY_NAME=true`. |
| `TRANSFER_LDAP_LINKED_NAMES` | none | Optional JSON object mapping verified email addresses to display names. Requires both linking and directory display names. Also accepts the `_FILE` form. |
| `TRANSFER_LDAP_LINK_ADMIN` | `false` | Share admin access across verified links in Active Directory. Requires OIDC, `TRANSFER_LDAP_JOIN_PROVIDER=true` and `TRANSFER_ADMIN_GROUP`. Each group named there is looked up by itself (`sAMAccountName`, exactly one group); one that isn't found grants nothing and doesn't stop the others. The names are looked up one after another, so with a slow directory every extra name can add to the time a sign-in takes. |
| `TRANSFER_LDAP_JOIN_PROVIDER` | `false` | [Link logins by verified email](#linking-logins-by-verified-email) within this installation. Requires `email` and `mail` below. |
| `TRANSFER_LDAP_JOIN_CLAIM`, `TRANSFER_LDAP_JOIN_ATTRIBUTE` | `preferred_username`, `uid` | Someone who signs in is the one who has the value of this claim in this attribute. Active Directory: the claim that has the UPN, and `userPrincipalName`. **Only a claim that people can't change themselves, and no two have alike.** |

The names are those of Fileflop, with `TRANSFER_` in front, except that its filter has a `{name}` in it and this one hasn't.

- The startup check finds one entry and looks it up again by ID. It does not test the speed of a name search.
- With `TRANSFER_LDAP_AD_SEARCH=true`, type the beginning of a display name, surname, given name,
  account name (`sAMAccountName`), email address or UPN. Two name parts can be in either order.
  For example, try `Bak`, `Noor Bak` or `Bakker, N`. A fragment from the middle of a name
  may no longer match. The existing base and eligibility filter still apply.
  The server asks AD to spend at most ten seconds searching and allows twelve seconds for a response.
  A partial result from an AD time limit shows as an incomplete list. Refine the query to narrow it.
  Selecting a recipient still requires an exact directory ID check when sending. Sign-in, account
  linking, admin checks and exact lookups retain their original time limits and matching rules.
- What is kept is the directory's id of someone. Another name or address changes nothing, and whoever gets their old one
  can't open it.
- By default the sign-in provider supplies the display name. With `TRANSFER_LDAP_USE_DISPLAY_NAME=true`,
  Transflop uses `TRANSFER_LDAP_NAME_ATTRIBUTE` from the same directory lookup when exactly one entry
  matches and has a nonempty name. The login, email and account ID stay the same.
- If the sign-in claim is present and accepted but the recipient lookup finds no unique usable identity,
  `TRANSFER_LDAP_DISPLAY_NAME_LOOKUPS` can supply a name. Each lookup searches under `TRANSFER_LDAP_BASE`
  without the recipient filter and requests only the name attribute. These matches never grant access to transfers.
  Configure only claims your provider controls and users cannot change, with attributes that identify one person.
  For example, if the provider sends a verified email and puts the account UPN in `name`, use
  `TRANSFER_LDAP_DISPLAY_NAME_LOOKUPS=email=mail,name=userPrincipalName`. Omit the second pair if `name`
  is free text. You can specify up to three pairs. The first unique exact match with a readable name wins.
  If none succeeds, or LDAP is unavailable, the provider's name stays until the next sign-in.
- By default, people are looked up when they sign in. Who isn't in the directory, or is found twice, comes in as well, but can't open
  what is for people chosen in it. Someone who is taken out of the directory keeps what they are signed in for: until the
  provider's sign-in ends, 12 hours at most.
- When the directory is away people can sign in, and send to everyone with the link. Choosing someone waits until it is
  back, and so does opening what was sent by name for who signed in meanwhile.
- **When you enable directory display names**, a typed full name from before LDAP was enabled no longer
  grants access. Select the recipient from the directory and save the transfer again. Existing typed email addresses
  and logins continue to work. With the option off, typed full names still match the provider's name.
- A version from before the directory can't read a transfer for people chosen in it, and leaves it alone.

### Linking logins by verified email

Enable this only when **every account with a given email belongs to one person**. Shared mailboxes,
reassigned addresses or user-editable identifiers can give another person access to private transfers.
The setting affects all users of this installation.

```properties
TRANSFER_LDAP_JOIN_PROVIDER=true
TRANSFER_LDAP_JOIN_CLAIM=email
TRANSFER_LDAP_JOIN_ATTRIBUTE=mail
```

- The provider must explicitly send `email_verified=true`. `TRANSFER_OIDC_TRUST_EMAIL` cannot enable linking.
  At sign-in Transflop finds all eligible directory entries with the exact email, ignoring ASCII case.
  The existing search base and recipient filter apply. More than 32 entries, incomplete results or a directory
  failure prevent linking and fail the sign-in. A previously linked account needs a confirmed match to sign in.
- Within one data directory and issuer, the first linked login supplies the primary profile, settings
  and key for new transfers. Further logins with the same verified email share that profile.
  Each existing login must sign in once to add its previous transfers. Sign in again to refresh an older session.
  Those transfers retain their original owner, key and storage accounting. Keep the original data and master key.
  A change of verified address on a linked login, or replacement of every linked directory ID, blocks automatic relinking.
- A session can open a transfer for **any** of its currently matched directory IDs. Typing an exact email as a new
  recipient records the matching IDs. Selecting a specific directory entry records that ID. A removed or filtered
  ID stops matching on the next sign-in. By default each login requires its own admin group claim.
- **Optional shared admin access** applies only where all accounts with one verified address belong to
  the same person. Never enable it for shared mailboxes, user-editable addresses or recycled addresses.
  With `TRANSFER_LDAP_LINK_ADMIN=true`, a verified link with multiple eligible directory IDs inherits
  admin access if any of them currently belongs to any of the configured AD groups, directly or through nesting.
  Use an LDAP filter that excludes disabled users. Each configured admin group must identify exactly one
  group by `sAMAccountName` under the LDAP base and correspond to the same group as in the OIDC claim.
  The bind account must be able to read it. A group that is missing or ambiguous, or whose membership
  results are incomplete, grants no inherited access. Direct OIDC group grants still work. Membership is checked at sign-in, never
  saved in the profile. Existing sessions retain access until sign-out, expiry or server restart.
- With `TRANSFER_LDAP_USE_DISPLAY_NAME=true`, all linked logins use the same directory name.
  Transflop skips email-style and domain-qualified logins, prefers names with spaces or commas, and
  resolves ties by stable directory ID. If none are available, the configured profile lookups can
  supply a name. An email-style login cannot replace an existing readable name on a linked profile.
- For an exact label, set `TRANSFER_LDAP_LINKED_NAMES={"alex@example.org":"Rivera, A"}` in a private
  configuration file. This is display-only, applies after a fresh verified link, and grants no access.
- The admin user list groups profiles by their verified email link, with a single storage control for
  the primary profile. An identical saved address alone cannot combine two accounts. Old transfers
  keep their original keys and accounting. The list includes their sizes in the combined total and
  shows them separately from the active quota. Historical audit records are unchanged.
- At each linked sign-in, the directory lookup refreshes the admin-only list of short usernames.
  The server uses `sAMAccountName`, then `userPrincipalName`, then `uid` for each eligible entry,
  strips the domain and removes duplicates. Administrators can search by these usernames.
  They are display labels only. They never grant access. After upgrading, sign in again to populate them.
- Turning linking off returns to per-subject sign-ins. It does not redistribute transfers created under the primary
  profile. Back up the data before enabling linking. Older server versions may discard link metadata when saving profiles.

## The server

| Variable | Without it | What it does |
| --- | --- | --- |
| `TRANSFER_DATA` | `data` (image: `/data`) | The folder with everything that was sent. One server at a time. |
| `TRANSFER_ADDR` | `0.0.0.0:8080` | Where it listens. |
| `TRANSFER_WEB` | `target/web` (image: set) | The folder with the page. |
| `TRANSFER_MIN_FREE` | `1073741824` (1 GB) | What stays free on the disk; uploads that need it are refused. |
| `TRANSFER_LOG_DAYS` | `184` | How many days the log for admins (who did what) goes back: six months. What is older is deleted. |
| `TRANSFER_TRUST_PROXY` | `false` | Take a visitor's address from the last one in `X-Forwarded-For`. **Set it to `true` behind a proxy**, and only there: requests at once (128 for each visitor), wrong passwords and sign-ins that were begun are counted by that address. Without it everyone behind the proxy is one visitor. |
| `TRANSFER_UPLOADED_WEBHOOK` | none | An address told about each file sent ([API.md](API.md#webhooks)). |
| `TRANSFER_DOWNLOADED_WEBHOOK` | none | An address told about each download. |
| `TRANSFER_ENCRYPTION_OLD_KEY_FILE` | none | The key of before, while the master key is being changed ([ENCRYPTION.md](ENCRYPTION.md#changing-the-master-key)). |

## OpenTelemetry

The server can send its logs to an OpenTelemetry collector: OTLP over HTTP, as JSON, to `<address>/v1/logs`. It uses
OpenTelemetry's own variables. Without an address nothing goes out. No traces and no metrics.

| Variable | Without it | What it does |
| --- | --- | --- |
| `OTEL_EXPORTER_OTLP_ENDPOINT` | nothing goes out | The collector: `http://collector:4318`. `/v1/logs` is added. |
| `OTEL_EXPORTER_OTLP_HEADERS` | none | `Authorization=Bearer%20…`, with commas between several. Better in a file: `OTEL_EXPORTER_OTLP_HEADERS_FILE`. |
| `OTEL_EXPORTER_OTLP_CERTIFICATE` | the public CAs | The certificate (PEM) of a private CA that made the collector's. Only that one is trusted then. |
| `OTEL_EXPORTER_OTLP_PROTOCOL` | `http/json` | Nothing else is possible: with another value the server doesn't start. |
| `OTEL_SERVICE_NAME` | `transflop` | What the lines are filed under. |
| `OTEL_RESOURCE_ATTRIBUTES` | none | More to say about this server: `deployment.environment=lab,team=x`. |
| `OTEL_SDK_DISABLED`, `OTEL_LOGS_EXPORTER` | | `true` and `none` switch it off. |

The address, headers, certificate and protocol can also be given for logs alone (`OTEL_EXPORTER_OTLP_LOGS_ENDPOINT` and
so on; that address is used as it is).

Two kinds of lines are sent:

- **What the server says**, the same as on stderr, with a severity. When the collector stays away they are tried for a
  while and then dropped. stderr has them all.
- **The log of who did what**, the one admins see. These have `event.dataset` = `transflop.audit`, `event.action`
  (`signed_in`, `sent`, `downloaded`, …), `user.name` (not for someone who isn't signed in), `transflop.event.what`
  (the title, or what was changed) and `transflop.event.number`. They wait on the disk until the collector takes
  them, also over a restart. The first time everything in the log is sent, with the time it happened. Now and then one can
  arrive twice, with the same number.

**On the disk that log is encrypted; what is sent isn't.** Names and titles can be read by who can read the collector's
lines: use `https://`, or a network that is trusted. Links, passwords, messages and names of files are never in it.

To send everything once more, take away the file `otel` in the data folder while the server is stopped.

## Files that hold a secret

Secrets in files are read once, at the start: after a change the server has to be started again.

## Behind a proxy

- In use it belongs behind one that does https: the page sends passwords.
- Files go up in pieces of 5 MB: let it pass bodies of at least 6 MB (`client_max_body_size 6m` in nginx).
- Have it send `X-Forwarded-Proto`: over https all cookies are then marked so.
- `GET /healthz` answers when it's up; `transflop --health` asks that from inside the container.

## From the version before

These no longer exist, and stop the start:

| Was | Now |
| --- | --- |
| `TRANSFER_UPLOAD_PASSWORD` (`_FILE`) | Who sends signs in. |
| `TRANSFER_ADMIN_PASSWORD` (`_FILE`) | `TRANSFER_ADMIN_GROUP` |
| `TRANSFER_MAX_AGE` | The longest of `TRANSFER_RETENTIONS`, and `TRANSFER_LONGER` |
| `one-time` in `TRANSFER_RETENTIONS` | The sender chooses how many times each file can be downloaded. |

Transfers of that version can't be opened by this one. They stay in the data folder as they were (not encrypted) until
their time is over, a week at most, and work again when the version before is started on it in that time. An admin can have them
kept: Limits, "Clean up old files". The server says at the start how many there are, and so does the Admin page.
