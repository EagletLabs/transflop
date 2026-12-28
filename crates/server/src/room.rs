//! How much each person may keep: what everyone gets, or something else that an admin gave them. Someone can ask for
//! twice or four times what everyone gets. Twice is allowed by itself after a while when an admin set that
//! (`Limits.double_after`); four times, or an amount they fill in themselves, is always for an admin.

use crate::api::{json, read, signed, words, MOST_WORDS};
use crate::http::{Answer, App};
use crate::store::now;
use crate::users::{Person, Profile};
use transflop_shared::api::*;
use transflop_shared::Why;
use serde::{Deserialize, Serialize};
use tiny_http::Request;

/// Bytes someone may keep, that aren't what everyone gets.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub enum OwnRoom {
    /// An admin filled this in: exactly this, also when it is less than what others get.
    Set(u64),
    /// Asked for and allowed: at least this, and more once everyone gets more.
    Allowed(u64),
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RoomNote {
    /// 0: an amount of their own.
    pub times: u8,
    /// Bytes: what it came to when it was asked.
    pub most: u64,
    pub reason: String,
    pub asked: u64,
    pub state: Wish,
}

/// None: no limit.
pub fn most(limits: &Limits, p: Option<&Profile>) -> Option<u64> {
    match (limits.per_person, p.and_then(|p| p.room)) {
        (_, Some(OwnRoom::Set(own))) => Some(own),
        (all, Some(OwnRoom::Allowed(own))) => all.map(|all| all.max(own)),
        (all, None) => all,
    }
}

/// After how many seconds so many times is allowed by itself.
fn after(limits: &Limits, p: &Profile, times: u8) -> Option<u64> {
    // (Who was refused could otherwise just ask again.)
    limits.double_after.filter(|_| times == ROOM_TIMES[0] && !p.room_refused)
}

/// The moment a wish that waits is allowed by itself.
fn by_itself(limits: &Limits, p: &Profile, n: &RoomNote) -> Option<u64> {
    after(limits, p, n.times).filter(|_| n.state == Wish::Waiting).map(|s| n.asked.saturating_add(s))
}

fn offers(limits: &Limits, p: &Profile) -> Vec<RoomOffer> {
    let (Some(all), Some(has)) = (limits.per_person, most(limits, Some(p))) else { return Vec::new() };
    let one = |times: u8| RoomOffer { times, most: all.saturating_mul(times.into()), after: after(limits, p, times) };
    ROOM_TIMES.map(one).into_iter().filter(|o| o.most > has).collect()
}

/// What was asked for, when that can be: the bytes, and after how long they are allowed by themselves.
fn wanted(limits: &Limits, p: &Profile, m: &MoreRoom) -> Option<(u64, Option<u64>)> {
    if m.times != 0 {
        return offers(limits, p).into_iter().find(|o| o.times == m.times).map(|o| (o.most, o.after));
    }
    limits.per_person?;
    let has = most(limits, Some(p))?;
    m.most.filter(|n| *n > has && *n <= MOST_ROOM).map(|n| (n, None))
}

/// What the page tells the person themselves.
pub fn shown(limits: &Limits, p: &Profile) -> Room {
    let asked = p.room_asked.as_ref().map(|n| RoomAsked { most: n.most, state: n.state, by_itself: by_itself(limits, p, n) });
    Room { own: limits.per_person.is_some(), offers: offers(limits, p), asked }
}

/// Everyone who waits for an answer, who asked first last.
pub fn waiting(app: &App) -> Vec<RoomWished> {
    let limits = app.store.limits();
    let mut all: Vec<(u64, RoomWished)> = Vec::new();
    for (id, p) in app.people.all() {
        let Some(n) = p.room_asked.as_ref().filter(|n| n.state == Wish::Waiting) else { continue };
        let one = RoomWished { used: app.store.used_by(&id), id, name: p.name.clone(), most: most(&limits, Some(&p)), wants: n.most, reason: n.reason.clone(), by_itself: by_itself(&limits, &p, n) };
        all.push((n.asked, one));
    }
    all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    all.into_iter().map(|(_, w)| w).collect()
}

fn failed(e: std::io::Error) -> Why {
    if e.kind() == std::io::ErrorKind::NotFound {
        return Why::Gone;
    }
    error!("a profile couldn't be written: {}", e.kind());
    Why::Failed
}

fn allow(p: &mut Profile) {
    if let Some(n) = &mut p.room_asked {
        n.state = Wish::Allowed;
        p.room = Some(OwnRoom::Allowed(n.most));
    }
}

/// Allows what this person waits for when its time has come. Gives their profile when that changed.
pub fn settle_one(app: &App, id: &str, now: u64) -> Option<Profile> {
    let limits = app.store.limits();
    let due = |p: &Profile| p.room_asked.as_ref().and_then(|n| by_itself(&limits, p, n)).is_some_and(|at| at <= now);
    app.people.get(id).filter(|p| due(p))?;
    let mut done = None;
    // (Looked at once more while nobody else can change it: an admin may just have refused.)
    let p = app.people.change(id, |p| {
        if due(p) {
            allow(p);
            done = p.room_asked.as_ref().map(|n| n.most);
        }
    });
    let p = p.map_err(failed).ok()?;
    app.log.add("", Did::RoomAllowed, &about(done?, &p.name));
    crate::mail::tell(app, id, crate::mail::News::Room(done?, true));
    Some(p)
}

/// Called each minute.
pub fn settle(app: &App, now: u64) {
    for (id, _) in app.people.all().iter().filter(|(_, p)| p.room_asked.as_ref().is_some_and(|n| n.state == Wish::Waiting)) {
        settle_one(app, id, now);
    }
}

/// For the log.
fn about(most: u64, name: &str) -> String {
    format!("most={most} who={name}")
}

fn yes() -> Result<Answer, Why> {
    Ok(json(200, &true))
}

pub fn ask(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, p) = signed(req, app)?;
    let m: MoreRoom = read(req)?;
    let (most, after) = wanted(&app.store.limits(), &p, &m).ok_or(Why::Bad)?;
    let note = RoomNote { times: m.times, most, reason: words(&m.reason, MOST_WORDS)?, asked: now(), state: Wish::Waiting };
    app.people.change(&who.id, |p| p.room_asked = Some(note)).map_err(failed)?;
    app.log.add(&who.name, Did::AskedRoom, &format!("most={most}"));
    crate::mattermost::request(if after.is_none() { "More storage requested" } else { "More storage requested (automatic approval scheduled)" });
    // (What goes by itself needs nobody.)
    if after.is_none() {
        crate::mail::ask_admins(app, &who, "meer opslagruimte");
    }
    yes()
}

/// An admin allows or refuses what someone waits for.
pub fn decide(req: &mut Request, app: &App, who: &Person) -> Result<Answer, Why> {
    let d: Decide = read(req)?;
    let mut done = None;
    let decide = |p: &mut Profile| {
        let Some(n) = p.room_asked.as_mut().filter(|n| n.state == Wish::Waiting) else { return };
        done = Some(n.most);
        if d.allow {
            // (An admin's yes also ends what an earlier no began.)
            allow(p);
            p.room_refused = false;
        } else {
            n.state = Wish::Refused;
            p.room_refused = true;
        }
    };
    let p = app.people.change(&d.id, decide).map_err(failed)?;
    app.log.add(&who.name, if d.allow { Did::RoomAllowed } else { Did::RoomRefused }, &about(done.ok_or(Why::Gone)?, &p.name));
    crate::mail::tell(app, &d.id, crate::mail::News::Room(done.ok_or(Why::Gone)?, d.allow));
    yes()
}

/// An admin says how much one person may keep.
pub fn set(req: &mut Request, app: &App, who: &Person) -> Result<Answer, Why> {
    let s: SetRoom = read(req)?;
    // (As in the limits: with no room at all nothing could be sent.)
    if s.most == Some(0) {
        return Err(Why::Bad);
    }
    let p = app.people.change(&s.id, |p| {
        p.room = s.most.map(OwnRoom::Set);
        // (What they asked for is answered by this, unless they got less than that.)
        p.room_asked = p.room_asked.take().filter(|n| n.state == Wish::Waiting && s.most.is_none_or(|most| most < n.most));
    });
    let name = p.map_err(failed)?.name;
    app.log.add(&who.name, Did::RoomSet, &s.most.map_or(format!("most=none who={name}"), |most| about(most, &name)));
    yes()
}
