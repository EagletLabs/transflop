//! What goes to an OpenTelemetry collector.

use super::*;
use crate::otel::{audit, Collector};
use serde_json::Value;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

/// A collector that answers with this status, and what it took.
struct Fake {
    at: String,
    answers: Arc<AtomicU16>,
    got: Arc<Mutex<Vec<Value>>>,
}

fn collector(status: u16) -> Fake {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let f = Fake { at: format!("http://{}", server.server_addr().to_ip().unwrap()), answers: Arc::new(status.into()), got: Default::default() };
    let (answers, got) = (f.answers.clone(), f.got.clone());
    std::thread::spawn(move || {
        while let Ok(mut r) = server.recv() {
            let status = answers.load(Ordering::SeqCst);
            let right = r.url() == "/v1/logs" && r.headers().iter().any(|h| h.field.equiv("Authorization") && h.value.as_str() == "Bearer x");
            let body: Value = serde_json::from_reader(r.as_reader()).unwrap();
            if right && status == 200 {
                got.lock().unwrap().push(body);
            }
            let _ = r.respond(tiny_http::Response::from_string("{}").with_status_code(if right { status } else { 401 }));
        }
    });
    f
}

impl Fake {
    fn vars(&self) -> [(&str, &str); 2] {
        [("OTEL_EXPORTER_OTLP_ENDPOINT", &self.at), ("OTEL_EXPORTER_OTLP_HEADERS", "Authorization=Bearer%20x")]
    }
    fn records(&self) -> Vec<Value> {
        self.got.lock().unwrap().iter().flat_map(|b| b["resourceLogs"][0]["scopeLogs"][0]["logRecords"].as_array().unwrap().clone()).collect()
    }
    fn wait(&self, many: usize) -> Vec<Value> {
        let until = Instant::now() + Duration::from_secs(20);
        while self.records().len() < many && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        self.records()
    }
}

fn begin(s: &Running) {
    audit(&s.app, Arc::new(Collector::new(s.app.settings.otel.clone().unwrap()).unwrap())).unwrap();
}

fn said(r: &Value) -> &str {
    r["body"]["stringValue"].as_str().unwrap()
}

#[test]
fn who_did_what_arrives_in_the_end() {
    let f = collector(503);
    let s = serve(&f.vars());
    // From before there was a collector, and while it can't take anything.
    s.app.log.add_at(1_796_083_200, "Sam", Did::Sent, "Open dag");
    begin(&s);
    let sam = s.sign_in(person("sam"));
    let asked = Instant::now();
    let (d, _) = s.send(&sam, terms(HOUR), &[("a.txt", b"x")]);
    assert!(asked.elapsed() < Duration::from_secs(3), "nobody waits for the collector");
    s.app.log.add("", Did::Downloaded, "Open dag");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(f.records().is_empty() && !s.data.0.join("data/otel").exists());
    f.answers.store(200, Ordering::SeqCst);
    let many = s.app.log.last() as usize;
    let all = f.wait(many);
    assert_eq!(all.len(), many);
    let first = &all[0];
    assert_eq!((first["timeUnixNano"].as_str(), first["severityNumber"].as_i64(), first["eventName"].as_str()), (Some("1796083200000000000"), Some(9), Some("transflop.sent")));
    assert_eq!(said(first), "sent by Sam: Open dag");
    let has = |r: &Value, key: &str| r["attributes"].as_array().unwrap().iter().find(|a| a["key"] == key).map(|a| a["value"].clone());
    assert_eq!(has(first, "event.dataset").unwrap()["stringValue"], "transflop.audit");
    assert_eq!(has(first, "transflop.event.number").unwrap()["intValue"], "1");
    assert_eq!(has(first, "user.name").unwrap()["stringValue"], "Sam");
    assert!(has(all.last().unwrap(), "user.name").is_none() && said(all.last().unwrap()).starts_with("downloaded by someone"));
    assert!(!f.got.lock().unwrap()[0].to_string().contains(&d.id), "never a link");
    let about = f.got.lock().unwrap()[0]["resourceLogs"][0]["resource"]["attributes"].to_string();
    assert!(about.contains("transflop") && about.contains(env!("CARGO_PKG_VERSION")));
    // After a restart it goes on where it was, and nothing goes twice.
    let until = Instant::now() + Duration::from_secs(10);
    while std::fs::read_to_string(s.data.0.join("data/otel")).ok() != Some(many.to_string()) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    let (data, app) = (s.data.clone(), Arc::downgrade(&s.app));
    drop(s);
    let again = serve_on(data, &f.vars());
    begin(&again);
    again.app.log.add("Noor", Did::Stopped, "x");
    let all = f.wait(many + 1);
    // (The first server is still there in this test, as its web server never ends: it has nothing new to send.)
    drop(app);
    assert_eq!((all.len(), said(&all[many])), (many + 1, "stopped by Noor: x"));
}

#[test]
fn more_than_fits_in_one_request() {
    let f = collector(200);
    let s = serve(&f.vars());
    for n in 0..1203 {
        s.app.log.add("Sam", Did::Changed, &n.to_string());
    }
    // (A number of before the log was taken away: it begins again.)
    std::fs::write(s.data.0.join("data/otel"), "5000").unwrap();
    begin(&s);
    let all = f.wait(1203);
    assert_eq!((all.len(), f.got.lock().unwrap().len()), (1203, 3));
    assert!(all.iter().enumerate().all(|(n, r)| said(r) == format!("changed by Sam: {n}")));
}
