//! "My transfers": what was sent and asked for, and what came in. What each line says is decided by the functions at the
//! top; under a line opens the way to keep it longer, and `Changing` is the label again, for what is there already.

use crate::app::{Route, Screen, Shared, View};
use crate::download::{card, count, name};
use crate::lang::Words;
use crate::net::{self, No};
use crate::terms::{Form, Had, Kind};
use crate::theme::*;
use crate::widgets::*;
use transflop_shared::api::{Change, Config, FileShown, Id, Longer, Me, MoreRoom, MyTransfer, PublishDraft, UploadDraft, Terms, What, Who, Wish, MOST_ROOM};
use transflop_shared::Keep;
use egui::{Stroke, Ui};
use std::rc::Rc;

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

// ---------------------------------------------------------------------------------------------------------------
// What is said about a transfer.

/// How long there still is. A little less than a whole day or hour counts as one: what was just sent for 3 days has
/// 3 days left, not 2.
fn time_left(w: &Words, left: u64) -> String {
    let many = |n: u64, one: &'static str, more: &'static str| if n == 1 { w.t(one).to_string() } else { w.with(more, &[&n.to_string()]) };
    match left {
        0 => w.t("screens.ended").into(),
        1..60 => w.t("screens.soon").into(),
        _ if left + 300 >= DAY => many(((left + 2 * HOUR) / DAY).max(1), "screens.dayLeft", "screens.daysLeft"),
        _ if left + 60 >= HOUR => many(((left + 300) / HOUR).max(1), "screens.hourLeft", "screens.hoursLeft"),
        _ => many(left / 60, "screens.minuteLeft", "screens.minutesLeft"),
    }
}

/// How much of its time is left, from 0 to 1, and whether that is little.
fn life(t: &MyTransfer, now: u64) -> (f32, bool) {
    let left = t.expires.saturating_sub(now);
    let part = left as f32 / t.expires.saturating_sub(t.created).max(1) as f32;
    (part.min(1.0), part <= 0.25 && left < 2 * DAY)
}

/// "Today 14:52", "Yesterday 16:20", else with the day.
fn moment(w: &Words, at: u64, now: u64) -> String {
    let day = w.day(at);
    if day == w.day(now) {
        w.with("screens.today", &[&w.time(at)])
    } else if day == w.day(now.saturating_sub(DAY)) {
        w.with("screens.yesterday", &[&w.time(at)])
    } else {
        w.when(at)
    }
}

/// Whether a file had its last download: it is no longer on the server.
fn used(limit: Option<u32>, f: &FileShown) -> bool {
    limit.is_some_and(|l| f.downloads >= l)
}

/// Nothing of it can be fetched any more; it only stays to tell that.
fn finished(t: &MyTransfer) -> bool {
    match t.what {
        What::Text => t.opened.is_some(),
        What::Request => false,
        What::Files | What::Received => t.files.iter().all(|f| used(t.terms.limit, f)),
    }
}

/// The files that go at once when this becomes the limit.
fn would_go(t: &MyTransfer, limit: Option<u32>) -> Vec<&FileShown> {
    t.files.iter().filter(|f| !used(t.terms.limit, f) && used(limit, f)).collect()
}

fn called(w: &Words, t: &MyTransfer) -> String {
    let own = name(w, t.what, &t.terms.title, &t.files);
    // (Without a title it is called "Request for files" already.)
    if matches!(t.what, What::Request | What::Received) && !t.terms.title.trim().is_empty() { w.with("screens.requestNamed", &[&own]) } else { own }
}

/// The small words under its name.
fn holds(w: &Words, t: &MyTransfer) -> String {
    let size = w.size(t.files.iter().map(|f| f.size).sum());
    match t.what {
        What::Text => w.t("screens.textOnceSmall").into(),
        What::Request => w.t("screens.aRequest").into(),
        What::Files => format!("{}, {size}", count(w, t.files.len())),
        What::Received if t.files.len() == 1 => w.with("screens.receivedOne", &[&size]),
        What::Received => w.with("screens.received", &[&t.files.len().to_string(), &size]),
    }
}

#[derive(Debug, PartialEq)]
struct Status {
    main: String,
    small: String,
    /// What an admin said about keeping it longer.
    also: Option<String>,
}

/// Whether it was opened and what was fetched. `answers`: how many times something came in through this request.
fn status(w: &Words, t: &MyTransfer, answers: usize, now: u64) -> Status {
    let when = |at: Option<u64>| at.map(|at| moment(w, at, now)).unwrap_or_default();
    let closed = || match &t.terms.who {
        _ if t.has_password => w.t("screens.withPassword").to_string(),
        Who::Anyone => w.t("screens.whoAnyone").into(),
        Who::SignedIn => w.t("screens.whoSignedIn").into(),
        Who::Named(all) if all.len() == 1 => w.with("screens.onlyOne", &[all[0].words()]),
        Who::Named(all) => w.with("screens.onlyNamed", &[&all.len().to_string()]),
    };
    let last = t.files.iter().filter_map(|f| f.last_download).max();
    let fetched = t.files.iter().filter(|f| f.downloads > 0).count();
    let gone = t.files.iter().filter(|f| used(t.terms.limit, f)).count();
    let (mut main, mut small) = match t.what {
        What::Text if t.opened.is_some() => (w.t("screens.wasRead").to_string(), when(t.opened)),
        What::Text => (w.t("screens.notRead").into(), closed()),
        What::Request => {
            let main = match answers {
                0 => w.t("screens.noAnswers").to_string(),
                1 => w.t("screens.oneAnswer").into(),
                n => w.with("screens.answers", &[&n.to_string()]),
            };
            let small = if t.opened.is_some() { w.with("screens.linkOpened", &[&when(t.opened)]) } else { w.t("screens.linkNotOpened").into() };
            (main, small)
        }
        What::Received => {
            let main = match t.sender.as_deref().filter(|s| !s.is_empty()) {
                Some(who) => w.with("screens.from", &[who]),
                None => w.t("screens.newFiles").into(),
            };
            (main, when(Some(t.created)))
        }
        What::Files if finished(t) => (w.t("screens.allGone").into(), when(last)),
        What::Files if fetched > 0 => {
            let main = match (t.files.len(), t.files[0].downloads) {
                (1, 1) => w.t("screens.fetched").to_string(),
                (1, n) => w.with("screens.fetchedMany", &[&n.to_string()]),
                (all, _) => w.with("screens.someFetched", &[&fetched.to_string(), &all.to_string()]),
            };
            (main, when(last))
        }
        What::Files if t.opened.is_some() => (w.t("screens.openedOnly").into(), when(t.opened)),
        What::Files => (w.t("screens.notOpened").into(), closed()),
    };
    if gone > 0 && !finished(t) {
        let words = if gone == 1 { w.t("screens.oneFileGone").to_string() } else { w.with("screens.filesGone", &[&gone.to_string()]) };
        small = format!("{small}. {words}");
    }
    let mut also = None;
    if let Some((keep, wish)) = t.wish.filter(|_| !finished(t)) {
        let keep = w.keep(keep);
        match wish {
            Wish::Waiting => {
                // (Whether it was opened is still to be seen when there is something to see.)
                also = (t.opened.is_some() || fetched > 0).then_some(main);
                (main, small) = (w.t("screens.waiting").into(), w.with("screens.askedFor", &[&keep]));
            }
            Wish::Allowed => also = Some(w.with("screens.allowed", &[&keep])),
            Wish::Refused => also = Some(w.with("screens.refused", &[&keep])),
        }
    }
    Status { main, small, also }
}

/// A time it can get: until when, and whether an admin has to say yes first.
#[derive(Debug, PartialEq, Clone, Copy)]
struct Longest {
    keep: Keep,
    end: u64,
    ask: bool,
}

fn had(t: &MyTransfer, c: &Config) -> Had {
    Had { keep: t.terms.keep, expires: t.expires, latest: t.created + c.keeps.iter().max().copied().unwrap_or(0) }
}

/// What gives it more time than it has, shortest first. (At least an hour more, or it isn't worth a button.)
fn longer(t: &MyTransfer, c: &Config, now: u64) -> Vec<Longest> {
    let had = had(t, c);
    let own = c.keeps.iter().map(|k| Longest { keep: *k, end: had.end(*k, now), ask: false });
    let asked = c.longer.iter().map(|k| Longest { keep: *k, end: now + k, ask: true });
    let mut out: Vec<Longest> = own.chain(asked).filter(|l| l.end >= t.expires + HOUR).collect();
    out.sort_by_key(|l| l.keep);
    // (Two that end at the same moment are one choice.)
    out.dedup_by_key(|l| l.end);
    out
}

/// What the first button of a line does.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Open,
    Longer,
    Change,
    Copy,
    Mail,
    Direct,
    See,
    Stop,
    /// Takes away a line of which nothing is left.
    Clear,
}

fn first(t: &MyTransfer, more_time: bool) -> Act {
    match t.what {
        _ if finished(t) => Act::Clear,
        What::Received => Act::Open,
        _ if matches!(t.wish, Some((_, Wish::Waiting))) || !more_time => Act::Change,
        _ => Act::Longer,
    }
}

/// What is under "More". `mails`: the server sends e-mail.
fn others(t: &MyTransfer, more_time: bool, mails: bool) -> Vec<Act> {
    let all: &[Act] = match t.what {
        _ if finished(t) => &[],
        What::Files => &[Act::Copy, Act::Mail, Act::Direct, Act::See, Act::Change, Act::Longer],
        What::Text => &[Act::Copy, Act::Mail, Act::Direct, Act::Change, Act::Longer],
        What::Request => &[Act::Copy, Act::Mail, Act::Direct, Act::Change, Act::Longer],
        What::Received => &[Act::Longer],
    };
    let first = first(t, more_time);
    all.iter().copied().filter(|a| *a != first && (*a != Act::Longer || more_time) && (*a != Act::Direct || mails)).collect()
}

fn words(a: Act) -> &'static str {
    match a {
        Act::Open => "screens.open",
        Act::Longer => "screens.longer",
        Act::Change => "change",
        Act::Copy => "send.copyLink",
        Act::Mail => "send.mail",
        Act::Direct => "send.mailDirect",
        Act::See => "screens.asRecipient",
        Act::Stop => "screens.stop",
        Act::Clear => "screens.clear",
    }
}

fn route(t: &MyTransfer) -> Route {
    if t.what == What::Request { Route::Answer(t.id.clone()) } else { Route::Link(t.id.clone()) }
}

/// What the server is told when something is changed. `form`: what the label says; it knows nothing of the password
/// there is already.
fn changed(form: Terms, t: &MyTransfer, new: Option<&str>, no_password: bool) -> Terms {
    let password = match new {
        Some(p) => Some(p.to_string()),
        None if no_password && t.has_password => Some(String::new()),
        None => None,
    };
    // (Only of files the label has a limit; of the others it stays as it was.)
    Terms { password, limit: if t.what == What::Files { form.limit } else { t.terms.limit }, ..form }
}

// ---------------------------------------------------------------------------------------------------------------
// The screen.

struct More {
    id: String,
    keep: Option<Keep>,
    reason: String,
}

/// Asking for more storage.
#[derive(Default)]
struct MoreStorage {
    times: Option<u8>,
    /// GB, as filled in.
    own: String,
    reason: String,
}

/// What of someone's storage is what: sent, received, and what isn't finished yet.
fn kinds(all: &[MyTransfer], limit_of: impl Fn(&MyTransfer) -> Option<u32>, used_now: u64) -> [u64; 3] {
    let size = |t: &MyTransfer| t.files.iter().filter(|f| !used(limit_of(t), f)).map(|f| f.size).sum::<u64>();
    let received: u64 = all.iter().filter(|t| t.what == What::Received).map(size).sum();
    let sent: u64 = all.iter().filter(|t| t.what != What::Received).map(size).sum();
    [sent, received, used_now.saturating_sub(sent + received)]
}

struct Changing {
    t: MyTransfer,
    form: Form,
    no_password: bool,
    /// The limit takes files away: the question stands.
    asking: bool,
}

impl Changing {
    fn terms(&self, v: &View) -> Terms {
        changed(self.form.terms(v), &self.t, self.form.password(), self.no_password)
    }

    fn touched(&self, v: &View) -> bool {
        self.terms(v) != Terms { password: None, ..self.t.terms.clone() }
    }
}

#[derive(Default)]
struct State {
    all: Option<Vec<MyTransfer>>,
    drafts: Vec<UploadDraft>,
    checked: u64,
    discarding: Option<String>,
    review: Option<Review>,
    no: Option<No>,
    /// How often the server was asked: only the last answer counts.
    asked: u32,
    busy: bool,
    more: Option<More>,
    changing: Option<Changing>,
    touched: bool,
    stopping: Option<String>,
    room: Option<MoreStorage>,
    /// For which moment the server was asked whether the storage was allowed by itself.
    looked: Option<u64>,
    /// A password that was just set, and for what: the server never says it again.
    password: Option<(String, String)>,
}

struct Review {
    draft: UploadDraft,
    form: Form,
    ask: Shared<crate::send::Ask>,
    ready: Option<transflop_shared::api::Link>,
}

async fn publish(state: Shared<State>, v: View, what: PublishDraft) {
    let result = v.ask::<transflop_shared::api::Link>("/api/publish-draft", &what).await;
    {
        let mut s = state.borrow_mut();
        s.busy = false;
        match result {
            Ok(link) => {
                if let Some(review) = &mut s.review {
                    if review.ask.borrow().below() == crate::terms::Below::Wished {
                        net::spawn(crate::send::ask_longer(v.clone(), review.ask.clone(), link.id.clone()));
                    }
                    review.ready = Some(link);
                }
                s.touched = false;
            }
            Err(no) => {
                if matches!(no, No::Why(transflop_shared::Why::Gone | transflop_shared::Why::Busy)) {
                    s.review = None;
                    s.touched = false;
                }
                v.failed(no);
            }
        }
    }
    v.me_again();
    v.repaint();
    load(state, v).await;
}

pub struct Mine {
    state: Shared<State>,
}

async fn load(state: Shared<State>, v: View) {
    let turn = {
        let mut s = state.borrow_mut();
        s.asked += 1;
        s.asked
    };
    let mut wait = 2000;
    loop {
        let got = v.ask::<transflop_shared::api::Mine>("/api/mine", &()).await;
        {
            let mut s = state.borrow_mut();
            if s.asked != turn {
                return;
            }
            v.repaint();
            match got {
                Ok(m) => {
                    if s.drafts.len() > m.drafts.len() {
                        // A draft may have expired or been published in another tab.
                        v.me_again();
                    }
                    s.checked = net::now();
                    s.drafts = m.drafts;
                    (s.all, s.no) = (Some(m.transfers), None);
                    return;
                }
                Err(no) => s.no = Some(no),
            }
            if s.no != Some(No::Unreachable) {
                return;
            }
        }
        net::pause(wait).await;
        wait = (wait * 2).min(15000);
        if Rc::strong_count(&state) == 1 {
            return;
        }
    }
}

/// Tells the server something about one of them, and looks again. `then`: only when it said yes.
async fn tell<T: serde::Serialize>(state: Shared<State>, v: View, url: &'static str, what: T, said: &'static str, then: impl FnOnce(&mut State)) {
    let got = v.ask::<bool>(url, &what).await;
    {
        let mut s = state.borrow_mut();
        s.busy = false;
        match got {
            Ok(_) => {
                then(&mut s);
                v.toast(v.t(said));
            }
            Err(no) => v.failed(no),
        }
    }
    v.me_again();
    load(state, v).await;
}

impl Mine {
    pub fn new(v: &View) -> Mine {
        let state = Shared::<State>::default();
        net::spawn(load(state.clone(), v.clone()));
        Mine { state }
    }

    #[cfg(test)]
    pub fn with_drafts(drafts: Vec<UploadDraft>) -> Self {
        let state = State { drafts, checked: net::now(), ..State::default() };
        Self { state: Shared::new(state.into()) }
    }

    pub fn reviewing(&self) -> bool {
        self.state.borrow().review.is_some()
    }

    pub fn review_on_send(&self, ui: &mut Ui, v: &View) {
        self.review(ui, v, &mut self.state.borrow_mut(), "screens.backToSend");
    }

    pub fn drafts_on_send(&self, ui: &mut Ui, v: &View, current: Option<&str>) {
        let mut s = self.state.borrow_mut();
        // The upload form above already owns this draft and its unsaved settings.
        s.drafts.retain(|d| Some(d.id.as_str()) != current);
        self.unpublished(ui, v, &mut s);
    }

    fn unpublished(&self, ui: &mut Ui, v: &View, s: &mut State) -> bool {
        let now = net::now();
        let before = s.drafts.len();
        s.drafts.retain(|d| d.delete_at > now && !d.files.is_empty());
        if s.drafts.len() < before {
            v.me_again();
        }
        let Some(next) = s.drafts.iter().map(|d| d.delete_at).min() else {
            s.discarding = None;
            return false;
        };
        ui.add_space(24.0);
        let mut refresh = false;
        sheet(ui, |ui| {
            sheet_head(ui, v.t("screens.drafts"), "", |ui| {
                refresh = link(ui, v.t("screens.refreshDrafts"), FINE).clicked();
            });
            for draft in &s.drafts {
                let Some(first) = draft.files.first() else { continue };
                let bytes = draft.files.iter().map(|f| f.size).sum::<u64>();
                let complete = draft.arrived == bytes;
                let here = v.sending.as_ref() == Some(&draft.id);
                let mut details = format!("{} · {}", count(&v.words, draft.files.len()), v.words.size(bytes));
                if !complete {
                    details = v.words.with("screens.incomplete", &[&v.words.size(draft.arrived), &v.words.size(bytes)]);
                }
                let row = FileRow {
                    tile: Tile::File(&first.name), name: &first.name, small: &details, tone: if complete { Tone::Good } else { Tone::Plain },
                    part: (!complete).then(|| draft.arrived as f32 / bytes.max(1) as f32),
                };
                row.show(ui, |ui| {
                    if (complete || here) && Button::new(v.t("screens.resumeDraft")).small().blue().on(!s.busy).show(ui).clicked() {
                        if here {
                            v.go(Route::Send);
                        } else {
                            s.review = Some(Review { draft: draft.clone(), form: Form::new(v, Kind::Send), ask: Shared::default(), ready: None });
                        }
                    }
                    if !here && Button::new(v.t("screens.delete")).small().danger().on(!s.busy).show(ui).clicked() {
                        s.discarding = Some(draft.id.clone());
                    }
                }, |ui| {
                    fine(ui, v.words.with("screens.draftUntil", &[&v.words.when(draft.delete_at)]));
                });
            }
            sheet_foot(ui, v.t("screens.draftLifetime"));
        });
        if let Some(id) = s.discarding.clone() {
            if let Some(d) = s.drafts.iter().find(|d| d.id == id) {
                let title = name(&v.words, What::Files, "", &d.files);
                let q = Question { title: v.t("screens.deleteTitle"), words: &v.words.with("screens.discardDraft", &[&title]), yes: v.t("screens.delete"), no: v.t("cancel"), danger: true };
                if let Some(yes) = ask_first(ui.ctx(), "discard draft", &q) {
                    if yes {
                        s.busy = true;
                        net::spawn(tell(self.state.clone(), v.clone(), "/api/discard-draft", Id { id }, "screens.discarded", |_| {}));
                    }
                    s.discarding = None;
                }
            } else {
                s.discarding = None;
            }
        }
        let elapsed = now.saturating_sub(s.checked);
        if !s.busy && s.discarding.is_none() && (refresh || elapsed >= 30) {
            s.checked = now;
            net::spawn(load(self.state.clone(), v.clone()));
        }
        ui.ctx().request_repaint_after(std::time::Duration::from_secs((next - now).min(30)));
        true
    }

    fn review(&self, ui: &mut Ui, v: &View, s: &mut State, back_key: &str) {
        let Some(review) = &mut s.review else { return };
        let draft = &review.draft;
        let mut back = false;
        if let Some(l) = &review.ready {
            let terms = review.form.terms(v);
            let title = name(&v.words, What::Files, &terms.title, &draft.files);
            let password = review.form.password();
            let until = v.words.when(l.expires);
            let ready = crate::link::Ready {
                to: Route::Link(l.id.clone()), title: &title, message: &terms.message, password,
                facts: &[(v.t("send.until"), &until), (v.t("screens.contents"), &count(&v.words, draft.files.len()))],
                invite: crate::mail::Invite { what: What::Files, terms: &terms, until: l.expires, has_password: password.is_some() },
            };
            middle(ui, 940.0, |ui| {
                headed(ui, v.t("send.ready"), v.t("send.readyMore"));
                ui.add_space(18.0);
                crate::link::show(ui, v, &ready, |ui| back = Button::new(v.t(back_key)).show(ui).clicked());
            });
        } else {
            let left = |ui: &mut Ui| {
                if !s.busy {
                    back = link(ui, v.t(back_key), USUAL).clicked();
                }
                ui.add_space(12.0);
                headed(ui, v.t("screens.resumeDraft"), v.t("screens.reviewDraft"));
                ui.add_space(16.0);
                sheet(ui, |ui| {
                    sheet_head(ui, &count(&v.words, draft.files.len()), &v.words.size(draft.arrived), |_| {});
                    egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for f in &draft.files {
                            let path = if f.path.is_empty() { f.name.clone() } else { format!("{}/{}", f.path, f.name) };
                            let row = FileRow { tile: Tile::File(&f.name), name: &path, small: &v.words.size(f.size), tone: Tone::Good, part: None };
                            row.show(ui, |_| {}, |_| {});
                        }
                    });
                    sheet_foot(ui, &v.words.with("screens.draftUntil", &[&v.words.when(draft.delete_at)]));
                });
            };
            let expired = draft.delete_at <= net::now();
            let action = crate::terms::Label { go: v.t("send.createLink"), on: !s.busy && !expired, hint: if expired { v.t("screens.ended") } else { "" } };
            let (_, go) = two(ui, left, |ui| ui.add_enabled_ui(!s.busy, |ui| crate::send::sharing(ui, v, &mut review.form, &mut review.ask.borrow_mut(), action)).inner);
            s.touched = review.form.typed() || review.form.password().is_some();
            if go {
                s.busy = true;
                let what = PublishDraft { id: draft.id.clone(), keys: draft.files.iter().map(|f| f.key.clone()).collect(), terms: review.form.terms(v) };
                net::spawn(publish(self.state.clone(), v.clone(), what));
            }
            if !expired {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(draft.delete_at.saturating_sub(net::now())));
            }
        }
        if back {
            s.review = None;
            s.touched = false;
            net::spawn(load(self.state.clone(), v.clone()));
        }
    }

    fn line(ui: &mut Ui, v: &View, t: &MyTransfer, answers: usize, now: u64, wide: f32, on: bool) -> Option<Act> {
        let w = &v.words;
        let said = status(w, t, answers, now);
        let done = finished(t);
        let more_time = !longer(t, &v.config, now).is_empty();
        let mut act = None;
        let mut buttons = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            let main = first(t, more_time);
            if Button::new(v.t(words(main))).small().on(on).show(ui).clicked() {
                act = Some(main);
            }
            if done {
                return;
            }
            if Button::new(v.t("screens.stop")).small().danger().on(on).show(ui).clicked() {
                act = Some(Act::Stop);
            }
            let r = Button::new(v.t("screens.more")).small().on(on).show(ui);
            menu(&r, 260.0, |ui| {
                for a in others(t, more_time, crate::mail::there(v)) {
                    if menu_item(ui, v.t(words(a))) {
                        act = Some(a);
                    }
                }
            });
        };
        let title = called(w, t);
        let holds = holds(w, t);
        let (part, low) = if done { (0.0, false) } else { life(t, now) };
        let left = if done { v.t("screens.done").to_string() } else { time_left(w, t.expires.saturating_sub(now)) };
        let mut cell = |ui: &mut Ui, n: usize| match n {
            0 => {
                strong(ui, &title);
                fine(ui, &holds);
            }
            1 => {
                usual(ui, &said.main);
                if !said.small.is_empty() {
                    fine(ui, &said.small);
                }
                if let Some(also) = &said.also {
                    fine(ui, also);
                }
            }
            2 => {
                fine(ui, &left).on_hover_text(w.with("screens.availableUntil", &[&w.when(t.expires)]));
                ui.add_space(6.0);
                bar(ui, part, low);
            }
            _ if phone(ui) => row(ui, 6.0, &mut buttons),
            _ => {
                sides(ui, 0.0, |_| {}, &mut buttons);
            }
        };
        if phone(ui) {
            for n in 0..4 {
                if n > 0 {
                    ui.add_space(8.0);
                }
                cell(ui, n);
            }
        } else {
            columns(ui, 18.0, &[Col::Part(1.5), Col::Part(1.1), Col::Part(1.0), Col::Wide(wide)], cell);
        }
        act
    }

    /// Under a line: how much longer, and what an admin has to know. Some(true): do it.
    fn more(ui: &mut Ui, v: &View, t: &MyTransfer, m: &mut More, now: u64, busy: bool) -> Option<(bool, Longest)> {
        let all = longer(t, &v.config, now);
        // (The longest that can be had without asking, else the first to ask for.)
        let usual_one = all.iter().rev().find(|l| !l.ask).or(all.first()).copied()?;
        let mut out = None;
        egui::Frame::new().fill(pal().ground).stroke(Stroke::new(1.0, pal().line)).corner_radius(ROUND_SMALL).inner_margin(14).show(ui, |ui| {
            ui.set_width(ui.available_width());
            strong(ui, v.t("screens.longerTitle"));
            if let Some((keep, Wish::Waiting)) = t.wish {
                fine(ui, v.words.with("screens.untilDecided", &[&v.words.keep(keep), &v.words.when(t.expires)]));
            }
            ui.add_space(10.0);
            let mut keep = m.keep.filter(|k| all.iter().any(|l| l.keep == *k)).unwrap_or(usual_one.keep);
            let [free, asks] = [false, true].map(|ask| all.iter().filter(|l| l.ask == ask).map(|l| l.keep).collect::<Vec<_>>());
            if crate::terms::by_approval(ui, v, &mut keep, &free, &asks) {
                m.keep = Some(keep);
            }
            let chosen = all.iter().find(|l| l.keep == keep).copied().unwrap_or(usual_one);
            ui.add_space(8.0);
            let end = v.words.when(chosen.end);
            fine(ui, v.words.with(if chosen.ask { "screens.longerAsk" } else { "screens.longerOwn" }, &[&end]));
            if chosen.ask {
                ui.add_space(8.0);
                Field::new("reason").hint(v.t("screens.reason")).show(ui, &mut m.reason);
            }
            ui.add_space(12.0);
            row(ui, 10.0, |ui| {
                if Button::new(v.t(if chosen.ask { "screens.askAdmin" } else { "screens.keepLonger" })).small().blue().on(!busy).show(ui).clicked() {
                    out = Some((true, chosen));
                }
                if Button::new(v.t("cancel")).small().show(ui).clicked() {
                    out = Some((false, chosen));
                }
            });
        });
        out
    }

    fn list(&self, ui: &mut Ui, v: &View, s: &mut State) {
        let State { all, more, busy, .. } = &mut *s;
        let all = all.as_deref().unwrap_or_default();
        let now = net::now();
        let shown = [Act::Open, Act::Longer, Act::Change, Act::Clear].map(|a| v.t(words(a)));
        let letters = |ui: &Ui, words: &str| ui.painter().layout_no_wrap(words.into(), font(FINE), pal().ink).size().x + 24.0;
        let widest = shown.iter().map(|w| letters(ui, w)).fold(0.0, f32::max);
        // (As wide on every line, so the columns are straight. 12 between the buttons, and the 10 `sides` keeps free.)
        let wide = (widest + letters(ui, v.t("screens.stop")) + letters(ui, v.t("screens.more")) + 24.0).ceil();
        let mut act = None;
        let mut give = None;
        sheet(ui, |ui| {
            for (n, t) in all.iter().enumerate() {
                if n > 0 {
                    part_line(ui);
                }
                let answers = all.iter().filter(|a| a.what == What::Received && a.request.as_deref() == Some(&t.id)).count();
                ui.push_id(&t.id, |ui| {
                    pad(ui, if phone(ui) { 14.0 } else { 20.0 }, 16.0, |ui| {
                        if let Some(a) = Self::line(ui, v, t, answers, now, wide, !*busy) {
                            act = Some((t, a));
                        }
                        if let Some(m) = more.as_mut().filter(|m| m.id == t.id) {
                            ui.add_space(14.0);
                            if let Some(got) = Self::more(ui, v, t, m, now, *busy) {
                                give = Some((t, got));
                            }
                        }
                    });
                });
            }
        });
        if let Some((t, (yes, chosen))) = give {
            let (id, reason) = (t.id.clone(), more.take().map(|m| m.reason.trim().to_string()).unwrap_or_default());
            if yes {
                *busy = true;
                let (state, v) = (self.state.clone(), v.clone());
                if chosen.ask {
                    net::spawn(tell(state, v, "/api/longer", Longer { id, keep: chosen.keep, reason }, "screens.askedAdmin", |_| {}));
                } else {
                    let terms = Terms { keep: chosen.keep, password: None, ..t.terms.clone() };
                    net::spawn(tell(state, v, "/api/change", Change { id, terms }, "screens.keptLonger", |_| {}));
                }
            }
            return;
        }
        let Some((t, act)) = act else { return };
        match act {
            Act::Open | Act::See => v.go(route(t)),
            Act::Copy => v.copy(v.url(&route(t))),
            Act::Mail => {
                let i = crate::mail::Invite { what: t.what, terms: &t.terms, until: t.expires, has_password: t.has_password };
                net::go(&crate::mail::local(v, &v.url(&route(t)), &i));
            }
            Act::Direct => crate::mail::open(v, &t.id, &crate::mail::addresses(&t.terms), t.has_password),
            Act::Stop => s.stopping = Some(t.id.clone()),
            Act::Longer => *more = if more.as_ref().is_some_and(|m| m.id == t.id) { None } else { Some(More { id: t.id.clone(), keep: None, reason: String::new() }) },
            Act::Clear => {
                *busy = true;
                net::spawn(tell(self.state.clone(), v.clone(), "/api/stop", Id { id: t.id.clone() }, "screens.cleared", |_| {}));
            }
            Act::Change => {
                let kind = match t.what {
                    What::Text => Kind::Text,
                    What::Request => Kind::Ask,
                    What::Files | What::Received => Kind::Send,
                };
                let mut form = Form::of(v, kind, &t.terms);
                form.had = Some(had(t, &v.config));
                let t = t.clone();
                s.changing = Some(Changing { t, form, no_password: false, asking: false });
            }
        }
    }

    /// One of them with its label, to change it.
    fn change(&self, ui: &mut Ui, v: &View, s: &mut State) {
        let State { changing, busy, touched, .. } = &mut *s;
        let Some(c) = changing else { return };
        let w = &v.words;
        let mut back = false;
        let t = &c.t;
        let no_password = &mut c.no_password;
        let new_password = c.form.password().is_some();
        let left = |ui: &mut Ui| {
            back = link(ui, v.t("screens.backToMine"), USUAL).clicked();
            ui.add_space(12.0);
            headed(ui, called(w, t).as_ref(), v.t("screens.changeLead"));
            ui.add_space(16.0);
            sheet(ui, |ui| {
                pad(ui, 20.0, 18.0, |ui| {
                    fine(ui, v.t("screens.link"));
                    let url = v.url(&route(t));
                    let short = url.split_once("://").map_or(url.as_str(), |(_, rest)| rest);
                    text(ui, short, bold(USUAL), pal().deep);
                    ui.add_space(8.0);
                    if Button::new(v.t("send.copyLink")).small().show(ui).clicked() {
                        v.copy(url.as_str());
                    }
                });
                part(ui, 20.0, 18.0, |ui| {
                    let said = status(w, t, 0, net::now());
                    let until = w.when(t.expires);
                    let what = holds(w, t);
                    // (How many times something came in is on the list.)
                    let opened = if t.what == What::Request { &said.small } else { &said.main };
                    columns(ui, 18.0, &[Col::Part(1.0), Col::Part(1.0)], |ui, n| {
                        fine(ui, if n == 0 { v.t("screens.contents") } else { v.t("screens.untilFact") });
                        strong(ui, if n == 0 { &what } else { &until });
                        if n == 0 {
                            fine(ui, opened);
                        }
                    });
                });
                if t.has_password {
                    part(ui, 20.0, 18.0, |ui| {
                        let words = match (new_password, *no_password) {
                            (true, _) => "screens.passwordNew",
                            (_, true) => "screens.passwordGoes",
                            _ => "screens.passwordStays",
                        };
                        let needed = v.config.password_required && t.what != What::Request;
                        sides(ui, 200.0, |ui| usual(ui, v.t(words)), |ui| {
                            if !new_password && !needed && Button::new(v.t(if *no_password { "screens.keepPassword" } else { "screens.dropPassword" })).small().show(ui).clicked() {
                                *no_password = !*no_password;
                            }
                        });
                    });
                }
            });
        };
        let form = &mut c.form;
        let right = |ui: &mut Ui| form.show(ui, v, crate::terms::Label { go: v.t("save"), on: !*busy, hint: "" }, |_, _, _| {});
        let ((), mut go) = two(ui, left, right);
        *touched = c.touched(v);
        let terms = c.terms(v);
        let goes = would_go(&c.t, terms.limit);
        if go && !goes.is_empty() {
            (go, c.asking) = (false, true);
        }
        if c.asking {
            let names: Vec<String> = goes.iter().take(5).map(|f| format!("\"{}\"", f.name)).collect();
            let names = names.join(", ") + if goes.len() > 5 { ", …" } else { "" };
            let q = Question { title: v.t("screens.limitTitle"), words: &w.with("screens.limitWarning", &[&names]), yes: v.t("screens.limitYes"), no: v.t("cancel"), danger: true };
            if let Some(yes) = ask_first(ui.ctx(), "limit", &q) {
                (go, c.asking) = (yes, false);
            }
        }
        if go {
            *busy = true;
            let new = c.form.password().map(|p| (called(w, &c.t), p.to_string()));
            let what = Change { id: c.t.id.clone(), terms };
            net::spawn(tell(self.state.clone(), v.clone(), "/api/change", what, "saved", move |s| {
                (s.changing, s.touched) = (None, false);
                if new.is_some() {
                    s.password = new;
                }
            }));
        } else if back {
            (s.changing, s.touched) = (None, false);
        }
    }

    fn stop(&self, ui: &Ui, v: &View, s: &mut State) {
        let Some(id) = &s.stopping else { return };
        let Some(t) = s.all.iter().flatten().find(|t| t.id == *id) else {
            s.stopping = None;
            return;
        };
        let words = match t.what {
            What::Request => "screens.stopRequest",
            What::Received => "screens.stopReceived",
            What::Files | What::Text => "screens.stopWarning",
        };
        let yes = v.t(if t.what == What::Received { "screens.delete" } else { "screens.stopYes" });
        let q = Question { title: v.t(if t.what == What::Received { "screens.deleteTitle" } else { "screens.stopTitle" }), words: &v.words.with(words, &[&called(&v.words, t)]), yes, no: v.t("cancel"), danger: true };
        let answer = ask_first(ui.ctx(), "stop", &q);
        if answer == Some(true) {
            s.busy = true;
            net::spawn(tell(self.state.clone(), v.clone(), "/api/stop", Id { id: id.clone() }, "screens.stopped", |_| {}));
        }
        if answer.is_some() {
            s.stopping = None;
        }
    }
}

/// The bytes of a whole number of GB that someone filled in, when it is more than they have.
fn own_room(gb: &str, has: u64) -> Option<u64> {
    gb.trim().parse::<u64>().ok()?.checked_mul(1 << 30).filter(|n| *n > has && *n <= MOST_ROOM)
}

impl Mine {
    /// How much of their storage is used, by what, and asking for more.
    fn storage(&self, ui: &mut Ui, v: &View, s: &mut State, me: &Me) {
        let w = &v.words;
        let [sent, received, rest] = kinds(s.all.as_deref().unwrap_or_default(), |t| t.terms.limit, me.used);
        let parts = [("screens.roomSent", sent, pal().sky), ("screens.roomReceived", received, pal().violet), ("screens.roomRest", rest, pal().grey)];
        let shown: Vec<_> = parts.into_iter().filter(|(_, n, color)| *n > 0 || *color == pal().sky).collect();
        let share = me.most.map(|most| me.used as f64 / most.max(1) as f64);
        let state = &self.state;
        let mut close = false;
        sheet(ui, |ui| {
            let small = phone(ui);
            pad(ui, if small { 16.0 } else { 24.0 }, 16.0, |ui| {
                let ring = |ui: &mut Ui| {
                    let all: Vec<_> = shown.iter().map(|(what, n, color)| (format!("{}: {}", v.t(what), w.size(*n)), *n as f64, *color)).collect();
                    let (big, small) = match share {
                        // (A little is not nothing, and nearly full is not full.)
                        Some(p) if p > 0.0 && p < 0.01 => ("<1%".to_string(), v.t("screens.roomUsed").to_string()),
                        Some(p) => (format!("{}%", (p * 100.0).floor()), v.t("screens.roomUsed").into()),
                        None => (w.size(me.used), v.t("screens.roomUsed").into()),
                    };
                    donut(ui, 116.0, me.most.unwrap_or(0) as f64, &all, &big, &small);
                };
                let words = |ui: &mut Ui| {
                    let much = match me.most {
                        Some(most) => w.with("screens.roomOf", &[&w.size(me.used), &w.size(most)]),
                        None => w.with("screens.roomNoLimit", &[&w.size(me.used)]),
                    };
                    sides(ui, 170.0, |ui| heading(ui, v.t("screens.roomTitle")), |ui| fine(ui, much));
                    ui.add_space(4.0);
                    for (what, n, color) in &shown {
                        legend(ui, *color, v.t(what), &w.size(*n));
                    }
                    if let Some(most) = me.most {
                        legend(ui, pal().track, v.t("screens.roomFree"), &w.size(most.saturating_sub(me.used)));
                    }
                };
                let mut ask = |ui: &mut Ui| {
                    if let Some(a) = &me.room.asked {
                        let size = w.size(a.most);
                        match a.state {
                            // (That some are approved by themselves is only for admins to know.)
                            Wish::Waiting => {
                                strong(ui, w.with("screens.roomAsked", &[&size]));
                                fine(ui, v.t("screens.roomWaits"));
                            }
                            Wish::Allowed => drop(fine(ui, w.with("screens.roomAllowed", &[&size]))),
                            Wish::Refused => drop(fine(ui, w.with("screens.roomRefused", &[&size]))),
                        }
                        ui.add_space(12.0);
                    }
                    let waiting = me.room.asked.is_some_and(|a| a.state == Wish::Waiting);
                    if me.room.own && !waiting {
                        if me.room.asked.is_none() {
                            fine(ui, v.t("screens.roomMore"));
                            ui.add_space(12.0);
                        }
                        if Button::new(v.t("screens.roomAsk")).on(!s.busy).show(ui).clicked() {
                            s.room = if s.room.is_some() { None } else { Some(MoreStorage::default()) };
                        }
                    }
                };
                if small {
                    ui.vertical_centered(ring);
                    ui.add_space(16.0);
                    words(ui);
                    ui.add_space(16.0);
                    ask(ui);
                } else {
                    let mut all = (Some(ring), Some(words), Some(ask));
                    columns(ui, 28.0, &[Col::Wide(116.0), Col::Part(1.0), Col::Part(0.9)], |ui, n| match n {
                        0 => all.0.take().into_iter().for_each(|f| f(ui)),
                        1 => all.1.take().into_iter().for_each(|f| f(ui)),
                        _ => all.2.take().into_iter().for_each(|mut f| f(ui)),
                    });
                }
            });
            let Some(r) = s.room.as_mut().filter(|_| me.room.own) else { return };
            part(ui, if small { 16.0 } else { 24.0 }, 18.0, |ui| {
                let mut times = r.times.filter(|t| *t == 0 || me.room.offers.iter().any(|o| o.times == *t)).unwrap_or(me.room.offers.first().map_or(0, |o| o.times));
                let mut said: Vec<(u8, String)> = me.room.offers.iter().map(|o| (o.times, w.with("screens.roomTimes", &[&w.size(o.most), &o.times.to_string()]))).collect();
                said.push((0, v.t("screens.roomOther").into()));
                // (Also for the one that is approved by itself after a while: that is only for admins to know.)
                let cards: Vec<(u8, &str, &str)> = said.iter().map(|(t, a)| (*t, a.as_str(), v.t("screens.roomByAdmin"))).collect();
                strong(ui, v.t("screens.roomHowMuch"));
                ui.add_space(10.0);
                if options(ui, &mut times, &cards) {
                    r.times = Some(times);
                }
                ui.add_space(12.0);
                let has = me.most.unwrap_or(0);
                let most = own_room(&r.own, has).filter(|_| times == 0);
                if times == 0 {
                    let field = Field::new("how many GB").hint("GB").most(6).wrong(!r.own.trim().is_empty() && most.is_none());
                    // (Next to its words, not at the far end of a wide page.)
                    ui.scope(|ui| {
                        ui.set_max_width(ui.available_width().min(400.0));
                        short_field(ui, v.t("screens.roomOwn"), &w.with("screens.roomOver", &[&w.size(has)]), field, &mut r.own);
                    });
                    ui.add_space(12.0);
                }
                Field::new("why more room").hint(v.t("screens.roomWhy")).show(ui, &mut r.reason);
                ui.add_space(14.0);
                row(ui, 10.0, |ui| {
                    if Button::new(v.t("screens.roomSend")).small().blue().on(!s.busy && (times != 0 || most.is_some())).show(ui).clicked() {
                        s.busy = true;
                        let what = MoreRoom { times, most, reason: r.reason.trim().into() };
                        net::spawn(tell(state.clone(), v.clone(), "/api/more-room", what, "screens.roomSentOff", |s| s.room = None));
                    }
                    close = Button::new(v.t("cancel")).small().show(ui).clicked();
                });
            });
        });
        if close {
            s.room = None;
        }
        // (Once its moment has come the server is asked how it is.)
        let Some(at) = me.room.asked.and_then(|a| a.by_itself) else { return };
        let now = net::now();
        if now > at && s.looked != Some(at) {
            s.looked = Some(at);
            v.me_again();
        } else if now <= at {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(at - now + 2));
        }
    }
}

impl Screen for Mine {
    fn show(&mut self, ui: &mut Ui, v: &View) {
        let mut guard = self.state.borrow_mut();
        let s = &mut *guard;
        if s.review.is_some() {
            return self.review(ui, v, s, "screens.backToMine");
        }
        if s.changing.is_some() {
            return self.change(ui, v, s);
        }
        headed(ui, v.t("tabMine"), v.t("screens.mineLead"));
        ui.add_space(16.0);
        if let Some((what, password)) = s.password.clone() {
            let words = |ui: &mut Ui| {
                fine(ui, v.words.with("screens.newPasswordOf", &[&what]));
                text(ui, &password, mono(USUAL), pal().ink);
            };
            let (_, away) = notice(ui, Tone::Plain, words, |ui| {
                if Button::new(v.t("screens.copyPassword")).small().show(ui).clicked() {
                    v.copy(password.as_str());
                }
                cross(ui, v.t("close")).clicked()
            });
            if away {
                s.password = None;
            }
            ui.add_space(20.0);
        }
        if let Some(no) = s.no {
            wrong(ui, v.said(no));
            ui.add_space(20.0);
        }
        let storage = v.me.as_ref().filter(|_| s.all.is_some());
        if let Some(me) = storage {
            self.storage(ui, v, s, me);
        }
        if self.unpublished(ui, v, s) || storage.is_some() {
            ui.add_space(24.0);
        }
        match &s.all {
            Some(all) if all.is_empty() && !s.drafts.is_empty() => {}
            None => {}
            Some(all) if all.is_empty() => {
                let to = card(ui, v.t("screens.emptyTitle"), v.t("screens.emptyMore"), |ui| {
                    let send = Button::new(v.t("tabSend")).blue().show(ui).clicked();
                    let ask = Button::new(v.t("tabAsk")).show(ui).clicked();
                    if send { Some(Route::Send) } else { ask.then_some(Route::Ask) }
                });
                if let Some(to) = to {
                    v.go(to);
                }
            }
            Some(_) => self.list(ui, v, s),
        }
        self.stop(ui, v, s);
        // (Only what is drawn: the time that is left. The server is asked again when the page comes back into view.)
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(60));
    }

    fn unsaved(&self) -> bool {
        let s = self.state.borrow();
        s.touched || s.room.as_ref().is_some_and(|r| !r.reason.trim().is_empty()) || s.more.as_ref().is_some_and(|m| !m.reason.trim().is_empty())
    }

    fn again(&mut self, v: &View) {
        net::spawn(load(self.state.clone(), v.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{config, painted};
    use crate::lang::Lang;

    const NOW: u64 = 1_798_119_600;

    fn file(name: &str, downloads: u32) -> FileShown {
        FileShown { key: name.into(), name: name.into(), path: String::new(), size: 1 << 20, kind: String::new(), comment: String::new(), downloads, last_download: (downloads > 0).then_some(NOW - 60) }
    }

    /// Sent a day ago, for three.
    fn sent(what: What, limit: Option<u32>, downloads: &[u32]) -> MyTransfer {
        let terms = Terms { title: "Tekeningen".into(), message: String::new(), keep: 3 * DAY, limit, who: Who::Anyone, password: None };
        let files = downloads.iter().enumerate().map(|(n, d)| file(&format!("{n}.pdf"), *d)).collect();
        MyTransfer { id: "k7".into(), what, terms, has_password: false, created: NOW - DAY, expires: NOW + 2 * DAY, files, opened: None, wish: None, request: None, sender: None }
    }

    #[test]
    fn time_left_around_its_edges() {
        let (nl, en) = (Words::new(Lang::Nl), Words::new(Lang::En));
        let all = [
            (0, "Verlopen"),
            (1, "Nog minder dan een minuut"),
            (59, "Nog minder dan een minuut"),
            (60, "Nog 1 minuut"),
            (120, "Nog 2 minuten"),
            (HOUR - 61, "Nog 58 minuten"),
            (HOUR - 60, "Nog 1 uur"),
            (HOUR, "Nog 1 uur"),
            (2 * HOUR - 301, "Nog 1 uur"),
            (2 * HOUR - 300, "Nog 2 uur"),
            (DAY - 301, "Nog 23 uur"),
            (DAY - 300, "Nog 1 dag"),
            (DAY, "Nog 1 dag"),
            (2 * DAY - 2 * HOUR - 1, "Nog 1 dag"),
            (2 * DAY - 2 * HOUR, "Nog 2 dagen"),
            (3 * DAY - 1, "Nog 3 dagen"),
            (91 * DAY, "Nog 91 dagen"),
        ];
        for (left, said) in all {
            assert_eq!(time_left(&nl, left), said, "{left}");
        }
        assert_eq!([DAY, 5 * HOUR, 90].map(|l| time_left(&en, l)), ["1 day left", "5 hours left", "1 minute left"]);
    }

    #[test]
    fn how_much_is_left_of_its_time() {
        let mut t = sent(What::Files, None, &[0]);
        let (part, low) = life(&t, NOW);
        assert!((part - 2.0 / 3.0).abs() < 0.001 && !low);
        assert!(life(&t, NOW + 2 * DAY - 5 * HOUR).1);
        assert_eq!(life(&t, NOW + 9 * DAY), (0.0, true));
        t.expires = NOW + 20 * DAY;
        t.created = NOW - 70 * DAY;
        assert!(!life(&t, NOW).1, "weeks are not nearly gone");
        // (The clock of this computer is behind that of the server.)
        assert_eq!(life(&t, NOW - 80 * DAY).0, 1.0);
    }

    #[test]
    fn what_happened_to_it() {
        let w = Words::new(Lang::Nl);
        let said = |t: &MyTransfer| status(&w, t, 0, NOW).main;
        let mut t = sent(What::Files, None, &[0, 0]);
        assert_eq!(status(&w, &t, 0, NOW), Status { main: "Nog niet geopend".into(), small: "Iedereen met de link".into(), also: None });
        t.has_password = true;
        assert_eq!(status(&w, &t, 0, NOW).small, "Met wachtwoord");
        t.opened = Some(NOW - 60);
        assert_eq!(said(&t), "Geopend, nog niets gedownload");
        assert_eq!(said(&sent(What::Files, None, &[3, 0])), "1 van 2 bestanden gedownload");
        assert_eq!(said(&sent(What::Files, None, &[1])), "Gedownload");
        assert_eq!(said(&sent(What::Files, None, &[3])), "3 keer gedownload");
        let some = status(&w, &sent(What::Files, Some(1), &[1, 0]), 0, NOW);
        assert!(some.main == "1 van 2 bestanden gedownload" && some.small.ends_with(". 1 bestand is al verwijderd"), "{some:?}");
        assert_eq!(said(&sent(What::Files, Some(1), &[1, 1])), "Alles gedownload en verwijderd");

        let mut t = sent(What::Text, Some(1), &[]);
        assert_eq!((said(&t).as_str(), finished(&t)), ("Nog niet gelezen", false));
        t.opened = Some(NOW);
        assert_eq!((said(&t).as_str(), finished(&t)), ("Gelezen en verwijderd", true));

        let t = sent(What::Request, None, &[]);
        assert_eq!([0, 1, 3].map(|n| status(&w, &t, n, NOW).main), ["Nog niets ontvangen", "1 keer bestanden ontvangen", "3 keer bestanden ontvangen"]);
        let mut t = sent(What::Received, None, &[0]);
        assert_eq!(said(&t), "Nieuwe bestanden via uw link");
        t.sender = Some("Noor Bakker".into());
        assert_eq!((said(&t).as_str(), called(&w, &t).as_str(), holds(&w, &t).as_str()), ("Van Noor Bakker", "Verzoek: Tekeningen", "1 bestand ontvangen, 1 MB"));
    }

    #[test]
    fn what_an_admin_said() {
        let w = Words::new(Lang::Nl);
        let mut t = sent(What::Files, None, &[0]);
        t.wish = Some((28 * DAY, Wish::Waiting));
        assert_eq!(status(&w, &t, 0, NOW), Status { main: "Wacht op goedkeuring".into(), small: "4 weken aangevraagd".into(), also: None });
        t.opened = Some(NOW);
        assert_eq!(status(&w, &t, 0, NOW).also.as_deref(), Some("Geopend, nog niets gedownload"));
        t.wish = Some((28 * DAY, Wish::Refused));
        let s = status(&w, &t, 0, NOW);
        assert_eq!((s.main.as_str(), s.also.as_deref()), ("Geopend, nog niets gedownload", Some("4 weken afgewezen door een beheerder")));
        t.wish = Some((28 * DAY, Wish::Allowed));
        assert_eq!(status(&w, &t, 0, NOW).also.as_deref(), Some("4 weken goedgekeurd door een beheerder"));
    }

    #[test]
    fn what_can_be_done_with_it() {
        let mut t = sent(What::Files, None, &[0]);
        assert_eq!((first(&t, true), first(&t, false)), (Act::Longer, Act::Change));
        assert_eq!(others(&t, true, false), [Act::Copy, Act::Mail, Act::See, Act::Change]);
        assert_eq!(others(&t, true, true), [Act::Copy, Act::Mail, Act::Direct, Act::See, Act::Change]);
        t.wish = Some((28 * DAY, Wish::Waiting));
        assert_eq!((first(&t, true), others(&t, true, false)), (Act::Change, vec![Act::Copy, Act::Mail, Act::See, Act::Longer]));
        assert_eq!(first(&sent(What::Received, None, &[0]), true), Act::Open);
        let over = sent(What::Files, Some(1), &[1]);
        assert_eq!((first(&over, true), others(&over, true, true)), (Act::Clear, vec![]));
        // A text can't be looked at by its sender without being gone.
        assert!(!others(&sent(What::Text, Some(1), &[]), true, true).contains(&Act::See));
        assert_eq!(route(&sent(What::Request, None, &[])), Route::Answer("k7".into()));
    }

    /// Only what really gives more time, with the end the server gives it.
    #[test]
    fn how_much_longer_it_can_be() {
        let c = config();
        let mut t = sent(What::Files, None, &[0]);
        let all = longer(&t, &c, NOW);
        // (A week counts from when it was sent, a day ago; what an admin allows counts from now.)
        assert_eq!(all[0], Longest { keep: 7 * DAY, end: NOW + 6 * DAY, ask: false });
        assert!(all.len() == 4 && all[1..].iter().all(|l| l.ask));
        t.terms.keep = 7 * DAY;
        t.expires = t.created + 7 * DAY;
        assert!(longer(&t, &c, NOW).iter().all(|l| l.ask), "it has the longest already");
        t.expires = NOW + 90 * DAY;
        assert!(longer(&t, &c, NOW).is_empty());
        // Its own time again changes nothing.
        let had = Had { keep: DAY, expires: NOW + HOUR, latest: NOW + 6 * DAY };
        assert_eq!([DAY, HOUR, 7 * DAY].map(|k| had.end(k, NOW)), [NOW + HOUR, NOW + HOUR, NOW + 6 * DAY]);
    }

    #[test]
    fn what_the_storage_is_made_of() {
        const MB: u64 = 1 << 20;
        let all = [sent(What::Files, Some(1), &[0, 1]), sent(What::Received, None, &[0, 3])];
        assert_eq!(kinds(&all, |t| t.terms.limit, 5 * MB), [MB, 2 * MB, 2 * MB], "what is gone takes nothing");
        assert_eq!(kinds(&all, |t| t.terms.limit, 0)[2], 0);
    }

    #[test]
    fn more_storage_can_be_asked_for() {
        use transflop_shared::api::{Room, RoomAsked, RoomOffer};
        const GB: u64 = 1 << 30;
        let offers = vec![RoomOffer { times: 2, most: 40 * GB, after: Some(600) }, RoomOffer { times: 4, most: 80 * GB, after: None }];
        let asked = |state, by_itself| Some(RoomAsked { most: 40 * GB, state, by_itself });
        for wide in [360.0, 390.0, 728.0, 1132.0] {
            for lang in [Lang::Nl, Lang::En] {
                let said = |me: Me, open: bool| {
                    painted(lang, wide, |ui, v| {
                        let m = Mine { state: Shared::default() };
                        m.storage(ui, v, &mut State { room: open.then(MoreStorage::default), ..State::default() }, &me);
                    })
                };
                let me = Me { used: 5 * GB, most: Some(20 * GB), room: Room { own: true, offers: offers.clone(), asked: None }, ..crate::app::tests::me() };
                let has = |all: String, nl: &str, en: &str| assert!(all.contains(if lang == Lang::Nl { nl } else { en }), "{wide}: {all}");
                has(said(me.clone(), false), "5 GB van 20 GB", "5 GB of 20 GB");
                has(said(me.clone(), false), "25%", "25%");
                assert_eq!(said(me.clone(), true).matches(if lang == Lang::Nl { "Met goedkeuring van een beheerder" } else { "An admin has to approve" }).count(), offers.len() + 1);
                let full = Me { room: Room { own: true, ..Room::default() }, ..me.clone() };
                has(said(full, true), "Meer dan de 20 GB", "More than the 20 GB");
                let with = |asked| Me { room: Room { own: true, offers: offers.clone(), asked }, ..me.clone() };
                for by_itself in [Some(NOW), None] {
                    has(said(with(asked(Wish::Waiting, by_itself)), false), "Uw aanvraag is in behandeling.", "Your request is being handled.");
                }
                has(said(with(asked(Wish::Refused, None)), false), "is afgewezen", "didn't approve");
                has(said(Me { most: None, room: Room::default(), ..me.clone() }, false), "geen limiet", "no limit");
            }
        }
    }

    #[test]
    fn an_amount_of_their_own() {
        const GB: u64 = 1 << 30;
        assert_eq!(own_room(" 150 ", 20 * GB), Some(150 * GB));
        for wrong in ["", "20", "0", "-5", "2,5", "veel", "99999999999999999999"] {
            assert_eq!(own_room(wrong, 20 * GB), None, "{wrong}");
        }
    }

    #[test]
    fn a_lower_limit_says_which_files_go() {
        let t = sent(What::Files, Some(5), &[0, 2, 4, 5]);
        let names = |limit| would_go(&t, limit).iter().map(|f| f.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(Some(1)), ["1.pdf", "2.pdf"], "the last one is gone already");
        assert!(names(Some(5)).is_empty() && names(None).is_empty());
    }

    /// Changing something else never takes the password off.
    #[test]
    fn the_password_stays_unless_told() {
        let mut t = sent(What::Files, None, &[0]);
        t.has_password = true;
        let form = || Terms { password: Some(String::new()), ..t.terms.clone() };
        assert_eq!(changed(form(), &t, None, false).password, None);
        assert_eq!(changed(form(), &t, None, true).password, Some(String::new()));
        assert_eq!(changed(form(), &t, Some("nieuw"), true).password, Some("nieuw".into()));
        t.has_password = false;
        assert_eq!(changed(form(), &t, None, true).password, None);
    }

    #[test]
    fn unpublished_uploads_and_review_fit_in_every_language() {
        let size = 20u64 << 30;
        let f = FileShown { size, path: "Archive".into(), ..file("backup.zip", 0) };
        let draft = UploadDraft { id: "ab12".into(), files: vec![f], arrived: size, delete_at: NOW + 6 * HOUR };
        for lang in Lang::ALL {
            let w = Words::new(lang);
            for wide in [360.0, 1400.0] {
                let mut m = Mine { state: Shared::default() };
                {
                    let mut s = m.state.borrow_mut();
                    s.all = Some(vec![]);
                    s.checked = NOW;
                    s.drafts.push(draft.clone());
                }
                let list = painted(lang, wide, |ui, v| m.show(ui, v));
                assert!(list.contains(w.t("screens.drafts")) && list.contains(w.t("screens.resumeDraft")));
                assert!(list.contains(&w.size(size)) && !list.contains(w.t("screens.emptyTitle")));
                m.state.borrow_mut().drafts[0].arrived -= 1;
                let partial = painted(lang, wide, |ui, v| m.show(ui, v));
                assert!(!partial.contains(w.t("screens.resumeDraft")));
                let review = painted(lang, wide, |ui, v| {
                    m.state.borrow_mut().review.get_or_insert_with(|| Review { draft: draft.clone(), form: Form::new(v, Kind::Send), ask: Shared::default(), ready: None });
                    m.show(ui, v);
                });
                assert!(review.contains("Archive/backup.zip") && review.contains(w.t("send.createLink")));
                m.state.borrow_mut().review.as_mut().unwrap().ready = Some(transflop_shared::api::Link { id: draft.id.clone(), expires: NOW + DAY });
                assert!(painted(lang, wide, |ui, v| m.show(ui, v)).contains("transfer.example.nl/ab12"));
            }
        }
    }

    #[test]
    fn every_line_and_every_part_fits() {
        let mut named = sent(What::Files, Some(5), &[1, 0]);
        named.terms.who = Who::Named(vec!["een.heel.lange.naam.van.een.collega@department.example.org".into()]);
        named.wish = Some((28 * DAY, Wish::Refused));
        let mut waiting = sent(What::Files, None, &[0]);
        (waiting.id, waiting.has_password, waiting.wish) = ("w".into(), true, Some((28 * DAY, Wish::Waiting)));
        let all = [named, waiting, sent(What::Text, Some(1), &[]), sent(What::Request, None, &[]), sent(What::Received, None, &[0, 0]), sent(What::Files, Some(1), &[1])];
        for lang in [Lang::Nl, Lang::En] {
            for wide in [360.0, 390.0, 728.0, 1400.0] {
                let mut m = Mine { state: Shared::default() };
                let said = painted(lang, wide, |ui, v| m.show(ui, v));
                assert!(!said.contains("Tekeningen"));
                m.state.borrow_mut().all = Some(vec![]);
                assert!(painted(lang, wide, |ui, v| m.show(ui, v)).contains(if lang == Lang::Nl { "U hebt nog geen transfers" } else { "Nothing here yet" }));
                for keep in [7 * DAY, 28 * DAY] {
                    let mut s = m.state.borrow_mut();
                    s.all = Some(all.to_vec());
                    s.password = Some(("Tekeningen".into(), "anker-tulp-mist-42".into()));
                    s.more = Some(More { id: "w".into(), keep: Some(keep), reason: String::new() });
                    drop(s);
                    let said = painted(lang, wide, |ui, v| m.show(ui, v));
                    assert!(said.contains("Tekeningen") && said.contains("anker-tulp-mist-42"));
                    assert_eq!(said.contains(if lang == Lang::Nl { "Aanvragen bij een beheerder" } else { "Ask an admin" }), keep == 28 * DAY);
                }
                for t in &all[..4] {
                    let said = painted(lang, wide, |ui, v| {
                        let mut s = m.state.borrow_mut();
                        if s.changing.as_ref().is_none_or(|c| c.t.id != t.id || c.t.what != t.what) {
                            let mut form = Form::of(v, Kind::Send, &t.terms);
                            form.had = Some(had(t, &v.config));
                            s.changing = Some(Changing { t: t.clone(), form, no_password: false, asking: false });
                        }
                        drop(s);
                        m.show(ui, v);
                    });
                    assert!(said.contains("transfer.example.nl/"));
                    assert!(!m.unsaved(), "nothing was changed yet");
                }
            }
        }
    }
}
