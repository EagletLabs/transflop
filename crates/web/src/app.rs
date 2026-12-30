//! The page as a whole: which screen it shows, who is signed in, and what screens can ask for.
//!
//! **A screen** is a struct that implements `Screen`. To add one: a `Route` (its address), a line in `make`, and for a
//! tab one in `TABS` in `frame.rs`. `show` draws it into a column that has the right width already; everything it
//! needs is in the `View`:
//! - `v.words` (`v.t("key")`, `v.words.with("key", &[…])`, `v.words.size(…)`, `.keep(…)`, `.when(…)`);
//! - `v.me` (None: not signed in; can't be on a screen that needs it), `v.config`, `v.origin`, `v.url(&route)`;
//! - `v.ask(url, &what).await` and `v.ask_with(url, token, &what).await`: the server's answer, or why not. `v.said(no)`
//!   is that in words, `v.failed(no)` shows it at the bottom of the page;
//!   Words are asked for in every frame, never kept: the person can take the other language at any moment;
//! - `v.go(route)`, `v.toast(words)`, `v.copy(text)`, `v.me_again()` (after something that changes the counts or the
//!   settings), `v.hovering()` (files hang above the page), `v.repaint()`.
//!
//! **Work that takes a while**: keep what it shares with the screen in a `Shared<State>` and `net::spawn` it with a copy of
//! the `View` (`v.clone()`, cheap). Never hold a `borrow()` over an `.await`. End with `v.repaint()`.
//!
//! **What the page does by itself.** A screen is made when it's first opened and then kept, so half-made things survive
//! another tab, and work goes on while another screen is in view. Files that are chosen, dropped or pasted go to
//! `files` of the screen in view when it `takes_files`; else, with a tab open, to "Send files". Without a sign-in only
//! links can be opened; the others go straight to the sign-in. When a session ends, the page goes there too, unless some
//! screen has something `unsaved`: then it stays, says so, and lets the person sign in in a window beside it.

use crate::lang::{Lang, Words};
use crate::net::{self, No, Picked};
use crate::pictures::Pictures;
use crate::widgets::{self, Button, Question, Tone};
use crate::{admin, ask, download, frame, mine, send, settings, text, theme};
use transflop_shared::api::{Config, Me};
use transflop_shared::Why;
use egui::{pos2, vec2, Context, Layout, Rect, Ui, UiBuilder};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// What a screen shares with the work it has going on.
pub type Shared<T> = Rc<RefCell<T>>;

pub trait Screen {
    fn show(&mut self, ui: &mut Ui, v: &View);

    /// Whether files can be added now; `files` then gets them.
    fn takes_files(&self) -> bool {
        false
    }
    fn files(&mut self, _v: &View, _files: Vec<Picked>) {}

    /// A draft that is still open in this tab, including any unsaved sharing settings.
    fn draft_id(&self) -> Option<String> { None }

    /// Whether leaving the page would throw something away: files on their way, words that were typed.
    fn unsaved(&self) -> bool {
        false
    }

    /// It is in view again: its tab was chosen, or the person came back to the page. The place to ask the server again.
    fn again(&mut self, _v: &View) {}
}

/// Every address of the page.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    Send,
    Text,
    Ask,
    Mine,
    Settings,
    Admin,
    /// After signing out. It has an address of its own, so loading it again doesn't lead to the sign-in: that would let
    /// the person in again without a word, as the sign-in service still knows them.
    SignedOut,
    /// Where someone answers a request: `/ask/<id>`.
    Answer(String),
    /// What someone sent: `/<id>`.
    Link(String),
    /// All widgets, in a page built for trying things out.
    #[cfg(debug_assertions)]
    Widgets,
}

impl Route {
    pub fn of(path: &str) -> Route {
        match path.trim_matches('/') {
            "" => Route::Send,
            "text" => Route::Text,
            "ask" => Route::Ask,
            "mine" => Route::Mine,
            "settings" => Route::Settings,
            "admin" => Route::Admin,
            "signed-out" => Route::SignedOut,
            #[cfg(debug_assertions)]
            "widgets" => Route::Widgets,
            other => match other.strip_prefix("ask/") {
                Some(id) => Route::Answer(id.into()),
                None => Route::Link(other.into()),
            },
        }
    }

    pub fn path(&self) -> String {
        match self {
            Route::Send => "/".into(),
            Route::Text => "/text".into(),
            Route::Ask => "/ask".into(),
            Route::Mine => "/mine".into(),
            Route::Settings => "/settings".into(),
            Route::Admin => "/admin".into(),
            Route::SignedOut => "/signed-out".into(),
            Route::Answer(id) => format!("/ask/{id}"),
            Route::Link(id) => format!("/{id}"),
            #[cfg(debug_assertions)]
            Route::Widgets => "/widgets".into(),
        }
    }

    /// Only for who is signed in. (A link decides that itself: the server says so when it is opened.)
    pub fn needs_sign_in(&self) -> bool {
        !self.is_link() && *self != Route::SignedOut
    }

    /// Something someone else sent or asks for.
    pub fn is_link(&self) -> bool {
        matches!(self, Route::Answer(_) | Route::Link(_))
    }

    /// What the browser's tab says.
    fn title(&self) -> &'static str {
        match self {
            Route::Send => "tabSend",
            Route::Text => "tabText",
            Route::Ask => "tabAsk",
            Route::Mine => "tabMine",
            Route::Settings => "mySettings",
            Route::Admin => "tabAdmin",
            Route::SignedOut => "signedOut",
            Route::Answer(_) => "pageAnswer",
            Route::Link(_) => "pageLink",
            #[cfg(debug_assertions)]
            Route::Widgets => "tabSend",
        }
    }
}

fn make(route: &Route, v: &View) -> Box<dyn Screen> {
    match route {
        Route::Send => Box::new(send::Send::new(v)),
        Route::Text => Box::new(text::Text::new(v)),
        Route::Ask => Box::new(ask::Ask::new(v)),
        Route::Mine => Box::new(mine::Mine::new(v)),
        Route::Settings => Box::new(settings::Settings::new(v)),
        Route::Admin => Box::new(admin::Admin::new(v)),
        Route::SignedOut => Box::new(SignedOut),
        Route::Answer(id) => Box::new(ask::Answer::new(v, id.clone())),
        Route::Link(id) => Box::new(download::Download::new(v, id.clone())),
        #[cfg(debug_assertions)]
        Route::Widgets => Box::new(crate::gallery::Gallery::new(v)),
    }
}

/// Only says so, with a way back in. Nothing here goes to the sign-in by itself.
struct SignedOut;

impl Screen for SignedOut {
    fn show(&mut self, ui: &mut Ui, v: &View) {
        widgets::title(ui, v.t("signedOut"));
        widgets::lead(ui, v.t("signedOutMore"));
        ui.add_space(24.0);
        if Button::new(v.t("signIn")).blue().show(ui).clicked() {
            net::sign_in("/", false);
        }
    }
}

/// What the page is asked to do, by a screen, by work that is done, or by the browser. Done before the next frame.
enum Wish {
    Go(Route),
    /// Back or forward was pressed: the address changed already.
    Moved,
    Toast(String),
    Files(Vec<Picked>),
    Config(Config),
    /// Who is signed in, as the server just said. None: nobody.
    Me(Option<Me>),
    MeAgain,
    /// The page came back into view.
    Back,
    /// The server can't be asked what the page has to know.
    Failing(No),
    SignOut,
    SignedOut,
}

/// What a screen needs to draw itself, and to ask for something. A copy costs nothing.
#[derive(Clone)]
pub struct View {
    pub words: Rc<Words>,
    pub me: Option<Rc<Me>>,
    pub config: Rc<Config>,
    /// "https://transfer.example.com"
    pub origin: Rc<str>,
    pub ctx: Context,
    /// The link that is being mailed: a box over the page.
    pub letter: Shared<Option<crate::mail::Letter>>,
    pub sending: Option<String>,
    pub session_ended: bool,
    wishes: Shared<Vec<Wish>>,
}

impl View {
    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        self.words.t(key)
    }

    pub fn repaint(&self) {
        self.ctx.request_repaint();
    }

    fn wish(&self, w: Wish) {
        self.wishes.borrow_mut().push(w);
        self.repaint();
    }

    pub fn go(&self, to: Route) {
        self.wish(Wish::Go(to));
    }

    /// The whole address of a screen, to give to someone.
    pub fn url(&self, of: &Route) -> String {
        format!("{}{}", self.origin, of.path())
    }

    /// A short message at the bottom of the page.
    pub fn toast(&self, words: impl Into<String>) {
        self.wish(Wish::Toast(words.into()));
    }

    /// Asks the server again who is signed in, with their settings and counts.
    pub fn me_again(&self) {
        self.wish(Wish::MeAgain);
    }

    /// Asks the server again what can be chosen: an admin changed the limits.
    pub fn config_again(&self) {
        let v = self.clone();
        net::spawn(async move {
            if let Ok(c) = net::get("/api/config").await.read::<Config>() {
                v.wish(Wish::Config(c));
            }
        });
    }

    /// Asks the person to sign in, and comes back here after it.
    pub fn sign_in(&self) {
        net::sign_in(&net::address().1, false);
    }

    /// Files hang above the page: what takes them can light up.
    pub fn hovering(&self) -> bool {
        self.ctx.input(|i| !i.raw.hovered_files.is_empty())
    }

    /// Puts a text on the clipboard and says so.
    pub fn copy(&self, text: impl Into<String>) {
        let (v, text) = (self.clone(), text.into());
        net::spawn(async move {
            let said = if net::copy(&text).await { "copied" } else { "copyFailed" };
            v.toast(v.t(said));
        });
    }

    pub async fn ask<T: serde::de::DeserializeOwned>(&self, url: &str, what: &impl serde::Serialize) -> Result<T, No> {
        self.heard(net::ask(url, None, what).await.read())
    }

    /// With the word that lets this browser add to a draft.
    pub async fn ask_with<T: serde::de::DeserializeOwned>(&self, url: &str, token: &str, what: &impl serde::Serialize) -> Result<T, No> {
        self.heard(net::ask(url, Some(token), what).await.read())
    }

    /// Notices a session that ended. Whoever isn't signed in hears it as any other answer.
    fn heard<T>(&self, got: Result<T, No>) -> Result<T, No> {
        if self.me.is_some() && matches!(got, Err(No::Why(Why::SignIn))) {
            self.me_again();
        }
        got
    }

    /// Why something didn't work out, in words.
    pub fn said(&self, no: No) -> &str {
        self.t(match no {
            No::Unreachable => "unreachable",
            No::Why(why) => match why {
                Why::Bad => "bad",
                Why::Gone => "gone",
                Why::PasswordNeeded | Why::WrongPassword => "wrongPassword",
                Why::TooManyTries => "tooManyTries",
                Why::FileTooBig | Why::TransferTooBig | Why::AnonymousSessionTooBig => "tooBig",
                Why::NoRoom => "noRoom",
                Why::Busy => "serverBusy",
                Why::Failed => "failed",
                Why::SignIn => "needsSignIn",
                Why::NotForYou => "notForYou",
                Why::OverQuota => "overQuota",
                Why::NotKnown => "notKnown",
                Why::NoDirectory => "noDirectory",
            },
        })
    }

    pub fn failed(&self, no: No) {
        if no == No::Why(Why::Bad) {
            // (What can be chosen may have changed since the page was opened.)
            self.config_again();
        }
        self.toast(self.said(no));
    }
}

/// How the page stands with whoever looks at it.
#[derive(Clone, Copy, PartialEq)]
enum Session {
    /// Not known yet.
    Asking,
    Nobody,
    Me,
    /// It ended while something wasn't finished.
    Ended,
}

/// What `start.js` runs, and the tests draw.
pub struct TransferApp {
    pics: Pictures,
    view: View,
    route: Route,
    made: HashMap<Route, Box<dyn Screen>>,
    /// The server's settings are there.
    ready: bool,
    session: Session,
    failing: Option<No>,
    /// The server is being asked who is signed in.
    asking: bool,
    /// What it answers was asked before the person signed out: it doesn't count.
    stale: bool,
    toast: Option<(String, f64)>,
    leaving: bool,
    busy: bool,
    /// What the browser's tab says already.
    titled: Option<(Route, Lang)>,
}

/// How long a short message stays, and fades at its end, in seconds.
const TOAST: (f64, f64) = (3.0, 0.3);

/// (Only until the server has said it: nothing is drawn with it.)
fn no_config() -> Config {
    Config { anonymous_uploads: false, max_anonymous_session: None, keeps: Vec::new(), usual_keep: 0, longer: Vec::new(), max_file: None, max_transfer: None, password_required: false, mail_template: String::new(), max_preview: 0 }
}

async fn learn(v: View) {
    let mut wait = 1000;
    loop {
        let config = net::get("/api/config").await.read::<Config>();
        let me = net::get("/api/me").await.read::<Me>();
        match (config, me) {
            (Ok(c), Ok(me)) => {
                v.wish(Wish::Config(c));
                return v.wish(Wish::Me(Some(me)));
            }
            (Ok(c), Err(No::Why(Why::SignIn))) => {
                v.wish(Wish::Config(c));
                return v.wish(Wish::Me(None));
            }
            (Err(no), _) | (_, Err(no)) => v.wish(Wish::Failing(no)),
        }
        net::pause(wait).await;
        wait = (wait * 2).min(15000);
    }
}

async fn who(v: View) {
    match net::get("/api/me").await.read::<Me>() {
        Ok(me) => v.wish(Wish::Me(Some(me))),
        Err(No::Why(Why::SignIn)) => v.wish(Wish::Me(None)),
        // (What the page knows may still be so; the next time it is asked again.)
        Err(no) => v.wish(Wish::Failing(no)),
    }
}

async fn sign_out(v: View) {
    match net::ask("/api/sign-out", None, &()).await.read::<bool>() {
        Ok(_) | Err(No::Why(Why::SignIn)) => v.wish(Wish::SignedOut),
        Err(no) => v.failed(no),
    }
}

impl TransferApp {
    pub fn new(ctx: &Context) -> TransferApp {
        let (origin, path) = net::address();
        let app = TransferApp::at(ctx, Lang::of(&net::language()), &origin, Route::of(&path));
        let v = &app.view;
        let (files, moved, back) = (v.clone(), v.clone(), v.clone());
        net::listen(move |f| files.wish(Wish::Files(f)), move || moved.wish(Wish::Moved), move || back.wish(Wish::Back));
        net::spawn(learn(v.clone()));
        app
    }

    fn at(ctx: &Context, lang: Lang, origin: &str, route: Route) -> TransferApp {
        theme::dress(ctx);
        let view = View { words: Rc::new(Words::new(lang)), me: None, config: Rc::new(no_config()), origin: origin.into(), ctx: ctx.clone(), letter: Shared::default(), sending: None, session_ended: false, wishes: Shared::default() };
        TransferApp {
            pics: Pictures::default(),
            view,
            route,
            made: HashMap::new(),
            ready: false,
            session: Session::Asking,
            failing: None,
            asking: false,
            stale: false,
            toast: None,
            leaving: false,
            busy: false,
            titled: None,
        }
    }

    fn unsaved(&self) -> bool {
        self.made.values().any(|s| s.unsaved())
    }

    fn requires_login(&self) -> bool {
        self.route.needs_sign_in() && !(self.route == Route::Send && self.view.config.anonymous_uploads)
    }

    /// The screen in view, made when it isn't there yet. None: it can't be shown (yet) to who is looking.
    fn screen(&mut self) -> Option<&mut Box<dyn Screen>> {
        let known = match self.session {
            Session::Me | Session::Ended => true,
            Session::Nobody => !self.requires_login(),
            Session::Asking => false,
        };
        if !self.ready || !known {
            return None;
        }
        if self.route.is_link() && !self.made.contains_key(&self.route) {
            // (Of the links only the last one is kept, unless something in it isn't finished.)
            self.made.retain(|r, s| !r.is_link() || s.unsaved());
        }
        let view = &self.view;
        Some(self.made.entry(self.route.clone()).or_insert_with_key(|r| make(r, view)))
    }

    /// Straight to the sign-in, but not once the person signed out here: that would sign them in again unasked, also
    /// after Back or a reload. Then only the button does it.
    fn leave_to_sign_in(&mut self) {
        if net::signed_out() {
            self.route = Route::SignedOut;
        } else {
            net::sign_in(&self.route.path(), false);
        }
    }

    fn go(&mut self, to: Route) {
        let known = self.made.contains_key(&to);
        self.route = to;
        // (Fields and menus of the screen before don't keep the keyboard.)
        egui::Popup::close_all(&self.view.ctx);
        self.view.ctx.memory_mut(|m| m.focused().inspect(|id| m.surrender_focus(*id)));
        if self.session == Session::Nobody && self.requires_login() {
            return self.leave_to_sign_in();
        }
        let v = self.view.clone();
        if let (true, Some(s)) = (known, self.screen()) {
            s.again(&v);
        }
    }

    fn fulfil(&mut self, w: Wish) {
        match w {
            Wish::Go(to) => {
                net::push(&to.path());
                self.go(to);
            }
            Wish::Moved => self.go(Route::of(&net::address().1)),
            Wish::Toast(words) => self.toast = Some((words, self.view.ctx.input(|i| i.time))),
            Wish::Files(files) => self.files(files),
            Wish::Config(c) => {
                self.view.config = Rc::new(c);
                self.ready = true;
                self.failing = None;
            }
            Wish::Me(me) => self.met(me),
            Wish::MeAgain => {
                if !self.asking {
                    self.asking = true;
                    net::spawn(who(self.view.clone()));
                }
            }
            Wish::Back => {
                if self.ready {
                    self.fulfil(Wish::MeAgain);
                    let v = self.view.clone();
                    if let Some(s) = self.screen() {
                        s.again(&v);
                    }
                }
            }
            Wish::Failing(no) => {
                self.asking = false;
                self.failing = (!self.ready).then_some(no);
            }
            Wish::SignOut => {
                self.leaving = false;
                net::spawn(sign_out(self.view.clone()));
            }
            Wish::SignedOut => {
                self.session = Session::Nobody;
                self.stale = self.asking;
                self.view.me = None;
                self.made.clear();
                self.route = Route::SignedOut;
                net::keep_signed_out(true);
                net::push(&self.route.path());
            }
        }
    }

    fn files(&mut self, files: Vec<Picked>) {
        let v = self.view.clone();
        let files = named(&v.words, files, net::now());
        let Some(s) = self.screen() else { return };
        if s.takes_files() {
            return s.files(&v, files);
        }
        // (On a link nobody means to send these to someone.)
        if !self.route.is_link() && self.route != Route::Send {
            self.fulfil(Wish::Go(Route::Send));
            if let Some(s) = self.screen().filter(|s| s.takes_files()) {
                return s.files(&v, files);
            }
        }
        v.toast(v.t("noFilesHere"));
    }

    /// The server said who this is.
    fn met(&mut self, me: Option<Me>) {
        self.asking = false;
        if std::mem::take(&mut self.stale) {
            return;
        }
        match me {
            Some(me) => {
                if self.session == Session::Nobody && self.view.config.anonymous_uploads {
                    self.made.remove(&Route::Send);
                }
                if self.view.me.as_ref().is_some_and(|before| before.email != me.email) {
                    // (Someone else signed in in this browser: nothing of who was here before stays.)
                    net::busy(false);
                    return net::reload();
                }
                if self.session == Session::Ended {
                    self.view.toast(self.view.t("signedInAgain"));
                }
                net::keep_signed_out(false);
                self.session = Session::Me;
                self.view.me = Some(Rc::new(me));
                if self.route == Route::SignedOut {
                    self.fulfil(Wish::Go(Route::Send));
                }
            }
            None if self.session == Session::Ended => {}
            None if self.session == Session::Me && self.unsaved() => self.session = Session::Ended,
            None => {
                if self.session == Session::Me && self.view.config.anonymous_uploads {
                    self.made.clear();
                    self.view.letter.borrow_mut().take();
                }
                self.session = Session::Nobody;
                self.view.me = None;
                if self.requires_login() {
                    net::busy(false);
                    self.leave_to_sign_in();
                }
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        theme::follow_system(ui.ctx());
        // (Fulfilling one can bring another: those wait for the next frame.)
        let wishes = std::mem::take(&mut *self.view.wishes.borrow_mut());
        wishes.into_iter().for_each(|w| self.fulfil(w));
        let mut v = self.view.clone();
        v.session_ended = self.session == Session::Ended;
        if self.route == Route::Mine {
            v.sending = self.made.get(&Route::Send).and_then(|screen| screen.draft_id());
        }
        let titled = Some((self.route.clone(), v.words.lang()));
        if self.titled != titled {
            self.titled = titled;
            net::page_title(&format!("{} - {}", v.t(self.route.title()), crate::branding().brand.name));
        }
        let page = ui.max_rect();
        ui.painter().rect_filled(page, 0.0, theme::pal().ground);
        egui::ScrollArea::vertical().id_salt(&self.route).auto_shrink([false, false]).show(ui, |ui| {
            ui.set_width(page.width());
            let who = match self.session {
                Session::Asking => frame::Who::Unknown,
                Session::Nobody => frame::Who::Nobody,
                Session::Me | Session::Ended => v.me.as_deref().map_or(frame::Who::Unknown, frame::Who::Me),
            };
            match frame::head(ui, &v, &mut self.pics, &self.route, who) {
                Some(frame::Pressed::Go(to)) => v.go(to),
                Some(frame::Pressed::SignIn) => net::sign_in(&if self.route == Route::SignedOut { Route::Send } else { self.route.clone() }.path(), false),
                Some(frame::Pressed::Speak(lang)) => {
                    net::keep_language(lang.code());
                    v.words.speak(lang);
                    if v.me.is_some() { v.me_again(); }
                    // (What is drawn already in this frame is in the other language.)
                    ui.ctx().request_discard("another language");
                }
                Some(frame::Pressed::SignOut) if self.unsaved() => self.leaving = true,
                Some(frame::Pressed::SignOut) => v.wish(Wish::SignOut),
                None => {}
            }
            self.main(ui, &v);
        });
        crate::mail::show(ui.ctx(), &v);
        if self.leaving {
            let q = Question { title: v.t("signOutTitle"), words: v.t("signOutWarning"), yes: v.t("signOut"), no: v.t("cancel"), danger: true };
            match widgets::ask_first(ui.ctx(), "sign out", &q) {
                Some(true) => v.wish(Wish::SignOut),
                Some(false) => self.leaving = false,
                None => {}
            }
        }
        self.message(ui);
        let busy = self.unsaved();
        if busy != self.busy {
            self.busy = busy;
            net::busy(busy);
        }
    }

    /// What is under the head: the screen, in the middle of the page.
    fn main(&mut self, ui: &mut Ui, v: &View) {
        let page = ui.available_width();
        let phone = widgets::phone(ui);
        let (side, top) = if phone { (16.0, 22.0) } else { (24.0, 26.0) };
        let wide = page.min(frame::WIDEST) - 2.0 * side;
        ui.add_space(top);
        let place = Rect::from_min_size(pos2(ui.cursor().min.x + (page - wide) / 2.0, ui.cursor().min.y), vec2(wide, f32::INFINITY));
        ui.scope_builder(UiBuilder::new().id_salt(&self.route).max_rect(place).layout(Layout::top_down(egui::Align::Min)), |ui| {
            ui.set_width(wide);
            if self.session == Session::Ended {
                widgets::notice(
                    ui,
                    Tone::Warn,
                    |ui| widgets::rich(ui, &[(v.t("ended"), theme::bold(15.0), theme::pal().ink), (" ", theme::font(15.0), theme::pal().ink), (v.t("endedMore"), theme::font(15.0), theme::pal().ink)]),
                    |ui| {
                        if Button::new(v.t("signInAgain")).small().show(ui).clicked() {
                            net::sign_in("/", true);
                        }
                    },
                );
                ui.add_space(20.0);
            }
            if let Some(s) = self.screen() {
                s.show(ui, v);
            } else if let Some(no) = self.failing {
                widgets::wrong(ui, v.said(no));
            }
        });
        ui.add_space(56.0);
    }

    fn message(&mut self, ui: &Ui) {
        let Some((words, since)) = &self.toast else { return };
        let left = since + TOAST.0 - ui.input(|i| i.time);
        if left <= 0.0 {
            self.toast = None;
            return;
        }
        widgets::toast(ui.ctx(), words, (left / TOAST.1).min(1.0) as f32);
        let quiet = (left - TOAST.1).max(0.0);
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(quiet));
    }
}

/// A screenshot that is pasted is called "image.png" by every browser: it gets its date and time as a name.
fn named(words: &Words, mut files: Vec<Picked>, now: u64) -> Vec<Picked> {
    for f in files.iter_mut().filter(|f| f.pasted && f.name == "image.png") {
        // (No colon: Windows doesn't take it in a name.)
        let when = format!("{} {}", words.day(now), words.time(now).replace(':', "."));
        f.name = format!("{}.png", words.with("screenshot", &[&when]));
    }
    files
}

#[cfg(target_arch = "wasm32")]
impl eframe::App for TransferApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use transflop_shared::api::{LockDownloads, MySettings, Room};
    use egui::epaint::{ClippedShape, Shape};

    pub fn config() -> Config {
        Config { anonymous_uploads: false, max_anonymous_session: None, keeps: vec![3600, 86400, 259_200, 604_800], usual_keep: 259_200, longer: vec![1_209_600, 2_419_200, 7_776_000], max_file: None, max_transfer: None, password_required: false, mail_template: "mailto:?body=%%URL%%".into(), max_preview: 1 << 20 }
    }

    pub fn me() -> Me {
        let settings = MySettings { lock: LockDownloads::Zips, ..Default::default() };
        Me { name: "Sam de Boer".into(), email: "sam.deboer@example.nl".into(), admin: true, settings, zip_password_set: true, key_made: 1_798_070_400, transfers: 4, waiting: 3, used: 0, most: None, room: Room::default(), mail: None, directory: false }
    }

    /// The page as someone sees it who is signed in (or not), at an address.
    fn page(ctx: &Context, lang: Lang, path: &str, who: Option<Me>) -> TransferApp {
        let app = TransferApp::at(ctx, lang, "https://transfer.example.nl", Route::of(path));
        app.view.wish(Wish::Config(config()));
        app.view.wish(Wish::Me(who));
        app
    }

    /// Draws it as wide as said until it is still, and gives what was drawn last.
    fn draw(ctx: &Context, app: &mut TransferApp, wide: f32) -> Vec<ClippedShape> {
        let mut last = Vec::new();
        for _ in 0..5 {
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(wide, 6000.0));
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(ctx.input(|i| i.time) + 0.05), focused: true, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| app.show(ui));
            out.textures_delta.clear();
            last = out.shapes;
        }
        last
    }

    fn each(shape: &Shape, f: &mut impl FnMut(&Shape)) {
        match shape {
            Shape::Vec(all) => all.iter().for_each(|s| each(s, f)),
            one => f(one),
        }
    }

    pub fn words_in(shapes: &[ClippedShape]) -> String {
        let mut out = String::new();
        for s in shapes {
            each(&s.shape, &mut |s| {
                if let Shape::Text(t) = s {
                    out += t.galley.text();
                    out += "\n";
                }
            });
        }
        out
    }

    /// One screen by itself, for the tests of that screen: drawn as wide as said until it is still. `events`: what the
    /// person does after that. Gives what was drawn last.
    pub fn alone(ctx: &Context, lang: Lang, wide: f32, screen: &mut dyn Screen, events: Vec<egui::Event>) -> Vec<ClippedShape> {
        let mut v = TransferApp::at(ctx, lang, "https://transfer.example.nl", Route::Send).view;
        (v.me, v.config) = (Some(Rc::new(me())), Rc::new(config()));
        let frames = (0..5).map(|_| None).chain(events.into_iter().map(Some)).chain([None, None]);
        let (began, mut last) = (ctx.input(|i| i.time), Vec::new());
        for (n, event) in frames.enumerate() {
            let page = Rect::from_min_size(pos2(0.0, 0.0), vec2(wide, 8000.0));
            let input = egui::RawInput { screen_rect: Some(page), time: Some(began + (n + 1) as f64 * 0.05), focused: true, events: event.into_iter().collect(), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| screen.show(ui, &v));
            out.textures_delta.clear();
            last = out.shapes;
        }
        last
    }

    const PATHS: [&str; 10] = ["/", "/text", "/ask", "/mine", "/settings", "/admin", "/ask/k7fmx2qh", "/k7fmx2qh", "/widgets", "/signed-out"];

    #[test]
    fn addresses_to_screens_and_back() {
        for p in PATHS {
            assert_eq!(Route::of(p).path(), p);
        }
        assert_eq!(Route::of("/mine/"), Route::Mine);
        assert_eq!(Route::of(""), Route::Send);
        assert_eq!(Route::of("/ask/abc"), Route::Answer("abc".into()));
        assert_eq!(Route::of("/abc"), Route::Link("abc".into()));
        let open: Vec<_> = PATHS.iter().filter(|p| !Route::of(p).needs_sign_in()).collect();
        assert_eq!(open, [&"/ask/k7fmx2qh", &"/k7fmx2qh", &"/signed-out"]);
    }

    /// Draws a screen in the state it was made in, and gives its words. Nothing in it may stick out of the page.
    pub fn drawn(lang: Lang, wide: f32, make: impl FnOnce(&View) -> Box<dyn Screen>) -> String {
        let ctx = Context::default();
        let mut app = page(&ctx, lang, "/", Some(me()));
        draw(&ctx, &mut app, wide);
        app.made.insert(Route::Send, make(&app.view));
        let shapes = draw(&ctx, &mut app, wide);
        for s in shapes.iter().filter(|s| s.clip_rect.height() > frame::TABS_HIGH) {
            each(&s.shape, &mut |shape| {
                let r = shape.visual_bounding_rect();
                let shadow = matches!(shape, Shape::Rect(r) if r.blur_width > 0.0);
                let said = if let Shape::Text(t) = shape { t.galley.text() } else { "" };
                assert!(shadow || !r.is_positive() || r.min.x >= -0.5 && r.max.x <= wide + 0.5, "{lang:?}, {wide} wide: {r:?} {said:?}");
            });
        }
        words_in(&shapes)
    }

    /// Nothing is drawn past the edges: on the narrowest page, where the mock changes, and in the languages that
    /// have all words. (The tabs may be wider: they scroll by themselves.)
    #[test]
    fn nothing_is_wider_than_the_page() {
        for wide in [360.0, 390.0, 601.0, 900.0, 901.0, 1024.0] {
            for language in Lang::ALL {
                for path in PATHS {
                    let ctx = Context::default();
                    let mut app = page(&ctx, language, path, if path == "/signed-out" { None } else { Some(me()) });
                    let mut tried = 0;
                    for s in draw(&ctx, &mut app, wide) {
                        if s.clip_rect.height() <= frame::TABS_HIGH {
                            continue;
                        }
                        each(&s.shape, &mut |shape| {
                            let shadow = matches!(shape, Shape::Rect(r) if r.blur_width > 0.0);
                            let r = shape.visual_bounding_rect();
                            if shadow || !r.is_positive() {
                                return;
                            }
                            tried += 1;
                            let said = if let Shape::Text(t) = shape { t.galley.text().to_string() } else { String::new() };
                            assert!(r.min.x >= -0.5 && r.max.x <= wide + 0.5, "{path} in {language:?}, {wide} wide: {r:?} {said:?}");
                        });
                    }
                    assert!(tried > 12, "{path}: hardly anything was drawn");
                }
            }
        }
    }

    #[test]
    fn anonymous_landing_keeps_sign_in_and_hides_account_controls() {
        for signed in [false, true] {
            let ctx = Context::default();
            let mut app = TransferApp::at(&ctx, Lang::En, "https://transfer.example.nl", Route::Send);
            app.view.wish(Wish::Config(Config { anonymous_uploads: true, ..config() }));
            app.view.wish(Wish::Me(signed.then(me)));
            let words = words_in(&draw(&ctx, &mut app, 1400.0));
            assert!(words.contains("Create link"));
            assert_eq!(words.contains("Sign in"), !signed);
            assert_eq!(words.contains("By name"), signed);
            assert_eq!(words.contains("My transfers"), signed);
            assert_eq!(words.contains("10 minutes"), !signed);
            assert_eq!(words.contains("Encrypted storage"), !signed);
        }
    }

    #[test]
    fn who_sees_which_tabs() {
        let seen = |path: &str, who: Option<Me>| {
            let ctx = Context::default();
            let mut app = page(&ctx, Lang::En, path, who);
            words_in(&draw(&ctx, &mut app, 1400.0))
        };
        assert!(seen("/settings", Some(me())).contains("Signed in as Sam de Boer."));
        let admin = seen("/", Some(me()));
        assert!(admin.contains("My transfers") && admin.contains("Admin") && admin.contains("Sam de Boer"));
        let other = seen("/", Some(Me { admin: false, ..me() }));
        assert!(other.contains("My transfers") && !other.contains("Admin"));
        let nobody = seen("/k7fmx2qh", None);
        assert!(nobody.contains("Sign in") && !nobody.contains("My transfers"));
    }

    /// The switch in the bar changes the words at once, for whoever is looking, and nothing that is half-made.
    #[test]
    fn dutch_first_and_english_when_chosen() {
        for who in [Some(me()), None] {
            let ctx = Context::default();
            let mut app = page(&ctx, Lang::of(""), "/k7fmx2qh", who.clone());
            let signed_in = who.is_some();
            let (dutch, english) = if signed_in { ("Mijn transfers", "My transfers") } else { ("Inloggen", "Sign in") };
            let said = words_in(&draw(&ctx, &mut app, 360.0));
            assert!(said.contains(dutch) && !said.contains(english));
            press(&ctx, &mut app, 360.0, "NL");
            press(&ctx, &mut app, 360.0, "English");
            let said = words_in(&draw(&ctx, &mut app, 360.0));
            assert!(said.contains(english) && !said.contains(dutch));
            press(&ctx, &mut app, 360.0, "EN");
            press(&ctx, &mut app, 360.0, "Nederlands");
            assert!(words_in(&draw(&ctx, &mut app, 360.0)).contains(dutch));
        }
    }

    #[test]
    fn pinned_language_hides_only_the_language_menu() {
        let ctx = Context::default();
        for path in ["/", "/signed-out", "/ask/abc"] {
            let mut app = page(&ctx, Lang::Fr, path, if path == "/" { Some(me()) } else { None });
            app.view.words = Rc::new(Words::new(Lang::Fr));
            Rc::get_mut(&mut app.view.words).unwrap().pinned = true;
            for width in [390.0, 1280.0] {
                let text = words_in(&draw(&ctx, &mut app, width));
                assert!(!text.lines().any(|t| t == "FR" || t == "\u{f0ac}"));
                assert!(text.contains('\u{f53f}'));
            }
        }
    }

    #[test]
    fn choose_languages_and_themes() {
        let ctx = Context::default();
        let mut app = page(&ctx, Lang::Nl, "/", Some(me()));
        for language in Lang::ALL.into_iter().skip(1) {
            let code = app.view.words.lang().code().to_uppercase();
            press(&ctx, &mut app, 390.0, &code);
            press(&ctx, &mut app, 390.0, language.name());
            assert_eq!(app.view.words.lang(), language);
        }
        assert_eq!(theme::choice(), "harbour");
        press(&ctx, &mut app, 390.0, "\u{f53f}");
        press(&ctx, &mut app, 390.0, "Ink");
        assert_eq!(theme::choice(), "ink");
        assert_eq!(theme::resolve("auto", true).id, "ember");
        assert_eq!(theme::resolve("auto", false).id, "sand");
        for t in &crate::themes::THEMES {
            theme::choose(&ctx, t.id);
            assert!(!draw(&ctx, &mut app, 390.0).is_empty());
            assert_eq!(theme::pal().ground, theme::rgb(t.bg));
            assert_eq!(ctx.theme() == egui::Theme::Dark, t.dark);
        }
    }

    /// Presses the first words on the page that are these.
    fn press(ctx: &Context, app: &mut TransferApp, wide: f32, words: &str) {
        let mut at = None;
        for s in draw(ctx, app, wide) {
            each(&s.shape, &mut |s| {
                if let Shape::Text(t) = s {
                    if at.is_none() && t.galley.text() == words {
                        at = Some(t.visual_bounding_rect().center());
                    }
                }
            });
        }
        let pos = at.unwrap_or_else(|| panic!("{words:?} isn't on the page"));
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        for (n, event) in [egui::Event::PointerMoved(pos), button(true), button(false), egui::Event::PointerGone].into_iter().enumerate() {
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(wide, 6000.0));
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(ctx.input(|i| i.time) + (n + 1) as f64 * 0.025), focused: true, events: vec![event], ..Default::default() };
            ctx.run_ui(input, |ui| app.show(ui)).textures_delta.clear();
        }
    }

    /// Presses these words one after the other, in Dutch.
    pub fn pressed(wide: f32, words: &[&str], mut show: impl FnMut(&mut Ui, &View)) {
        let ctx = Context::default();
        let mut view = page(&ctx, Lang::Nl, "/", None).view;
        (view.config, view.me) = (Rc::new(config()), Some(Rc::new(me())));
        let mut time = 0.0;
        let mut frame = |events| {
            time += 0.05;
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(wide, 6000.0));
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), time: Some(time), focused: true, events, ..Default::default() }, |ui| show(ui, &view));
            out.textures_delta.clear();
            out.shapes
        };
        for words in words {
            let mut at = None;
            for _ in 0..2 {
                at = None;
                for s in frame(vec![]) {
                    each(&s.shape, &mut |s| {
                        if let Shape::Text(t) = s {
                            if at.is_none() && t.galley.text() == *words {
                                at = Some(t.visual_bounding_rect().center());
                            }
                        }
                    });
                }
            }
            let pos = at.unwrap_or_else(|| panic!("{words:?} isn't there"));
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for event in [egui::Event::PointerMoved(pos), button(true), button(false), egui::Event::PointerGone] {
                frame(vec![event]);
            }
        }
    }

    /// For the tests of the screens: draws something of a page as wide as said, signed in, and gives the words on it.
    /// Stops when something is drawn past the edges, or when there are no words for a key.
    pub fn painted(lang: Lang, wide: f32, mut show: impl FnMut(&mut Ui, &View)) -> String {
        let ctx = Context::default();
        let mut view = page(&ctx, lang, "/", None).view;
        (view.config, view.me) = (Rc::new(config()), Some(Rc::new(me())));
        let mut last = Vec::new();
        for _ in 0..5 {
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(wide, 6000.0));
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(ctx.input(|i| i.time) + 0.05), focused: true, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let place = Rect::from_min_size(pos2(16.0, 0.0), vec2(wide - 32.0, f32::INFINITY));
                ui.scope_builder(UiBuilder::new().max_rect(place).layout(Layout::top_down(egui::Align::Min)), |ui| {
                    ui.set_width(wide - 32.0);
                    show(ui, &view);
                });
            });
            out.textures_delta.clear();
            last = out.shapes;
        }
        for s in &last {
            each(&s.shape, &mut |shape| {
                let shadow = matches!(shape, Shape::Rect(r) if r.blur_width > 0.0);
                // (What is in a field may be longer: it is cut off there.)
                let r = shape.visual_bounding_rect().intersect(s.clip_rect);
                let said = if let Shape::Text(t) = shape { t.galley.text().to_string() } else { String::new() };
                assert!(shadow || !r.is_positive() || r.min.x >= -0.5 && r.max.x <= wide + 0.5, "in {lang:?}, {wide} wide: {r:?} {said:?}");
            });
        }
        words_in(&last)
    }

    /// Something that isn't finished stays when another tab is chosen, and when the session ends.
    #[test]
    fn half_made_things_stay() {
        struct Half(Rc<RefCell<u32>>);
        impl Screen for Half {
            fn show(&mut self, _: &mut Ui, _: &View) {}
            fn unsaved(&self) -> bool {
                true
            }
            fn again(&mut self, _: &View) {
                *self.0.borrow_mut() += 1;
            }
        }
        let ctx = Context::default();
        let mut app = page(&ctx, Lang::En, "/", Some(me()));
        let again = Rc::new(RefCell::new(0));
        app.made.insert(Route::Send, Box::new(Half(again.clone())));
        app.view.go(Route::Mine);
        draw(&ctx, &mut app, 1400.0);
        assert!(app.route == Route::Mine && app.made.contains_key(&Route::Send) && *again.borrow() == 0);
        app.view.go(Route::Send);
        draw(&ctx, &mut app, 1400.0);
        assert_eq!(*again.borrow(), 1);

        press(&ctx, &mut app, 1400.0, "EN");
        press(&ctx, &mut app, 1400.0, "Nederlands");
        assert!(app.made.contains_key(&Route::Send));
        press(&ctx, &mut app, 1400.0, "NL");
        press(&ctx, &mut app, 1400.0, "English");

        app.view.wish(Wish::Me(None));
        let words = words_in(&draw(&ctx, &mut app, 1400.0));
        assert!(app.session == Session::Ended && app.made.contains_key(&Route::Send) && words.contains("Your session has ended."));
        app.view.wish(Wish::Me(Some(me())));
        assert!(!words_in(&draw(&ctx, &mut app, 1400.0)).contains("Your session has ended."));
        assert!(app.made.contains_key(&Route::Send));

        app.view.wish(Wish::SignedOut);
        assert!(words_in(&draw(&ctx, &mut app, 1400.0)).contains("You are signed out"));
        assert_eq!(app.made.keys().collect::<Vec<_>>(), [&Route::SignedOut], "nothing of who was here stays");
        // Another page that needs a sign-in, by Back or the bar: still signed out, until someone signs in.
        app.go(Route::Text);
        assert!(app.route == Route::SignedOut);
        app.view.wish(Wish::Me(Some(me())));
        draw(&ctx, &mut app, 1400.0);
        assert!(app.route == Route::Send && !net::signed_out());
    }

    #[test]
    fn a_pasted_screenshot_gets_a_name() {
        let w = Words::new(Lang::En);
        let one = |name: &str, pasted| Picked { file: net::make_file(&[], "", ""), name: name.into(), path: String::new(), size: 1, kind: "image/png".into(), changed: 0, pasted };
        let names: Vec<_> = named(&w, vec![one("image.png", true), one("image.png", false), one("plan.png", true)], 0).into_iter().map(|f| f.name).collect();
        assert_eq!(names, ["Screenshot 30 september 2026 20.48.png", "image.png", "plan.png"]);
    }
}
