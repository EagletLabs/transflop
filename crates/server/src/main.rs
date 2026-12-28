//! Transflop: send files with a link. `transflop` serves; `--health` asks a running server whether it
//! is well (the image's health check); `--version` says which this is.

#[macro_use]
mod otel;
mod admin;
mod api;
mod branding;
mod config;
mod directory;
mod download;
mod hooks;
mod http;
mod log;
mod mail;
mod mattermost;
mod oidc;
mod page;
mod room;
mod sealed;
mod secrets;
mod sessions;
mod maintenance;
mod store;
#[cfg(test)]
mod tests;
mod tickets;
mod usage;
mod users;

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("--version") => println!("transflop {}", env!("CARGO_PKG_VERSION")),
        Some("--health") => std::process::exit(if http::healthy() { 0 } else { 1 }),
        Some(other) => {
            eprintln!("transflop: \"{other}\" isn't known. Without anything it serves; --health, --version.");
            std::process::exit(2);
        }
        None => {
            if let Err(e) = mattermost::begin().and_then(|_| http::serve()) {
                error!("{e}");
                mattermost::flush();
                otel::end();
                std::process::exit(1);
            }
        }
    }
}
