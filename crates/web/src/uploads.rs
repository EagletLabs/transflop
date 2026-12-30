//! Files on their way to the server: the drop area, the list with how far each is, the photos that say where they were
//! taken, and the work itself. "Send files" has one, and so has the other side of "Ask for files" (`ask.rs`, `Answer`).
//!
//! **How it goes.** Every change (files that come, an answer, something that is done) ends in `tend`, which looks at how
//! it is and starts what can be done now: looking at photos, naming files to the server (`/api/files`, the first ones
//! make the draft), sending them in pieces (`AT_ONCE` files at a time), taking files out again, and when `finish` was
//! called and all of it is there, finishing. Each of those is one small piece of work that finds its file back by its
//! number and its key after every wait: a file that was removed meanwhile, or a draft that is another one now, makes it
//! stop.
//!
//! **A lost connection** is waited for, however long it takes. A draft the server doesn't have any more (a page that was
//! open for days) is made again and everything goes up once more; nobody has to know.
//!
//! **A photo that says where it was taken** isn't named to the server until the person has answered. `finish` waits for
//! that answer like it does for the last byte.

use crate::app::{Shared, View};
use crate::net::{self, No, Picked};
use crate::photo::{self, Edit, Seen};
use crate::theme::*;
use crate::widgets::*;
use transflop_shared::api::{Draft, Finish, Link, NewDraft, Terms, PIECE};
use transflop_shared::{Have, NewFile, Why, MOST_FILES, MOST_NAME};
use egui::{pos2, vec2, Rect, Sense, TextureHandle, Ui};
use std::collections::{HashMap, VecDeque};

/// Files on their way at the same time.
const AT_ONCE: usize = 3;
/// Files that are named to the server at once.
const NAMED: usize = 200;
/// Letters in a note. (Fewer than the server takes: the note of a folder goes with each of its files.)
const MOST_NOTE: usize = 500;
/// Pieces in a row of which nothing was added, before it is given up.
const STUCK: u32 = 5;
/// A larger picture isn't shown small.
const MOST_PICTURE: u64 = 50 << 20;
/// Seconds over which is measured how fast it goes.
const PACE: f64 = 15.0;
/// With more rows than this, those that aren't in view aren't drawn.
const DRAWN: usize = 100;

/// How it is with all of it together.
#[derive(Clone, Debug)]
pub enum Stage {
    /// Nothing chosen.
    Empty,
    /// Files were chosen; they go up by themselves, and more can be added.
    Open,
    /// `finish` was called; it waits for the last bytes.
    Ending,
    /// All is on the server and the link works.
    Done(Link),
}

#[derive(Clone, Debug, PartialEq)]
enum Look {
    /// It may be a photo, and nobody looked yet.
    Todo,
    Fine,
    /// It says where it was taken, and the person didn't answer yet.
    Place(Vec<Edit>),
    Unknown,
}

/// Why one file can't go.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Wrong {
    /// Larger than this.
    TooBig(u64),
    /// It isn't as it was when it was chosen, or not there any more.
    Changed,
}

struct One {
    number: u64,
    f: Picked,
    look: Look,
    /// Its place was taken out.
    cleaned: bool,
    /// What the server calls it; empty: not named yet.
    key: String,
    sent: u64,
    /// The server has all of it.
    whole: bool,
    /// Someone is sending it.
    held: bool,
    wrong: Option<Wrong>,
    /// It is in a transfer that was finished: it can't be taken out here any more.
    kept: bool,
    picture: Option<TextureHandle>,
    pictured: bool,
}

impl One {
    fn to_name(&self) -> bool {
        self.key.is_empty() && !self.kept && self.wrong.is_none() && matches!(self.look, Look::Fine | Look::Unknown)
    }

    fn to_send(&self) -> bool {
        !self.key.is_empty() && !self.whole && !self.held && self.wrong.is_none()
    }

    fn forget_server(&mut self) {
        if !self.kept {
            (self.key, self.sent, self.whole, self.held) = (String::new(), 0, false, false);
        }
    }

    /// As the browser can show it.
    fn is_picture(&self) -> bool {
        self.f.size < MOST_PICTURE && photo::may_be(&self.f.name, &self.f.kind)
    }
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Row {
    One(u64),
    /// Everything in it, however deep.
    Folder(String),
}

#[derive(Default)]
struct State {
    files: Vec<One>,
    count: u64,
    draft: Option<Draft>,
    /// `finish` was called, with these.
    ending: Option<Option<Terms>>,
    /// The server is being told; nothing can be added now.
    closing: bool,
    done: Option<Link>,
    /// Files are added to `done`.
    adding: bool,
    /// Keys of files that were removed here, for the server to remove too. (Else it would wait for them.)
    forget: Vec<String>,

    looking: bool,
    picturing: bool,
    naming: bool,
    forgetting: bool,
    working: usize,

    /// The connection is gone; it is being tried again.
    waiting: bool,
    /// Everything stands still because of this, until the person does something.
    no: Option<No>,
    /// So many were chosen, which is too many; none of them was added.
    too_many: Option<usize>,
    /// The server may know files that we don't: an answer of it got lost.
    doubtful: bool,
    /// Drafts that were gone.
    lost: u32,

    notes: HashMap<Row, String>,
    open_note: Option<Row>,
    /// The question about photos has to be brought into view.
    point: bool,
    highs: HashMap<Row, f32>,
    /// When (in seconds) how many bytes were there, of the last while: how fast it goes.
    pace: VecDeque<(f64, u64)>,
}

/// Cheap to clone: a clone is the same uploads.
#[derive(Clone)]
pub struct Uploads {
    /// The request these answer, and its password (or empty).
    request: Option<(String, String)>,
    state: Shared<State>,
}

/// A name the server takes: not too long (then without the end, but with what kind of file it is), and not empty.
fn fitting(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        return "-".into();
    }
    if name.len() <= MOST_NAME {
        return name.into();
    }
    let ending = name.rfind('.').map(|at| &name[at..]).filter(|e| e.len() <= 20).unwrap_or("");
    let mut to = MOST_NAME - ending.len();
    while !name.is_char_boundary(to) {
        to -= 1;
    }
    format!("{}{ending}", name[..to].trim_end())
}

/// "scan.png" when it is free, else "scan (2).png".
fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let (before, ending) = name.rfind('.').filter(|at| *at > 0).map_or((name, ""), |at| name.split_at(at));
    (2..).map(|n| format!("{before} ({n}){ending}")).find(|n| !taken(n)).filter(|_| taken(name)).unwrap_or_else(|| name.into())
}

fn row_of(f: &One) -> Row {
    match f.f.path.split('/').find(|p| !p.is_empty()) {
        Some(folder) => Row::Folder(folder.into()),
        None => Row::One(f.number),
    }
}

impl State {
    fn rows(&self) -> Vec<(Row, Vec<usize>)> {
        let mut out: Vec<(Row, Vec<usize>)> = Vec::new();
        let mut folders: HashMap<Row, usize> = HashMap::new();
        for (n, f) in self.files.iter().enumerate() {
            let row = row_of(f);
            match folders.get(&row) {
                Some(at) => out[*at].1.push(n),
                None => {
                    folders.insert(row.clone(), out.len());
                    out.push((row, vec![n]));
                }
            }
        }
        out
    }

    /// Whether files can come now.
    fn open(&self) -> bool {
        !self.closing && (self.done.is_none() || self.adding)
    }

    fn new_ones(&self) -> impl Iterator<Item = &One> {
        self.files.iter().filter(|f| !f.kept)
    }

    fn asks_about_places(&self) -> usize {
        self.files.iter().filter(|f| matches!(f.look, Look::Place(_))).count()
    }

    /// Everything that was chosen is on the server, and it knows of nothing else.
    fn all_there(&self) -> bool {
        self.new_ones().next().is_some() && self.new_ones().all(|f| f.whole) && !self.naming && self.forget.is_empty()
    }

    fn find(&mut self, number: u64) -> Option<&mut One> {
        self.files.iter_mut().find(|f| f.number == number)
    }

    /// The file a piece of work is about, when it is still that one.
    fn ours(&mut self, number: u64, key: &str) -> Option<&mut One> {
        self.find(number).filter(|f| f.key == key)
    }

    /// It can't go on like this: back to where the person can do something.
    fn stop(&mut self, no: No) {
        self.no = Some(no);
        self.ending = None;
        self.waiting = false;
    }

    /// The server doesn't have this draft (any more): the next one starts from nothing.
    fn start_again(&mut self) {
        self.draft = None;
        self.doubtful = false;
        self.forget.clear();
        self.files.iter_mut().for_each(One::forget_server);
        self.lost += 1;
        // (What was finished can't be made again, and neither can one that goes every time.)
        if self.adding || self.lost > 3 {
            self.stop(No::Why(Why::Gone));
        }
    }

    /// Takes in what was chosen. False: these are too many.
    fn take(&mut self, files: Vec<Picked>, most: Option<u64>) -> bool {
        (self.no, self.too_many) = (None, None);
        let mut new = Vec::new();
        for mut f in files {
            f.name = fitting(&f.name);
            let same = |o: &One| o.f.name == f.name && o.f.path == f.path;
            if f.pasted {
                f.name = free_name(&f.name, |n| self.files.iter().any(|o| o.f.name == n && o.f.path.is_empty()));
            } else if let Some(o) = self.files.iter_mut().find(|o| same(o) && o.wrong.is_some()) {
                // (Chosen again because something was wrong with it: in the place of the one before.)
                if !o.key.is_empty() {
                    self.forget.push(std::mem::take(&mut o.key));
                }
                let number = o.number;
                *o = one(number, f, most);
                continue;
            } else if self.files.iter().chain(&new).any(|o| same(o) && !o.kept && o.f.size == f.size && o.f.changed == f.changed) {
                continue;
            }
            self.count += 1;
            new.push(one(self.count, f, most));
        }
        if self.files.len() + new.len() > MOST_FILES {
            self.too_many = Some(new.len());
            return false;
        }
        self.files.extend(new);
        true
    }

    fn remove(&mut self, row: &Row) {
        let away = |f: &One| !f.kept && row_of(f) == *row;
        let keys: Vec<String> = self.files.iter().filter(|f| away(f) && !f.key.is_empty()).map(|f| f.key.clone()).collect();
        self.forget.extend(keys);
        self.files.retain(|f| !away(f));
        self.notes.remove(row);
        self.highs.remove(row);
        (self.no, self.too_many) = (None, None);
        if self.new_ones().next().is_none() {
            self.ending = None;
        }
    }

    /// Each note with the key of its file; that of a folder goes with every file in it.
    fn comments(&self) -> Vec<(String, String)> {
        let note = |f: &One| self.notes.get(&row_of(f)).map(|n| n.trim().to_string());
        // (Of a file that was sent before also an empty one: it may have had another.)
        self.files.iter().filter_map(|f| note(f).filter(|n| f.kept || !n.is_empty()).map(|n| (f.key.clone(), n))).collect()
    }

    /// Bytes that are there, and all bytes, of what is new.
    fn progress(&self) -> (u64, u64) {
        self.new_ones().fold((0, 0), |(a, b), f| (a + f.sent.min(f.f.size), b + f.f.size))
    }
}

impl State {
    /// Bytes a second over the last while. None: not known yet.
    fn speed(&mut self, now: f64, sent: u64) -> Option<f64> {
        if self.pace.back().is_some_and(|(_, before)| *before > sent) {
            self.pace.clear();
        }
        if self.pace.back().is_none_or(|(at, _)| now - at >= 1.0) {
            self.pace.push_back((now, sent));
        }
        // (The one before the last while stays, to measure from.)
        while self.pace.get(1).is_some_and(|(at, _)| now - at >= PACE) {
            self.pace.pop_front();
        }
        let ((from, had), (to, has)) = (self.pace.front()?, self.pace.back()?);
        (to - from >= 2.0 && has > had).then(|| (has - had) as f64 / (to - from))
    }
}

/// How long it still takes, in words. Not more exact than anybody can know.
fn time_left(v: &View, seconds: f64) -> String {
    let minutes = (seconds / 60.0).ceil() as u64;
    match minutes {
        0 | 1 if seconds < 50.0 => v.t("send.almostThere").into(),
        0 | 1 => v.t("send.aboutMinute").into(),
        2..90 => v.words.with("send.aboutMinutes", &[&minutes.to_string()]),
        _ => v.words.with("send.aboutHours", &[&((seconds / 3600.0).round() as u64).to_string()]),
    }
}

fn one(number: u64, f: Picked, most: Option<u64>) -> One {
    let look = if photo::may_be(&f.name, &f.kind) { Look::Todo } else { Look::Fine };
    let wrong = most.filter(|m| f.size > *m).map(Wrong::TooBig);
    One { number, f, look, cleaned: false, key: String::new(), sent: 0, whole: false, held: false, wrong, kept: false, picture: None, pictured: false }
}

/// Whether a chosen file can still be read as it was, to its last byte.
async fn readable(f: &net::File, size: u64) -> bool {
    size == 0 || net::read(f, size - 1, size).await.is_some_and(|b| b.len() == 1)
}

fn worth_another_try(no: No) -> bool {
    matches!(no, No::Unreachable | No::Why(Why::Busy))
}

/// Part of all, in whole percents: 100 only when it's all there.
fn percent(part: u64, all: u64) -> u64 {
    if all == 0 { 100 } else { (part as f64 / all as f64 * 100.0) as u64 }
}

// ---- What the screens use

impl Uploads {
    pub fn new(request: Option<(String, String)>) -> Uploads {
        Uploads { request, state: Default::default() }
    }

    pub fn draft_id(&self) -> Option<String> {
        self.state.borrow().draft.as_ref().map(|d| d.id.clone())
    }

    pub fn stage(&self) -> Stage {
        let s = self.state.borrow();
        match &s.done {
            Some(link) if !s.adding => Stage::Done(link.clone()),
            _ if s.ending.is_some() => Stage::Ending,
            _ if s.files.is_empty() => Stage::Empty,
            _ => Stage::Open,
        }
    }

    /// Adds files; the first ones start the transfer. (From `Screen::files`.)
    pub fn add(&self, v: &View, files: Vec<Picked>) {
        if !self.takes_files() {
            return v.toast(v.t("noFilesHere"));
        }
        self.state.borrow_mut().take(files, v.config.max_file);
        self.tend(v);
    }

    /// The drop area with this title and these words while there is nothing, else the list. `high`: as high as this, and
    /// a longer list scrolls in it. 0: as high as it is.
    pub fn show(&self, ui: &mut Ui, v: &View, title: &str, lead: &str, high: f32) {
        let empty = self.state.borrow().files.is_empty();
        if empty {
            let top = ui.cursor().min.y;
            if let Some(n) = self.state.borrow().too_many {
                too_many(ui, v, n);
                ui.add_space(16.0);
            }
            return crate::send::drop_box(ui, v, title, lead, high - (ui.cursor().min.y - top));
        }
        let asked = self.list(ui, v, high);
        match asked {
            Some(Asked::Remove(row)) => self.state.borrow_mut().remove(&row),
            Some(Asked::Clean) => self.clean(),
            Some(Asked::Keep) => self.state.borrow_mut().files.iter_mut().filter(|f| matches!(f.look, Look::Place(_))).for_each(|f| f.look = Look::Fine),
            Some(Asked::Again) => {
                let mut s = self.state.borrow_mut();
                (s.no, s.lost) = (None, 0);
            }
            None => return,
        }
        self.tend(v);
    }

    /// Ends it as soon as the last byte is there. `terms`: None for what answers a request. What goes wrong is shown on
    /// the page, and brings it back to `Open`.
    pub fn finish(&self, v: &View, terms: Option<Terms>) {
        {
            let mut s = self.state.borrow_mut();
            if !s.open() || s.new_ones().next().is_none() {
                return;
            }
            if s.files.iter().any(|f| f.wrong.is_some()) {
                return v.toast(v.t("send.fixFirst"));
            }
            (s.ending, s.no) = (Some(terms), None);
            s.point = s.asks_about_places() > 0;
        }
        self.tend(v);
    }

    /// Whether leaving the page would throw something away.
    pub fn unsaved(&self) -> bool {
        let s = self.state.borrow();
        s.open() && s.new_ones().next().is_some() || s.closing
    }

    /// Whether files can be added now. (Not in the moment in which it is finished, nor after it.)
    pub fn takes_files(&self) -> bool {
        self.state.borrow().open()
    }

    /// Whether there is something new to finish, with nothing wrong with it.
    pub fn can_finish(&self) -> bool {
        let s = self.state.borrow();
        s.open() && s.new_ones().next().is_some() && s.files.iter().all(|f| f.wrong.is_none())
    }

    /// How it goes, in one sentence: for under the button that finishes it.
    pub fn hint(&self, v: &View) -> String {
        let s = self.state.borrow();
        let (sent, all) = s.progress();
        if s.new_ones().next().is_none() {
            v.t("send.filesFirst").into()
        } else if s.files.iter().any(|f| f.wrong.is_some()) {
            v.t("send.fixFirst").into()
        } else if s.asks_about_places() > 0 {
            v.t("send.placeFirst").into()
        } else if s.new_ones().all(|f| f.whole) {
            if self.request.is_none() && !s.adding && s.ending.is_none() {
                v.t("send.savedDraft").into()
            } else {
                v.t("send.allThere").into()
            }
        } else if s.waiting {
            v.t("send.offlineShort").into()
        } else if s.ending.is_some() {
            v.words.with("send.toGo", &[&percent(sent, all).to_string(), &v.words.counting(all.saturating_sub(sent))])
        } else {
            v.t("send.noNeedToWait").into()
        }
    }

    /// How much of what is new is on the server, from 0 to 1.
    pub fn part(&self) -> f32 {
        let (sent, all) = self.state.borrow().progress();
        if all == 0 { 1.0 } else { (sent as f64 / all as f64) as f32 }
    }

    /// Rows in the list, and bytes.
    pub fn count(&self) -> (usize, u64) {
        let s = self.state.borrow();
        (s.rows().len(), s.files.iter().map(|f| f.f.size).sum())
    }

    /// Back from `Ending` to `Open`: something is still to be changed. The files go on.
    pub fn not_yet(&self) {
        let mut s = self.state.borrow_mut();
        if !s.closing {
            s.ending = None;
        }
    }

    /// Files can be added to what was finished. (`finish` then takes no terms: they stay.)
    pub fn more(&self) {
        let mut s = self.state.borrow_mut();
        s.adding = s.done.is_some();
        (s.draft, s.no, s.lost) = (None, None, 0);
    }

    pub fn is_adding(&self) -> bool {
        self.state.borrow().adding
    }

    /// Nothing is added after all; what was finished stays as it was.
    pub fn no_more(&self) {
        let mut s = self.state.borrow_mut();
        if s.closing || !s.adding {
            return;
        }
        // (The server drops what came in meanwhile with the next `/api/more`, or else after a day.)
        (s.adding, s.draft, s.ending, s.no, s.waiting) = (false, None, None, None, false);
        s.forget.clear();
        s.files.retain(|f| f.kept);
    }
}

// ---- The work

impl Uploads {
    /// Starts everything that can be done now. Called after every change; it may be called too often, never too little.
    fn tend(&self, v: &View) {
        let mut s = self.state.borrow_mut();
        if !s.looking && s.files.iter().any(|f| f.look == Look::Todo && f.wrong.is_none()) {
            s.looking = true;
            net::spawn(self.clone().look(v.clone()));
        }
        if !s.picturing && !s.looking && s.files.iter().any(|f| !f.pictured && f.is_picture()) {
            s.picturing = true;
            net::spawn(self.clone().pictures(v.clone()));
        }
        v.repaint();
        if s.no.is_some() || !s.open() {
            return;
        }
        if !s.naming && s.files.iter().any(One::to_name) {
            s.naming = true;
            net::spawn(self.clone().name(v.clone()));
        }
        if !s.forgetting && !s.forget.is_empty() {
            s.forgetting = true;
            net::spawn(self.clone().forget(v.clone()));
        }
        let more = s.files.iter().filter(|f| f.to_send()).count().min(AT_ONCE - s.working.min(AT_ONCE));
        for _ in 0..more {
            s.working += 1;
            net::spawn(self.clone().work(v.clone()));
        }
        if s.ending.is_some() && s.all_there() {
            s.closing = true;
            net::spawn(self.clone().close(v.clone()));
        }
    }

    /// Waits before the next try, longer every time; without a network until there is one.
    async fn wait(&self, v: &View, tries: u32) {
        self.state.borrow_mut().waiting = true;
        v.repaint();
        if net::online() {
            net::pause((500.0 * 1.7f64.powi(tries.min(10) as i32)).min(10_000.0) as i32).await;
        }
        while !net::online() {
            net::pause(500).await;
        }
    }

    /// Looks at the photos, one after the other.
    async fn look(self, v: View) {
        loop {
            let next = self.state.borrow().files.iter().find(|f| f.look == Look::Todo && f.wrong.is_none()).map(|f| (f.number, f.f.clone()));
            let Some((number, f)) = next else { break };
            let seen = photo::look(&f).await;
            let gone = seen.is_none();
            let mut s = self.state.borrow_mut();
            if let Some(o) = s.find(number).filter(|o| o.look == Look::Todo) {
                o.look = match seen {
                    Some(Seen::Place(edits)) => Look::Place(edits),
                    Some(Seen::Unknown) => Look::Unknown,
                    Some(Seen::Nothing) => Look::Fine,
                    None => {
                        o.wrong = Some(Wrong::Changed);
                        Look::Fine
                    }
                };
            }
            if gone {
                s.ending = None;
            }
            drop(s);
            self.tend(&v);
        }
        self.state.borrow_mut().looking = false;
        self.tend(&v);
    }

    /// Small pictures of the pictures that have a row of their own.
    async fn pictures(self, v: View) {
        loop {
            let next = {
                let mut s = self.state.borrow_mut();
                let next = s.files.iter_mut().find(|f| !f.pictured && f.is_picture());
                next.map(|f| {
                    f.pictured = true;
                    (f.number, f.f.file.clone(), matches!(row_of(f), Row::One(_)))
                })
            };
            let Some((number, file, own)) = next else { break };
            if !own {
                continue;
            }
            if let Some(img) = net::picture_of(&file, 108).await {
                let t = v.ctx.load_texture(format!("chosen {number}"), img, egui::TextureOptions::LINEAR);
                if let Some(f) = self.state.borrow_mut().find(number) {
                    f.picture = Some(t);
                }
                v.repaint();
            }
        }
        self.state.borrow_mut().picturing = false;
    }

    /// Takes the place out of every photo that has one, so they can go.
    fn clean(&self) {
        for f in &mut self.state.borrow_mut().files {
            if let Look::Place(edits) = &f.look {
                f.f.file = photo::without(&f.f, edits);
                (f.look, f.cleaned) = (Look::Fine, true);
            }
        }
    }

    // A weak reference lets closing or replacing the form stop heartbeats, even when
    // the tab is still open. No draft token is stored in browser storage.
    async fn heartbeat(state: std::rc::Weak<std::cell::RefCell<State>>, draft: Draft) {
        let url = format!("/api/heartbeat?id={}", draft.id);
        loop {
            net::pause(30_000).await;
            let active = state.upgrade().is_some_and(|state| {
                let s = state.borrow();
                s.done.is_none() && s.draft.as_ref().is_some_and(|d| d.token == draft.token)
            });
            if !active || matches!(net::ask(&url, Some(&draft.token), &()).await.read::<bool>(), Err(No::Why(Why::Gone | Why::SignIn))) {
                break;
            }
        }
    }

    /// Tells the server which files come, and learns what it calls them.
    async fn name(self, v: View) {
        let done = self.name_all(&v).await;
        {
            let mut s = self.state.borrow_mut();
            s.naming = false;
            if let Err(no) = done {
                s.stop(no);
            }
        }
        self.tend(&v);
    }

    async fn name_all(&self, v: &View) -> Result<(), No> {
        let mut tries = 0;
        loop {
            let (new, known, finished) = {
                let s = self.state.borrow();
                let size: u64 = s.files.iter().map(|f| f.f.size).sum();
                if v.config.max_transfer.is_some_and(|m| size > m) {
                    return Err(No::Why(Why::TransferTooBig));
                }
                if self.request.is_none() && v.me.is_none() && v.config.max_anonymous_session.is_some_and(|m| size > m) {
                    return Err(No::Why(Why::AnonymousSessionTooBig));
                }
                let new: Vec<(u64, NewFile)> = s.files.iter().filter(|f| f.to_name()).take(NAMED).map(|f| (f.number, NewFile { name: f.f.name.clone(), path: f.f.path.clone(), size: f.f.size, kind: f.f.kind.clone(), comment: String::new() })).collect();
                (new, s.draft.clone(), s.done.as_ref().filter(|_| s.adding).map(|l| l.id.clone()))
            };
            if new.is_empty() || self.state.borrow().no.is_some() || !self.state.borrow().open() {
                return Ok(());
            }
            let Some(draft) = known else {
                let got = match (&finished, &self.request) {
                    (Some(id), _) => v.ask::<Draft>(&format!("/api/more?id={id}"), &()).await,
                    (None, Some((id, password))) => v.ask("/api/draft", &NewDraft { request: Some(id.clone()), password: password.clone() }).await,
                    (None, None) if v.me.is_some() && v.config.anonymous_uploads => v.ask("/api/draft?personal=1", &NewDraft::default()).await,
                    (None, None) => v.ask("/api/draft", &NewDraft::default()).await,
                };
                match got {
                    Ok(d) => {
                        let mut s = self.state.borrow_mut();
                        // (It may have been called off meanwhile.)
                        if s.adding == finished.is_some() {
                            if self.request.is_none() && v.me.is_none() && v.config.anonymous_uploads {
                                net::spawn(Self::heartbeat(std::rc::Rc::downgrade(&self.state), d.clone()));
                            }
                            s.draft = Some(d);
                        }
                        (s.waiting, tries) = (false, 0);
                    }
                    Err(no) if worth_another_try(no) => {
                        self.wait(v, tries).await;
                        tries += 1;
                    }
                    Err(no) => return Err(no),
                }
                continue;
            };
            let files: Vec<&NewFile> = new.iter().map(|(_, f)| f).collect();
            let got = v.ask_with::<Vec<String>>(&format!("/api/files?id={}", draft.id), &draft.token, &files).await;
            let again = {
                let mut s = self.state.borrow_mut();
                if s.draft.as_ref().is_none_or(|d| d.token != draft.token) {
                    continue;
                }
                match got {
                    Ok(keys) if keys.len() == new.len() => {
                        s.waiting = false;
                        for ((number, f), key) in new.iter().zip(keys) {
                            // (Removed while it was being named: then the server has to remove it again.)
                            match s.find(*number).filter(|o| o.to_name()) {
                                Some(o) => (o.key, o.whole) = (key, f.size == 0),
                                None => s.forget.push(key),
                            }
                        }
                        false
                    }
                    Ok(_) => return Err(No::Why(Why::Failed)),
                    Err(No::Why(Why::Gone)) => {
                        s.start_again();
                        continue;
                    }
                    Err(no) if worth_another_try(no) => {
                        if no == No::Unreachable {
                            // (Maybe it did hear us, and now waits for files under names we never got. With nothing sent yet
                            // another draft costs nothing; else that shows when it is finished.)
                            if s.new_ones().all(|f| f.key.is_empty()) {
                                s.draft = None;
                            } else {
                                s.doubtful = true;
                            }
                        }
                        true
                    }
                    Err(no) => return Err(no),
                }
            };
            if again {
                self.wait(v, tries).await;
                tries += 1;
            } else {
                tries = 0;
                self.tend(v);
            }
        }
    }

    /// Has the server remove what was removed here.
    async fn forget(self, v: View) {
        let mut tries = 0;
        loop {
            let next = {
                let s = self.state.borrow();
                s.draft.clone().zip(s.forget.first().cloned())
            };
            let Some((draft, key)) = next else { break };
            let got = v.ask_with::<bool>(&format!("/api/remove-file?id={}&key={key}", draft.id), &draft.token, &()).await;
            if got.is_err_and(worth_another_try) {
                self.wait(&v, tries).await;
                tries += 1;
                continue;
            }
            let mut s = self.state.borrow_mut();
            s.waiting = false;
            s.forget.retain(|k| *k != key);
            // (Gone is as good. After anything else it may still be waited for.)
            s.doubtful |= matches!(got, Err(no) if no != No::Why(Why::Gone));
        }
        self.state.borrow_mut().forgetting = false;
        self.tend(&v);
    }

    /// One of those that send: takes the next file until there are none.
    async fn work(self, v: View) {
        loop {
            let next = {
                let mut s = self.state.borrow_mut();
                let (draft, still) = (s.draft.clone(), s.no.is_none() && s.open());
                let f = s.files.iter_mut().find(|f| still && f.to_send());
                f.zip(draft).map(|(f, d)| {
                    f.held = true;
                    (d, f.number, f.key.clone())
                })
            };
            let Some((draft, number, key)) = next else { break };
            self.send(&v, &draft, number, &key).await;
            if let Some(f) = self.state.borrow_mut().ours(number, &key) {
                f.held = false;
            }
            self.tend(&v);
        }
        self.state.borrow_mut().working -= 1;
        self.tend(&v);
    }

    /// Sends what the server doesn't have of one file.
    async fn send(&self, v: &View, draft: &Draft, number: u64, key: &str) {
        let Some((file, size, mut at)) = self.state.borrow_mut().ours(number, key).map(|f| (f.f.file.clone(), f.f.size, f.sent)) else { return };
        let about = format!("id={}&key={key}", draft.id);
        // (What was under way when it broke off may have arrived, or not: then the server is asked how much it has.)
        let mut unsure = at > 0;
        let (mut tries, mut stuck) = (0, 0);
        loop {
            {
                let mut s = self.state.borrow_mut();
                let stands_still = s.no.is_some() || !s.open();
                let Some(f) = s.ours(number, key) else { return };
                f.sent = at;
                f.whole = at >= size;
                if f.whole || stands_still {
                    return;
                }
            }
            let got = if unsure {
                v.ask_with::<Have>(&format!("/api/have?{about}"), &draft.token, &()).await
            } else {
                let to = (at + PIECE).min(size);
                let (me, again, own) = (self.clone(), v.clone(), key.to_string());
                let progress = move |n: f64| {
                    let mut s = me.state.borrow_mut();
                    // (Removed: what is still on its way is broken off.)
                    let Some(f) = s.ours(number, &own) else { return false };
                    f.sent = (at + n as u64).min(to);
                    again.repaint();
                    true
                };
                net::send_part(&format!("/api/piece?{about}&at={at}"), &draft.token, &file, at, to, progress).await.read::<Have>()
            };
            if self.state.borrow_mut().ours(number, key).is_none() {
                return;
            }
            match got {
                Ok(h) => {
                    if h.have > at {
                        (tries, stuck) = (0, 0);
                    } else if !unsure {
                        stuck += 1;
                    }
                    (at, unsure) = (h.have, false);
                    self.state.borrow_mut().waiting = false;
                    if stuck >= STUCK {
                        return self.state.borrow_mut().stop(No::Why(Why::Failed));
                    }
                }
                Err(No::Why(Why::Gone)) => return self.state.borrow_mut().start_again(),
                Err(no) => {
                    if let Some(f) = self.state.borrow_mut().ours(number, key) {
                        f.sent = at;
                    }
                    // (A browser says nothing about why: a file that was changed looks like a connection that broke.)
                    if !unsure && !readable(&file, size).await {
                        let mut s = self.state.borrow_mut();
                        if let Some(f) = s.ours(number, key) {
                            f.wrong = Some(Wrong::Changed);
                            s.ending = None;
                        }
                        return;
                    }
                    if !worth_another_try(no) {
                        return self.state.borrow_mut().stop(no);
                    }
                    self.wait(v, tries).await;
                    tries += 1;
                    unsure = true;
                }
            }
        }
    }

    /// Every byte is there: from now on the link works.
    async fn close(self, v: View) {
        let mut tries = 0;
        let (draft, finish) = {
            let s = self.state.borrow();
            (s.draft.clone(), Finish { terms: s.ending.clone().flatten(), comments: s.comments() })
        };
        let done = loop {
            let Some(draft) = &draft else { break Err(No::Why(Why::Gone)) };
            match v.ask_with::<Link>(&format!("/api/finish?id={}", draft.id), &draft.token, &finish).await {
                Err(no) if worth_another_try(no) => {
                    self.wait(&v, tries).await;
                    tries += 1;
                }
                other => break other,
            }
        };
        {
            let mut s = self.state.borrow_mut();
            (s.closing, s.waiting) = (false, false);
            match done {
                Ok(link) => {
                    s.done = Some(link);
                    (s.adding, s.draft, s.ending, s.open_note, s.lost) = (false, None, None, None, 0);
                    s.files.iter_mut().for_each(|f| f.kept = true);
                }
                // (It waits for files we don't know of: once more, with another draft.)
                Err(No::Why(Why::Bad)) if s.doubtful => {
                    let adding = std::mem::take(&mut s.adding);
                    s.start_again();
                    s.adding = adding;
                }
                Err(No::Why(Why::Gone)) => s.start_again(),
                Err(no) => {
                    if no == No::Why(Why::Bad) {
                        // (An admin may have changed the limits since the page was opened.)
                        v.config_again();
                    }
                    s.stop(no);
                }
            }
        }
        if matches!(self.stage(), Stage::Done(_)) {
            v.me_again();
        }
        self.tend(&v);
    }
}

// ---- The list

/// How high the foot of the sheet is, with its line.
const FOOT: f32 = 50.0;

/// What was pressed in it.
enum Asked {
    Remove(Row),
    /// Take the places out of the photos.
    Clean,
    Keep,
    Again,
}

fn too_many(ui: &mut Ui, v: &View, n: usize) {
    let words = |ui: &mut Ui| usual(ui, v.words.with("send.tooMany", &[&n.to_string(), &MOST_FILES.to_string()]));
    notice(ui, Tone::Bad, words, |_| {});
}

/// "1 photo", "13 photos": which of two keys.
fn counted(v: &View, n: usize, one: &str, more: &str) -> String {
    if n == 1 { v.t(one).into() } else { v.words.with(more, &[&n.to_string()]) }
}

/// Bold words, and usual ones after them.
fn told(ui: &mut Ui, first: &str, rest: &str) {
    rich(ui, &[(first, bold(USUAL), pal().ink), (" ", font(USUAL), pal().ink), (rest, font(USUAL), pal().ink)]);
}

impl Uploads {
    fn list(&self, ui: &mut Ui, v: &View, high: f32) -> Option<Asked> {
        let mut guard = self.state.borrow_mut();
        let s = &mut *guard;
        let rows = s.rows();
        let mut asked = None;
        sheet(ui, |ui| {
            let above = ui.cursor().min.y;
            let items = counted(v, rows.len(), "send.item", "send.items");
            let size = v.words.size(s.files.iter().map(|f| f.f.size).sum());
            let open = s.open();
            sheet_head(ui, &items, &size, |ui| {
                if open && Button::new(v.t("send.addFiles")).small().show(ui).clicked() {
                    net::pick();
                }
                if open && Button::new(v.t("send.addFolder")).small().show(ui).clicked() {
                    net::pick_folder();
                }
            });
            how_far(ui, v, s);
            notices(ui, v, s, &mut asked);
            let mut lines = |ui: &mut Ui| {
                let top = ui.cursor().min.x;
                for (row, of) in &rows {
                    let place = Rect::from_min_size(pos2(top, ui.cursor().min.y), vec2(ui.available_width(), s.highs.get(row).copied().unwrap_or(0.0)));
                    if rows.len() > DRAWN && place.height() > 0.0 && !ui.is_rect_visible(place) {
                        ui.allocate_exact_size(place.size(), Sense::hover());
                        continue;
                    }
                    let r = ui.push_id(row, |ui| one_row(ui, v, s, row, of, &mut asked)).response.rect;
                    s.highs.insert(row.clone(), r.height());
                }
            };
            // (Between what is above it and the foot.)
            let room = high - (ui.cursor().min.y - above) - FOOT;
            if room >= 150.0 {
                egui::ScrollArea::vertical().id_salt("files").max_height(room).min_scrolled_height(room).auto_shrink([false, false]).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    lines(ui);
                });
            } else {
                lines(ui);
            }
            sheet_foot(ui, v.t("send.dropMore"));
        });
        ui.add_space(1.0);
        asked
    }
}

/// How far all of it is together: in large letters, how long it still takes, and a bar.
fn how_far(ui: &mut Ui, v: &View, s: &mut State) {
    // (Without what can't go: that would never be all of it.)
    let going = || s.new_ones().filter(|f| f.wrong.is_none());
    let (sent, all) = going().fold((0, 0), |(a, b), f| (a + f.sent.min(f.f.size), b + f.f.size));
    if going().next().is_none() {
        return;
    }
    let whole = going().all(|f| f.whole);
    let still = s.waiting || s.no.is_some() || s.asks_about_places() > 0 && s.working == 0 && !s.naming;
    if still || whole {
        s.pace.clear();
    }
    let speed = if still || whole { None } else { s.speed(ui.input(|i| i.time), sent) };
    let (tone, title, small) = if whole {
        (Tone::Good, v.t("send.allIn").to_string(), v.words.with("send.keptSafe", &[&v.words.size(all)]))
    } else {
        let of = v.words.with("send.partOf", &[&v.words.counting(sent), &v.words.size(all)]);
        match speed {
            _ if still => (Tone::Warn, v.t("send.standsStill").into(), of),
            Some(speed) if phone(ui) => (Tone::Plain, time_left(v, (all - sent) as f64 / speed), of),
            Some(speed) => (Tone::Plain, time_left(v, (all - sent) as f64 / speed), format!("{of}, {}", v.words.with("send.speed", &[&v.words.counting(speed as u64)]))),
            None => (Tone::Plain, v.t("send.uploading").into(), of),
        }
    };
    let (part, said) = if whole { (1.0, 100) } else { ((sent as f64 / all.max(1) as f64) as f32, percent(sent, all).min(99)) };
    let (fill, color) = if whole { (pal().good_pale, pal().good_deep) } else { (pal().pale, pal().deep) };
    // (On a phone without the speed: every line has to stay one line, or the list below it jumps.)
    let small_screen = phone(ui);
    let (side, large, usual) = if small_screen { (14.0, 25.0, USUAL) } else { (20.0, 32.0, 17.0) };
    pad(ui, side, 0.0, |ui| {
        let wide = ui.available_width();
        egui::Frame::new().fill(fill).corner_radius(10).inner_margin(egui::Margin::symmetric(18, 16)).show(ui, |ui| {
            ui.set_width(wide - 36.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = if small_screen { 12.0 } else { 16.0 };
                // (As wide as the widest, so the words beside it stand still.)
                let most = ui.painter().layout_no_wrap("100%".into(), bold(large), color).size();
                ui.allocate_ui_with_layout(most, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_size(most);
                    text(ui, format!("{said}%"), bold(large), color);
                });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    text(ui, title, bold(usual), if whole { pal().good_deep } else { pal().ink });
                    fine(ui, small);
                });
            });
            ui.add_space(12.0);
            progress(ui, part, 12.0, tone);
        });
    });
    ui.add_space(16.0);
}

/// What there is to know about all of them together.
fn notices(ui: &mut Ui, v: &View, s: &mut State, asked: &mut Option<Asked>) {
    let one = |ui: &mut Ui, body: &mut dyn FnMut(&mut Ui)| {
        let r = ui.scope(|ui| pad(ui, 20.0, 0.0, |ui| body(ui))).response;
        ui.add_space(16.0);
        r
    };
    if let Some(no) = s.no {
        let words = match (no, v.config.max_transfer) {
            (No::Why(Why::TransferTooBig), Some(most)) => v.words.with("send.allTooBig", &[&v.words.size(most)]),
            (No::Why(Why::AnonymousSessionTooBig), _) => v.words.with("send.sessionTooBig", &[&v.words.size(v.config.max_anonymous_session.unwrap_or_default())]),
            (No::Why(Why::Gone), _) if s.adding => v.t("send.linkGone").into(),
            _ => v.said(no).into(),
        };
        one(ui, &mut |ui| {
            let again = notice(ui, Tone::Bad, |ui| usual(ui, words.as_str()), |ui| Button::new(v.t("send.tryAgain")).small().show(ui).clicked()).1;
            if again {
                *asked = Some(Asked::Again);
            }
        });
    } else if s.waiting {
        one(ui, &mut |ui| {
            notice(ui, Tone::Warn, |ui| told(ui, v.t("send.offline"), v.t("send.offlineMore")), |_| {});
        });
    }
    if let Some(n) = s.too_many {
        one(ui, &mut |ui| too_many(ui, v, n));
    }
    let places = s.asks_about_places();
    if places > 0 {
        let said = counted(v, places, "send.place", "send.places");
        let r = one(ui, &mut |ui| {
            notice(ui, Tone::Warn, |ui| told(ui, &said, v.t("send.placesMore")), |ui| {
                if Button::new(v.t("send.removePlace")).small().show(ui).clicked() {
                    *asked = Some(Asked::Clean);
                }
                if flat(ui, v.t("send.keepPlace")).clicked() {
                    *asked = Some(Asked::Keep);
                }
            });
        });
        if std::mem::take(&mut s.point) {
            r.scroll_to_me(Some(egui::Align::Center));
        }
    } else if s.files.iter().any(|f| f.cleaned) {
        one(ui, &mut |ui| {
            notice(ui, Tone::Good, |ui| told(ui, v.t("send.placeGone"), v.t("send.placeGoneMore")), |_| {});
        });
    }
    let unknown = s.files.iter().filter(|f| f.look == Look::Unknown && !f.kept).count();
    if unknown > 0 {
        let said = counted(v, unknown, "send.unknownPhoto", "send.unknownPhotos");
        one(ui, &mut |ui| {
            notice(ui, Tone::Plain, |ui| usual(ui, said.as_str()), |_| {});
        });
    }
}

fn one_row(ui: &mut Ui, v: &View, s: &mut State, row: &Row, of: &[usize], asked: &mut Option<Asked>) {
    let files: Vec<&One> = of.iter().map(|n| &s.files[*n]).collect();
    let new: Vec<&&One> = files.iter().filter(|f| !f.kept).collect();
    let (name, tile) = match row {
        Row::Folder(name) => (name.clone(), Tile::Folder),
        Row::One(_) => (files[0].f.name.clone(), files[0].picture.as_ref().map_or(Tile::File(&files[0].f.name), Tile::Picture)),
    };
    let size = files.iter().map(|f| f.f.size).sum();
    let (sent, all) = new.iter().fold((0, 0), |(a, b), f| (a + f.sent.min(f.f.size), b + f.f.size));
    let whole = new.iter().all(|f| f.whole);
    let wrong: Vec<&&One> = files.iter().filter(|f| f.wrong.is_some()).collect();
    let (single, mut how_far_only) = (s.files.len() == of.len(), false);
    let how = if new.is_empty() {
        v.t("send.sentBefore").into()
    } else if whole {
        v.t("send.isThere").into()
    } else if new.iter().any(|f| matches!(f.look, Look::Place(_))) && new.iter().all(|f| f.whole || matches!(f.look, Look::Place(_))) {
        v.t("send.waitsForYou").into()
    } else {
        how_far_only = true;
        v.words.with("send.percent", &[&percent(sent, all).min(99).to_string()])
    };
    let mut small = v.words.size(size);
    if matches!(row, Row::Folder(_)) {
        small = format!("{}, {small}", counted(v, files.len(), "send.file", "send.files"));
    }
    if wrong.is_empty() {
        // (Of a single one it is above it already, in large letters.)
        if !(single && how_far_only) {
            small = format!("{small}, {how}");
        }
    }
    let changed = wrong.iter().any(|f| f.wrong == Some(Wrong::Changed));
    let why = wrong.first().map(|f| match (f.wrong, row) {
        (Some(Wrong::TooBig(most)), Row::One(_)) => v.words.with("send.tooBig", &[&v.words.size(most)]),
        (Some(Wrong::TooBig(most)), _) => v.words.with("send.tooBigIn", &[&f.f.name, &v.words.size(most)]),
        (_, Row::One(_)) => v.t("send.changed").into(),
        _ => v.words.with("send.changedIn", &[&f.f.name]),
    });
    let part = (!single && !whole && wrong.is_empty() && sent > 0).then(|| (sent as f64 / all.max(1) as f64) as f32);
    let tone = if whole && !new.is_empty() { Tone::Good } else { Tone::Plain };
    let (removable, open) = (!new.is_empty() && !s.closing, s.open() && !s.closing);
    let is_folder = matches!(row, Row::Folder(_));

    let editing = s.open_note.as_ref() == Some(row);
    let note = s.notes.get(row).cloned().unwrap_or_default();
    let (mut pressed_note, mut typed) = (false, note.clone());
    let buttons = |ui: &mut Ui| {
        if open && !phone(ui) {
            pressed_note = flat(ui, if note.trim().is_empty() { v.t("send.addNote") } else { v.t("send.editNote") }).clicked();
        }
        if removable && cross(ui, &v.words.with("send.remove", &[&name])).clicked() {
            *asked = Some(Asked::Remove(row.clone()));
        }
    };
    let mut entered_note = false;
    let below = |ui: &mut Ui| {
        if let Some(why) = &why {
            text(ui, why.as_str(), font(FINE), pal().bad);
            if changed {
                ui.add_space(6.0);
                if Button::new(v.t("send.chooseAgain")).small().show(ui).clicked() {
                    if is_folder { net::pick_folder() } else { net::pick() }
                }
            }
            ui.add_space(4.0);
        }
        if editing {
            ui.add_space(4.0);
            let r = Field::new(("note", row)).hint(v.t("send.noteHint")).most(MOST_NOTE).show(ui, &mut typed);
            entered_note = entered(ui, &r);
        } else if !note.trim().is_empty() {
            fine(ui, note.trim());
        }
    };
    FileRow { tile, name: &name, small: &small, tone, part }.show(ui, buttons, below);
    if editing && typed != note {
        s.notes.insert(row.clone(), typed);
    }
    if entered_note || pressed_note && editing {
        s.open_note = None;
    } else if pressed_note {
        s.open_note = Some(row.clone());
        ui.memory_mut(|m| m.request_focus(egui::Id::unique(("note", row))));
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::app::tests::drawn;
    use crate::lang::Lang;

    fn file(path: &str, name: &str, size: u64) -> Picked {
        Picked { file: net::make_file(&[], "", ""), name: name.into(), path: path.into(), size, kind: String::new(), changed: 7, pasted: false }
    }

    fn with(files: Vec<Picked>) -> State {
        let mut s = State::default();
        assert!(s.take(files, None));
        s
    }

    fn rows(s: &State) -> Vec<(Row, usize)> {
        s.rows().into_iter().map(|(r, of)| (r, of.len())).collect()
    }

    #[test]
    fn a_folder_is_one_row() {
        let s = with(vec![file("Photos/2026", "a.txt", 1), file("", "plan.txt", 2), file("Photos", "b.txt", 3), file("Photos/2025/May", "a.txt", 4), file("Other", "a.txt", 5)]);
        assert_eq!(rows(&s), [(Row::Folder("Photos".into()), 3), (Row::One(2), 1), (Row::Folder("Other".into()), 1)]);
    }

    #[test]
    fn a_folder_goes_as_one() {
        let mut s = with(vec![file("Photos/2026", "a.txt", 1), file("", "plan.txt", 2), file("Photos", "b.txt", 3)]);
        s.files[0].key = "k1".into();
        s.files[1].key = "k2".into();
        s.notes.insert(Row::Folder("Photos".into()), " From Saturday ".into());
        assert_eq!(s.comments()[0], ("k1".into(), "From Saturday".into()), "its note goes with each file");
        assert_eq!(s.comments().len(), 2);
        s.ending = Some(None);
        s.remove(&Row::Folder("Photos".into()));
        assert_eq!(rows(&s), [(Row::One(2), 1)]);
        assert_eq!(s.forget, ["k1"], "the server has to know, of those it knew");
        assert!(s.notes.is_empty() && s.ending.is_some());
        s.remove(&Row::One(2));
        assert!(s.ending.is_none(), "nothing left to finish");
    }

    #[test]
    fn the_same_file_twice() {
        let mut s = with(vec![file("", "a.txt", 1), file("", "a.txt", 1), file("", "b.txt", 1)]);
        s.take(vec![file("", "b.txt", 1), file("", "b.txt", 2)], None);
        let sizes: Vec<_> = s.files.iter().map(|f| (f.f.name.as_str(), f.f.size)).collect();
        assert_eq!(sizes, [("a.txt", 1), ("b.txt", 1), ("b.txt", 2)], "only what is really the same is left out");
        let pasted = || Picked { pasted: true, ..file("", "shot.png", 9) };
        s.take(vec![pasted()], None);
        s.take(vec![pasted()], None);
        assert_eq!(s.files.last().unwrap().f.name, "shot (2).png");
    }

    #[test]
    fn a_changed_file_is_chosen_again() {
        let mut s = with(vec![file("", "a.txt", 5), file("", "b.txt", 5)]);
        s.files[0].key = "k1".into();
        s.files[0].wrong = Some(Wrong::Changed);
        s.take(vec![file("", "a.txt", 6)], None);
        assert_eq!((s.files.len(), s.files[0].f.size, s.files[0].wrong, s.files[0].key.as_str()), (2, 6, None, ""));
        assert_eq!(s.forget, ["k1"]);
        assert!(s.files[0].to_name(), "it goes up from the start");
    }

    #[test]
    fn too_many_and_too_large() {
        let many = |n: usize| (0..n).map(|n| file("Map", &format!("{n}.txt"), 1)).collect::<Vec<_>>();
        let mut s = with(many(MOST_FILES - 1));
        assert!(!s.take(vec![file("", "a", 1), file("", "b", 1)], None));
        assert_eq!((s.files.len(), s.too_many), (MOST_FILES - 1, Some(2)), "all or nothing");
        assert!(s.take(vec![file("", "a", 1)], None) && s.too_many.is_none());

        let mut s = State::default();
        s.take(vec![file("", "large", 11), file("", "fits", 10)], Some(10));
        assert_eq!(s.files.iter().map(|f| f.wrong).collect::<Vec<_>>(), [Some(Wrong::TooBig(10)), None]);
        assert!(!s.files[0].to_name());
    }

    #[test]
    fn a_photo_waits_for_the_answer() {
        let mut s = with(vec![file("", "a.jpg", 5)]);
        assert!(s.files[0].look == Look::Todo && !s.files[0].to_name(), "not before someone looked");
        s.files[0].look = Look::Place(vec![(1, vec![0])]);
        assert!(!s.files[0].to_name() && s.asks_about_places() == 1);
        let u = Uploads { request: None, state: Shared::new(s.into()) };
        u.clean();
        let s = u.state.borrow();
        assert!(s.files[0].to_name() && s.files[0].cleaned && s.asks_about_places() == 0);
    }

    #[test]
    fn finished_when_everything_is_there() {
        let mut s = with(vec![file("", "a", 5), file("", "b", 0)]);
        s.files.iter_mut().for_each(|f| (f.key, f.whole) = ("k".into(), true));
        assert!(s.all_there());
        s.forget.push("x".into());
        assert!(!s.all_there(), "the server still waits for one that was removed");
        s.forget.clear();
        s.files[0].whole = false;
        assert!(!s.all_there());
        assert!(!State::default().all_there());
    }

    #[test]
    fn a_draft_that_is_gone_is_made_again() {
        let mut s = with(vec![file("", "a", 5), file("", "b", 5)]);
        s.files.iter_mut().for_each(|f| (f.key, f.whole, f.sent) = ("k".into(), true, 5));
        s.files[0].kept = true;
        s.ending = Some(None);
        s.start_again();
        assert!(s.files[0].whole && s.files[1].to_name() && s.files[1].sent == 0);
        assert!(s.ending.is_some() && s.no.is_none(), "and it goes on to the end");
        (0..3).for_each(|_| s.start_again());
        assert!(s.no == Some(No::Why(Why::Gone)) && s.ending.is_none(), "but not for ever");
    }

    #[test]
    fn names_the_server_takes() {
        assert_eq!([" a.txt ", "  ", "é"].map(fitting), ["a.txt", "-", "é"]);
        let long = fitting(&format!("{}.docx", "é".repeat(200)));
        assert!(long.len() <= MOST_NAME && long.ends_with("é.docx"));
        assert_eq!(free_name("a.b.png", |n| n != "a.b (4).png"), "a.b (4).png");
        assert_eq!(free_name("a", |_| false), "a");
    }

    #[test]
    fn percents() {
        assert_eq!([(0, 9), (9, 9), (0, 0)].map(|(a, b)| percent(a, b)), [0, 100, 100]);
        assert_eq!(percent(999_999, 1_000_000), 99, "not all of it");
    }

    #[test]
    fn how_fast_it_goes() {
        let mut s = State::default();
        assert_eq!([(0.0, 0), (1.0, 100), (2.0, 200)].map(|(at, sent)| s.speed(at, sent)), [None, None, Some(100.0)]);
        // Only the last while counts, and what was taken away begins it again.
        for at in 3..60 {
            s.speed(at as f64, 200 + (at - 2) * 10);
        }
        assert_eq!(s.speed(60.0, 780), Some(10.0));
        assert!(s.pace.len() <= PACE as usize + 2);
        assert_eq!((s.speed(61.0, 5), s.speed(62.0, 5), s.speed(64.0, 5)), (None, None, None), "it stands still");
        crate::app::tests::painted(Lang::Nl, 390.0, |_, v| {
            let said = [3.0, 55.0, 61.0, 5000.0, 7300.0].map(|s| time_left(v, s));
            assert_eq!(said, ["Nog minder dan een minuut", "Nog ongeveer 1 minuut", "Nog ongeveer 2 minuten", "Nog ongeveer 84 minuten", "Nog ongeveer 2 uur"]);
        });
    }

    /// As it is in the middle of it, for the tests that draw: one of every kind of row, with every notice there is.
    pub fn busy() -> Uploads {
        let mut s = with(vec![
            file("", "Report open day.docx", 2_400_000),
            file("Photos/2026", "a.jpg", 200_000_000),
            file("Photos", "b.jpg", 12_000_000),
            file("", "IMG_2041.jpg", 6_100_000),
            file("", "A file with a name that is much too long to fit in this row, whatever its width is.nef", 800_000),
            file("", "Budget 2027.xlsx", 800_000),
            file("", "large.bin", 5_000_000_000),
            file("Plans", "hangar.dwg", 5),
        ]);
        for f in &mut s.files {
            f.look = Look::Fine;
        }
        for n in [0, 1] {
            (s.files[n].key, s.files[n].sent, s.files[n].whole) = (format!("k{n}"), 2_400_000, n == 0);
        }
        s.files[1].sent = 135_000_000;
        s.files[3].look = Look::Place(vec![(0, vec![0])]);
        s.files[4].look = Look::Unknown;
        s.files[5].wrong = Some(Wrong::Changed);
        s.files[6].wrong = Some(Wrong::TooBig(4_000_000_000));
        s.files[7].wrong = Some(Wrong::Changed);
        s.notes.insert(Row::One(1), "Page 3 is still a draft".into());
        s.open_note = Some(Row::Folder("Photos".into()));
        (s.waiting, s.too_many) = (true, Some(2000));
        Uploads { request: None, state: Shared::new(s.into()) }
    }

    /// Everything arrived, and it is finished.
    pub fn finished() -> Uploads {
        let u = busy();
        {
            let mut s = u.state.borrow_mut();
            s.files.truncate(4);
            s.files.iter_mut().for_each(|f| (f.kept, f.whole, f.look) = (true, true, Look::Fine));
            (s.waiting, s.too_many, s.done) = (false, None, Some(Link { id: "k7fmx2qhk7fmx2qhk7fmx2qh".into(), expires: 7 }));
        }
        u
    }

    #[test]
    fn everything_is_said_and_fits() {
        for lang in [Lang::Nl, Lang::En] {
            for wide in [360.0, 390.0, 728.0, 901.0, 1400.0] {
                let u = busy();
                // (Beside the choices the list scrolls: it is also drawn at its full height.)
                let said = drawn(lang, wide, move |v| Box::new(crate::send::tests::sending(v, u)))
                    + &crate::app::tests::painted(lang, wide, |ui, v| busy().show(ui, v, "", "", 0.0));
                let has = |nl: &str, en: &str| assert!(said.contains(if lang == Lang::Nl { nl } else { en }), "{nl:?} at {wide}: {said}");
                has("7 onderdelen", "7 items");
                has("geüpload en versleuteld", "uploaded and encrypted");
                has("2 bestanden", "2 files");
                has("1 foto laat zien", "1 photo shows");
                has("Van 1 foto kunnen we niet", "We couldn't check 1 photo");
                has("nadat u het had gekozen", "after you chose it");
                has("hangar.dwg is gewijzigd", "hangar.dwg was changed");
                has("Dit bestand is te groot", "This file is too large");
                has("De verbinding is verbroken", "The connection is gone");
                has("2000 bestanden", "2000 more files");
                has("Page 3 is still a draft", "Page 3 is still a draft");
            }
        }
    }

    /// Of a thousand rows only those in view are drawn, and the page is as long as with all of them.
    #[test]
    fn a_long_list() {
        let u = Uploads { request: None, state: Shared::new(with((0..900).map(|n| file("", &format!("file {n}.txt"), 1)).collect()).into()) };
        let said = drawn(Lang::En, 1400.0, move |v| Box::new(crate::send::tests::sending(v, u)));
        assert!(said.contains("900 items") && said.contains("file 0.txt") && !said.contains("file 800.txt"));
    }
}
