//! Administration: monitoring, people, requests, settings, maintenance notices and the log.

use crate::app::{Screen, Shared, View};
use crate::lang::{Lang, Words};
use crate::net::{self, No};
use crate::theme::*;
use crate::widgets::*;
use transflop_shared::api::*;
use transflop_shared::Keep;
use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, FontId, Layout, Mesh, Pos2, Rect, Role, Sense, Shape, Stroke, Ui, WidgetInfo};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

#[path = "monitoring.rs"]
mod monitoring;
use monitoring::Panel;

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
/// Lines of a list that isn't folded open, and how many more are shown each time once it is.
const FEW: usize = 5;
const MANY: usize = 50;
/// Events asked for at once.
const EVENTS: u32 = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Tab {
    #[default]
    Watch,
    People,
    Wishes,
    Settings,
    Maintenance,
    Log,
}

#[derive(Default)]
struct State {
    tab: Tab,
    panel: Panel,
    dashboard: monitoring::Dashboard,
    loading: bool,
    updated: u64,
    checked: u64,
    inventory_current: bool,
    log_current: bool,
    /// None: not known yet.
    overview: Option<Rc<Overview>>,
    unread: Unread,
    /// Largest first.
    all: Rc<Vec<Held>>,
    /// Newest first.
    log: Rc<Vec<Event>>,
    /// There may be more of the log than is here.
    older: bool,
    failed: Option<No>,
    /// Which time it is that the server is asked: what an earlier one answers doesn't count.
    turn: u32,
    /// What is being decided on or deleted.
    busy: HashSet<String>,
    deleting: Option<Held>,
    form: Option<Form>,
    said: Said,

    year: bool,
    table: bool,
    /// How many lines are shown of a list that is folded open. None: only the first few.
    transfers: Option<usize>,
    people: Option<usize>,
    find: String,
    find_person: String,
    mail: Option<MailForm>,
    /// Whose storage is being changed.
    room: Option<RoomForm>,
    maintenance: Maintenance,
}

#[derive(serde::Deserialize)]
struct Schedule {
    now: u64,
    notice: Option<Notice>,
}

#[derive(serde::Deserialize)]
struct Notice {
    message: String,
    start: u64,
    end: u64,
}

#[derive(Default)]
struct Maintenance {
    schedule: Option<Result<Schedule, No>>,
    checked: u64,
    busy: bool,
}

/// One person's storage while it is being changed.
struct RoomForm {
    id: String,
    gb: String,
    began: String,
    pressed: bool,
}

/// The steps of a slider for storage, in GB.
const STEPS: [u64; 21] = [1, 2, 5, 10, 15, 20, 30, 40, 50, 75, 100, 150, 200, 250, 300, 400, 500, 750, 1000, 1500, 2000];

/// The step that is nearest to what a field says.
fn step(gb: &str) -> usize {
    let bytes = gigabytes(gb).ok().flatten().unwrap_or(0);
    (0..STEPS.len()).min_by_key(|n| (STEPS[*n] << 30).abs_diff(bytes)).unwrap_or(0)
}

/// A number of GB, with a slider for the usual ones under it.
fn room_field(ui: &mut Ui, v: &View, id: &str, words: &str, gb: &mut String, wrong: bool, on: bool) -> egui::Response {
    let r = Field::new(id).hint(v.t("admin.noLimit")).most(12).wrong(wrong).on(on).show(ui, gb);
    if wrong {
        ui.add_space(6.0);
        text(ui, v.t("admin.wrongGB"), font(FINE), pal().bad);
    }
    ui.add_space(8.0);
    let mut at = step(gb);
    if slider(ui, words, &mut at, STEPS.len()) && on {
        *gb = STEPS[at].to_string();
    }
    sides(ui, 40.0, |ui| fine(ui, "1 GB"), |ui| fine(ui, "2000 GB"));
    r
}

/// Where mail may go, while that is being changed.
struct MailForm {
    on: bool,
    domains: String,
    pressed: bool,
    was: MailRules,
}

impl MailForm {
    fn new(was: &MailRules) -> MailForm {
        MailForm { on: was.on, domains: was.domains.join(", "), pressed: false, was: was.clone() }
    }

    /// Err: one of them isn't a domain.
    fn rules(&self) -> Result<MailRules, ()> {
        let all: Vec<String> = self.domains.split([',', ';', '\n', ' ']).map(String::from).collect();
        Ok(MailRules { on: self.on, domains: domains(&all).ok_or(())? })
    }

    fn changed(&self) -> bool {
        self.rules().as_ref() != Ok(&self.was)
    }
}

/// The limits while they are being changed.
struct Form {
    longest: Keep,
    double: bool,
    minutes: String,
    remove_old: bool,
    gb: String,
    percent: String,
    /// "Save" was pressed: what isn't right is said.
    pressed: bool,
    busy: bool,
    was: Limits,
    /// The words the fields began with. (Bytes that are no round number of GB stay what they are, left alone.)
    began: (String, String, String),
}

pub struct Admin {
    state: Shared<State>,
}

// ---------------------------------------------------------------------------------------------------------------
// Asking the server.

/// Ask for detailed rows only on the two screens that display them.
fn load(state: &Shared<State>, v: &View) {
    let mut s = state.borrow_mut();
    s.turn += 1;
    s.loading = true;
    net::spawn(learn(state.clone(), v.clone(), s.turn, s.tab, s.panel));
}

async fn learn(state: Shared<State>, v: View, turn: u32, tab: Tab, panel: Panel) {
    let result = async {
        let o = v.ask::<Overview>("/api/admin/overview", &()).await?;
        let unread = v.ask::<Unread>("/api/admin/unread", &()).await?;
        let all = if tab == Tab::Watch && panel == Panel::Data {
            let mut rows = v.ask::<Vec<Held>>("/api/admin/transfers", &()).await?;
            rows.sort_by(|a, b| b.size.cmp(&a.size).then(b.created.cmp(&a.created)));
            Some(rows)
        } else { None };
        let log = if tab == Tab::Log {
            Some(v.ask::<Vec<Event>>("/api/admin/log", &LogAsk { before: None, most: EVENTS }).await?)
        } else { None };
        Ok((o, unread, all, log))
    }.await;
    let mut s = state.borrow_mut();
    if s.turn != turn { return }
    s.loading = false;
    s.checked = net::now();
    match result {
        Ok((o, unread, all, log)) => {
            s.failed = None;
            s.updated = s.checked;
            s.unread = unread;
            s.inventory_current = all.is_some();
            s.log_current = log.is_some();
            s.dashboard.update(&o, all.as_deref().unwrap_or_default());
            s.all = Rc::new(all.unwrap_or_default());
            if let Some(log) = log {
                let full = log.len() == EVENTS as usize;
                let (log, kept) = joined(&s.log, log);
                s.log = Rc::new(log);
                if !kept { s.older = full; }
            }
            s.overview = Some(Rc::new(o));
        }
        Err(no) => {
            s.failed = Some(no);
            v.me_again();
        }
    }
    v.repaint();
}

/// The newest events before those that were there, as far as they fit together; and whether any of those were kept.
fn joined(before: &[Event], mut new: Vec<Event>) -> (Vec<Event>, bool) {
    let Some(last) = new.last().map(|e| e.number) else { return (new, false) };
    // (When more happened than was asked for, there is a hole between the two: then only the new ones.)
    let older: Vec<Event> = if before.first().is_some_and(|e| e.number + 1 >= last) { before.iter().filter(|e| e.number < last).cloned().collect() } else { Vec::new() };
    let kept = !older.is_empty();
    new.extend(older);
    (new, kept)
}

async fn older(state: Shared<State>, v: View, before: u64) {
    let got = v.ask::<Vec<Event>>("/api/admin/log", &LogAsk { before: Some(before), most: EVENTS }).await;
    let mut s = state.borrow_mut();
    s.busy.remove(OLDER);
    match got {
        Ok(some) if s.log.last().is_some_and(|e| e.number == before) => {
            s.older = some.len() == EVENTS as usize;
            Rc::make_mut(&mut s.log).extend(some);
        }
        Ok(_) => {}
        Err(no) => v.failed(no),
    }
    v.repaint();
}

/// In `busy`, while older events are on their way. (No transfer has this name.)
const OLDER: &str = "older events";

/// Decides on something or deletes it, and then looks how it all is now.
async fn act(state: Shared<State>, v: View, url: &'static str, id: String, what: impl serde::Serialize, done: &'static str) {
    let got = v.ask::<bool>(url, &what).await;
    state.borrow_mut().busy.remove(&id);
    match got {
        Ok(_) => v.toast(v.t(done)),
        Err(no) => v.failed(no),
    }
    load(&state, &v);
    v.me_again();
}

/// `None`: that wasn't changed.
async fn save(state: Shared<State>, v: View, new: Option<Limits>, mail: Option<MailRules>) {
    let mut got = Ok(true);
    if let Some(mail) = mail {
        got = v.ask::<bool>("/api/admin/mail", &mail).await;
    }
    if let (Ok(_), Some(new)) = (got, new) {
        got = v.ask::<bool>("/api/admin/limits", &new).await;
    }
    match got {
        Ok(_) => {
            {
                let mut s = state.borrow_mut();
                (s.form, s.mail) = (None, None);
            }
            v.me_again();
            v.toast(v.t("saved"));
            // (The other screens offer what can be chosen now.)
            v.config_again();
            load(&state, &v);
        }
        Err(no) => {
            if let Some(f) = &mut state.borrow_mut().form {
                f.busy = false;
            }
            v.failed(no);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// In words.

/// Moments in words, asked of the browser once: it takes its time for them, and there can be hundreds on the page.
#[derive(Default)]
struct Said(HashMap<(u64, Lang, u8), String>);

impl Said {
    fn get(&mut self, w: &Words, at: u64, kind: u8, how: impl FnOnce() -> String) -> String {
        self.0.entry((at, w.lang(), kind)).or_insert_with(how).clone()
    }

    /// "24 December 2026"
    fn day(&mut self, w: &Words, at: u64) -> String {
        self.get(w, at, 0, || w.day(at))
    }

    /// "24 Dec"
    fn short_day(&mut self, w: &Words, at: u64) -> String {
        self.get(w, at, 1, || {
            let when = w.when(at);
            // ("Thu 24 Dec, 14:40", without what is around it.)
            when.split_once(' ').and_then(|(_, rest)| rest.split_once(',')).map(|(day, _)| day.to_string()).unwrap_or(when)
        })
    }

    /// "14:52" of today, "Wed 23 Dec, 14:52" of another day.
    fn moment(&mut self, w: &Words, at: u64, today: &str) -> String {
        if self.day(w, at) == today { self.get(w, at, 2, || w.time(at)) } else { self.get(w, at, 3, || w.when(at)) }
    }
}

/// How long it is still there.
fn left(v: &View, h: &Held, now: u64) -> String {
    if h.finished { until(v, h.expires, now) } else { v.t("admin.unfinished").into() }
}

fn until(v: &View, expires: u64, now: u64) -> String {
    match expires.saturating_sub(now) {
        s if s <= HOUR => v.t("admin.withinHour").into(),
        s if s <= 23 * HOUR => v.words.with("admin.inHours", &[&s.div_ceil(HOUR).to_string()]),
        s if s < DAY * 3 / 2 => v.t("admin.inDay").into(),
        s => v.words.with("admin.inDays", &[&((s + DAY / 2) / DAY).to_string()]),
    }
}

fn or<'a>(words: &'a str, instead: &'a str) -> &'a str {
    if words.is_empty() { instead } else { words }
}

/// An event as a sentence.
fn sentence(v: &View, e: &Event) -> String {
    let who = if e.did == Did::Sent && e.who.is_empty() { v.t("anonymous") } else { or(&e.who, v.t("admin.someone")) };
    let nameless = if e.did == Did::Asked { "admin.aRequest" } else { "admin.aTransfer" };
    let what = if e.what.is_empty() { v.t(nameless).to_string() } else { format!("\"{}\"", e.what) };
    let key = match e.did {
        Did::SignedIn => "admin.didSignIn",
        Did::Sent => "admin.didSend",
        Did::Received => "admin.didReceive",
        Did::Asked => "admin.didAsk",
        Did::Downloaded => "admin.didDownload",
        Did::ReadText => "admin.didRead",
        Did::Changed => "admin.didChange",
        Did::Stopped => "admin.didStop",
        Did::AskedLonger => "admin.didAskLonger",
        Did::Allowed => "admin.didAllow",
        Did::Refused => "admin.didRefuse",
        Did::Deleted => "admin.didDelete",
        Did::Mailed => "admin.didMail",
        Did::AskedRoom | Did::RoomAllowed | Did::RoomRefused | Did::RoomSet => return about_room(v, e),
        Did::Limits if e.what.starts_with("maintenance=") => {
            let key = if e.what == "maintenance=off" { "admin.noticeCleared" } else { "admin.noticeSet" };
            return v.words.with(key, &[who]);
        }
        Did::Limits => return v.words.with("admin.didLimits", &[who, &limits_changed(v, &e.what)]),
    };
    v.words.with(key, &[who, &what])
}

/// What the server notes about someone's storage: "most=21474836480 who=Sam de Boer".
fn about_room(v: &View, e: &Event) -> String {
    let (most, whose) = e.what.split_once(" who=").unwrap_or((&e.what, ""));
    let most = most.strip_prefix("most=").and_then(|n| n.parse().ok()).map_or(v.t("admin.theUsual").to_string(), |n| v.words.size(n));
    let (who, whose) = (or(&e.who, v.t("admin.unknown")), or(whose, v.t("admin.unknown")));
    match e.did {
        Did::AskedRoom => v.words.with("admin.didAskRoom", &[who, &most]),
        Did::RoomAllowed if e.who.is_empty() => v.words.with("admin.didAllowRoomItself", &[whose, &most]),
        Did::RoomAllowed => v.words.with("admin.didAllowRoom", &[who, whose, &most]),
        Did::RoomRefused => v.words.with("admin.didRefuseRoom", &[who, whose, &most]),
        _ => v.words.with("admin.didSetRoom", &[who, whose, &most]),
    }
}

/// "longest=604800 per_person=none warn_at=80", as the server notes it.
fn limits_changed(v: &View, what: &str) -> String {
    let one = |part: &str| {
        let (name, value) = part.split_once('=')?;
        let number = value.parse::<u64>().ok();
        Some(match name {
            "longest" => v.words.with("admin.nowLongest", &[&v.words.keep(number?)]),
            "per_person" => v.words.with("admin.nowPerPerson", &[&number.map_or(v.t("admin.noLimit").into(), |n| v.words.size(n))]),
            "double_after" => number.map_or(v.t("admin.nowDoubleNot").into(), |n| v.words.with("admin.nowDouble", &[&v.words.keep(n)])),
            "warn_at" => v.words.with("admin.nowWarnAt", &[value]),
            "remove_old" => v.t(if value == "true" { "admin.nowOldGo" } else { "admin.nowOldStay" }).into(),
            "mail" => v.t(if value == "true" { "admin.nowMail" } else { "admin.nowNoMail" }).into(),
            "mail_domains" if value == "none" => v.t("admin.nowMailAll").into(),
            "mail_domains" => v.words.with("admin.nowMailOnly", &[&value.replace(',', ", ")]),
            _ => return None,
        })
    };
    what.split(' ').filter_map(one).collect::<Vec<_>>().join(", ")
}

/// With a decimal comma outside English, and at most so many decimals.
fn number(w: &Words, n: f64, decimals: usize) -> String {
    let mut said = format!("{n:.decimals$}");
    if said.contains('.') {
        said = said.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if w.lang() != Lang::En { said.replace('.', ",") } else { said }
}

/// Bytes, from a number of GB with a comma or a point in it. Ok(None): nothing was filled in.
fn gigabytes(words: &str) -> Result<Option<u64>, ()> {
    let words = words.trim();
    if words.is_empty() {
        return Ok(None);
    }
    if !words.bytes().all(|b| b.is_ascii_digit() || b == b',' || b == b'.') {
        return Err(());
    }
    // (1.000 is a thousand to the one and one to the other: better asked again than guessed.)
    if words.split_once([',', '.']).is_some_and(|(_, after)| after.len() == 3) {
        return Err(());
    }
    let bytes = words.replace(',', ".").parse::<f64>().map_err(|_| ())? * (1u64 << 30) as f64;
    // (As far as a number in JSON stays exactly itself.)
    if (1.0..=(1u64 << 53) as f64).contains(&bytes) { Ok(Some(bytes.round() as u64)) } else { Err(()) }
}

impl Form {
    fn new(w: &Words, was: &Limits) -> Form {
        let gb = was.per_person.map_or(String::new(), |n| number(w, n as f64 / (1u64 << 30) as f64, 2));
        let percent = was.warn_at.to_string();
        let minutes = (was.double_after.unwrap_or(600) / 60).to_string();
        let began = (gb.clone(), percent.clone(), minutes.clone());
        Form { longest: was.longest, double: was.double_after.is_some(), minutes, remove_old: was.remove_old, began, gb, percent, pressed: false, busy: false, was: was.clone() }
    }

    fn changed(&self) -> bool {
        self.longest != self.was.longest || self.gb != self.began.0 || self.percent != self.began.1 || self.double != self.was.double_after.is_some() || self.double && self.minutes != self.began.2 || self.remove_old != self.was.remove_old
    }

    fn per_person(&self) -> Result<Option<u64>, ()> {
        if self.gb == self.began.0 { Ok(self.was.per_person) } else { gigabytes(&self.gb) }
    }

    fn warn_at(&self) -> Result<u8, ()> {
        self.percent.trim().trim_end_matches('%').trim_end().parse().ok().filter(|n| (1..=100).contains(n)).ok_or(())
    }

    /// Seconds after which twice the storage is allowed by itself.
    fn double_after(&self) -> Result<Option<u64>, ()> {
        if !self.double {
            return Ok(None);
        }
        if self.minutes == self.began.2 && self.was.double_after.is_some() {
            return Ok(self.was.double_after);
        }
        self.minutes.trim().parse::<u64>().ok().filter(|n| (1..=43_200).contains(n)).map(|n| Some(n * 60)).ok_or(())
    }

    fn limits(&self) -> Result<Limits, ()> {
        Ok(Limits { double_after: self.double_after()?, longest: self.longest, per_person: self.per_person()?, warn_at: self.warn_at()?, remove_old: self.remove_old })
    }
}

/// Whether everything someone looks for is in its name or its owner's.
fn found(h: &Held, find: &str) -> bool {
    let all = format!("{} {}", h.title, h.owner).to_lowercase();
    find.to_lowercase().split_whitespace().all(|word| all.contains(word))
}

// ---------------------------------------------------------------------------------------------------------------
// What the page is made of here only.

fn wide_of(ui: &Ui, words: &str, font: FontId) -> f32 {
    ui.painter().layout_no_wrap(words.into(), font, pal().ink).size().x.ceil()
}

/// As wide as the widest of these.
fn widest<'a>(ui: &Ui, all: impl IntoIterator<Item = &'a str>) -> f32 {
    all.into_iter().map(|w| wide_of(ui, w, font(FINE))).fold(0.0, f32::max)
}

/// One line that ends in "…" where it doesn't fit; the mouse on it says all of it.
fn cut(ui: &mut Ui, words: &str, font: FontId, color: Color32) {
    ui.add(egui::Label::new(egui::RichText::new(words).font(font).color(color).line_height(Some(21.0))).truncate());
}

fn at_right(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    ui.with_layout(Layout::top_down(Align::Max), body);
}

/// A line of a table: thin line above it, and its columns.
fn line(ui: &mut Ui, cols: &[Col], body: impl FnMut(&mut Ui, usize)) {
    part(ui, 20.0, 10.0, |ui| columns(ui, 16.0, cols, body));
}

fn nothing(ui: &mut Ui, words: &str) {
    part(ui, 20.0, 14.0, |ui| fine(ui, words));
}

/// The bold line of something to know, and the rest of it.
fn known(ui: &mut Ui, tone: Tone, bold_words: &str, words: &str) {
    notice(ui, tone, |ui| rich(ui, &[(bold_words, bold(USUAL), pal().ink), (" ", font(USUAL), pal().ink), (words, font(USUAL), pal().ink)]), |_| {});
    ui.add_space(12.0);
}

/// The field to search with, in a sheet's head.
fn finder(ui: &mut Ui, field: Field, value: &mut String) {
    ui.scope(|ui| {
        ui.set_max_width(ui.available_width().min(280.0));
        field.most(200).show(ui, value);
    });
}

/// The button at the right of a sheet's head, that folds a list open and closed. True: it was pressed.
fn fold(ui: &mut Ui, title: &str, button: Option<&str>) -> bool {
    sheet_head(ui, title, "", |ui| button.is_some_and(|b| Button::new(b).small().show(ui).clicked()))
}

// ---------------------------------------------------------------------------------------------------------------
// The chart.

/// The highest number on the axis, in kB (1), MB (2), GB (3) and so on. That is the disk's size, unless so little of it
/// is used that the line would lie on the ground.
fn axis(most: u64, disk: u64) -> (f64, u32) {
    let goal = if most >= disk / 4 { disk.max(most) } else { most }.max(1 << 20) as f64;
    let unit = (1..5).take_while(|n| goal / 1024f64.powi(*n) >= 1.0).last().unwrap_or(1);
    let n = goal / 1024f64.powi(unit);
    let ten = 10f64.powf(n.log10().floor());
    let round = [1.0, 2.0, 4.0, 5.0, 6.0, 8.0, 10.0].into_iter().find(|r| r * ten >= n * 0.999).unwrap_or(10.0);
    (round * ten, unit as u32)
}

const UNITS: [&str; 5] = ["kB", "MB", "GB", "TB", "PB"];

/// A day is kept as its start in UTC: the middle of it is that same day here too.
fn noon(day: u64) -> u64 {
    day + DAY / 2
}

fn chart(ui: &mut Ui, v: &View, said: &mut Said, days: &[(u64, u64)], span: u64, disk: u64) {
    let w = &v.words;
    // (As high as the five people beside it.)
    let high = if narrow(ui) { 224.0 } else { 254.0 };
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::hover());
    let (Some(&(today, _)), most, least) = (days.last(), days.iter().map(|d| d.1).max().unwrap_or(0), days.iter().map(|d| d.1).min().unwrap_or(0)) else { return };
    let (top, unit) = axis(most, disk);
    let ticks = [0.0, 0.5, 1.0].map(|part| (part, number(w, top * part, 1)));
    let first = today.saturating_sub((span - 1) * DAY);
    let first_said = if span > 60 { said.day(w, noon(first)) } else { said.short_day(w, noon(first)) };
    r.widget_info(|| WidgetInfo::labeled(Role::Image, true, w.with("admin.chartSaid", &[&first_said, &w.size(least), &w.size(most)])));

    let p = ui.painter().clone();
    let side = widest(ui, ticks.iter().map(|t| t.1.as_str())) + 16.0;
    let plot = Rect::from_min_max(pos2(rect.min.x + side, rect.min.y + 14.0), pos2(rect.max.x, rect.max.y - 30.0));
    for (part, words) in &ticks {
        let y = plot.max.y - plot.height() * *part as f32;
        p.hline(plot.x_range(), y, Stroke::new(1.0, pal().track));
        p.text(pos2(rect.min.x, y), Align2::LEFT_CENTER, words, font(FINE), pal().soft);
    }
    let y = rect.max.y - 10.0;
    p.text(pos2(plot.min.x, y), Align2::LEFT_CENTER, &first_said, font(FINE), pal().soft);
    p.text(pos2(plot.center().x, y), Align2::CENTER_CENTER, said.short_day(w, noon(today - span / 2 * DAY)), font(FINE), pal().soft);
    p.text(pos2(plot.max.x, y), Align2::RIGHT_CENTER, v.t("admin.today"), font(FINE), pal().soft);

    let bytes = top * 1024f64.powi(unit as i32);
    let at = |(day, used): (u64, u64)| pos2(plot.min.x + plot.width() * (day - first) as f32 / ((span - 1) * DAY) as f32, plot.max.y - (plot.height() as f64 * used as f64 / bytes) as f32);
    let points: Vec<Pos2> = days.iter().map(|d| at(*d)).collect();
    // (A shape with any outline can't be filled as one: a strip between each two days.)
    let mut under = Mesh::default();
    for (n, point) in points.iter().enumerate() {
        under.colored_vertex(*point, pal().sky.gamma_multiply(0.1));
        under.colored_vertex(pos2(point.x, plot.max.y), pal().sky.gamma_multiply(0.1));
        if n > 0 {
            let i = n as u32 * 2;
            under.add_triangle(i - 2, i - 1, i);
            under.add_triangle(i - 1, i, i + 1);
        }
    }
    p.add(Shape::mesh(under));
    if points.len() == 1 {
        p.circle_filled(points[0], 4.0, pal().sky);
    }
    p.add(Shape::line(points.clone(), Stroke::new(2.0, pal().sky)));

    let Some(mouse) = r.hover_pos() else { return };
    let away = |n: &usize| (points[*n].x - mouse.x).abs();
    let Some(n) = (0..points.len()).min_by(|a, b| away(a).total_cmp(&away(b))) else { return };
    let point = points[n];
    p.vline(point.x, plot.y_range(), Stroke::new(1.0, pal().soft));
    p.circle(point, 4.0, pal().sky, Stroke::new(2.0, WHITE));
    let words = w.with("admin.tip", &[&if span > 60 { said.day(w, noon(days[n].0)) } else { said.short_day(w, noon(days[n].0)) }, &w.size(days[n].1)]);
    let galley = p.layout_no_wrap(words, font(13.0), WHITE);
    let size = galley.size() + vec2(18.0, 10.0);
    let x = (point.x - size.x / 2.0).clamp(rect.min.x, rect.max.x - size.x);
    let tip = Rect::from_min_size(pos2(x, point.y - size.y - 10.0), size);
    p.rect_filled(tip, CornerRadius::same(6), pal().panel);
    p.galley(tip.min + vec2(9.0, 5.0), galley, WHITE);
}

// ---------------------------------------------------------------------------------------------------------------
// The parts of the page.

impl Admin {
    pub fn new(v: &View) -> Admin {
        let a = Admin { state: Shared::default() };
        a.ask(v);
        a
    }

    fn ask(&self, v: &View) {
        if v.me.as_ref().is_some_and(|m| m.admin) {
            load(&self.state, v);
        }
    }

    fn to_know(ui: &mut Ui, v: &View, s: &State, o: &Overview) {
        let Unread { damaged, old } = s.unread;
        if full(o) >= o.limits.warn_at.into() {
            known(ui, Tone::Warn, &v.words.with("admin.fullTitle", &[&full(o).to_string()]), &v.words.with("admin.fullMore", &[&v.words.size(o.free)]));
        }
        if damaged > 0 {
            let words = if damaged == 1 { v.t("admin.damagedOne").into() } else { v.words.with("admin.damaged", &[&damaged.to_string()]) };
            known(ui, Tone::Bad, &words, v.t("admin.damagedMore"));
        }
        if old > 0 {
            let words = if old == 1 { v.t("admin.oldOne").into() } else { v.words.with("admin.old", &[&old.to_string()]) };
            known(ui, Tone::Plain, &words, v.t(if o.limits.remove_old { "admin.oldGo" } else { "admin.oldStay" }));
        }
    }

    fn storage(ui: &mut Ui, v: &View, s: &mut State, o: &Overview) {
        let span = if s.year { 366 } else { 30 };
        let first = o.days.last().map_or(0, |d| d.0.saturating_sub((span - 1) * DAY));
        let days: Vec<_> = o.days.iter().filter(|d| d.0 >= first).copied().collect();
        let (_, unit) = axis(days.iter().map(|d| d.1).max().unwrap_or(0), o.disk);
        sheet(ui, |ui| {
            let title = v.t(if s.year { "admin.storageYear" } else { "admin.storageMonth" });
            let small = v.words.with("admin.inUnit", &[UNITS[unit as usize - 1], &v.words.size(o.disk), &v.words.size(o.free)]);
            sheet_head(ui, title, &small, |ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                if link(ui, v.t(if s.table { "admin.asChart" } else { "admin.asTable" }), FINE).clicked() {
                    s.table = !s.table;
                }
                if link(ui, v.t(if s.year { "admin.onlyMonth" } else { "admin.wholeYear" }), FINE).clicked() {
                    s.year = !s.year;
                }
            });
            if s.table {
                let cols = [Col::Part(1.0), Col::Part(1.0)];
                line(ui, &cols, |ui, n| {
                    if n == 0 {
                        fine(ui, v.t("admin.day"));
                    } else {
                        at_right(ui, |ui| drop(fine(ui, v.t("admin.mostUsed"))));
                    }
                });
                egui::ScrollArea::vertical().id_salt("days").max_height(260.0).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (day, used) in days.iter().rev() {
                        line(ui, &cols, |ui, n| {
                            if n == 0 {
                                text(ui, s.said.day(&v.words, noon(*day)), font(FINE), pal().ink);
                            } else {
                                at_right(ui, |ui| drop(text(ui, v.words.size(*used), font(FINE), pal().ink)));
                            }
                        });
                    }
                });
            } else {
                pad(ui, 20.0, 0.0, |ui| chart(ui, v, &mut s.said, &days, span, o.disk));
                ui.add_space(14.0);
            }
        });
    }

    fn transfers(ui: &mut Ui, v: &View, s: &mut State) {
        let all = s.all.clone();
        let open = s.transfers.is_some();
        sheet(ui, |ui| {
            let button = v.t(if open { "admin.onlyLargest" } else { "admin.all" });
            let folded = sheet_head(ui, v.t(if open { "admin.all" } else { "admin.largest" }), "", |ui| {
                if open {
                    finder(ui, Field::new("find a transfer").hint(v.t("admin.find")), &mut s.find);
                }
                (open || !all.is_empty()) && Button::new(button).small().show(ui).clicked()
            });
            if folded {
                s.transfers = if open { None } else { Some(MANY) };
                s.find.clear();
                s.dashboard.filter = None;
            }
            let fits: Vec<&Held> = all.iter().filter(|h| s.dashboard.matches(h)).filter(|h| if open { found(h, &s.find) } else { h.size > 0 }).collect();
            if fits.is_empty() {
                return nothing(ui, v.t(if open && !all.is_empty() { "admin.nothingFound" } else { "admin.noTransfers" }));
            }
            let now = net::now();
            let shown = &fits[..fits.len().min(s.transfers.unwrap_or(FEW))];
            let said: Vec<(String, String)> = shown.iter().map(|h| (v.words.size(h.size), left(v, h, now))).collect();
            let heads = ["admin.name", "admin.owner", "admin.size", "admin.expires"].map(|k| v.t(k));
            let cols = [
                Col::Part(1.6),
                Col::Part(1.0),
                Col::Wide(widest(ui, said.iter().map(|x| x.0.as_str()).chain([heads[2]]))),
                Col::Wide(widest(ui, said.iter().map(|x| x.1.as_str()).chain([heads[3]]))),
                Col::Wide(wide_of(ui, v.t("admin.delete"), font(FINE)) + 24.0),
            ];
            // (On a phone a table would put the button outside the page: there each is a few lines.)
            let small = phone(ui);
            if !small {
                line(ui, &cols, |ui, n| match n {
                    2 => at_right(ui, |ui| drop(fine(ui, heads[2]))),
                    4 => {}
                    n => drop(fine(ui, heads[n])),
                });
            }
            for (h, (size, left)) in shown.iter().zip(&said) {
                let owner = if h.anonymous { v.t("anonymous") } else { or(&h.owner, v.t("admin.unknown")) };
                let kind = match h.what {
                    What::Files => None,
                    What::Text => Some(v.t("admin.isText")),
                    What::Request => Some(v.t("admin.isRequest")),
                    What::Received => Some(v.t("admin.isReceived")),
                };
                let mut pressed = false;
                let on = !s.busy.contains(&h.id);
                let mut delete = |ui: &mut Ui| pressed |= Button::new(v.t("admin.delete")).small().danger().on(on).show(ui).clicked();
                let name = |ui: &mut Ui| {
                    cut(ui, or(&h.title, v.t("admin.noName")), bold(FINE), pal().ink);
                    if let Some(kind) = kind {
                        cut(ui, kind, font(FINE), pal().soft);
                    }
                };
                if small {
                    part(ui, 20.0, 12.0, |ui| {
                        let words = |ui: &mut Ui| {
                            name(ui);
                            fine(ui, format!("{owner}, {size}, {left}"));
                        };
                        sides(ui, 150.0, words, delete)
                    });
                } else {
                    line(ui, &cols, |ui, n| match n {
                        0 => name(ui),
                        1 => cut(ui, owner, font(FINE), pal().ink),
                        2 => at_right(ui, |ui| drop(text(ui, size, font(FINE), pal().ink))),
                        3 => drop(text(ui, left, font(FINE), pal().ink)),
                        _ => delete(ui),
                    });
                }
                if pressed {
                    s.deleting = Some((*h).clone());
                }
            }
            more(ui, v, &mut s.transfers, fits.len());
        });
    }

    /// Who uses most, beside the chart.
    fn most(ui: &mut Ui, v: &View, s: &mut State, o: &Overview) {
        sheet(ui, |ui| {
            if fold(ui, v.t("admin.mostPeople"), Some(v.t("admin.allPeople"))) {
                s.tab = Tab::People;
            }
            let mut shown = o.people.iter().filter(|p| p.used > 0).take(FEW).peekable();
            if shown.peek().is_none() {
                nothing(ui, v.t("admin.nobody"));
            }
            for p in shown {
                part(ui, 20.0, 11.0, |ui| {
                    let size = v.words.size(p.used);
                    let wide = wide_of(ui, &size, font(FINE));
                    columns(ui, 12.0, &[Col::Part(1.0), Col::Wide(wide)], |ui, n| if n == 0 { cut(ui, or(&p.name, v.t("admin.unknown")), bold(FINE), pal().ink) } else { drop(text(ui, &size, font(FINE), pal().ink)) });
                    ui.add_space(6.0);
                    let current = p.used.saturating_sub(p.legacy_used);
                    let of = p.most.unwrap_or(o.disk).max(1);
                    bar(ui, current as f32 / of as f32, p.most.is_some() && current as f64 >= of as f64 * 0.9);
                });
            }
        });
    }

    /// Everyone, with what each may keep.
    fn people(&self, ui: &mut Ui, v: &View, s: &mut State, o: &Overview) {
        sheet(ui, |ui| {
            sheet_head(ui, v.t("admin.people"), "", |ui| finder(ui, Field::new("find a person").hint(v.t("admin.findPerson")), &mut s.find_person));
            let find = s.find_person.to_lowercase();
            let fits: Vec<&PersonUse> = o.people.iter().filter(|p| {
                if find.is_empty() {
                    return true;
                }
                let all = format!("{} {} {}", p.name, p.email, p.usernames.join(" ")).to_lowercase();
                find.split_whitespace().all(|w| all.contains(w))
            }).collect();
            if fits.is_empty() {
                return nothing(ui, v.t("admin.nothingFound"));
            }
            let shown = &fits[..fits.len().min(s.people.unwrap_or(MANY))];
            let small = phone(ui);
            let button = Col::Wide(wide_of(ui, v.t("admin.setRoom"), font(FINE)) + 24.0);
            for p in shown {
                let name = |ui: &mut Ui| {
                    let title = or(&p.name, v.t("admin.unknown"));
                    if p.usernames.is_empty() {
                        cut(ui, title, bold(FINE), pal().ink);
                    } else {
                        let accounts = format!("  ·  {}", p.usernames.join(", "));
                        rich(ui, &[(title, bold(FINE), pal().ink), (&accounts, font(FINE), pal().soft)]);
                    }
                    if !p.email.is_empty() && p.email != p.name {
                        cut(ui, &p.email, font(FINE), pal().soft);
                    }
                };
                let room = |ui: &mut Ui| {
                    let most = p.most.map_or(v.t("admin.noLimit").to_string(), |n| v.words.size(n));
                    let own = if p.own { format!(" ({})", v.t("admin.ownRoom")) } else { String::new() };
                    let current = p.used.saturating_sub(p.legacy_used);
                    text(ui, v.words.with("admin.ofRoom", &[&v.words.size(current), &most]) + &own, font(FINE), pal().ink);
                    if p.legacy_used > 0 {
                        fine(ui, v.words.with("admin.linkedUsage", &[&v.words.size(p.used), &v.words.size(p.legacy_used)]));
                    }
                    ui.add_space(5.0);
                    let of = p.most.unwrap_or(o.disk).max(1);
                    bar(ui, current as f32 / of as f32, p.most.is_some() && current as f64 >= of as f64 * 0.9);
                };
                let (open, on) = (s.room.as_ref().is_some_and(|r| r.id == p.id), !s.busy.contains(&p.id));
                let mut pressed = false;
                let mut set = |ui: &mut Ui| pressed |= Button::new(v.t("admin.setRoom")).small().on(on).show(ui).clicked();
                ui.push_id(&p.id, |ui| {
                    if small {
                        part(ui, 20.0, 12.0, |ui| {
                            sides(ui, 100.0, name, set);
                            ui.add_space(8.0);
                            room(ui);
                        });
                    } else {
                        line(ui, &[Col::Part(1.2), Col::Part(1.0), button], |ui, n| match n {
                            0 => name(ui),
                            1 => room(ui),
                            _ => set(ui),
                        });
                    }
                    if open {
                        self.set_room(ui, v, s, o, p);
                    }
                });
                if pressed {
                    let gb = p.most.map_or(String::new(), |n| number(&v.words, n as f64 / (1u64 << 30) as f64, 2));
                    s.room = if open { None } else { Some(RoomForm { id: p.id.clone(), began: gb.clone(), gb, pressed: false }) };
                }
            }
            s.people.get_or_insert(MANY);
            more(ui, v, &mut s.people, fits.len());
        });
    }

    /// Under someone's line: how much they may keep.
    fn set_room(&self, ui: &mut Ui, v: &View, s: &mut State, o: &Overview, p: &PersonUse) {
        let Some(f) = &mut s.room else { return };
        let mut send = None;
        let mut close = false;
        pad(ui, 20.0, 0.0, |ui| {
            egui::Frame::new().fill(pal().ground).stroke(Stroke::new(1.0, pal().line)).corner_radius(ROUND_SMALL).inner_margin(16).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let title = v.words.with("admin.roomFor", &[or(&p.name, v.t("admin.unknown"))]);
                setting(ui, &title, "GB");
                // (Empty is for the button beside "Save": without a number nothing is said about this person.)
                let got = gigabytes(&f.gb).ok().flatten();
                let r = room_field(ui, v, "storage of one person", &title, &mut f.gb, f.pressed && got.is_none(), true);
                let warn = match got {
                    Some(n) if n < p.used.saturating_sub(p.legacy_used) => Some(v.t("admin.lessThanUsed").to_string()),
                    Some(n) if n > o.disk => Some(v.words.with("admin.moreThanDisk", &[&v.words.size(o.disk)])),
                    _ => None,
                };
                if let Some(words) = warn {
                    ui.add_space(8.0);
                    text(ui, words, font(FINE), pal().bar_over);
                }
                ui.add_space(14.0);
                let enter = entered(ui, &r);
                row(ui, 10.0, |ui| {
                    if Button::new(v.t("save")).small().blue().show(ui).clicked() || enter {
                        f.pressed = true;
                        if got.is_some() && f.gb == f.began {
                            close = true;
                        } else if got.is_some() {
                            send = Some(got);
                        }
                    }
                    if p.own {
                        let words = o.limits.per_person.map_or(v.t("admin.usualNone").to_string(), |n| v.words.with("admin.usualRoom", &[&v.words.size(n)]));
                        if Button::new(&words).small().show(ui).clicked() {
                            send = Some(None);
                        }
                    }
                    close |= Button::new(v.t("cancel")).small().show(ui).clicked();
                });
            });
        });
        ui.add_space(16.0);
        if let Some(most) = send {
            s.busy.insert(p.id.clone());
            net::spawn(act(self.state.clone(), v.clone(), "/api/admin/room", p.id.clone(), SetRoom { id: p.id.clone(), most }, "admin.roomSaved"));
        }
        if close || send.is_some() {
            s.room = None;
        }
    }

    fn rooms(&self, ui: &mut Ui, v: &View, s: &mut State, o: &Overview) {
        sheet(ui, |ui| {
            fold(ui, v.t("admin.moreRoom"), None);
            if o.rooms.is_empty() {
                nothing(ui, v.t("admin.noMoreRoom"));
            }
            for w in &o.rooms {
                part(ui, 20.0, 14.0, |ui| {
                    cut(ui, or(&w.name, v.t("admin.unknown")), bold(USUAL), pal().ink);
                    let (wants, has) = (v.words.size(w.wants), w.most.map_or(v.t("admin.noLimit").into(), |n| v.words.size(n)));
                    fine(ui, v.words.with("admin.wantsRoom", &[&wants, &has, &v.words.size(w.used)]));
                    if let Some(at) = w.by_itself {
                        fine(ui, v.words.with("admin.goesByItself", &[&v.words.when(at)]));
                    } else {
                        fine(ui, v.t("admin.needsYou"));
                    }
                    if !w.reason.is_empty() {
                        ui.add_space(4.0);
                        usual(ui, &w.reason);
                    }
                    ui.add_space(10.0);
                    self.answer(ui, v, s, &w.id, &wants, "/api/admin/decide-room");
                });
            }
        });
    }

    /// The buttons for yes and no under a wish.
    fn answer(&self, ui: &mut Ui, v: &View, s: &mut State, id: &str, what: &str, url: &'static str) {
        let on = !s.busy.contains(id);
        let allow = row(ui, 10.0, |ui| {
            let yes = Button::new(&v.words.with("admin.allow", &[what])).small().blue().on(on).show(ui).clicked();
            let no = Button::new(v.t("admin.refuse")).small().on(on).show(ui).clicked();
            if yes || no { Some(yes) } else { None }
        });
        if let Some(allow) = allow {
            s.busy.insert(id.into());
            let done = if allow { "admin.allowed" } else { "admin.refused" };
            net::spawn(act(self.state.clone(), v.clone(), url, id.into(), Decide { id: id.into(), allow }, done));
        }
    }

    fn wishes(&self, ui: &mut Ui, v: &View, s: &mut State, o: &Overview) {
        let now = net::now();
        sheet(ui, |ui| {
            fold(ui, v.t("admin.longer"), None);
            if o.wishes.is_empty() {
                nothing(ui, v.t("admin.noLonger"));
            }
            for w in &o.wishes {
                part(ui, 20.0, 14.0, |ui| {
                    cut(ui, or(&w.title, v.t("admin.noName")), bold(USUAL), pal().ink);
                    let keep = v.words.keep(w.keep);
                    fine(ui, v.words.with("admin.wants", &[or(&w.owner, v.t("admin.unknown")), &v.words.size(w.size), &keep, &until(v, w.expires, now)]));
                    if !w.reason.is_empty() {
                        ui.add_space(4.0);
                        usual(ui, &w.reason);
                    }
                    ui.add_space(10.0);
                    self.answer(ui, v, s, &w.id, &keep, "/api/admin/decide");
                });
            }
        });
    }

    // Only the Maintenance tab asks for unpublished text. The browser dialog uses native
    // local date/time controls. Refresh after it closes, including on cancellation.
    fn maintenance(&self, ui: &mut Ui, v: &View, m: &mut Maintenance, entered: bool) {
        let elapsed = net::now().saturating_sub(m.checked);
        let mut refresh = entered || m.schedule.is_none() || elapsed >= 30;
        if !refresh {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(30 - elapsed));
        }
        let mut edit = false;
        sheet(ui, |ui| {
            fold(ui, v.t("admin.noticeTitle"), None);
            part(ui, 20.0, 18.0, |ui| {
                match &m.schedule {
                    None => { fine(ui, v.t("admin.noticeLoading")); }
                    Some(Err(no)) => {
                        text(ui, v.said(*no), font(USUAL), pal().bad);
                        ui.add_space(12.0);
                        refresh |= Button::new(v.t("admin.tryAgain")).on(!m.busy).show(ui).clicked();
                    }
                    Some(Ok(schedule)) => {
                        let now = schedule.now + elapsed;
                        let notice = schedule.notice.as_ref().filter(|n| n.end > now);
                        if let Some(n) = notice {
                            let next = if n.start > now { n.start } else { n.end };
                            ui.ctx().request_repaint_after(std::time::Duration::from_secs(next - now));
                            strong(ui, v.t(if n.start > now { "admin.noticePlanned" } else { "admin.noticeLive" }));
                            ui.add_space(4.0);
                            let time = |at| format!("{} · {}", v.words.day(at), v.words.time(at));
                            fine(ui, format!("{}  –  {}", time(n.start), time(n.end)));
                            ui.add_space(12.0);
                            usual(ui, &n.message);
                        } else {
                            usual(ui, v.t("admin.noticeEmpty"));
                        }
                        ui.add_space(16.0);
                        let action = if notice.is_some() { "admin.noticeEdit" } else { "admin.noticePlan" };
                        edit = Button::new(v.t(action)).blue().on(!m.busy).show(ui).clicked();
                    }
                }
            });
            sheet_foot(ui, v.t("admin.noticeHelp"));
        });
        if !m.busy && (refresh || edit) {
            m.busy = true;
            let (state, v) = (self.state.clone(), v.clone());
            net::spawn(async move {
                let result = if edit && !net::edit_notice().await {
                    Err(No::Unreachable)
                } else {
                    v.ask("/api/admin/maintenance", &serde_json::json!({"action": "get"})).await
                };
                state.borrow_mut().maintenance = Maintenance { schedule: Some(result), checked: net::now(), busy: false };
                v.repaint();
            });
        }
    }

    fn settings(&self, ui: &mut Ui, v: &View, s: &mut State, o: &Overview) {
        // (As it is on the server, until something is changed here.)
        if s.form.as_ref().is_none_or(|f| !f.busy && !f.changed() && (f.was != o.limits || f.pressed)) {
            s.form = Some(Form::new(&v.words, &o.limits));
        }
        if let Some(rules) = o.mail.as_ref().filter(|r| s.mail.as_ref().is_none_or(|m| !m.changed() && m.was != **r)) {
            s.mail = Some(MailForm::new(rules));
        }
        let old = s.unread.old > 0;
        let Some(f) = &mut s.form else { return };
        let mut enter = false;
        let wrong = |ui: &mut Ui, words: &str| {
            ui.add_space(6.0);
            text(ui, words, font(FINE), pal().bad);
        };
        let keeping = |ui: &mut Ui, f: &mut Form| {
            let mut enter = false;
            sheet(ui, |ui| {
                fold(ui, v.t("admin.keepTitle"), None);
                part(ui, 20.0, 14.0, |ui| {
                    setting(ui, v.t("admin.longest"), "");
                    let mut times: Vec<Keep> = v.config.keeps.iter().chain(&v.config.longer).copied().chain([f.was.longest]).collect();
                    times.sort_unstable();
                    times.dedup();
                    segments(ui, &mut f.longest, &times.into_iter().map(|t| (t, v.words.keep(t))).collect::<Vec<_>>());
                    ui.add_space(8.0);
                    fine(ui, v.t("admin.longestMore"));
                });
                if old {
                    part(ui, 20.0, 14.0, |ui| {
                        switch_line(ui, v.t("admin.removeOld"), &mut f.remove_old);
                        ui.add_space(6.0);
                        fine(ui, v.t("admin.removeOldMore"));
                    });
                }
                part(ui, 20.0, 14.0, |ui| {
                    let bad = f.pressed && f.warn_at().is_err();
                    let r = short_field(ui, v.t("admin.warnAt"), v.t("admin.inPercent"), Field::new("warn at").most(4).wrong(bad).on(!f.busy), &mut f.percent);
                    enter |= entered(ui, &r);
                    if bad {
                        wrong(ui, v.t("admin.wrongPercent"));
                    }
                });
            });
            enter
        };
        let storage = |ui: &mut Ui, f: &mut Form| {
            let mut enter = false;
            sheet(ui, |ui| {
                fold(ui, v.t("admin.roomSettings"), None);
                part(ui, 20.0, 14.0, |ui| {
                    setting(ui, v.t("admin.perPerson"), v.t("admin.inGB"));
                    let bad = f.pressed && f.per_person().is_err();
                    let r = room_field(ui, v, "storage per person", v.t("admin.perPerson"), &mut f.gb, bad, !f.busy);
                    enter |= entered(ui, &r);
                });
                part(ui, 20.0, 14.0, |ui| {
                    switch_line(ui, v.t("admin.double"), &mut f.double);
                    ui.add_space(6.0);
                    fine(ui, v.t("admin.doubleMore"));
                    if f.double {
                        ui.add_space(12.0);
                        let bad = f.pressed && f.double_after().is_err();
                        let r = short_field(ui, v.t("admin.doubleAfter"), v.t("admin.minutes"), Field::new("minutes").most(5).wrong(bad).on(!f.busy), &mut f.minutes);
                        enter |= entered(ui, &r);
                        if bad {
                            wrong(ui, v.t("admin.wrongMinutes"));
                        }
                    }
                });
            });
            enter
        };
        if narrow(ui) {
            enter |= keeping(ui, f);
            ui.add_space(16.0);
            enter |= storage(ui, f);
        } else {
            beside(ui, 16.0, &[1.0, 1.0], |ui, n| enter |= if n == 0 { keeping(ui, f) } else { storage(ui, f) });
        }
        ui.add_space(16.0);
        sheet(ui, |ui| {
            fold(ui, v.t("admin.mail"), None);
            part(ui, 20.0, 14.0, |ui| {
                let Some(m) = &mut s.mail else {
                    fine(ui, v.t("admin.mailNone"));
                    return;
                };
                switch_line(ui, v.t("admin.mailOn"), &mut m.on);
                ui.add_space(6.0);
                fine(ui, v.t("admin.mailOnMore"));
                if m.on {
                    ui.add_space(18.0);
                    setting(ui, v.t("admin.mailDomains"), "");
                    let bad = m.pressed && m.rules().is_err();
                    let r = Field::new("mail domains").hint(v.t("admin.mailDomainsHint")).most(20_000).wrong(bad).on(!f.busy).show(ui, &mut m.domains);
                    enter |= entered(ui, &r);
                    if bad {
                        wrong(ui, v.t("admin.mailWrong"));
                    }
                    ui.add_space(8.0);
                    fine(ui, v.t(if m.domains.trim().is_empty() { "admin.mailAll" } else { "admin.mailOnly" }));
                }
            });
        });
        ui.add_space(20.0);
        let mail = s.mail.as_ref().filter(|m| m.changed()).map(MailForm::rules);
        let changed = f.changed() || mail.is_some();
        let (go, stop) = row(ui, 12.0, |ui| {
            let go = Button::new(v.t("save")).blue().on(changed && !f.busy).show(ui).clicked();
            let stop = changed && Button::new(v.t("cancel")).on(!f.busy).show(ui).clicked();
            if changed {
                ui.add_space(4.0);
                fine(ui, v.t("admin.notSaved"));
            }
            (go, stop)
        });
        if stop {
            (s.form, s.mail) = (None, None);
        } else if changed && !f.busy && (go || enter) {
            let limits = f.changed().then(|| f.limits());
            match (limits.transpose(), mail.transpose()) {
                (Ok(new), Ok(mail)) => {
                    f.busy = true;
                    net::spawn(save(self.state.clone(), v.clone(), new, mail));
                }
                _ => {
                    f.pressed = true;
                    if let Some(m) = &mut s.mail {
                        m.pressed = true;
                    }
                }
            }
        }
    }

    fn log(&self, ui: &mut Ui, v: &View, s: &mut State) {
        let log = s.log.clone();
        sheet(ui, |ui| {
            fold(ui, v.t("admin.log"), None);
            if log.is_empty() {
                return nothing(ui, v.t("admin.noLog"));
            }
            let today = v.words.day(net::now());
            let times: Vec<String> = log.iter().map(|e| s.said.moment(&v.words, e.at, &today)).collect();
            let wide = widest(ui, times.iter().map(|t| t.as_str()));
            for (e, time) in log.iter().zip(&times) {
                let words = |ui: &mut Ui| drop(text(ui, sentence(v, e), font(FINE), pal().ink));
                // (With a day before the time there is too little left beside it on a phone.)
                if wide > 60.0 && phone(ui) {
                    part(ui, 20.0, 10.0, |ui| {
                        fine(ui, time);
                        words(ui);
                    });
                } else {
                    line(ui, &[Col::Wide(wide), Col::Part(1.0)], |ui, n| if n == 0 { drop(text(ui, time, font(FINE), pal().soft)) } else { words(ui) });
                }
            }
            if let (true, Some(last)) = (s.older, log.last()) {
                part(ui, 20.0, 14.0, |ui| {
                    if Button::new(v.t("admin.older")).small().on(!s.busy.contains(OLDER)).show(ui).clicked() {
                        s.busy.insert(OLDER.into());
                        net::spawn(older(self.state.clone(), v.clone(), last.number));
                    }
                });
            }
        });
    }

    fn delete(&self, ui: &Ui, v: &View, s: &mut State) {
        let Some(h) = s.deleting.clone() else { return };
        let (title, owner) = (or(&h.title, v.t("admin.noName")), if h.anonymous { v.t("anonymous") } else { or(&h.owner, v.t("admin.unknown")) });
        let (ask, words) = if h.what == What::Request {
            ("admin.deleteRequestTitle", v.words.with("admin.deleteRequestWords", &[title, owner]))
        } else {
            let files = if h.what == What::Text { v.t("admin.isText").to_string() } else if h.files == 1 { v.t("admin.file").into() } else { v.words.with("admin.files", &[&h.files.to_string()]) };
            ("admin.deleteTitle", v.words.with("admin.deleteWords", &[title, owner, &files, &v.words.size(h.size)]))
        };
        let q = Question { title: v.t(ask), words: &words, yes: v.t("admin.delete"), no: v.t("cancel"), danger: true };
        let Some(yes) = ask_first(ui.ctx(), "delete a transfer", &q) else { return };
        s.deleting = None;
        if yes {
            s.busy.insert(h.id.clone());
            net::spawn(act(self.state.clone(), v.clone(), "/api/admin/delete", h.id.clone(), Id { id: h.id }, "admin.deleted"));
        }
    }
}

/// How full the disk is, in percent, whatever it is full of.
fn full(o: &Overview) -> u64 {
    (o.disk.saturating_sub(o.free) as u128 * 100 / o.disk.max(1) as u128) as u64
}

/// The button for more lines of a list that is folded open.
fn more(ui: &mut Ui, v: &View, shown: &mut Option<usize>, there: usize) {
    if let Some(n) = shown.as_mut().filter(|n| **n < there) {
        part(ui, 20.0, 14.0, |ui| {
            if Button::new(v.t("admin.more")).small().show(ui).clicked() {
                *n += MANY;
            }
        });
    }
}

impl Screen for Admin {
    fn show(&mut self, ui: &mut Ui, v: &View) {
        let admin = v.me.as_ref().is_some_and(|m| m.admin);
        headed(ui, v.t("admin.title"), v.t(if admin { "admin.lead" } else { "admin.onlyAdmins" }));
        if !admin {
            return;
        }
        ui.add_space(16.0);
        let mut guard = self.state.borrow_mut();
        let s = &mut *guard;
        if let Some(no) = s.failed {
            let (_, again) = notice(ui, Tone::Bad, |ui| text(ui, v.said(no), bold(USUAL), pal().bad), |ui| Button::new(v.t("admin.tryAgain")).small().show(ui).clicked());
            if again {
                s.failed = None;
                drop(guard);
                return self.ask(v);
            }
            ui.add_space(12.0);
        }
        let Some(o) = s.overview.clone() else {
            if s.loading {
                fine(ui, v.t("admin.loading"));
            } else if monitoring::due(ui, s.checked) {
                drop(guard);
                self.ask(v);
            }
            return;
        };
        if o.sign_in_test {
            if link(ui, v.t("admin.signInTest"), USUAL).clicked() {
                net::open_tab("/sign-in-test");
            }
            ui.add_space(12.0);
        }
        let above = ui.cursor().min.y;
        Self::to_know(ui, v, s, &o);
        if ui.cursor().min.y > above {
            ui.add_space(4.0);
        }
        let waiting = o.wishes.len() + o.rooms.len();
        let wishes = if waiting > 0 { v.words.with("admin.tabWishesN", &[&waiting.to_string()]) } else { v.t("admin.tabWishes").into() };
        let all = [(Tab::Watch, v.t("admin.tabWatch").into()), (Tab::People, v.t("admin.tabPeople").into()), (Tab::Wishes, wishes), (Tab::Settings, v.t("admin.tabSettings").into()), (Tab::Maintenance, v.t("admin.tabMaintenance").into()), (Tab::Log, v.t("admin.tabLog").into())];
        let changed = tabs(ui, &mut s.tab, &all);
        ui.add_space(16.0);
        let mut refresh = false;
        match s.tab {
            Tab::Watch => {
                refresh = monitoring::show(ui, v, s, &o);
            }
            Tab::People => self.people(ui, v, s, &o),
            Tab::Wishes if narrow(ui) => {
                self.rooms(ui, v, s, &o);
                ui.add_space(16.0);
                self.wishes(ui, v, s, &o);
            }
            Tab::Wishes => drop(beside(ui, 16.0, &[1.0, 1.0], |ui, n| if n == 0 { self.rooms(ui, v, s, &o) } else { self.wishes(ui, v, s, &o) })),
            Tab::Settings => self.settings(ui, v, s, &o),
            Tab::Maintenance => self.maintenance(ui, v, &mut s.maintenance, changed),
            Tab::Log if s.log_current => self.log(ui, v, s),
            Tab::Log => {
                if s.failed.is_none() {
                    fine(ui, v.t("admin.loading"));
                    refresh = true;
                }
            }
        }
        self.delete(ui, v, s);
        if refresh && !s.loading && s.deleting.is_none() {
            drop(guard);
            self.ask(v);
        }
    }

    fn unsaved(&self) -> bool {
        Some(self.state.borrow()).is_some_and(|s| s.form.as_ref().is_some_and(|f| f.changed()) || s.room.as_ref().is_some_and(|r| r.gb != r.began))
    }

    fn again(&mut self, v: &View) {
        self.ask(v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{alone, words_in};
    use egui::{Context, Event as Input};

    const LONG: &str = "Een transfer met een naam die veel te lang is voor deze regel, hoe breed die ook is, en-zonder-een-spatie-waar-het-kan-breken";

    fn held(n: u64) -> Held {
        let title = match n % 4 {
            0 => LONG.into(),
            1 => String::new(),
            _ => format!("Foto's {n}"),
        };
        let what = [What::Files, What::Text, What::Request, What::Received][n as usize / 2 % 4];
        Held { anonymous: false, id: format!("id{n}"), what, title, owner: if n == 3 { String::new() } else { format!("Persoon {n}") }, files: n as u32, size: (400 - n) << 28, created: n, expires: net::now() + n * 7 * HOUR, finished: n != 5 }
    }

    fn event(number: u64) -> Event {
        let all = [Did::SignedIn, Did::Sent, Did::Received, Did::Asked, Did::Downloaded, Did::ReadText, Did::Changed, Did::Stopped, Did::AskedLonger, Did::Allowed, Did::Refused, Did::Deleted, Did::Limits, Did::AskedRoom, Did::RoomAllowed, Did::RoomRefused, Did::RoomSet, Did::Mailed];
        let did = all[number as usize % all.len()];
        let what = if matches!(did, Did::AskedRoom | Did::RoomAllowed | Did::RoomRefused | Did::RoomSet) { "most=21474836480 who=Noor Bakker".into() } else if did == Did::Limits { "longest=604800 per_person=none warn_at=80".into() } else if number.is_multiple_of(5) { String::new() } else { format!("Titel {number}") };
        Event { number, at: net::now() - number * HOUR, who: if number.is_multiple_of(4) { String::new() } else { "Sam de Boer".into() }, did, what }
    }

    fn page(o: Overview) -> Admin {
        let maintenance = Maintenance { schedule: Some(Ok(Schedule { now: net::now(), notice: None })), checked: net::now(), busy: false };
        let s = State { overview: Some(Rc::new(o)), checked: net::now(), updated: net::now(), inventory_current: true, log_current: true, maintenance, ..Default::default() };
        Admin { state: Shared::new(s.into()) }
    }

    fn empty() -> Overview {
        let limits = Limits { longest: 604_800, per_person: None, warn_at: 80, remove_old: true, double_after: Some(600) };
        Overview { sign_in_test: false, signed_in: None, activity: None, used: 0, disk: 50 << 30, free: 40 << 30, transfers: 0, going: 0, days: vec![(net::now() / DAY * DAY, 0)], wishes: vec![], rooms: vec![], people: vec![], limits, mail: None }
    }

    fn busy() -> Admin {
        let today = net::now() / DAY * DAY;
        let wish = |n: u64| Wished { id: format!("w{n}"), title: if n == 0 { LONG.into() } else { String::new() }, owner: "Sam de Boer".into(), size: 5 << 30, expires: net::now() + DAY, keep: 2_419_200, reason: if n == 0 { LONG.repeat(3) } else { String::new() } };
        let room = |n: u64| RoomWished { id: format!("r{n}"), name: if n == 0 { LONG.into() } else { "Noor Bakker".into() }, used: 9 << 30, most: Some(10 << 30), wants: 20 << 30, reason: if n == 0 { LONG.repeat(2) } else { String::new() }, by_itself: (n == 1).then(|| net::now() + 60) };
        let person = |n: u64| PersonUse { usernames: vec![format!("user{n}"), format!("second{n}")], legacy_used: 0, id: format!("p{n}"), most: Some(100 << 30), own: n.is_multiple_of(3), name: format!("Persoon {n}"), email: format!("een.heel.lang.adres.van.persoon.{n}@afdeling.example.nl"), transfers: 1000, used: (200 - n) << 29 };
        let a = page(Overview {
            signed_in: Some(12),
            activity: Some(Activity { at: net::now(), days: 30, hours: (0..720).map(|h| {
                ((net::now() / HOUR - h) * HOUR, Actions { sign_ins: h % 11, shares: h % 19, reads: h % 27 })
            }).collect() }),
            used: 45 << 30,
            free: 3 << 30,
            transfers: 148,
            going: 5 << 30,
            days: (0..366).map(|n| (today - (365 - n) * DAY, (n % 45) << 30)).collect(),
            wishes: (0..2).map(wish).collect(),
            rooms: (0..2).map(room).collect(),
            people: (0..60).map(person).collect(),
            limits: Limits { per_person: Some(10 << 30), ..empty().limits },
            ..empty()
        });
        {
            let mut s = a.state.borrow_mut();
            s.unread = Unread { damaged: 1, old: 2 };
            s.maintenance.schedule = Some(Ok(Schedule { now: net::now(), notice: Some(Notice {
                start: net::now() + HOUR, end: net::now() + DAY, message: LONG.repeat(3),
            }) }));
            s.all = Rc::new((0..120).map(held).collect());
            let o = s.overview.clone().unwrap();
            let rows = s.all.clone();
            s.dashboard.update(&o, &rows);
            s.log = Rc::new((1..=200).rev().map(event).collect());
            s.older = true;
        }
        a
    }

    fn seen(a: &mut Admin, lang: Lang, wide: f32) -> String {
        words_in(&alone(&Context::default(), lang, wide, a, vec![]))
    }

    const TABS: [Tab; 6] = [Tab::Watch, Tab::People, Tab::Wishes, Tab::Settings, Tab::Maintenance, Tab::Log];

    /// What all parts say together.
    fn all_seen(a: &mut Admin, lang: Lang, wide: f32) -> String {
        let mut views = Vec::new();
        for panel in [Panel::Overview, Panel::Users, Panel::Data] {
            a.state.borrow_mut().panel = panel;
            views.push(seen(a, lang, wide));
        }
        views.extend(TABS.map(|tab| {
            a.state.borrow_mut().tab = tab;
            seen(a, lang, wide)
        }));
        views.join("\n")
    }

    /// Presses the first of these words that are on the page, and gives what is there after it.
    fn press(ctx: &Context, a: &mut Admin, wide: f32, words: &str) -> String {
        let mut at = None;
        for s in alone(ctx, Lang::Nl, wide, a, vec![]) {
            if let Shape::Text(t) = &s.shape {
                if at.is_none() && t.galley.text() == words {
                    at = Some(t.visual_bounding_rect().center());
                }
            }
        }
        let pos = at.unwrap_or_else(|| panic!("{words:?} isn't on the page"));
        let button = |pressed| Input::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        words_in(&alone(ctx, Lang::Nl, wide, a, vec![Input::PointerMoved(pos), button(true), button(false), Input::PointerGone]))
    }

    /// With nothing at all, and with much of everything, folded open too: all of it stays on the page.
    #[test]
    fn nothing_is_wider_than_the_page() {
        for wide in [360.0, 390.0, 601.0, 728.0, 901.0, 1132.0] {
            for lang in Lang::ALL {
                let mut open = busy();
                {
                    let mut s = open.state.borrow_mut();
                    (s.transfers, s.people, s.table, s.year) = (Some(MANY), Some(MANY), true, true);
                    s.room = Some(RoomForm { id: "p0".into(), gb: "x".into(), began: String::new(), pressed: true });
                    s.form = Some(Form { pressed: true, percent: "x".into(), gb: "x".into(), ..Form::new(&Words::new(lang), &empty().limits) });
                }
                for a in [&mut page(empty()), &mut busy(), &mut open] {
                    for (tab, panel) in TABS.map(|t| (t, Panel::Overview)).into_iter().chain([(Tab::Watch, Panel::Users), (Tab::Watch, Panel::Data)]) {
                        a.state.borrow_mut().panel = panel;
                        a.state.borrow_mut().tab = tab;
                        let drawn = alone(&Context::default(), lang, wide, a, vec![]);
                        assert!(drawn.len() > 10, "{tab:?}");
                        for s in drawn {
                            let r = s.shape.visual_bounding_rect();
                            let said = if let Shape::Text(t) = &s.shape { t.galley.text() } else { "" };
                            assert!(!r.is_positive() || r.min.x >= -0.5 && r.max.x <= wide + 0.5, "{tab:?}, {lang:?}, {wide} wide: {r:?} {said:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn requests_count_separately_from_their_replies() {
        let mut a = page(empty());
        {
            let mut s = a.state.borrow_mut();
            s.panel = Panel::Data;
            let rows = vec![
                Held { what: What::Files, size: 31, title: "Direct".into(), ..held(0) },
                Held { what: What::Received, size: 17, ..held(6) },
                Held { what: What::Text, size: 0, ..held(2) },
                Held { what: What::Text, size: 5, ..held(3) },
                Held { what: What::Request, size: 0, files: 0, title: "Vraag".into(), ..held(4) },
            ];
            s.dashboard.update(&empty(), &rows);
            s.all = Rc::new(rows);
        }
        let said = seen(&mut a, Lang::Nl, 1132.0);
        for value in ["1  ·  31 B", "1  ·  17 B", "2  ·  5 B"] {
            assert!(said.contains(value), "{said}");
        }
        assert!(!said.contains("1  ·  0 B"), "{said}");
        let ctx = Context::default();
        let direct = press(&ctx, &mut a, 1132.0, "Transfers");
        assert!(direct.contains("Direct") && !direct.contains("Foto's 6") && !direct.contains("Vraag"), "{direct}");
        press(&ctx, &mut a, 1132.0, "Filter wissen");
        let filtered = press(&ctx, &mut a, 1132.0, "Bestandsverzoek");
        assert!(filtered.contains("Vraag") && !filtered.contains("Foto's 6"), "{filtered}");
    }

    #[test]
    fn data_filters_inventory_and_refresh_keeps_the_selection() {
        let (ctx, mut a) = (Context::default(), busy());
        press(&ctx, &mut a, 1132.0, "Gegevens");
        assert!(a.state.borrow().panel == Panel::Data);
        let said = press(&ctx, &mut a, 1132.0, "Binnen 24 uur");
        assert!(said.contains("Foto's 2") && !said.contains("Foto's 30"), "{said}");
        assert!(press(&ctx, &mut a, 1132.0, "Filter wissen").contains("Foto's 30"));
        {
            let mut s = a.state.borrow_mut();
            s.find = "persoon 30".into();
            s.checked -= 29;
        }
        seen(&mut a, Lang::Nl, 1132.0);
        assert!(!a.state.borrow().loading);
        a.state.borrow_mut().checked -= 1;
        seen(&mut a, Lang::Nl, 1132.0);
        seen(&mut a, Lang::Nl, 1132.0);
        let s = a.state.borrow();
        assert!(s.loading && s.turn == 1 && s.panel == Panel::Data && s.find == "persoon 30");
    }

    #[test]
    fn activity_periods_and_manual_refresh() {
        let (ctx, mut a) = (Context::default(), busy());
        press(&ctx, &mut a, 1132.0, "Gebruikers");
        assert!(seen(&mut a, Lang::Nl, 1132.0).contains("Drukste moment"));
        press(&ctx, &mut a, 1132.0, "30 dagen");
        press(&ctx, &mut a, 1132.0, "Vernieuwen");
        assert!(a.state.borrow().loading);
        let mut a = busy();
        a.state.borrow_mut().tab = Tab::Settings;
        a.state.borrow_mut().checked -= 31;
        seen(&mut a, Lang::Nl, 1132.0);
        assert!(!a.state.borrow().loading);
    }

    #[test]
    fn maintenance_is_managed_only_from_its_own_tab() {
        let mut a = page(empty());
        let ctx = Context::default();
        for width in [360.0, 1132.0] {
            a.state.borrow_mut().tab = Tab::Watch;
            assert!(!seen(&mut a, Lang::Nl, width).contains("Bericht plannen"));
            press(&ctx, &mut a, width, "Onderhoud");
            assert!(seen(&mut a, Lang::Nl, width).contains("Bericht plannen"));
        }
        let mut a = busy();
        a.state.borrow_mut().tab = Tab::Maintenance;
        let scheduled = seen(&mut a, Lang::Nl, 1132.0);
        assert!(scheduled.contains("Ingepland") && scheduled.contains("Bericht wijzigen"));
        a.state.borrow_mut().maintenance.checked -= HOUR;
        assert!(seen(&mut a, Lang::Nl, 1132.0).contains("Nu zichtbaar"));
        a.state.borrow_mut().maintenance.checked -= DAY;
        assert!(seen(&mut a, Lang::Nl, 1132.0).contains("Bericht plannen"));
    }

    #[test]
    fn what_there_is_when_there_is_nothing() {
        let said = all_seen(&mut page(empty()), Lang::Nl, 1132.0);
        for words in ["Er zijn geen openstaande aanvragen.", "Er zijn geen transfers.", "Er is geen opslag in gebruik.", "Er zijn nog geen gebeurtenissen.", "geen limiet"] {
            assert!(said.contains(words), "{words}");
        }
        assert!(!said.contains("De schijf is voor"));
        // Until the server has answered there are no figures, and why not is said.
        let mut a = page(empty());
        (a.state.borrow_mut().overview, a.state.borrow_mut().failed) = (None, Some(No::Unreachable));
        let said = seen(&mut a, Lang::Nl, 1132.0);
        assert!(said.contains("Opnieuw proberen") && !said.contains("Opslag in gebruik"));
    }

    #[test]
    fn what_an_admin_has_to_know() {
        let said = all_seen(&mut busy(), Lang::Nl, 1132.0);
        for words in ["Aanvragen (4)", "20 GB goedkeuren", "Alleen na goedkeuring door een beheerder.", "Wordt automatisch goedgekeurd op", "De aanvraag van Noor Bakker voor 20 GB opslag is automatisch goedgekeurd", "De schijf is 94% vol.", "Eén transfer kan niet worden gelezen.", "2 transfers van de vorige versie", "4 weken goedkeuren", "Zonder naam", "van 50 GB"] {
            assert!(said.contains(words), "{words}");
        }
        // Exactly as full as the warning says, and just not.
        for (free, warned) in [(10 << 30, true), (11 << 30, false)] {
            assert_eq!(seen(&mut page(Overview { free, ..empty() }), Lang::En, 1132.0).contains("full."), warned);
        }
        // The address of a transfer is what opens it: it is nowhere on the page.
        assert!(!said.contains("id2") && !said.contains("w0"));
    }

    #[test]
    fn what_the_version_before_left_is_a_setting_while_there_is_any() {
        for (mut a, there) in [(busy(), true), (page(empty()), false)] {
            a.state.borrow_mut().tab = Tab::Settings;
            assert_eq!(seen(&mut a, Lang::Nl, 1132.0).contains("Oude bestanden automatisch verwijderen"), there);
        }
        let mut f = Form::new(&Words::new(Lang::Nl), &empty().limits);
        f.remove_old = false;
        assert!(f.changed() && !f.limits().unwrap().remove_old);
    }

    #[test]
    fn deleting_asks_first_and_names_what_goes() {
        let (ctx, mut a) = (Context::default(), busy());
        a.state.borrow_mut().panel = Panel::Data;
        // (The first line is that with the long name.)
        let said = press(&ctx, &mut a, 1132.0, "Verwijderen");
        assert!(said.contains("Transfer verwijderen?") && said.contains(&format!("\"{LONG}\" van Persoon 0 (0 bestanden, 100 GB)")), "{said}");
        assert!(a.state.borrow().busy.is_empty(), "nothing is done yet");
        press(&ctx, &mut a, 1132.0, "Annuleren");
        assert!(a.state.borrow().deleting.is_none() && a.state.borrow().busy.is_empty());
        a.state.borrow_mut().deleting = Some(Held { what: What::Request, ..held(7) });
        assert!(seen(&mut a, Lang::Nl, 390.0).contains("Het bestandsverzoek \"Foto's 7\" van Persoon 7 wordt verwijderd."));
    }

    #[test]
    fn everything_and_what_is_looked_for() {
        let (ctx, mut a) = (Context::default(), busy());
        a.state.borrow_mut().panel = Panel::Data;
        assert!(!seen(&mut a, Lang::Nl, 1132.0).contains("Foto's 30"));
        assert!(press(&ctx, &mut a, 1132.0, "Alle transfers").contains("Foto's 30"));
        a.state.borrow_mut().find = "persoon FOTO 118".into();
        let said = seen(&mut a, Lang::Nl, 1132.0);
        assert!(said.contains("Foto's 118") && !said.contains("Foto's 30"));
        a.state.borrow_mut().find = "bestaat niet".into();
        assert!(seen(&mut a, Lang::Nl, 1132.0).contains("Geen resultaten gevonden."));
    }

    #[test]
    fn a_person_is_found_and_gets_a_limit() {
        let (ctx, mut a) = (Context::default(), busy());
        assert!(press(&ctx, &mut a, 1132.0, "Gebruikersbeheer").contains("Persoon 0"));
        a.state.borrow_mut().find_person = "PERSOON 59".into();
        let said = press(&ctx, &mut a, 1132.0, "Aanpassen");
        assert!(said.contains("Persoon 59") && !said.contains("Persoon 5\n"), "{said}");
        let said = seen(&mut a, Lang::Nl, 1132.0);
        assert!(said.contains("Opslag van Persoon 59") && !said.contains("Terug naar de standaard"), "{said}");
        a.state.borrow_mut().room.as_mut().unwrap().gb = "300".into();
        assert!(seen(&mut a, Lang::Nl, 1132.0).contains("meer dan de hele schijf (50 GB)"));
        a.state.borrow_mut().room.as_mut().unwrap().gb = "1".into();
        assert!(seen(&mut a, Lang::Nl, 1132.0).contains("minder dan er nu in gebruik is"));
        // Nothing filled in is never "no limit" for one person.
        a.state.borrow_mut().room.as_mut().unwrap().gb = String::new();
        press(&ctx, &mut a, 1132.0, "Opslaan");
        assert!(a.state.borrow().busy.is_empty() && a.state.borrow().room.is_some());
        // Someone with a limit of their own can go back.
        a.state.borrow_mut().find_person = "persoon 57".into();
        press(&ctx, &mut a, 1132.0, "Aanpassen");
        assert!(seen(&mut a, Lang::Nl, 1132.0).contains("Terug naar de standaard (10 GB)"));
    }

    #[test]
    fn people_show_and_find_linked_logins_beside_the_name() {
        let mut a = busy();
        a.state.borrow_mut().tab = Tab::People;
        a.state.borrow_mut().find_person = "SECOND57 persoon".into();
        for width in [360.0, 1132.0] {
            let words = seen(&mut a, Lang::Nl, width);
            assert!(words.contains("Persoon 57  ·  user57, second57") && !words.contains("Persoon 56"), "{words}");
        }
    }

    #[test]
    fn twice_the_storage_by_itself() {
        let form = |after| Form::new(&Words::new(Lang::Nl), &Limits { double_after: after, ..empty().limits });
        let mut f = form(Some(630));
        assert!(!f.changed() && f.limits().unwrap().double_after == Some(630), "to the second when left alone");
        f.minutes = "60".into();
        assert!(f.changed() && f.limits().unwrap().double_after == Some(3600));
        for minutes in ["0", "", "x", "43201", "1,5"] {
            f.minutes = minutes.into();
            assert!(f.limits().is_err(), "{minutes}");
        }
        f.double = false;
        assert!(f.changed() && f.limits().unwrap().double_after.is_none(), "switched off the minutes don't matter");
        let mut f = form(None);
        assert!(!f.changed() && f.limits().unwrap().double_after.is_none());
        f.double = true;
        assert!(f.changed() && f.limits().unwrap().double_after == Some(600));
    }

    #[test]
    fn a_slider_for_storage() {
        assert_eq!(STEPS[step("300")], 300);
        assert_eq!(STEPS[step("290")], 300);
        assert_eq!((step(""), step("99999")), (0, STEPS.len() - 1));
    }

    #[test]
    fn the_axis_is_round() {
        const GB: u64 = 1 << 30;
        assert_eq!(axis(31 * GB, 50 * GB), (50.0, 3));
        assert_eq!(axis(200 * GB, 494 * GB), (500.0, 3));
        assert_eq!(axis(3 * GB, 2048 * GB), (4.0, 3), "a line on the ground says nothing");
        assert_eq!(axis(0, 0), (1.0, 2));
        assert_eq!(axis(1000 * GB, 1023 * GB), (2000.0, 3));
        for most in [1, 1023, 1 << 20, 77 * GB, 5000 * GB, u64::MAX] {
            let (top, unit) = axis(most, 0);
            assert!(top * 1024f64.powi(unit as i32) >= most as f64 * 0.999 && (1..=5).contains(&unit), "{most}");
        }
    }

    #[test]
    fn a_number_of_gigabytes() {
        const GB: u64 = 1 << 30;
        for (words, wanted) in [("", Ok(None)), (" 10 ", Ok(Some(10 * GB))), ("2,5", Ok(Some(5 * GB / 2))), ("2.5", Ok(Some(5 * GB / 2))), ("1000", Ok(Some(1000 * GB)))] {
            assert_eq!(gigabytes(words), wanted, "{words}");
        }
        for words in ["0", "-1", "1.000", "1,000", "10 GB", "inf", "1e3", ",", "1.2.3", "99999999999"] {
            assert_eq!(gigabytes(words), Err(()), "{words}");
        }
        // What isn't touched stays to the byte.
        let mut f = Form::new(&Words::new(Lang::Nl), &Limits { per_person: Some(10 * GB + 7), ..empty().limits });
        assert!(f.gb == "10" && !f.changed() && f.limits().unwrap().per_person == Some(10 * GB + 7));
        (f.gb, f.percent) = (String::new(), "90%".into());
        assert!(f.changed() && f.limits().unwrap() == Limits { per_person: None, warn_at: 90, ..empty().limits });
        for percent in ["0", "101", "", "x"] {
            f.percent = percent.into();
            assert!(f.limits().is_err(), "{percent}");
        }
    }

    #[test]
    fn the_log_stays_whole_when_it_is_asked_again() {
        let some = |from: u64, to: u64| (to..=from).rev().map(event).collect::<Vec<_>>();
        let numbers = |(all, kept): (Vec<Event>, bool)| (all.iter().map(|e| e.number).collect::<Vec<_>>(), kept);
        assert_eq!(numbers(joined(&some(8, 1), some(10, 6))), ((1..=10).rev().collect(), true));
        assert_eq!(numbers(joined(&some(5, 1), some(10, 6))), ((1..=10).rev().collect(), true), "just next to each other");
        assert_eq!(numbers(joined(&some(4, 1), some(10, 6))), ((6..=10).rev().collect(), false), "a hole");
        assert_eq!(numbers(joined(&[], some(3, 1))), (vec![3, 2, 1], false));
        assert_eq!(numbers(joined(&some(4, 1), vec![])), (vec![], false));
    }
}
