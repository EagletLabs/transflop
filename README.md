<p align="center"><a href="https://transflop.eaglet.nl/"><img src="docs/images/transflop.png" width="96" height="96" alt=""></a></p>
<h1 align="center">Transflop</h1>
<p align="center">
  <a href="https://transflop.eaglet.nl/">Project site</a> ·
  <a href="https://transflop.eaglet.nl/#tour">Product tour</a> ·
  <a href="#trying-it">Quick start</a>
</p>

Transflop is a self-hosted service for sharing files, sending one-time notes and requesting uploads by link.
By default senders sign in with OpenID Connect. They can choose who can open a link, set an expiry, add a password
and limit downloads. Administrators can also allow [anonymous file uploads](docs/CONFIGURATION.md#anonymous-file-uploads).

The Rust server stores data in a single directory and [encrypts it at rest](docs/ENCRYPTION.md).
The browser runs an egui client compiled to WebAssembly. Both ship in one image. No database is required.

[Configuration](docs/CONFIGURATION.md) · [Branding and app menu](docs/BRANDING.md) · [API](docs/API.md)

Use the globe to change language and the palette to choose one of 17 themes. Harbour is the blue
default. Match system follows your device, using Sand in light mode and Ember in dark mode.
Both choices are saved in your browser. [Deployment branding](docs/BRANDING.md) can supply a
fixed theme, custom menu and assets at runtime.

Admins can [schedule a maintenance notice](docs/CONFIGURATION.md#maintenance-notices) for everyone without interrupting transfers.

## Trying it

GitHub Actions builds and tests the [container image](https://github.com/EagletLabs/transflop/pkgs/container/transflop)
on Linux AMD64 and ARM64. A release tag such as `v0.1.21` must match the workspace version in
`Cargo.toml`. Once all checks pass, the workflow publishes the tested images as `0.1.21` and `latest`.

```sh
docker run --rm -p 127.0.0.1:8080:8080 -e TRANSFER_DEV_USER=sam:admin ghcr.io/eagletlabs/transflop:0.1.21
```

Open http://localhost:8080. **Local testing only.** Everyone who can reach this instance is an admin and its key is stored beside the data.

## Running it

Configure an OpenID Connect provider and generate a key once. **Keep a separate backup of the key.**
Losing it makes stored data unreadable.

```sh
# Grant user 10001 or group 0 read access to the key and client secret.
# Run this only for a new installation.
openssl rand -base64 32 > /etc/transflop/encryption-key
docker run -d -p 8080:8080 -v transfer-data:/data -v /etc/transflop:/run/transfer:ro \
  -e TRANSFER_ENCRYPTION_KEY_FILE=/run/transfer/encryption-key \
  -e TRANSFER_PUBLIC_URL=https://transfer.example.com \
  -e TRANSFER_OIDC_ISSUER=https://idp.example.com \
  -e TRANSFER_OIDC_CLIENT_ID=transflop \
  -e TRANSFER_OIDC_CLIENT_SECRET_FILE=/run/transfer/oidc-client-secret \
  -e TRANSFER_ADMIN_GROUP=transfer-admins \
  ghcr.io/eagletlabs/transflop:0.1.21
```

`TRANSFER_ADMIN_GROUP` can name several groups separated by commas (`a,b,c`); a member of any one is an admin. A group name containing a comma can no longer be used.

Use an HTTPS reverse proxy. See the [configuration guide](docs/CONFIGURATION.md) for the OIDC callback URL and production settings.

## Working on it

Install Rust 1.95, then run `rustup target add wasm32-unknown-unknown` and `cargo install --locked wasm-bindgen-cli@0.2.130`.

```sh
scripts/web.sh                              # the page, into target/web (`scripts/web.sh dev` builds faster)
TRANSFER_DEV_USER=sam:admin TRANSFER_ADDR=127.0.0.1:8080 cargo run -p transflop-server   # files in ./data
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p transflop-web --target wasm32-unknown-unknown -- -D warnings
```

The Dutch, English, German, French and Spanish UI strings live in [crates/web/lang](crates/web/lang).
Run `docker build -t transflop .` and then `sh ci/try-image.sh transflop` with Docker, curl and bsdtar to test the image locally.
GitHub Actions runs the Rust checks and container tests on pushes and pull requests.

### Project website

GitHub Pages serves the static site from `docs/` on `main`. Open [index.html](docs/index.html) locally to preview changes.
The [app icon](crates/web/static/favicon.svg) is also copied to [the site](docs/images/transflop.svg).
The site bundles [Manrope](docs/fonts/manrope-OFL.txt) and [Source Serif 4](docs/fonts/sourceserif4-OFL.txt) under the SIL Open Font License.

## License

Transflop is licensed under [Apache 2.0](LICENSE). It includes UI elements and wording derived from
[PsiTransfer](https://github.com/psi-4ward/psitransfer) under its [BSD license](docs/LICENSE-PsiTransfer.txt).
The palettes and parts of the translations are adapted from [Fileflop](https://github.com/EagletLabs/fileflop) under Apache 2.0.
See [font licenses](assets/fonts) and the [modified tiny_http library](vendor/tiny_http) for third-party notices.
