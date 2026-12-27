//! One public, informational notice. The server decides when it is visible.
use crate::api::{json, read, words};
use crate::http::{Answer, App};
use crate::store::now;
use crate::users::Person;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tiny_http::Request;
use transflop_shared::{api::Did, Why};

#[derive(Clone, Deserialize, Serialize)]
pub struct Notice {
    message: String,
    start: u64,
    end: u64,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum Action {
    Get,
    Set(Notice),
    Clear,
}

// No draft text or future schedule in the public response. Wake up near a boundary even on an already open page.
fn visible(notice: Option<Notice>, at: u64) -> serde_json::Value {
    let notice = notice.filter(|n| at < n.end);
    let next = notice.as_ref().map(|n| if at < n.start { n.start } else { n.end });
    let refresh = next.map_or(30, |t| (t - at).min(30));
    json!({ "now": at, "refresh": refresh, "notice": notice.filter(|n| n.start <= at) })
}

pub fn public(app: &App) -> Answer {
    json(200, &visible(app.store.maintenance(), now()))
}

pub fn admin(req: &mut Request, app: &App, who: &Person) -> Result<Answer, Why> {
    let action = read(req)?;
    let at = now();
    match action {
        Action::Get => {}
        Action::Set(mut n) => {
            n.message = words(&n.message, 500)?;
            if n.message.trim().is_empty() || n.start >= n.end || n.end <= at || n.end > 253_402_300_799 {
                return Err(Why::Bad);
            }
            let change = format!("maintenance={}-{}", n.start, n.end);
            app.store.set_maintenance(Some(n))?;
            app.log.add(&who.name, Did::Limits, &change);
        }
        Action::Clear => {
            app.store.set_maintenance(None)?;
            app.log.add(&who.name, Did::Limits, "maintenance=off");
        }
    }
    Ok(json(200, &json!({ "now": at, "notice": app.store.maintenance().filter(|n| n.end > at) })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_during_the_scheduled_window() {
        let page = |at| visible(Some(Notice { message: "Restart".into(), start: 100, end: 200 }), at);
        assert!(page(99)["notice"].is_null());
        assert_eq!(page(99)["refresh"], 1);
        assert_eq!(page(100)["notice"]["message"], "Restart");
        assert_eq!(page(199)["refresh"], 1);
        assert!(page(200)["notice"].is_null());
    }
}
