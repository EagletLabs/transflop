//! Webhooks: a POST to an address of the owner's when a file has arrived or was downloaded. The same words as the
//! old Transflop (PsiTransfer) sent, but never a password.

use crate::store::{now, Note, Sent};
use serde_json::{json, Value};
use std::time::Duration;

pub struct Hooks {
    pub uploaded: Option<String>,
    pub downloaded: Option<String>,
}

fn post(to: &str, all: Vec<Value>) {
    let to = to.to_string();
    // (Beside the answer: nobody waits for someone else's server.)
    let _ = std::thread::Builder::new().name("webhook".into()).spawn(move || {
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(10)).redirects(0).build();
        for one in all {
            if let Err(e) = agent.post(&to).send_json(one) {
                let what = match e {
                    ureq::Error::Status(n, _) => format!("answered {n}"),
                    ureq::Error::Transport(t) => format!("{:?}", t.kind()),
                };
                warning!("a webhook failed: {what}");
            }
        }
    });
}

fn millis() -> u64 {
    now() * 1000
}

impl Hooks {
    /// `files`: those that arrived just now.
    pub fn uploaded(&self, note: &Note, files: &[Sent]) {
        let Some(to) = &self.uploaded else { return };
        let retention = if note.limit == Some(1) { json!("one-time") } else { json!(note.keep) };
        let one = |f: &Sent| {
            json!({ "metadata": { "sid": note.id, "retention": retention, "name": f.name, "comment": f.comment, "type": f.kind,
                                  "key": f.key, "createdAt": note.created * 1000 }, "date": millis() })
        };
        post(to, files.iter().map(one).collect());
    }

    pub fn downloaded(&self, id: &str, file: &str) {
        if let Some(to) = &self.downloaded {
            post(to, vec![json!({ "fid": id, "file": file, "date": millis() })]);
        }
    }
}
