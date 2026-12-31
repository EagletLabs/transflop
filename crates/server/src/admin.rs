//! What admins see and decide. Names, sizes and dates, never what is in a file: nothing here opens one.

use crate::api::{json, offered, read};
use crate::http::{Answer, App};
use crate::store::{folder, now, Note};
use crate::users::{Person, Profile};
use transflop_shared::api::*;
use transflop_shared::Why;
use std::collections::HashMap;
use tiny_http::Request;

const DAY: u64 = 24 * 3600;
/// Events in one answer.
const MOST_EVENTS: u32 = 200;

/// Answers its own routes under `/api/`; None: not one of them. (`api.rs` asked for a `POST` with `HEADER` already.)
pub fn answer(req: &mut Request, app: &App, path: &str) -> Option<Result<Answer, Why>> {
    let what = path.strip_prefix("/api/admin/")?;
    // (Before anything else, and the same for every address: who isn't an admin doesn't learn what there is.)
    // (Nobody signed in is another matter: an admin whose session ended is asked to sign in again.)
    let Some(who) = app.sessions.person(req) else { return Some(Err(Why::SignIn)) };
    if !who.admin {
        return Some(Err(Why::Gone));
    }
    Some(match what {
        "maintenance" => crate::maintenance::admin(req, app, &who),
        "overview" => overview(app),
        "unread" => Ok(json(200, &Unread { damaged: app.store.unread as u32, old: app.store.old() as u32 })),
        "transfers" => {
            let names = admin_names(app);
            Ok(json(200, &there(app).iter().map(|n| held(&names, n)).collect::<Vec<_>>()))
        }
        "decide" => decide(req, app, &who),
        "decide-room" => crate::room::decide(req, app, &who),
        "room" => crate::room::set(req, app, &who),
        "delete" => delete(req, app, &who),
        "limits" => limits(req, app, &who),
        "mail" => crate::mail::set(req, app, &who),
        "log" => read(req).map(|l: LogAsk| json(200, &app.log.read(l.before, l.most.min(MOST_EVENTS)))),
        _ => Err(Why::Gone),
    })
}

fn yes() -> Result<Answer, Why> {
    Ok(json(200, &true))
}

fn admin_names(app: &App) -> HashMap<String, String> {
    let linked_names = app.directory.as_ref().is_some_and(|d| d.join_provider() && d.use_display_name());
    app.people.admin_names(linked_names)
}

fn owner(names: &HashMap<String, String>, n: &Note) -> String {
    names.get(&n.owner).cloned().unwrap_or_default()
}

/// Everything but what had its time and only waits to be removed.
fn there(app: &App) -> Vec<Note> {
    app.store.list().into_iter().filter(|n| !n.finished || n.live()).collect()
}

/// Its title or, without one, the name of its first file.
fn called(n: &Note) -> String {
    let first = || n.files.iter().chain(&n.coming).chain(&n.gone).map(|f| f.name.clone()).next().unwrap_or_default();
    if n.title.is_empty() { first() } else { n.title.clone() }
}

fn held(names: &HashMap<String, String>, n: &Note) -> Held {
    Held {
        // (Never the id itself: whoever has that can open it.)
        id: folder(&n.id),
        anonymous: n.owner == crate::store::ANONYMOUS,
        what: n.what,
        title: called(n),
        owner: owner(names, n),
        files: (n.files.len() + n.coming.len()) as u32,
        size: n.size(),
        created: n.created,
        expires: n.expires,
        finished: n.finished,
    }
}

fn overview(app: &App) -> Result<Answer, Why> {
    let (all, t) = (there(app), now());
    crate::room::settle(app, t);
    let limits = app.store.limits();
    let used = app.store.used();
    let (disk, free) = app.store.disk().map_err(|e| {
        warning!("the disk doesn't say how large it is: {}", e.kind());
        Why::Failed
    })?;
    let names = admin_names(app);
    let known: HashMap<String, Profile> = app.people.all().into_iter().filter(|(id, _)| id != crate::store::ANONYMOUS).collect();
    // Group only subjects already linked by verified email. A stored address on
    // its own is insufficient, and disabling linking restores individual rows.
    let linking = app.directory.as_ref().is_some_and(|d| d.join_provider());
    let mut primary = HashMap::new();
    if linking {
        for (id, p) in &known {
            if let Some((subjects, _)) = p.admin_links() {
                for subject in subjects {
                    primary.insert(subject.as_str(), id.as_str());
                }
            }
        }
    }
    let mut people = HashMap::new();
    for id in known.keys() {
        let owner = primary.get(id.as_str()).copied().unwrap_or(id);
        people.entry(owner).or_insert((0u32, 0u64, 0u64));
    }
    for n in all.iter().filter(|n| n.owner != crate::store::ANONYMOUS) {
        let owner = primary.get(n.owner.as_str()).copied().unwrap_or(&n.owner);
        let (count, used, legacy) = people.entry(owner).or_default();
        *count += u32::from(n.finished);
        *used = used.saturating_add(n.size());
        if owner != n.owner {
            *legacy = legacy.saturating_add(n.size());
        }
    }
    let person = |(id, (transfers, used, legacy_used)): (&str, (u32, u64, u64))| {
        let p = known.get(id);
        let usernames = p.filter(|_| linking).and_then(Profile::admin_links)
            .map(|(_, names)| names.to_vec()).unwrap_or_default();
        PersonUse {
            usernames,
            legacy_used,
            id: id.into(),
            name: names.get(id).cloned().unwrap_or_default(),
            email: p.map(|p| p.email.clone()).unwrap_or_default(),
            transfers,
            used,
            most: crate::room::most(&limits, p),
            own: crate::room::most(&limits, p) != limits.per_person,
        }
    };
    let mut people: Vec<PersonUse> = people.into_iter().map(person).collect();
    people.sort_by(|a, b| b.used.cmp(&a.used).then_with(|| a.name.cmp(&b.name)));
    let wished = |n: Note| {
        let w = n.wish.as_ref()?;
        Some(Wished { id: folder(&n.id), title: called(&n), owner: owner(&names, &n), size: n.size(), expires: n.expires, keep: w.keep, reason: w.reason.clone() })
    };
    Ok(json(
        200,
        &Overview {
            sign_in_test: crate::oidc::test_enabled(app),
            signed_in: Some(app.sessions.signed_in(t, &primary)),
            activity: app.log.activity(t, app.settings.log_days).map_err(|e| {
                warning!("activity counts unavailable: {}", e.kind());
            }).ok(),
            used,
            disk,
            free,
            transfers: all.iter().filter(|n| n.finished).count() as u32,
            going: all.iter().filter(|n| n.finished && n.expires <= t + DAY).fold(0, |sum, n| sum.saturating_add(n.size())),
            days: app.usage.days(used, t),
            wishes: app.store.wishes().into_iter().filter_map(wished).collect(),
            rooms: crate::room::waiting(app).into_iter().map(|mut room| {
                if let Some(name) = names.get(&room.id) {
                    room.name.clone_from(name);
                }
                room
            }).collect(),
            people,
            limits,
            mail: app.mail.rules(),
        },
    ))
}

fn decide(req: &mut Request, app: &App, who: &Person) -> Result<Answer, Why> {
    let d: Decide = read(req)?;
    let note = app.store.decide(&app.store.id_of(&d.id)?, d.allow)?;
    app.log.add(&who.name, if d.allow { Did::Allowed } else { Did::Refused }, &note.title);
    crate::mail::tell(app, &note.owner, crate::mail::News::Longer(&note, d.allow));
    yes()
}

fn delete(req: &mut Request, app: &App, who: &Person) -> Result<Answer, Why> {
    let Id { id } = read(req)?;
    let note = app.store.delete(&app.store.id_of(&id)?)?;
    app.log.add(&who.name, Did::Deleted, &note.title);
    yes()
}

fn limits(req: &mut Request, app: &App, who: &Person) -> Result<Answer, Why> {
    let new: Limits = read(req)?;
    // (With no room at all for anyone nothing could be sent.)
    if !offered(app).contains(&new.longest) || new.per_person == Some(0) || new.double_after.is_some_and(|s| !(60..=30 * DAY).contains(&s)) {
        return Err(Why::Bad);
    }
    let was = app.store.limits();
    app.store.set_limits(new.clone())?;
    // The log says what changed as "longest=604800 per_person=none warn_at=80"; the page puts that in words.
    let mut changed = Vec::new();
    if new.longest != was.longest {
        changed.push(format!("longest={}", new.longest));
    }
    if new.per_person != was.per_person {
        changed.push(format!("per_person={}", new.per_person.map_or("none".into(), |n| n.to_string())));
    }
    if new.warn_at != was.warn_at {
        changed.push(format!("warn_at={}", new.warn_at));
    }
    if new.remove_old != was.remove_old {
        changed.push(format!("remove_old={}", new.remove_old));
    }
    if new.double_after != was.double_after {
        changed.push(format!("double_after={}", new.double_after.map_or("none".into(), |n| n.to_string())));
    }
    if !changed.is_empty() {
        app.log.add(&who.name, Did::Limits, &changed.join(" "));
    }
    yes()
}
