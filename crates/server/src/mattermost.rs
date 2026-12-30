//! Optional admin alerts. Only the configured prefix, fixed descriptions and disk
//! percentages are sent. Never queue log arguments, request data, credentials or URLs.
use crate::store::lock;
use std::collections::HashMap;
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use transflop_shared::Why;

static ALERTS: OnceLock<Alerts> = OnceLock::new();
const REPEAT: Duration = Duration::from_secs(300);

enum Message {
    Post(String),
    Flush(mpsc::Sender<()>),
}

struct Alerts {
    sender: mpsc::SyncSender<Message>,
    recent: Mutex<HashMap<(&'static str, &'static str), Instant>>,
    threshold: u64,
    high: Mutex<bool>,
}

pub fn begin() -> Result<(), String> {
    if let Some(alerts) = Alerts::open(|key| std::env::var(key).ok())? {
        ALERTS.set(alerts).map_err(|_| "Mattermost already configured")?;
    }
    Ok(())
}

impl Alerts {
    fn open(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let read = |key| get(key).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        let url = match read("TRANSFER_MATTERMOST_WEBHOOK_FILE") {
            Some(file) => std::fs::read_to_string(file).map_err(|_| "cannot read TRANSFER_MATTERMOST_WEBHOOK_FILE")?.trim().to_owned(),
            None => match read("TRANSFER_MATTERMOST_WEBHOOK") {
                Some(url) => url,
                None => return Ok(None),
            },
        };
        if !crate::oidc::safe(&url) || url::Url::parse(&url).is_err() {
            return Err("TRANSFER_MATTERMOST_WEBHOOK requires HTTPS (HTTP only on localhost)".into());
        }
        let threshold = read("TRANSFER_MATTERMOST_DISK_PERCENT").map_or(Some(90), |s| s.parse().ok())
            .filter(|n| (1..=100).contains(n)).ok_or("TRANSFER_MATTERMOST_DISK_PERCENT must be 1 through 100")?;
        // Labels go directly into Mattermost Markdown. Keep them short and free of mentions.
        let label = |key| -> Result<Option<String>, String> {
            let Some(value) = read(key) else { return Ok(None) };
            if value.chars().count() > 64 || !value.chars().all(|c| c.is_alphanumeric() || " ._-".contains(c)) {
                return Err(format!("{key} must be at most 64 characters using letters, numbers, spaces, dots, underscores or hyphens"));
            }
            Ok(Some(value))
        };
        let name = label("TRANSFER_MATTERMOST_NAME")?.unwrap_or_else(|| "Transflop".into());
        let prefix = match label("TRANSFER_MATTERMOST_ENVIRONMENT")? {
            Some(env) => format!("**[{env}] {name}**"),
            None => {
                let instance = read("TRANSFER_PUBLIC_URL").and_then(|s| url::Url::parse(&s).ok())
                    .and_then(|u| u.host_str().map(str::to_owned)).unwrap_or_else(|| "local".into());
                format!("**{name}** ({instance})")
            }
        };
        let ca = read("TRANSFER_MATTERMOST_CA_CERT");
        let agent = crate::oidc::agent(ca.as_deref().map(std::path::Path::new))?;
        let (sender, queue) = mpsc::sync_channel(128);
        std::thread::Builder::new().name("mattermost".into()).spawn(move || {
            for message in queue {
                match message {
                    Message::Flush(done) => { let _ = done.send(()); }
                    Message::Post(summary) => {
                        let text = format!("{prefix} — {summary}");
                        let body = serde_json::json!({ "text": text });
                        for attempt in 0..3 {
                            let retry = match agent.post(&url).send_json(&body) {
                                Ok(r) if r.status() / 100 == 2 => break,
                                Err(ureq::Error::Transport(_)) => true,
                                Err(ureq::Error::Status(n, _)) => n == 429 || n >= 500,
                                _ => false,
                            };
                            // Never feed delivery failures back into the alert channel.
                            if !retry || attempt == 2 {
                                eprintln!("transflop: Mattermost delivery failed, check endpoint and connectivity");
                                break;
                            }
                            std::thread::sleep(Duration::from_secs(1 << attempt));
                        }
                    }
                }
            }
        }).map_err(|_| "cannot start Mattermost worker")?;
        Ok(Some(Self { sender, recent: Mutex::default(), threshold, high: Mutex::default() }))
    }

    fn send(&self, text: String) -> bool {
        if self.sender.try_send(Message::Post(text)).is_err() {
            eprintln!("transflop: Mattermost queue unavailable, alert dropped");
            return false;
        }
        true
    }

    fn issue(&self, area: &'static str, summary: &'static str) {
        let mut recent = lock(&self.recent);
        let key = (area, summary);
        if recent.get(&key).is_some_and(|t| t.elapsed() < REPEAT) {
            return;
        }
        if self.send(format!("**{area}** — {summary}. Check the server logs.")) {
            recent.insert(key, Instant::now());
        }
    }

    fn sample(&self, total: u64, free: u64) {
        if total == 0 || free > total {
            self.issue("Storage", "Invalid data volume statistics");
            return;
        }
        let used = u128::from(total - free) * 100 / u128::from(total);
        let high = used >= u128::from(self.threshold);
        let mut was = lock(&self.high);
        if high != *was {
            let state = if high { "Storage warning" } else { "Storage recovered" };
            if self.send(format!("**{state}** — data volume {used}% used (threshold {}%).", self.threshold)) {
                *was = high;
            }
        }
    }

    fn flush(&self) {
        let (tx, rx) = mpsc::channel();
        if self.sender.try_send(Message::Flush(tx)).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(3));
        }
    }
}

pub fn flush() {
    if let Some(a) = ALERTS.get() { a.flush(); }
}

pub fn disk(store: &crate::store::Store) {
    if let Some(a) = ALERTS.get() {
        match store.disk() {
            Ok((total, free)) => a.sample(total, free),
            Err(_) => a.issue("Storage", "Cannot read data volume usage"),
        }
    }
}

pub fn request(what: &'static str) {
    if let Some(a) = ALERTS.get() {
        a.send(format!("**New request** — {what}. See Administration."));
    }
}

pub fn issue(area: &'static str, summary: &'static str) {
    if let Some(a) = ALERTS.get() { a.issue(area, summary); }
}

/// Only the literal part before any formatted arguments, even for startup failures.
pub fn log(module: &'static str, template: &'static str, error: bool) {
    let Some(a) = ALERTS.get() else { return };
    let area = module.rsplit("::").next().unwrap_or("server");
    let summary = template.split('{').next().unwrap_or_default().trim_end_matches([' ', ':', '(']);
    let message = match (area, summary) {
        ("sealed", _) => "Development key generated beside the data",
        ("oidc", s) if s.starts_with("TRANSFER_DEV_USER") => "Development login enabled for all visitors",
        ("http", "") if template.contains("master key") => "Unreadable transfers still need the old master key",
        ("http", "") => "Legacy transfers require attention",
        ("usage", "") => "Storage history could not be read",
        ("transflop", "") => "Server failed to start or stopped",
        ("store", "") => "Storage operation failed",
        (_, "") if error => "Server error",
        (_, "") => "Server warning",
        _ => summary,
    };
    a.issue(area, message);
}

pub fn blocked(why: Why) {
    let what = match why {
        Why::Bad => "Invalid request",
        Why::WrongPassword => "Incorrect transfer password",
        Why::TooManyTries => "Attempt limit reached",
        Why::FileTooBig => "File size limit exceeded",
        Why::AnonymousSessionTooBig => "Anonymous session size limit exceeded",
        Why::TransferTooBig => "Transfer size limit exceeded",
        Why::NoRoom => "Insufficient disk space",
        Why::Busy => "Conflicting operation",
        Why::Failed => "Server operation failed",
        Why::NotForYou => "Access denied",
        Why::OverQuota => "Storage quota exceeded",
        Why::NotKnown => "Recipient could not be resolved",
        Why::NoDirectory => "Directory unavailable",
        Why::Gone | Why::PasswordNeeded | Why::SignIn => return,
    };
    issue("Request blocked", what);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::Scratch;
    use tiny_http::{Response, Server};

    #[test]
    fn disabled_by_default_and_rejects_bad_settings_without_printing_secrets() {
        assert!(Alerts::open(|_| None).unwrap().is_none());
        for (url, limit) in [("http://remote.test/hooks/private", "90"), ("https://remote.test/hooks/private", "101"),
                             ("https://remote.test/hooks/private", "0"), ("https://a:b@remote.test/hooks/private", "10")] {
            let config = Alerts::open(|k| match k {
                "TRANSFER_MATTERMOST_WEBHOOK" => Some(url.into()),
                "TRANSFER_MATTERMOST_DISK_PERCENT" => Some(limit.into()),
                _ => None,
            });
            assert!(!config.err().unwrap().contains("private"));
        }
    }

    #[test]
    fn webhook_name_and_environment_can_be_set_independently() {
        let server = Server::http("127.0.0.1:0").unwrap();
        for (name, environment, expected) in [
            ("", " ", "**Transflop** (files.test)"),
            ("Transfer", "", "**Transfer** (files.test)"),
            ("", "DEV", "**[DEV] Transflop**"),
            (" Transfer ", " PROD ", "**[PROD] Transfer**"),
            ("File Desk", "ACC-2", "**[ACC-2] File Desk**"),
        ] {
            let alerts = Alerts::open(|key| match key {
                "TRANSFER_MATTERMOST_WEBHOOK" => Some(format!("http://{}/hook", server.server_addr())),
                "TRANSFER_PUBLIC_URL" => Some("https://files.test".into()),
                "TRANSFER_MATTERMOST_NAME" => Some(name.into()),
                "TRANSFER_MATTERMOST_ENVIRONMENT" => Some(environment.into()),
                _ => None,
            }).unwrap().unwrap();
            assert!(alerts.send("Test alert".into()));
            let mut r = server.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
            let body: serde_json::Value = serde_json::from_reader(r.as_reader()).unwrap();
            r.respond(Response::from_string("ok")).unwrap();
            assert_eq!(body["text"], format!("{expected} — Test alert"));
        }
    }

    #[test]
    fn rejects_mentions_and_markup_without_echoing_the_label() {
        for key in ["TRANSFER_MATTERMOST_NAME", "TRANSFER_MATTERMOST_ENVIRONMENT"] {
            for value in ["@channel", "one\ntwo", "name**", "[link](https://files.test)"] {
                let result = Alerts::open(|k| match k {
                    "TRANSFER_MATTERMOST_WEBHOOK" => Some("https://files.test/hook".into()),
                    _ if k == key => Some(value.into()),
                    _ => None,
                });
                let error = result.err().unwrap();
                assert!(error.contains(key) && !error.contains(value));
            }
        }
    }

    #[test]
    fn sends_disk_transitions_and_deduplicates_issues_without_following_redirects() {
        let server = Server::http("127.0.0.1:0").unwrap();
        let dir = Scratch::new();
        let file = dir.0.join("hook");
        let target = format!("http://{}/hooks/private", server.server_addr());
        std::fs::write(&file, format!("{target}\n")).unwrap();
        let alerts = Alerts::open(|k| match k {
            "TRANSFER_MATTERMOST_WEBHOOK_FILE" => Some(file.display().to_string()),
            "TRANSFER_MATTERMOST_WEBHOOK" => Some("unused".into()),
            "TRANSFER_PUBLIC_URL" => Some("https://files.test/private".into()),
            _ => None,
        }).unwrap().unwrap();
        alerts.sample(1000, 101);
        alerts.sample(1000, 100);
        alerts.sample(1000, 30);
        alerts.sample(1000, 400);
        alerts.sample(u64::MAX, 0);
        alerts.issue("Storage", "No room");
        alerts.issue("Storage", "No room");
        alerts.send("First request".into());
        alerts.send("Second request".into());
        for expected in ["90% used", "recovered", "100% used", "No room", "First request", "Second request"] {
            let mut r = server.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
            assert_eq!(r.method(), &tiny_http::Method::Post);
            assert_eq!(r.url(), "/hooks/private");
            let body: serde_json::Value = serde_json::from_reader(r.as_reader()).unwrap();
            assert_eq!(body.as_object().unwrap().len(), 1);
            let text = body["text"].as_str().unwrap();
            assert!(text.starts_with("**Transflop** (files.test) — ") && text.contains(expected) && !text.contains("private"), "{text}");
            if expected == "First request" {
                let to = tiny_http::Header::from_bytes("Location", format!("{target}/redirect")).unwrap();
                r.respond(Response::empty(307).with_header(to)).unwrap();
            } else {
                r.respond(Response::from_string("ok")).unwrap();
            }
        }
        alerts.flush();
        assert!(server.try_recv().unwrap().is_none());
    }
}
