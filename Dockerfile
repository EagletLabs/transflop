# Transflop as one image: the server and the page it serves.
#
#   docker build -t transflop .
#
# How to start it, with a key and a way to sign in: README.md.
#
# The libraries are compiled in a layer of their own, which only changes with Cargo.lock, so the pipeline's cache
# in the registry saves most of the work.

ARG RUST_IMAGE=rust:1.95.0-slim-trixie
ARG BASE_IMAGE=debian:trixie-slim

FROM ${RUST_IMAGE} AS tools
# (Has to be the version of wasm-bindgen in Cargo.lock; scripts/web.sh checks it.)
ARG WASM_BINDGEN_VERSION=0.2.130
RUN apt-get update && apt-get install -y --no-install-recommends brotli gcc libc6-dev && rm -rf /var/lib/apt/lists/*
RUN rustup target add wasm32-unknown-unknown
RUN cargo install --locked "wasm-bindgen-cli@${WASM_BINDGEN_VERSION}" && rm -rf /usr/local/cargo/registry

# ---- The libraries, with empty crates in place of ours ----
FROM tools AS libraries
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY vendor/ vendor/
COPY crates/shared/Cargo.toml crates/shared/
COPY crates/server/Cargo.toml crates/server/
COPY crates/web/Cargo.toml crates/web/
RUN mkdir -p crates/shared/src crates/server/src crates/web/src \
 && touch crates/shared/src/lib.rs crates/web/src/lib.rs \
 && echo 'fn main() {}' > crates/server/src/main.rs \
 && cargo build --locked --release -p transflop-server \
 && cargo build --locked --profile page -p transflop-web --target wasm32-unknown-unknown --target-dir target/wasm

# ---- Ours ----
FROM libraries AS build
COPY . .
# (Newer than the empty ones, so they are built again.)
RUN find crates -name '*.rs' -exec touch {} + \
 && cargo build --locked --release -p transflop-server \
 && scripts/web.sh \
 && mkdir -p /out && cp target/release/transflop /out/ && cp -r target/web /out/web

FROM ${BASE_IMAGE}
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates tini && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --gid 0 --home-dir /data --shell /usr/sbin/nologin transfer \
 && mkdir -p /data && chown 10001:0 /data && chmod 0770 /data
# (Group 0 may write too: OpenShift runs the image as a user of its own choosing, in that group.)
COPY --from=build /out/transflop /usr/local/bin/transflop
COPY --from=build /out/web /usr/share/transflop/web
COPY LICENSE vendor/tiny_http/LICENSE-MIT vendor/tiny_http/LICENSE-APACHE docs/LICENSE-PsiTransfer.txt assets/fonts/LICENSE-*.txt /usr/share/doc/transflop/
ENV TRANSFER_DATA=/data TRANSFER_ADDR=0.0.0.0:8080 TRANSFER_WEB=/usr/share/transflop/web
USER 10001
VOLUME ["/data"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s CMD ["transflop", "--health"]
ENTRYPOINT ["tini", "--", "transflop"]
