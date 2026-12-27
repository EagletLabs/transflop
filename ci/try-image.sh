#!/bin/sh
# Starts an image and tries it from outside, as people use it: first with everyone signed in (TRANSFER_DEV_USER), then
# on the same data with nobody signed in. Usage: ci/try-image.sh <image> [host]
# (In the pipeline the containers run in the docker service: its name is the host. So nothing of this computer can be
# mounted in them, and the key is made in a volume. The JSON is put together outside "$(…)": the sh of macOS reads quotes
# in quotes there wrongly.) Needs docker, curl and bsdtar, which opens zips with a password.
set -eu
image="$1"; host="${2:-127.0.0.1}"; port="${PORT:-18080}"; name="try-transfer-$$"
at="http://$host:$port"; tmp="$(mktemp -d)"
gone() { docker rm -f -v "$name" >/dev/null 2>&1 || true; }
trap 'gone; docker volume rm -f "$name-data" "$name-key" >/dev/null 2>&1 || true; rm -rf "$tmp"' EXIT
fail() { echo "FAILED: $1" >&2; docker logs "$name" >&2 2>/dev/null || true; exit 1; }
command -v bsdtar >/dev/null || fail "bsdtar isn't here (Alpine: libarchive-tools)"

# ---- Without someone who can sign in, or without a key, it doesn't start.
# wont_start <what it says> <settings…>
wont_start() {
  says="$1"; shift; gone
  docker run -d --name "$name" --read-only "$@" "$image" >/dev/null
  n=0
  while [ "$(docker inspect -f '{{.State.Running}}' "$name")" = true ]; do n=$((n + 1)); [ "$n" -lt 10 ] || return 1; sleep 1; done
  docker logs "$name" 2>&1 | grep -qF "$says"
}
# (A provider that never answers: it is only asked when someone signs in.)
provider="-e TRANSFER_OIDC_ISSUER=http://127.0.0.1:9 -e TRANSFER_OIDC_CLIENT_ID=try -e TRANSFER_OIDC_CLIENT_SECRET=try -e TRANSFER_PUBLIC_URL=http://127.0.0.1:$port"
wont_start "set TRANSFER_OIDC_ISSUER" || fail "it starts though nobody can sign in"
# shellcheck disable=SC2086
wont_start "TRANSFER_ENCRYPTION_KEY_FILE is needed" $provider || fail "it starts without a key"

# ---- Everyone signed in.
docker run --rm --user 0:0 -v "$name-key:/key" --entrypoint sh "$image" -c 'umask 027; head -c 32 /dev/urandom | base64 > /key/key' || fail "making a key"
start() {
  gone
  # (As a user the image doesn't know, in group 0: the way OpenShift runs it.)
  docker run -d --name "$name" -p "$port:8080" --user 1000680000:0 --read-only -v "$name-data:/data" -v "$name-key:/run/key:ro" \
    -e TRANSFER_ENCRYPTION_KEY_FILE=/run/key/key "$@" "$image" >/dev/null
  n=0
  until curl -fsS "$at/healthz" >/dev/null 2>&1; do n=$((n + 1)); [ "$n" -lt 30 ] || fail "it doesn't answer"; sleep 1; done
}
start -e TRANSFER_DEV_USER=sam
docker exec "$name" transflop --health || fail "--health"
curl -fsS "$at/" | grep -q '<title>Transflop</title>' || fail "the page"
for f in start.js maintenance.js api/maintenance transflop_web.js transflop_web_bg.wasm; do curl -fsS -o /dev/null "$at/$f" || fail "$f"; done

# (Each `who` is a browser of its own: a file with its cookies.)
who=sender
api() { curl -fsS -b "$tmp/$who" -c "$tmp/$who" -H 'X-Transfer-Request: 1' "$@"; }
code() { curl -s -b "$tmp/$who" -c "$tmp/$who" -o "$tmp/said" -w '%{http_code}' -H 'X-Transfer-Request: 1' "$@"; }
field() { sed -n "s/.*\"$1\":\"\([^\"]*\)\".*/\1/p"; }
words="een-zin-die-nergens-leesbaar-mag-zijn"; file="naam-van-het-bestand.txt"; title="Titel van de zending"
password="wachtwoord-van-de-zending"; zipped="wachtwoord-van-de-zip"
size="$(printf %s "$words" | wc -c | tr -d ' ')"
api "$at/api/me" | grep -q '"name":"sam"' || fail "who is signed in"

# terms <anyone, or a login name> <downloads> <password>; send: the same, and it leaves `id` and `key`
terms() {
  if [ "$1" = anyone ]; then to="\"anyone\""; else to="{\"named\":[\"$1\"]}"; fi
  echo "{\"title\":\"$title\",\"message\":\"\",\"keep\":3600,\"limit\":$2,\"who\":$to,\"password\":\"$3\"}"
}
send() {
  draft="$(api -d '{"request":null,"password":""}' "$at/api/draft")" || fail "a draft"
  id="$(echo "$draft" | field id)"; token="X-Transfer-Token: $(echo "$draft" | field token)"
  new="[{\"name\":\"$file\",\"path\":\"\",\"size\":$size,\"kind\":\"text/plain\",\"comment\":\"\"}]"
  key="$(api -H "$token" -d "$new" "$at/api/files?id=$id" | tr -d '[]"')" || fail "naming a file"
  end="{\"terms\":$(terms "$@"),\"comments\":[]}"
  [ "$(code -H "$token" -d "$end" "$at/api/finish?id=$id")" = 400 ] || fail "it finishes before the file is there"
  api -H "$token" --data-binary "$words" "$at/api/piece?id=$id&key=$key&at=0" | grep -q "\"have\":$size" || fail "a piece"
  api -H "$token" -d "$end" "$at/api/finish?id=$id" | grep -q "\"id\":\"$id\"" || fail "finishing"
}
send anyone null ""; open="$id"; open_key="$key"
[ "$(api "$at/d/$id/$key")" = "$words" ] || fail "the download"
{ api -o "$tmp/all.zip" "$at/d/$id/all.zip" && [ "$(bsdtar -xOf "$tmp/all.zip" "$file")" = "$words" ]; } || fail "the zip"

# A zip with a password: got ready with a ticket, which works once.
ask="{\"id\":\"$id\",\"keys\":null,\"how\":{\"locked\":{\"typed\":\"$zipped\"}}}"
ticket="$(api -d "$ask" "$at/api/ticket" | field ticket)" || fail "a ticket"
api -o "$tmp/locked.zip" "$at/t/$ticket" || fail "the zip with a password"
[ "$(bsdtar --passphrase "$zipped" -xOf "$tmp/locked.zip" "$file")" = "$words" ] || fail "opening the zip with its password"
if bsdtar --passphrase another-password -xOf "$tmp/locked.zip" "$file" >"$tmp/said" 2>/dev/null; then fail "the zip opens with another password"; fi
if grep -aqF "$words" "$tmp/said" "$tmp/locked.zip"; then fail "the zip with a password can be read without it"; fi
[ "$(code "$at/t/$ticket")" = 404 ] || fail "a ticket works twice"

send sam null ""; inside="$id"; inside_key="$key"
send anyone null "$password"; guarded="$id"; guarded_key="$key"
send anyone 1 ""
[ "$(api "$at/d/$id/$key")" = "$words" ] || fail "a download that is allowed once"
[ "$(code "$at/d/$id/$key")" = 303 ] || fail "a download that is allowed once can be had twice"
new="{\"terms\":$(terms anyone null ""),\"text\":\"$words\"}"
text="$(api -d "$new" "$at/api/text" | field id)"
[ -n "$text" ] || fail "a text"

# ---- Nothing of that can be read on the disk. (First: that there is something, and that this way of looking finds.)
# (A transfer's folder isn't called after its link: docs/ENCRYPTION.md.)
folder="$(docker exec "$name" sh -c 'printf "folder %s" "$1" | sha256sum | cut -d" " -f1' - "$open")"
[ "$(docker exec "$name" stat -c %s "/data/transfers/$folder/$open_key")" = $((size + 28)) ] || fail "the file isn't on the disk as it should be"
found() {
  s=0; docker exec "$name" grep -raqF "$@" /data || s=$?
  [ "$s" -lt 2 ] || fail "the data can't be searched"
  return "$s"
}
found -e '"key"' || fail "the search finds nothing at all"
if found -e "$words" -e "$file" -e "$title" -e "$password" -e "$zipped"; then fail "something that was sent can be read on the disk"; fi
quiet() {
  docker logs "$name" >"$tmp/log" 2>&1
  if grep -qF -e "$words" -e "$file" -e "$title" -e "$password" -e "$zipped" -e "$open" "$tmp/log"; then fail "the log says too much"; fi
}
quiet

# ---- The same data and key after a new start, and nobody signed in.
# shellcheck disable=SC2086
start $provider
who=visitor
# refused <why> <what is asked…>
refused() { why="$1"; shift; [ "$(code "$@")" = 401 ] && grep -q "\"$why\"" "$tmp/said"; }
refused sign_in "$at/api/me" || fail "someone who isn't signed in has a name"
refused sign_in -d '{"request":null,"password":""}' "$at/api/draft" || fail "someone who isn't signed in can send"
refused sign_in -d null "$at/api/mine" || fail "someone who isn't signed in has transfers"
refused sign_in -d null "$at/api/admin/overview" || fail "a visitor is not asked to sign in for the admin page"
[ "$(api "$at/d/$open/$open_key")" = "$words" ] || fail "a link for anyone, after a new start"
refused sign_in -d "{\"id\":\"$inside\",\"password\":\"\"}" "$at/api/open" || fail "a link for one person opens for others"
[ "$(code "$at/d/$inside/$inside_key")" = 303 ] || fail "a file for one person can be had by others"
refused password_needed -d "{\"id\":\"$guarded\",\"password\":\"\"}" "$at/api/open" || fail "the password isn't asked"
refused wrong_password -d "{\"id\":\"$guarded\",\"password\":\"another\"}" "$at/api/open" || fail "a wrong password isn't refused"
[ "$(code "$at/d/$guarded/$guarded_key")" = 303 ] || fail "the password doesn't guard the download"
api -d "{\"id\":\"$guarded\",\"password\":\"$password\"}" "$at/api/open" | grep -qF "$file" || fail "opening with the password"
[ "$(api "$at/d/$guarded/$guarded_key")" = "$words" ] || fail "the download with its password"
ask="{\"id\":\"$text\",\"password\":\"\"}"
[ "$(api -d "$ask" "$at/api/read-text")" = "\"$words\"" ] || fail "reading a text"
[ "$(code -d "$ask" "$at/api/read-text")" = 404 ] || fail "a text can be read twice"
[ "$(code "$at/sign-in")" = 502 ] || fail "signing in with a provider that doesn't answer"
quiet
echo "The image works."
