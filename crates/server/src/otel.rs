//! What the server says about itself, and who did what, for an OpenTelemetry collector: OTLP over HTTP, as JSON
//! (docs/CONFIGURATION.md). Without an address nothing goes out.
//!
//! The two go their own way. What the server says is on stderr too, waits in memory, and is let go when the collector
//! stays away. Who did what is read from the log on the disk, and `<data>/otel` has the number of the last event that
//! arrived: what happened while there was no collector goes later, also after a restart. One can arrive twice (when the
//! server stops between the two), never not at all, as long as the log goes back that far.

use crate::config::Otel;
use crate::http::App;
use crate::store::{lock, write_whole};
use transflop_shared::api::Event;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::Read;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Lines that wait for the collector; more are dropped.
const MOST_WAITING: usize = 2048;
/// In one request.
const MOST_AT_ONCE: usize = 500;
/// How often the same lines are tried.
const TRIES: u32 = 5;
const EACH: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// OpenTelemetry's numbers for them.
#[derive(Clone, Copy)]
pub enum Level {
    Info = 9,
    Warning = 13,
    Error = 17,
}

macro_rules! info { ($($t:tt)*) => { crate::otel::say(crate::otel::Level::Info, format!($($t)*)) } }
macro_rules! warning {
    ($message:literal $(, $arg:expr)* $(,)?) => {{
        crate::mattermost::log(module_path!(), $message, false);
        crate::otel::say(crate::otel::Level::Warning, format!($message $(, $arg)*))
    }}
}
macro_rules! error {
    ($message:literal $(, $arg:expr)* $(,)?) => {{
        crate::mattermost::log(module_path!(), $message, true);
        crate::otel::say(crate::otel::Level::Error, format!($message $(, $arg)*))
    }}
}

static LINES: OnceLock<Arc<Lines>> = OnceLock::new();

/// For who runs the server. Never what a request carried: no title, name, link or password.
pub fn say(level: Level, text: String) {
    eprintln!("transflop: {text}");
    if let Some(lines) = LINES.get() {
        lines.add(level, text);
    }
}

fn nanos() -> String {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos().to_string()
}

fn text(key: &str, value: &str) -> Value {
    json!({ "key": key, "value": { "stringValue": value } })
}

// ----- the collector -----

pub struct Collector {
    agent: ureq::Agent,
    to: Otel,
}

struct Refused {
    /// It may take the same later.
    later: bool,
    why: String,
}

impl Collector {
    pub fn new(to: Otel) -> Result<Collector, String> {
        let agent = crate::oidc::agent(to.ca_file.as_deref()).map_err(|e| format!("OTEL_EXPORTER_OTLP_CERTIFICATE: {e}"))?;
        Ok(Collector { agent, to })
    }

    fn send(&self, scope: &str, records: &[Value]) -> Result<(), Refused> {
        let mut resource = vec![text("service.name", &self.to.service), text("service.version", env!("CARGO_PKG_VERSION"))];
        resource.extend(self.to.resource.iter().map(|(k, v)| text(k, v)));
        let body = json!({ "resourceLogs": [{ "resource": { "attributes": resource }, "scopeLogs": [{ "scope": { "name": scope }, "logRecords": records }] }] });
        let mut r = self.agent.post(&self.to.url).set("Content-Type", "application/json");
        for (k, v) in &self.to.headers {
            r = r.set(k, v);
        }
        // (Its own words aren't repeated: they could hold what was sent.)
        let answer = r.send_bytes(body.to_string().as_bytes()).map_err(|e| match e {
            ureq::Error::Status(n, _) => Refused { later: matches!(n, 429 | 502 | 503 | 504), why: format!("it answered {n}") },
            ureq::Error::Transport(t) => Refused { later: true, why: format!("{:?}", t.kind()) },
        })?;
        if answer.status() / 100 != 2 {
            return Err(Refused { later: false, why: format!("it answered {}", answer.status()) });
        }
        // (What it takes only a part of isn't sent again: that is how the protocol has it.)
        let said: Value = serde_json::from_reader(answer.into_reader().take(1 << 16)).unwrap_or_default();
        let refused = &said["partialSuccess"]["rejectedLogRecords"];
        let refused = refused.as_u64().or_else(|| refused.as_str()?.parse().ok()).unwrap_or(0);
        if refused > 0 {
            crate::mattermost::issue("Telemetry", "Collector refused records");
            eprintln!("transflop: the OpenTelemetry collector refused {refused} of {} log records", records.len());
        }
        Ok(())
    }
}

/// Says it once when the collector goes away, and once when it is back. Only on stderr: not to the collector itself.
#[derive(Default)]
struct Trouble(bool);

impl Trouble {
    fn is(&mut self, what: &str, now: Option<&str>) {
        match now {
            Some(why) if !self.0 => {
                crate::mattermost::issue("Telemetry", "Collector unavailable");
                eprintln!("transflop: {what} can't be sent to the OpenTelemetry collector: {why}");
            }
            None if self.0 => eprintln!("transflop: {what} can be sent to the OpenTelemetry collector again"),
            _ => {}
        }
        self.0 = now.is_some();
    }
}

// ----- what the server says -----

#[derive(Default)]
struct Waiting {
    lines: VecDeque<Value>,
    sending: bool,
    lost: usize,
}

#[derive(Default)]
pub struct Lines(Mutex<Waiting>);

impl Lines {
    fn add(&self, level: Level, line: String) {
        let mut w = lock(&self.0);
        if w.lines.len() >= MOST_WAITING {
            w.lost += 1;
            return;
        }
        let name = match level {
            Level::Info => "INFO",
            Level::Warning => "WARN",
            Level::Error => "ERROR",
        };
        let at = nanos();
        w.lines.push_back(json!({ "timeUnixNano": at, "observedTimeUnixNano": at, "severityNumber": level as i32, "severityText": name, "body": { "stringValue": line } }));
    }

    fn start(to: Arc<Collector>) -> Result<Arc<Lines>, String> {
        let lines = Arc::<Lines>::default();
        let mine = lines.clone();
        let run = move || {
            let mut trouble = Trouble::default();
            loop {
                sleep(EACH);
                mine.send(&to, &mut trouble);
            }
        };
        std::thread::Builder::new().name("otel".into()).spawn(run).map_err(|e| e.to_string())?;
        Ok(lines)
    }

    fn send(&self, to: &Collector, trouble: &mut Trouble) {
        loop {
            let some: Vec<Value> = {
                let mut w = lock(&self.0);
                let n = w.lines.len().min(MOST_AT_ONCE);
                w.sending = n > 0;
                w.lines.drain(..n).collect()
            };
            if some.is_empty() {
                return;
            }
            let mut tried = 0;
            let sent = loop {
                match to.send("transflop", &some) {
                    Ok(()) => break true,
                    Err(r) => {
                        trouble.is("log lines", Some(&r.why));
                        tried += 1;
                        if !r.later || tried == TRIES {
                            break false;
                        }
                        sleep(EACH * 2u32.pow(tried - 1));
                    }
                }
            };
            let lost = {
                let mut w = lock(&self.0);
                w.sending = false;
                w.lost += if sent { 0 } else { some.len() };
                if sent { std::mem::take(&mut w.lost) } else { 0 }
            };
            if sent {
                trouble.is("log lines", None);
            }
            if lost > 0 {
                self.add(Level::Warning, format!("{lost} log line(s) before this one were lost: the collector wasn't there"));
            }
        }
    }
}

/// From here on what the server says goes to the collector too.
pub fn begin(to: Arc<Collector>) -> Result<(), String> {
    let _ = LINES.set(Lines::start(to)?);
    Ok(())
}

/// Before the server ends by itself: the last lines say why, so they get a moment.
pub fn end() {
    let Some(lines) = LINES.get() else { return };
    let until = Instant::now() + Duration::from_secs(4);
    while Instant::now() < until {
        {
            let w = lock(&lines.0);
            if w.lines.is_empty() && !w.sending {
                return;
            }
        }
        sleep(Duration::from_millis(50));
    }
}

// ----- who did what -----

fn record(e: &Event) -> Value {
    let did = serde_json::to_value(e.did).ok().and_then(|d| d.as_str().map(String::from)).unwrap_or_default();
    let mut said = format!("{did} by {}", if e.who.is_empty() { "someone who isn't signed in" } else { &e.who });
    // (`event.dataset` is what a collector or Elasticsearch can tell these from the other lines by.)
    let mut more = vec![
        text("event.dataset", "transflop.audit"),
        text("event.action", &did),
        json!({ "key": "transflop.event.number", "value": { "intValue": e.number.to_string() } }),
    ];
    if !e.who.is_empty() {
        more.push(text("user.name", &e.who));
    }
    if !e.what.is_empty() {
        said += &format!(": {}", e.what);
        more.push(text("transflop.event.what", &e.what));
    }
    json!({
        "timeUnixNano": (u128::from(e.at) * 1_000_000_000).to_string(), "observedTimeUnixNano": nanos(), "severityNumber": Level::Info as i32, "severityText": "INFO",
        "eventName": format!("transflop.{did}"), "body": { "stringValue": said }, "attributes": more,
    })
}

/// Sends the events that didn't arrive yet, and from then on each that is added, as long as the server is there.
pub fn audit(app: &Arc<App>, to: Arc<Collector>) -> Result<(), String> {
    let at = app.settings.data.join("otel");
    let mut arrived: u64 = std::fs::read_to_string(&at).ok().and_then(|n| n.trim().parse().ok()).unwrap_or(0);
    // (The numbers began again: the log was emptied, or taken away.)
    if arrived > app.log.last() {
        arrived = 0;
    }
    let of = Arc::downgrade(app);
    let run = move || {
        let (mut trouble, mut wait) = (Trouble::default(), EACH);
        loop {
            sleep(wait);
            let Some(app) = of.upgrade() else { return };
            while app.log.last() > arrived {
                let sent = app.log.after(arrived, MOST_AT_ONCE).map_err(|e| format!("the log can't be read: {}", e.kind())).and_then(|(events, last)| {
                    if !events.is_empty() {
                        to.send("transflop.audit", &events.iter().map(record).collect::<Vec<_>>()).map_err(|r| r.why)?;
                    }
                    Ok(last)
                });
                match sent {
                    Ok(last) => {
                        trouble.is("the log of who did what", None);
                        wait = EACH;
                        // (None could be read: what is missing is gone, and isn't asked for again and again.)
                        let moved = last > arrived;
                        arrived = last.max(arrived);
                        if let Err(e) = write_whole(&at, arrived.to_string().as_bytes()) {
                            warning!("how far the log was sent couldn't be noted: {}", e.kind());
                        }
                        if !moved {
                            break;
                        }
                    }
                    // (Whatever it answers, these wait: an address or a password that is wrong gets put right.)
                    Err(why) => {
                        trouble.is("the log of who did what", Some(&why));
                        wait = (wait * 2).min(LONGEST_WAIT);
                        break;
                    }
                }
            }
        }
    };
    std::thread::Builder::new().name("audit".into()).spawn(run).map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to(url: String) -> Collector {
        Collector::new(Otel { url, headers: vec![], service: "x".into(), resource: vec![], ca_file: None }).unwrap()
    }

    #[test]
    fn what_the_server_says() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let at = format!("http://{}/v1/logs", server.server_addr().to_ip().unwrap());
        // It can't take the first, then it is there again.
        let took = std::thread::spawn(move || {
            [400, 200, 200].map(|status| {
                let mut r = server.recv().unwrap();
                let body: Value = serde_json::from_reader(r.as_reader()).unwrap();
                r.respond(tiny_http::Response::from_string("{}").with_status_code(status)).unwrap();
                body["resourceLogs"][0]["scopeLogs"][0]["logRecords"].clone()
            })
        });
        let (lines, to, mut trouble) = (Lines::default(), to(at), Trouble::default());
        lines.add(Level::Info, "a".into());
        lines.send(&to, &mut trouble);
        assert!(trouble.0 && lock(&lines.0).lost == 1);
        lines.add(Level::Error, "b".into());
        lines.send(&to, &mut trouble);
        let took = took.join().unwrap();
        assert_eq!((took[1][0]["body"]["stringValue"].as_str(), took[1][0]["severityNumber"].as_i64(), took[1][0]["severityText"].as_str()), (Some("b"), Some(17), Some("ERROR")));
        assert!(took[2][0]["body"]["stringValue"].as_str().unwrap().starts_with("1 log line(s)") && !trouble.0);
        assert!(lock(&lines.0).lines.is_empty() && !lock(&lines.0).sending);
    }

    #[test]
    fn a_collector_that_stays_away_fills_nothing() {
        let lines = Lines::default();
        for n in 0..MOST_WAITING + 10 {
            lines.add(Level::Info, n.to_string());
        }
        let w = lock(&lines.0);
        assert_eq!((w.lines.len(), w.lost), (MOST_WAITING, 10));
    }
}
