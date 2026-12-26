#!/usr/bin/env bash
# Builds the page into target/web, where `cargo run -p transflop-server` finds it. `scripts/web.sh dev`: faster to
# build, slower to load. Needs once: rustup target add wasm32-unknown-unknown, and wasm-bindgen-cli of the version
# in Cargo.lock.
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
want="$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/"/, "", $3); print $3; exit}' Cargo.lock)"
have="$(wasm-bindgen --version 2>/dev/null | awk '{print $2}')"
if [ "$have" != "$want" ]; then
  echo "wasm-bindgen $want is needed (found: ${have:-none}): cargo install --locked wasm-bindgen-cli@$want" >&2
  exit 1
fi
profile="${1:-page}"
dir="$profile"; [ "$profile" = dev ] && dir=debug
# (A build folder of its own, so the page and the server can be built at the same time.)
cargo build --locked --profile "$profile" -p transflop-web --target wasm32-unknown-unknown --target-dir target/wasm
out=target/web
rm -rf "$out"
wasm-bindgen --target web --no-typescript --remove-name-section --out-dir "$out" "target/wasm/wasm32-unknown-unknown/$dir/transflop_web.wasm"
cp crates/web/static/* "$out/"
# The packed copies the server sends to browsers that take them.
if [ "$profile" != dev ] && command -v brotli >/dev/null; then
  for f in "$out"/*.wasm "$out"/*.js; do brotli -q 11 -w 24 -f -o "$f.br" "$f" & done
  wait
fi
echo "The page is in $out."
