//! What is behind a link: the password or the sign-in when it asks for one, the files, a look at them, and a zip with a
//! password. A link to a text goes on in `text.rs`. `Gate` and `card` are also the way in to a request (`ask.rs`).
//!
//! One file and everything together come straight from `/d/…`. A folder, and all that gets a password, is got ready with
//! `/api/ticket` first, so no password is ever in an address.

use crate::app::{Route, Screen, Shared, View};
use crate::lang::Words;
use crate::net::{self, No};
use crate::text::Reading;
use crate::theme::*;
use crate::widgets::*;
use transflop_shared::api::{self, FileShown, How, LockDownloads, Opened, Ticket, What, ZipPassword, ZIP_PASSWORD_LEAST, ZIP_PASSWORD_MOST};
use transflop_shared::{preview, Open, Preview, Why, ONCE};
use egui::{vec2, Context, Id, Key, TextureHandle, Ui};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// A line longer than this is broken off and goes on on the next: none is laid out as a whole.
const LONGEST_LINE: usize = 2000;
/// How large the picture on a file's tile is read, for screens with twice the dots.
const THUMB: u32 = 92;

// ---------------------------------------------------------------------------------------------------------------
// The way in.

/// What can be done when something can't be opened.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Nothing,
    SignIn,
    Again,
}

/// What is said then: a heading, words (None: those of the answer itself), and what can be done.
fn closed(no: No) -> (&'static str, Option<&'static str>, Way) {
    match no {
        No::Why(Why::SignIn) => ("screens.signInTitle", Some("screens.signInMore"), Way::SignIn),
        No::Why(Why::NotForYou) => ("screens.notYouTitle", Some("screens.notYouMore"), Way::Nothing),
        No::Why(Why::Gone | Why::Bad) => ("screens.goneTitle", Some("screens.goneMore"), Way::Nothing),
        _ => ("screens.failedTitle", None, Way::Again),
    }
}

/// Between someone and what is behind a link: asks for the password, or says why it can't be opened.
#[derive(Default)]
pub struct Gate {
    id: String,
    /// Kept as long as the page is open, for a browser that keeps no cookies.
    password: String,
    asks: bool,
    pub busy: bool,
    no: Option<No>,
}

impl Gate {
    pub fn new(id: String) -> Gate {
        Gate { id, ..Gate::default() }
    }

    /// What to ask the server with; until the answer is `heard` nothing can be pressed.
    pub fn open(&mut self) -> Open {
        self.busy = true;
        self.now()
    }

    pub fn now(&self) -> Open {
        Open { id: self.id.clone(), password: self.password.clone() }
    }

    pub fn heard<T>(&mut self, got: Result<T, No>) -> Option<T> {
        self.busy = false;
        self.no = None;
        match got {
            Ok(t) => return Some(t),
            Err(No::Why(Why::PasswordNeeded)) => (self.asks, self.password) = (true, String::new()),
            Err(no) => {
                // (The box for the password stays for what a password can still solve.)
                self.asks &= matches!(no, No::Unreachable | No::Why(Why::WrongPassword | Why::TooManyTries | Why::Failed | Why::Busy));
                self.no = Some(no);
            }
        }
        None
    }

    pub fn unreachable(&self) -> bool {
        self.no == Some(No::Unreachable)
    }

    /// Whether asking again could give another answer without anything typed.
    pub fn stuck(&self) -> bool {
        !self.busy && !self.asks && self.no.is_some()
    }

    /// True: ask the server again.
    pub fn show(&mut self, ui: &mut Ui, v: &View) -> bool {
        if self.asks {
            let wrong = self.no.map(|no| v.said(no));
            let ask = Ask { title: v.t("password"), words: v.t("screens.passwordMore"), wrong, button: v.t("screens.open"), busy: self.busy };
            return middle(ui, 460.0, |ui| ask_password(ui, "link password", &mut self.password, ask));
        }
        let Some(no) = self.no else { return false };
        let (title, words, way) = closed(no);
        let words = match words {
            Some("screens.notYouMore") => v.words.with("screens.notYouMore", &[v.me.as_ref().map_or("", |m| if m.name.is_empty() { &m.email } else { &m.name })]),
            Some(key) => v.t(key).to_string(),
            None => v.said(no).to_string(),
        };
        card(ui, v.t(title), &words, |ui| match way {
            Way::SignIn => {
                if Button::new(v.t("signIn")).blue().show(ui).clicked() {
                    v.sign_in();
                }
                false
            }
            Way::Again => Button::new(v.t("screens.again")).on(!self.busy).show(ui).clicked(),
            Way::Nothing => false,
        })
    }
}

/// Asks until the server can be reached: the page says that it keeps trying. None: it said no, or the screen is gone.
pub async fn through<S, T: serde::de::DeserializeOwned>(state: &Shared<S>, v: &View, url: &str, gate: impl Fn(&mut S) -> &mut Gate) -> Option<T> {
    let mut wait = 2000;
    loop {
        let ask = gate(&mut state.borrow_mut()).open();
        let got = v.ask::<T>(url, &ask).await;
        {
            let mut s = state.borrow_mut();
            let g = gate(&mut s);
            let got = g.heard(got);
            v.repaint();
            if got.is_some() || !g.unreachable() {
                return got;
            }
            g.busy = true;
        }
        net::pause(wait).await;
        wait = (wait * 2).min(15000);
        if Rc::strong_count(state) == 1 {
            return None;
        }
    }
}

/// One thing to say in the middle of the page.
pub fn card<R>(ui: &mut Ui, title: &str, words: &str, buttons: impl FnOnce(&mut Ui) -> R) -> R {
    middle(ui, 560.0, |ui| {
        sheet(ui, |ui| {
            pad(ui, 28.0, 26.0, |ui| {
                text(ui, title, house(25.0), pal().deep);
                ui.add_space(6.0);
                usual(ui, words);
                ui.add_space(16.0);
                row(ui, 10.0, buttons)
            })
        })
    })
}

// ---------------------------------------------------------------------------------------------------------------
// What is said about files.

/// "1 file", "4 files".
pub fn count(w: &Words, files: usize) -> String {
    if files == 1 { w.t("screens.file").into() } else { w.with("screens.files", &[&files.to_string()]) }
}

/// What something is called: its title, and without one what is in it.
pub fn name(w: &Words, what: What, title: &str, files: &[FileShown]) -> String {
    match (title.trim(), what, files) {
        ("", What::Text, _) => w.t("screens.aText").into(),
        ("", What::Request, _) => w.t("screens.aRequest").into(),
        ("", What::Files | What::Received, [one]) => one.name.clone(),
        ("", What::Files, all) => count(w, all.len()),
        ("", What::Received, _) => w.t("screens.receivedFiles").into(),
        (title, ..) => title.into(),
    }
}

fn size(files: &[&FileShown]) -> u64 {
    files.iter().map(|f| f.size).sum()
}

/// How often a file can still be downloaded. `here`: how many there will have been once what was started here is done.
fn left(limit: Option<u32>, f: &FileShown, here: Option<u32>) -> Option<u32> {
    limit.map(|l| l.saturating_sub(f.downloads.max(here.unwrap_or(0))))
}

/// The small words under a file's name. `inside`: it is shown under the folder with this name.
fn small(w: &Words, f: &FileShown, left: Option<u32>, mine: bool, inside: Option<&str>) -> String {
    let below = inside.and_then(|top| f.path.strip_prefix(top)).map(|p| p.trim_matches('/')).unwrap_or("");
    let mut all = Vec::new();
    if !below.is_empty() {
        all.push(below.to_string());
    }
    all.push(w.size(f.size));
    match left {
        Some(0) => all.push(w.t("screens.noneLeft").into()),
        Some(1) => all.push(w.t("screens.oneLeft").into()),
        Some(n) => all.push(w.with("screens.timesLeft", &[&n.to_string()])),
        None => {}
    }
    match f.downloads {
        1 if mine => all.push(w.t("screens.fetchedOnce").into()),
        n if mine && n > 1 => all.push(w.with("screens.fetchedTimes", &[&n.to_string()])),
        _ => {}
    }
    all.join(", ")
}

#[derive(Debug, PartialEq)]
enum Item {
    File(usize),
    Folder(String, Vec<usize>),
}

/// Files as they were sent: those in a folder together under the first folder of their path, where the first of them is.
fn items(files: &[FileShown]) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for (n, f) in files.iter().enumerate() {
        let top = f.path.split('/').next().unwrap_or("");
        if top.is_empty() {
            out.push(Item::File(n));
        } else if let Some(Item::Folder(_, all)) = at.get(top).and_then(|i| out.get_mut(*i)) {
            all.push(n);
        } else {
            at.insert(top, out.len());
            out.push(Item::Folder(top.into(), vec![n]));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Downloading.

/// What someone wants to have. `keys`: None: everything.
struct Take {
    keys: Option<Vec<String>>,
    how: How,
}

/// Where that comes from.
enum From {
    Address(String),
    /// Got ready first: with a password, a part of it all, or files with a limit (then the server says what others are
    /// just fetching).
    Ticket(api::Ask),
}

fn from(id: &str, files: &[FileShown], limited: bool, t: Take) -> From {
    match (&t.how, &t.keys) {
        _ if limited => From::Ticket(api::Ask { id: id.into(), keys: t.keys, how: t.how }),
        (How::Plain, None) if files.len() == 1 => From::Address(format!("/d/{id}/{}", files[0].key)),
        (How::Plain, None) => From::Address(format!("/d/{id}/all.zip")),
        (How::TarGz, None) => From::Address(format!("/d/{id}/all.tar.gz")),
        (How::Plain, Some(keys)) if keys.len() == 1 => From::Address(format!("/d/{id}/{}", keys[0])),
        _ => From::Ticket(api::Ask { id: id.into(), keys: t.keys, how: t.how }),
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Choice {
    Mine,
    Make,
    Type,
}

/// The part that is open under "Download as locked zip".
#[derive(Default)]
struct Zip {
    /// None: as the person's settings say.
    open: Option<bool>,
    choice: Option<Choice>,
    typed: String,
    short: bool,
}

impl Zip {
    fn choice(&self, fixed: bool) -> Choice {
        self.choice.filter(|c| fixed || *c != Choice::Mine).unwrap_or(if fixed { Choice::Mine } else { Choice::Make })
    }

    /// The password as the server wants it. None: what was typed is too short.
    fn password(&self, fixed: bool) -> Option<ZipPassword> {
        match self.choice(fixed) {
            Choice::Mine => Some(ZipPassword::Mine),
            Choice::Make => Some(ZipPassword::Make),
            Choice::Type => (self.typed.chars().count() >= ZIP_PASSWORD_LEAST).then(|| ZipPassword::Typed(self.typed.clone())),
        }
    }
}

/// A password the server made: it says it only this once.
struct Made {
    file: String,
    password: String,
    copied: bool,
}

enum Seen {
    Loading,
    Nothing,
    Image(TextureHandle),
    Text(Vec<String>),
}

struct Peek {
    key: String,
    seen: Seen,
    /// The lines broken to fit so many letters, and those lines.
    broken: Option<(usize, Vec<String>)>,
}

#[derive(Default)]
struct State {
    gate: Gate,
    opened: Option<Opened>,
    /// It was open, and now it is gone.
    over: bool,
    reading: Reading,
    zip: Zip,
    /// A download is being got ready.
    readying: bool,
    made: Option<Made>,
    /// How many downloads a file has once those that were started here are done.
    here: HashMap<String, u32>,
    unfolded: HashSet<String>,
    /// None in it: there is no picture to show.
    thumbs: HashMap<String, Option<TextureHandle>>,
    thumbing: bool,
    peek: Option<Peek>,
    long_lines: bool,
}

pub struct Download {
    state: Shared<State>,
}

async fn open(state: Shared<State>, v: View) {
    if let Some(o) = through::<_, Opened>(&state, &v, "/api/open", |s| &mut s.gate).await {
        state.borrow_mut().opened = Some(o);
        v.repaint();
    }
}

/// Looks again at what is open already: how many downloads are left, and whether it is still there.
async fn refresh(state: Shared<State>, v: View) {
    let ask = state.borrow().gate.now();
    let got = v.ask::<Opened>("/api/open", &ask).await;
    let mut s = state.borrow_mut();
    match got {
        Ok(o) => (s.opened, s.over) = (Some(o), false),
        Err(No::Why(Why::Gone)) => s.over = true,
        // (Its sender changed who may open it.)
        Err(no @ No::Why(Why::NotForYou | Why::SignIn | Why::PasswordNeeded | Why::WrongPassword)) => {
            s.opened = None;
            s.gate.heard::<()>(Err(no));
        }
        Err(_) => {}
    }
    v.repaint();
}

async fn read_text(state: Shared<State>, v: View) {
    let ask = state.borrow().gate.now();
    let got = v.ask::<String>("/api/read-text", &ask).await;
    state.borrow_mut().reading.heard(got);
    v.repaint();
}

async fn ready(state: Shared<State>, v: View, ask: api::Ask, limited: bool) {
    let got = v.ask::<Ticket>("/api/ticket", &ask).await;
    {
        let mut s = state.borrow_mut();
        s.readying = false;
        match got {
            Ok(t) => {
                // (The word works once, and not for long.)
                net::download(&format!("/t/{}", t.ticket));
                s.started(ask.keys.as_deref());
                if let Some(password) = t.password {
                    s.made = Some(Made { file: t.name, password, copied: false });
                }
                s.zip.typed.clear();
                match t.left_out {
                    0 => v.toast(v.t("screens.started")),
                    1 => v.toast(v.t("screens.startedWithoutOne")),
                    n => v.toast(v.words.with("screens.startedWithout", &[&n.to_string()])),
                }
            }
            // (Too many are waiting to be fetched: those are over in a minute. Or its last downloads go to others.)
            Err(No::Why(Why::Busy)) => return v.toast(v.t("screens.manyWaiting")),
            Err(no) => return v.failed(no),
        }
    }
    if limited {
        later(state, v).await;
    }
}

/// A download is counted once it's all there: a moment later it is known how many are left.
async fn later(state: Shared<State>, v: View) {
    net::pause(4000).await;
    refresh(state, v).await;
}

/// The lines of a text, none longer than `most` letters. A tab is four spaces.
fn lines(text: &str, most: usize) -> Vec<String> {
    let most = most.max(1);
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.replace('\t', "    ");
        let mut rest = line.as_str();
        while let Some((at, _)) = rest.char_indices().nth(most) {
            out.push(rest[..at].to_string());
            rest = &rest[at..];
        }
        out.push(rest.to_string());
    }
    out
}

async fn look(state: Shared<State>, v: View, key: String, how: Preview) {
    let url = format!("/d/{}/{key}?preview=1", state.borrow().gate.id);
    let seen = match (net::bytes(&url).await, how) {
        (None, _) => Seen::Nothing,
        (Some(b), Preview::Text) => Seen::Text(lines(&String::from_utf8_lossy(&b), LONGEST_LINE)),
        (Some(b), Preview::Image) => match net::picture(&b, 2048).await {
            Some(img) => Seen::Image(v.ctx.load_texture(format!("look {key}"), img, egui::TextureOptions::LINEAR)),
            None => Seen::Nothing,
        },
    };
    if let Some(p) = state.borrow_mut().peek.as_mut().filter(|p| p.key == key) {
        p.seen = seen;
    }
    v.repaint();
}

/// The picture on a file's tile, one at a time and only of what is in view.
async fn thumb(state: Shared<State>, v: View, key: String) {
    let url = format!("/d/{}/{key}?preview=1", state.borrow().gate.id);
    let image = match net::bytes(&url).await {
        Some(b) => net::picture(&b, THUMB).await,
        None => None,
    };
    let picture = image.map(|i| v.ctx.load_texture(format!("thumb {key}"), i, egui::TextureOptions::LINEAR));
    let mut s = state.borrow_mut();
    s.thumbing = false;
    s.thumbs.insert(key, picture);
    v.repaint();
}

impl State {
    /// Counts what was started here: a file with one download left isn't asked for twice.
    fn started(&mut self, keys: Option<&[String]>) {
        let Some(o) = &self.opened else { return };
        for f in o.files.iter().filter(|f| keys.is_none_or(|k| k.contains(&f.key))) {
            self.here.insert(f.key.clone(), f.downloads.max(self.here.get(&f.key).copied().unwrap_or(0)) + 1);
        }
    }
}

/// How a file can be looked at. Of one with a limit there is no preview: a look isn't counted.
fn how_seen(o: &Opened, f: &FileShown, most: u64) -> Option<Preview> {
    preview(&f.name, &f.kind, f.size, if o.limit.is_some() { ONCE } else { 1 }, most)
}

impl Download {
    pub fn new(v: &View, id: String) -> Download {
        let state = Shared::new(State { gate: Gate::new(id), ..State::default() }.into());
        net::spawn(open(state.clone(), v.clone()));
        Download { state }
    }

    fn take(&self, v: &View, s: &mut State, t: Take) {
        let Some(o) = &s.opened else { return };
        let limited = o.limit.is_some();
        match from(&s.gate.id, &o.files, limited, Take { keys: t.keys.clone(), how: t.how }) {
            From::Address(url) => {
                net::download(&url);
                s.started(t.keys.as_deref());
                v.toast(v.t("screens.started"));
            }
            From::Ticket(ask) => {
                s.readying = true;
                net::spawn(ready(self.state.clone(), v.clone(), ask, limited));
            }
        }
    }

    /// The choices for a zip with a password. True: download everything in one.
    fn locked(ui: &mut Ui, v: &View, zip: &mut Zip, fixed: bool, always: bool, on: bool) -> bool {
        let mut choice = zip.choice(fixed);
        let least = v.words.with("screens.typeMore", &[&ZIP_PASSWORD_LEAST.to_string()]);
        let mut cards = vec![(Choice::Make, v.t("screens.make"), v.t("screens.makeMore")), (Choice::Type, v.t("screens.type"), least.as_str())];
        if fixed {
            cards.insert(0, (Choice::Mine, v.t("screens.fixed"), v.t("screens.fixedMore")));
        }
        if options(ui, &mut choice, &cards) {
            (zip.choice, zip.short) = (Some(choice), false);
            if choice == Choice::Type {
                ui.ctx().memory_mut(|m| m.request_focus(Id::unique("zip typed")));
            }
        }
        ui.add_space(10.0);
        let button = |ui: &mut Ui| Button::new(v.t("screens.lockedZip")).blue().on(on).show(ui).clicked();
        let pressed = if choice == Choice::Type {
            let field = Field::new("zip typed").mono().hint(v.t("screens.typeHint")).most(ZIP_PASSWORD_MOST).wrong(zip.short);
            let (r, pressed) = field.beside(ui, &mut zip.typed, button);
            if r.changed() {
                zip.short = false;
            }
            if zip.short {
                ui.add_space(6.0);
                text(ui, &least, font(FINE), pal().bad);
            }
            pressed || on && entered(ui, &r)
        } else {
            button(ui)
        };
        ui.add_space(8.0);
        let more = [v.t("screens.opensWith"), v.t("screens.namesShow"), v.t(if always { "screens.locksAll" } else { "screens.locksFolders" })];
        fine(ui, more.join(" "));
        if v.me.is_some() && !fixed && link(ui, v.t("screens.setFixed"), FINE).clicked() {
            v.go(Route::Settings);
        }
        pressed
    }

    fn body(&self, ui: &mut Ui, v: &View, s: &mut State) {
        let State { opened, over, zip, readying, here, unfolded, thumbs, thumbing, peek, long_lines, .. } = &mut *s;
        let Some(o) = opened else { return };
        let me = v.me.as_deref();
        let fixed = me.is_some_and(|m| m.zip_password_set);
        let setting = me.map_or(LockDownloads::Never, |m| m.settings.lock);
        let always = setting == LockDownloads::Always;
        let lock = zip.open.unwrap_or(setting != LockDownloads::Never);
        let more = |f: &FileShown| left(o.limit, f, here.get(&f.key).copied());
        let any = |f: &FileShown| more(f) != Some(0);
        let all: Vec<&FileShown> = o.files.iter().filter(|f| any(f)).collect();
        let (on, whole) = (!*readying && all.len() == o.files.len(), v.words.size(size(&all)));
        // (What was asked for, and whether it gets a password.)
        let mut take: Option<(Option<Vec<String>>, bool)> = None;
        let mut tar = false;
        let mut look_at = None;
        let mut thumb_of = None;
        // (As far from the edge as what is in a `FileRow`.)
        let side = if phone(ui) { 14.0 } else { 20.0 };
        label(ui, |ui| {
            label_head(ui, |ui| {
                label_words(ui, &name(&v.words, o.what, &o.title, &o.files), &o.message);
                let sender = match (o.from.as_str(), o.what) {
                    ("", What::Received) => v.t("screens.throughRequest").to_string(),
                    ("", _) => String::new(),
                    (from, _) => v.words.with("screens.from", &[from]),
                };
                if !sender.is_empty() {
                    ui.add_space(8.0);
                    text(ui, sender, bold(FINE), WHITE);
                }
            });
            if *over {
                return pad(ui, side, 20.0, |ui| {
                    strong(ui, v.t("screens.overTitle"));
                    usual(ui, v.t("screens.overMore"));
                });
            }
            pad(ui, side, 18.0, |ui| {
                let buttons = |ui: &mut Ui| {
                    row(ui, 10.0, |ui| {
                        // (Who has zips locked by a setting reads on the button that this one isn't.)
                        let plain = if lock && setting != LockDownloads::Never { "screens.downloadPlain" } else if o.files.len() == 1 { "screens.downloadOne" } else { "screens.downloadAll" };
                        let plain = v.words.with(plain, &[&whole]);
                        let button = Button::new(&plain).on(on);
                        if if lock && setting != LockDownloads::Never { button } else { button.blue() }.show(ui).clicked() {
                            take = Some((None, false));
                        }
                        if Button::new(v.t("screens.asLocked")).show(ui).clicked() {
                            zip.open = Some(!lock);
                        }
                    });
                };
                let until = v.words.with("screens.availableUntil", &[&v.words.when(o.expires)]);
                sides(ui, 300.0, buttons, |ui| fine(ui, until));
                if lock {
                    ui.add_space(18.0);
                    if Self::locked(ui, v, zip, fixed, always, on) {
                        take = Some((None, true));
                    }
                }
                if o.limit.is_some() {
                    ui.add_space(14.0);
                    let once = o.limit == Some(1);
                    let words = if once { v.t("screens.limitOnce").to_string() } else { v.words.with("screens.limitTimes", &[&o.limit.unwrap_or(0).to_string()]) };
                    let words = |ui: &mut Ui| {
                        usual(ui, words);
                        if o.files.len() > 1 {
                            fine(ui, v.t("screens.limitZip"));
                        }
                    };
                    notice(ui, Tone::Plain, words, |_| {});
                }
            });
            let mut one = |ui: &mut Ui, f: &FileShown, inside: Option<&str>| {
                let how = how_seen(o, f, v.config.max_preview);
                let picture = thumbs.get(&f.key).and_then(|t| t.as_ref());
                if how == Some(Preview::Image) && !thumbs.contains_key(&f.key) && ui.clip_rect().y_range().contains(ui.cursor().min.y) {
                    thumb_of.get_or_insert_with(|| f.key.clone());
                }
                let words = small(&v.words, f, more(f), o.mine && o.what == What::Files, inside);
                let row = FileRow { tile: picture.map_or(Tile::File(&f.name), Tile::Picture), name: &f.name, small: &words, tone: Tone::Plain, part: None };
                row.show(
                    ui,
                    |ui| {
                        if let Some(how) = how {
                            if flat(ui, v.t("screens.look")).clicked() {
                                look_at = Some((f.key.clone(), how));
                            }
                        }
                        if Button::new(v.t("screens.download")).small().on(!*readying && any(f)).show(ui).clicked() {
                            take = Some((Some(vec![f.key.clone()]), lock && always));
                        }
                    },
                    |ui| {
                        if !f.comment.is_empty() {
                            ui.add_space(4.0);
                            fine(ui, &f.comment);
                        }
                    },
                );
            };
            let mut folder = None;
            for item in items(&o.files) {
                match item {
                    Item::File(n) => one(ui, &o.files[n], None),
                    Item::Folder(top, inside) => {
                        let inside: Vec<&FileShown> = inside.iter().map(|n| &o.files[*n]).collect();
                        let words = format!("{}, {}", count(&v.words, inside.len()), v.words.size(size(&inside)));
                        let is_open = unfolded.contains(&top);
                        let row = FileRow { tile: Tile::Folder, name: &top, small: &words, tone: Tone::Plain, part: None };
                        row.show(
                            ui,
                            |ui| {
                                if flat(ui, if is_open { v.t("screens.foldIn") } else { v.t("screens.foldOut") }).clicked() && !unfolded.remove(&top) {
                                    unfolded.insert(top.clone());
                                }
                                if Button::new(v.t("screens.download")).small().on(!*readying && inside.iter().all(|f| any(f))).show(ui).clicked() {
                                    folder = Some(inside.iter().map(|f| f.key.clone()).collect::<Vec<_>>());
                                }
                            },
                            |_| {},
                        );
                        if is_open {
                            inside.iter().for_each(|f| one(ui, f, Some(&top)));
                        }
                    }
                }
            }
            if let Some(keys) = folder {
                take = Some((Some(keys), lock));
            }
            if o.files.len() > 1 {
                part(ui, side, 14.0, |ui| tar = link(ui, v.t("screens.tarGz"), FINE).clicked() && on);
            } else {
                ui.add_space(12.0);
            }
        });
        let turn = peek.as_mut().and_then(|p| look_window(ui.ctx(), v, o, p, long_lines));
        match turn {
            Some(Turn::Close) => *peek = None,
            Some(Turn::To(key, how)) => look_at = Some((key, how)),
            None => {}
        }
        if let Some((key, how)) = look_at {
            *peek = Some(Peek { key: key.clone(), seen: Seen::Loading, broken: None });
            net::spawn(look(self.state.clone(), v.clone(), key, how));
        }
        if let Some(key) = thumb_of.filter(|_| !*thumbing) {
            *thumbing = true;
            net::spawn(thumb(self.state.clone(), v.clone(), key));
        }
        if tar {
            return self.take(v, s, Take { keys: None, how: How::TarGz });
        }
        match take {
            Some((keys, false)) => self.take(v, s, Take { keys, how: How::Plain }),
            Some((keys, true)) => match s.zip.password(fixed) {
                Some(p) => self.take(v, s, Take { keys, how: How::Locked(p) }),
                None => {
                    s.zip.short = true;
                    ui.ctx().memory_mut(|m| m.request_focus(Id::unique("zip typed")));
                }
            },
            None => {}
        }
    }
}

/// The password the server made, until the person has it. True: it can go.
fn made(ui: &mut Ui, v: &View, m: &mut Made) -> bool {
    let words = |ui: &mut Ui| {
        fine(ui, v.words.with("screens.madeFor", &[&m.file]));
        text(ui, &m.password, mono(USUAL), pal().ink);
        ui.add_space(4.0);
        strong(ui, v.t("screens.madeOnce"));
    };
    let mut away = false;
    let (_, copy) = notice(ui, Tone::Warn, words, |ui| {
        let copy = Button::new(v.t("screens.copyPassword")).small().show(ui).clicked();
        away = Button::new(v.t("screens.haveIt")).small().show(ui).clicked();
        copy
    });
    if copy {
        v.copy(m.password.as_str());
        m.copied = true;
    }
    away
}

impl Screen for Download {
    fn show(&mut self, ui: &mut Ui, v: &View) {
        let mut guard = self.state.borrow_mut();
        let s = &mut *guard;
        // (Above everything, also when the link stopped in the meantime.)
        if let Some(m) = &mut s.made {
            if middle(ui, 940.0, |ui| made(ui, v, m)) {
                s.made = None;
            }
            ui.add_space(20.0);
        }
        let Some(o) = &s.opened else {
            if s.gate.show(ui, v) {
                net::spawn(open(self.state.clone(), v.clone()));
            }
            return;
        };
        let (own, is_text) = (o.mine, o.what == What::Text);
        middle(ui, 940.0, |ui| {
            if is_text {
                let State { reading, opened: Some(o), .. } = &mut *s else { return };
                if reading.show(ui, v, o) {
                    net::spawn(read_text(self.state.clone(), v.clone()));
                }
            } else {
                self.body(ui, v, s);
            }
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                let (words, to) = if own { (v.t("screens.backToMine"), Route::Mine) } else { (v.t("screens.sendToo"), Route::Send) };
                if link(ui, words, USUAL).clicked() {
                    v.go(to);
                }
            });
        });
    }

    fn unsaved(&self) -> bool {
        let s = self.state.borrow();
        s.made.as_ref().is_some_and(|m| !m.copied) || s.reading.unsaved()
    }

    fn again(&mut self, v: &View) {
        let mut s = self.state.borrow_mut();
        if s.opened.as_ref().is_some_and(|o| o.what != What::Text) {
            s.here.clear();
            net::spawn(refresh(self.state.clone(), v.clone()));
        } else if s.gate.stuck() {
            net::spawn(open(self.state.clone(), v.clone()));
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// A look at a file.

enum Turn {
    Close,
    To(String, Preview),
}

/// The window with a file in it, over the page.
fn look_window(ctx: &Context, v: &View, o: &Opened, p: &mut Peek, long_lines: &mut bool) -> Option<Turn> {
    // (In the order of the page: a folder's files are together.)
    let order = items(&o.files).into_iter().flat_map(|i| match i {
        Item::File(n) => vec![n],
        Item::Folder(_, all) => all,
    });
    let all: Vec<(&FileShown, Preview)> = order.map(|n| &o.files[n]).filter_map(|f| Some((f, how_seen(o, f, v.config.max_preview)?))).collect();
    let at = all.iter().position(|(f, _)| f.key == p.key)?;
    let to = |n: usize| all.get(n).map(|(f, how)| Turn::To(f.key.clone(), *how));
    let page = ctx.content_rect();
    let wide = (page.width() - 32.0).min(900.0) - 40.0;
    let high = (page.height() - 200.0).max(120.0);
    let mut turn = None;
    let frame = egui::Frame::new().fill(pal().card).stroke(egui::Stroke::new(1.0, pal().line)).corner_radius(ROUND).inner_margin(20);
    let r = egui::Modal::new(Id::unique("look")).frame(frame).backdrop_color(pal().ink.gamma_multiply(0.45)).show(ctx, |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        ui.set_width(wide);
        sides(
            ui,
            150.0,
            |ui| {
                strong(ui, &all[at].0.name);
                if all.len() > 1 {
                    fine(ui, format!("{} / {}", at + 1, all.len()));
                }
            },
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if all[at].1 == Preview::Text && flat(ui, if *long_lines { v.t("screens.wrap") } else { v.t("screens.noWrap") }).clicked() {
                    *long_lines = !*long_lines;
                }
                if all.len() > 1 {
                    if Button::new(v.t("screens.previous")).small().on(at > 0).show(ui).clicked() {
                        turn = at.checked_sub(1).and_then(to);
                    }
                    if Button::new(v.t("screens.next")).small().on(at + 1 < all.len()).show(ui).clicked() {
                        turn = to(at + 1);
                    }
                }
                if cross(ui, v.t("close")).clicked() {
                    turn = Some(Turn::Close);
                }
            },
        );
        ui.add_space(14.0);
        match &p.seen {
            Seen::Loading => {
                ui.allocate_space(vec2(wide, 80.0));
            }
            Seen::Nothing => {
                usual(ui, v.t("screens.noLook"));
            }
            Seen::Image(t) => {
                let size = t.size_vec2();
                let size = size * (wide / size.x).min(high / size.y).min(1.0);
                ui.vertical_centered(|ui| ui.image((t.id(), size)));
            }
            Seen::Text(whole) => {
                let font = mono(13.0);
                let letter = ui.painter().layout_no_wrap("m".into(), font.clone(), pal().ink).size().x.max(1.0);
                let fits = (((wide - 34.0) / letter) as usize).max(10);
                let shown = if *long_lines {
                    whole
                } else {
                    if p.broken.as_ref().is_none_or(|(n, _)| *n != fits) {
                        p.broken = Some((fits, whole.iter().flat_map(|l| if l.is_empty() { vec![String::new()] } else { lines(l, fits) }).collect()));
                    }
                    p.broken.as_ref().map(|(_, l)| l).unwrap_or(whole)
                };
                egui::Frame::new().fill(pal().ground).stroke(egui::Stroke::new(1.0, pal().line)).corner_radius(ROUND_SMALL).inner_margin(12).show(ui, |ui| {
                    egui::ScrollArea::both().max_height(high - 24.0).min_scrolled_height(high - 24.0).auto_shrink([false, true]).show_rows(ui, 19.0, shown.len(), |ui, seen| {
                        for line in &shown[seen] {
                            ui.add(egui::Label::new(egui::RichText::new(line).font(font.clone()).color(pal().ink).line_height(Some(19.0))).extend());
                        }
                    });
                });
            }
        }
    });
    if r.should_close() {
        turn = Some(Turn::Close);
    }
    ctx.input(|i| {
        if i.key_pressed(Key::ArrowLeft) && at > 0 {
            turn = to(at - 1);
        } else if i.key_pressed(Key::ArrowRight) && at + 1 < all.len() {
            turn = to(at + 1);
        }
    });
    turn
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::painted;
    use crate::lang::Lang;

    fn file(key: &str, path: &str, downloads: u32) -> FileShown {
        FileShown { key: key.into(), name: format!("{key}.txt"), path: path.into(), size: 2048, kind: "text/plain".into(), comment: String::new(), downloads, last_download: None }
    }

    fn opened(limit: Option<u32>, files: Vec<FileShown>) -> Opened {
        Opened { what: What::Files, title: "Open dag".into(), message: "Alles van zaterdag.".into(), from: "Noor Bakker".into(), expires: 1_798_200_000, limit, files, mine: false }
    }

    #[test]
    fn long_lines_are_broken_and_none_is_lost() {
        assert_eq!(lines("ab\n\ncdéfg\r\nh", 3), ["ab", "", "cdé", "fg", "h"]);
        assert_eq!(lines("abc", 3), ["abc"]);
        assert_eq!(lines("\tx", 80), ["    x"]);
        assert!(lines("", 3).is_empty());
    }

    #[test]
    fn folders_come_together() {
        let files = [file("a", "", 0), file("b", "Fotos/2026", 0), file("c", "", 0), file("d", "Fotos", 0), file("e", "Fotos2", 0)];
        assert_eq!(items(&files), [Item::File(0), Item::Folder("Fotos".into(), vec![1, 3]), Item::File(2), Item::Folder("Fotos2".into(), vec![4])]);
        let w = Words::new(Lang::En);
        assert_eq!(small(&w, &files[1], None, false, Some("Fotos")), "2026, 2 kB");
        assert_eq!(small(&w, &files[3], None, false, Some("Fotos")), "2 kB");
    }

    #[test]
    fn how_many_downloads_are_left() {
        let w = Words::new(Lang::Nl);
        let said = |limit, had, here, mine| small(&w, &file("a", "", had), left(limit, &file("a", "", had), here), mine, None);
        assert_eq!(said(None, 3, None, false), "2 kB");
        assert_eq!(said(None, 3, None, true), "2 kB, 3 keer gedownload");
        assert_eq!(said(Some(5), 3, None, false), "2 kB, nog 2 keer");
        assert_eq!(said(Some(5), 3, Some(4), false), "2 kB, nog 1 keer");
        assert_eq!(said(Some(1), 0, Some(1), false), "2 kB, gedownload");
        assert_eq!(left(Some(2), &file("a", "", 3), None), Some(0), "the limit was made lower");
    }

    #[test]
    fn a_password_is_never_in_an_address() {
        let two = [file("a", "", 0), file("b", "F", 0)];
        let at = |files: &[FileShown], keys: Option<&[&str]>, how: How| match from("k7", files, false, Take { keys: keys.map(|k| k.iter().map(|k| k.to_string()).collect()), how }) {
            From::Address(url) => url,
            From::Ticket(ask) => format!("{:?}", ask),
        };
        assert_eq!(at(&two, None, How::Plain), "/d/k7/all.zip");
        assert_eq!(at(&two[..1], None, How::Plain), "/d/k7/a");
        assert_eq!(at(&two, None, How::TarGz), "/d/k7/all.tar.gz");
        assert_eq!(at(&two, Some(&["b"]), How::Plain), "/d/k7/b");
        assert!(at(&two, Some(&["a", "b"]), How::Plain).starts_with("Ask"));
        let once = Take { keys: Some(vec!["a".into()]), how: How::Plain };
        assert!(matches!(from("k7", &two, true, once), From::Ticket(_)), "a limit: the server says whether it can be had");
        for keys in [None, Some(&["a"][..])] {
            let said = at(&two, keys, How::Locked(ZipPassword::Typed("geheim-genoeg".into())));
            assert!(said.starts_with("Ask") && !said.contains("geheim"), "{said}");
        }
    }

    #[test]
    fn which_password_a_zip_gets() {
        let mut z = Zip::default();
        assert!(z.password(true) == Some(ZipPassword::Mine) && z.password(false) == Some(ZipPassword::Make));
        z.choice = Some(Choice::Mine);
        assert!(z.password(false) == Some(ZipPassword::Make), "there is no fixed one (any more)");
        z.choice = Some(Choice::Type);
        z.typed = "zeven77".into();
        assert!(z.password(true).is_none());
        z.typed = "achttien".into();
        assert!(z.password(true) == Some(ZipPassword::Typed("achttien".into())));
    }

    #[test]
    fn the_way_in() {
        let no = |why| Err::<(), No>(No::Why(why));
        let mut g = Gate::new("k7".into());
        g.heard(no(Why::PasswordNeeded));
        assert!(g.asks && g.no.is_none() && !g.stuck());
        g.password = "fout".into();
        assert_eq!(g.open().password, "fout");
        g.heard(no(Why::WrongPassword));
        assert!(g.asks && !g.busy && g.no.is_some());
        g.heard(Err::<(), No>(No::Unreachable));
        assert!(g.asks && g.unreachable(), "what was typed can be sent again");
        // It ended while the password was typed: no box for a password any more.
        g.heard(no(Why::Gone));
        assert!(!g.asks && g.stuck());
        assert_eq!(g.heard(Ok(3)), Some(3));
        assert!(!g.stuck());
    }

    /// Every way it can be closed, and nothing of what it is about.
    #[test]
    fn what_is_said_when_it_stays_closed() {
        let said = |why, lang| {
            let mut g = Gate::new("k7".into());
            g.heard(Err::<(), No>(No::Why(why)));
            painted(lang, 390.0, |ui, v| {
                g.show(ui, v);
            })
        };
        let other = said(Why::NotForYou, Lang::Nl);
        assert!(other.contains("Dit is niet voor u bestemd") && other.contains("Sam de Boer") && !other.contains("sam.deboer@example.nl"));
        assert!(said(Why::SignIn, Lang::En).contains("Sign in to open this"));
        assert!(said(Why::Gone, Lang::Nl).contains("Deze link werkt niet of niet meer"));
        assert!(said(Why::Failed, Lang::En).contains("Try again"));
        assert!(said(Why::PasswordNeeded, Lang::Nl).contains("De afzender heeft dit beveiligd met een wachtwoord."));
    }

    /// The files, with everything on them, on every width.
    #[test]
    fn the_files_as_they_are_shown() {
        let mut long = file("a", "", 0);
        (long.name, long.comment) = ("Een hele lange naam van een bestand die nergens past, op geen enkele breedte.docx".into(), "Bladzijde 3 is nog niet af, de rest wel. ".repeat(4));
        for lang in Lang::ALL {
            for wide in [360.0, 390.0, 728.0, 1400.0] {
                for (limit, over, open, choice) in [(None, false, Some(true), Choice::Mine), (Some(1), false, Some(true), Choice::Type), (Some(5), false, Some(false), Choice::Make), (None, true, None, Choice::Make)] {
                    let mut o = opened(limit, vec![long.clone(), file("b", "Fotos/2026", 0), file("c", "Fotos", 1)]);
                    o.mine = limit == Some(5);
                    let mut s = State { gate: Gate::new("k7".into()), opened: Some(o), over, ..State::default() };
                    s.zip = Zip { open, choice: Some(choice), typed: "kort".into(), short: choice == Choice::Type };
                    s.made = Some(Made { file: "Open dag.zip".into(), password: "demo-demo-demo-demo-1234".into(), copied: false });
                    s.unfolded.insert("Fotos".into());
                    let mut d = Download { state: Shared::new(s.into()) };
                    let said = painted(lang, wide, |ui, v| d.show(ui, v));
                    assert!(said.contains("demo-demo-demo-demo-1234") && said.contains("Noor Bakker"));
                    assert_eq!(said.contains("b.txt"), !over);
                    assert_eq!(said.contains("AES-256"), open == Some(true));
                }
            }
        }
    }

    #[test]
    fn a_made_password_is_not_lost_by_leaving() {
        let d = Download { state: Shared::default() };
        assert!(!d.unsaved());
        d.state.borrow_mut().made = Some(Made { file: "a.zip".into(), password: "x".into(), copied: false });
        assert!(d.unsaved());
        d.state.borrow_mut().made.as_mut().unwrap().copied = true;
        assert!(!d.unsaved());
    }
}
