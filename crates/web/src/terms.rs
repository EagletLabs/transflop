//! The label with what a person decides about what they send or ask: name, message, how long, who, how often, a
//! password. "Send files", "Send text" and "Ask for files" all have it at their right side.
//!
//! ```ignore
//! let l = Label { kind: Kind::Send, go: v.t("send.createLink"), hint: …, on: true };
//! if self.form.show(ui, v, l, |ui, keep, picked| { /* under how long: "Need it longer?" */ }) {
//!     // The button was pressed: `self.form.terms(v)` is what the server wants.
//! }
//! ```

use crate::app::{Shared, View};
use crate::net::{self, No};
use crate::send;
use crate::theme::*;
use crate::widgets::*;
use transflop_shared::api::{Colleague, Colleagues, Search, Terms, Who, Whom, LEAST_SEARCHED, MOST_MESSAGE, MOST_NAMED, MOST_TITLE};
use transflop_shared::Keep;
use egui::Ui;

/// The longest time that is always there to choose; what is longer is behind "Need it longer?".
const ROW: Keep = 604_800;

/// The times that can be had without asking: those that are always there, and the longer ones.
pub fn times(v: &View) -> (Vec<Keep>, Vec<Keep>) {
    let (row, more): (Vec<Keep>, Vec<Keep>) = v.config.keeps.iter().partition(|k| **k <= ROW);
    if row.is_empty() { (more, row) } else { (row, more) }
}

/// A choice of time in two groups, so it is plain before choosing which of them an admin has to approve.
pub fn by_approval(ui: &mut Ui, v: &View, keep: &mut Keep, free: &[Keep], asks: &[Keep]) -> bool {
    let mut changed = false;
    let mut first = true;
    for (words, color, times) in [("noApproval", pal().good, free), ("needsApproval", pal().accent, asks)] {
        if times.is_empty() {
            continue;
        }
        if !std::mem::take(&mut first) {
            ui.add_space(14.0);
        }
        row(ui, 8.0, |ui| {
            dot(ui, color);
            strong(ui, v.t(words));
        });
        ui.add_space(6.0);
        changed |= segments(ui, keep, &times.iter().map(|k| (*k, v.words.keep(*k))).collect::<Vec<_>>());
    }
    changed
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Send,
    /// It is read once: no choice of how often.
    Text,
    /// Only whoever asks can open what comes in: no choice of who, nor how often.
    Ask,
}

/// What the box with the longer times, under the row that is always there, has to say about that row: a time is chosen
/// in only one of the two.
#[derive(Clone, Copy, PartialEq, Default)]
pub enum Below {
    /// It isn't open: a longer time that was chosen stands in the row.
    #[default]
    Shut,
    /// It is open: a longer time that was chosen stands in there.
    Open,
    /// A time an admin has to approve is chosen in there, so nothing in the row.
    Wished,
}

#[derive(Clone, Copy, PartialEq)]
enum WhoKind {
    Anyone,
    SignedIn,
    Named,
}

pub struct Form {
    kind: Kind,
    pub title: String,
    pub message: String,
    pub keep: Keep,
    pub limit: Option<u32>,
    who: WhoKind,
    /// It was sent to everyone who signs in, before that went: only then it can still be chosen.
    signed_in: bool,
    /// Typed names; with a directory what is searched for in it.
    names: String,
    /// Those who were chosen in the directory, and with one also who was typed before there was one.
    chosen: Vec<Whom>,
    finder: Shared<Finder>,
    with_password: bool,
    password: String,
    /// The button was pressed while something was missing: say what.
    pressed: bool,
    /// When it changes something that is there already ("My transfers").
    pub had: Option<Had>,
    pub below: Below,
}

/// Seconds without a letter before the directory is asked.
const STILL: f64 = 0.3;

/// What the directory was asked while someone types.
#[derive(Default)]
struct Finder {
    /// When the text last changed.
    typed: f64,
    asked: String,
    /// The answer, and what it is to.
    got: Option<(String, Result<Colleagues, No>)>,
    /// The one Enter takes.
    at: usize,
}

async fn find(v: View, finder: Shared<Finder>, text: String) {
    let got = v.ask::<Colleagues>("/api/people", &Search { text: text.clone() }).await;
    let mut f = finder.borrow_mut();
    // (An answer that was overtaken by a later question is nothing.)
    if f.asked == text {
        (f.got, f.at) = (Some((text, got)), 0);
    }
    v.repaint();
}

/// Name, and under it what tells them from others with that name.
fn about(c: &Colleague) -> String {
    [&c.mail, &c.department].into_iter().filter(|t| !t.is_empty()).cloned().collect::<Vec<_>>().join(" · ")
}

fn directory(v: &View) -> bool {
    v.me.as_ref().is_some_and(|m| m.directory)
}

/// The time of something that is being changed.
#[derive(Clone, Copy)]
pub struct Had {
    pub keep: Keep,
    pub expires: u64,
    /// The latest it can end without an admin: the longest time, from when it was sent.
    pub latest: u64,
}

impl Had {
    /// When it ends with this time, as the server decides it (`Note::decide` in `store.rs`).
    pub fn end(&self, keep: Keep, now: u64) -> u64 {
        if keep == self.keep { self.expires } else { now.saturating_add(keep).min(self.expires.max(self.latest)) }
    }
}

/// What is in the lowest part of the label.
pub struct Label<'a> {
    /// The large button: its words, and whether it can be pressed.
    pub go: &'a str,
    pub on: bool,
    /// The small words under it.
    pub hint: &'a str,
}

/// The names in a line of text, with a comma, a semicolon or a line between them. E-mail addresses may also have only a
/// space between them; anything else with a space in it stays as it is: someone's full name.
pub fn names(line: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        let known = out.iter().any(|n| n.to_lowercase() == name.to_lowercase());
        if !name.is_empty() && !known {
            out.push(name.into());
        }
    };
    for part in line.split([',', ';', '\n']).map(str::trim) {
        if part.split_whitespace().all(|p| p.contains('@')) {
            part.split_whitespace().for_each(&mut add);
        } else {
            add(part);
        }
    }
    out
}

impl Form {
    /// Empty, with the time the person usually takes.
    pub fn new(v: &View, kind: Kind) -> Form {
        let own = v.me.as_ref().and_then(|m| m.settings.keep).filter(|k| v.config.keeps.contains(k));
        Form {
            kind,
            title: String::new(),
            message: String::new(),
            keep: own.unwrap_or(v.config.usual_keep),
            limit: None,
            who: WhoKind::Anyone,
            signed_in: false,
            names: String::new(),
            chosen: Vec::new(),
            finder: Default::default(),
            with_password: v.config.password_required,
            password: if v.config.password_required { send::password(v) } else { String::new() },
            pressed: false,
            had: None,
            below: Below::Shut,
        }
    }

    /// With the terms something has already, to change them. The server never says a password: None leaves it.
    pub fn of(v: &View, kind: Kind, t: &Terms) -> Form {
        let (who, all) = match &t.who {
            Who::Anyone => (WhoKind::Anyone, Vec::new()),
            Who::SignedIn => (WhoKind::SignedIn, Vec::new()),
            Who::Named(all) => (WhoKind::Named, all.clone()),
        };
        // (Typed names stay text to change, unless people are chosen.)
        let (chosen, typed): (Vec<Whom>, Vec<Whom>) = all.into_iter().partition(|w| directory(v) || matches!(w, Whom::Known(_)));
        let names = typed.iter().map(Whom::words).collect::<Vec<_>>().join(", ");
        Form { title: t.title.clone(), message: t.message.clone(), keep: t.keep, limit: t.limit, who, signed_in: who == WhoKind::SignedIn, names, chosen, with_password: false, password: String::new(), ..Form::new(v, kind) }
    }

    /// Whether anything was typed that would be a pity to lose.
    pub fn typed(&self) -> bool {
        !self.title.trim().is_empty() || !self.message.trim().is_empty() || !self.names.trim().is_empty() || !self.chosen.is_empty()
    }

    /// The password as it is on the label, to show beside the link. None: there is none.
    pub fn password(&self) -> Option<&str> {
        (self.with_password && !self.password.is_empty()).then_some(self.password.as_str())
    }

    pub fn terms(&self, v: &View) -> Terms {
        Terms {
            title: self.title.trim().into(),
            message: self.message.trim().into(),
            keep: if self.keep == 0 { v.config.usual_keep } else { self.keep },
            limit: if self.kind == Kind::Send { self.limit } else { None },
            who: match self.who {
                _ if self.kind == Kind::Ask => Who::Anyone,
                WhoKind::Anyone => Who::Anyone,
                WhoKind::SignedIn => Who::SignedIn,
                WhoKind::Named => Who::Named(self.named(v)),
            },
            password: Some(self.password().unwrap_or("").into()),
        }
    }

    fn named(&self, v: &View) -> Vec<Whom> {
        let typed = if directory(v) { Vec::new() } else { names(&self.names) };
        self.chosen.iter().cloned().chain(typed.into_iter().map(Whom::Typed)).collect()
    }

    /// "By name" without a name, or with more than there may be; or someone was searched for but not chosen.
    fn nameless(&self, v: &View) -> bool {
        let all = self.named(v).len();
        self.kind != Kind::Ask && self.who == WhoKind::Named && (all == 0 || all > MOST_NAMED || directory(v) && !self.names.trim().is_empty())
    }

    fn no_password(&self) -> bool {
        self.with_password && self.password.is_empty()
    }

    /// The label. `under_keep`: something under the choice of how long; it hears whether one was just
    /// chosen there. True: the large button was pressed, and
    /// everything that is needed is filled in.
    pub fn show(&mut self, ui: &mut Ui, v: &View, l: Label, under_keep: impl FnOnce(&mut Ui, &mut Keep, bool)) -> bool {
        let id = match self.kind {
            Kind::Send => "send label",
            Kind::Text => "text label",
            Kind::Ask => "ask label",
        };
        label(ui, |ui| {
            let (name, message) = if self.kind == Kind::Ask { (v.t("nameRequest"), v.t("explainRequest")) } else { (v.t("nameTransfer"), v.t("addMessage")) };
            label_head(ui, |ui| label_fields(ui, id, (&mut self.title, name), (&mut self.message, message), (MOST_TITLE, MOST_MESSAGE)));
            pad(ui, 22.0, 16.0, |ui| {
                self.how_long(ui, v, under_keep);
                if self.kind != Kind::Ask {
                    ui.add_space(18.0);
                    self.who(ui, v, id);
                }
                if self.kind == Kind::Send {
                    ui.add_space(18.0);
                    self.how_often(ui, v);
                }
                if self.kind == Kind::Text {
                    // (Nothing to choose, but good to know; and it makes this label as high as that for files.)
                    ui.add_space(18.0);
                    setting(ui, v.t("reading"), v.t("readingMore"));
                    segments(ui, &mut (), &[((), v.t("once").to_string())]);
                }
                ui.add_space(18.0);
                self.with_password(ui, v, id);
                ui.add_space(18.0);
                if v.me.is_none() {
                    encrypted(ui, v.t("anonymousEncrypted"), v.t("anonymousEncryptedMore"));
                } else {
                    encrypted(ui, v.t("encrypted"), v.t("encryptedMore"));
                }
            });
            perforation(ui);
            let mut go = false;
            pad(ui, 22.0, 20.0, |ui| {
                if Button::new(l.go).go().on(l.on).show(ui).clicked() {
                    self.pressed = true;
                    go = !self.nameless(v) && !self.no_password();
                }
                if !l.hint.is_empty() {
                    ui.add_space(10.0);
                    ui.vertical_centered(|ui| fine(ui, l.hint));
                }
                ui.add_space(2.0);
            });
            go
        })
    }

    fn how_long(&mut self, ui: &mut Ui, v: &View, under: impl FnOnce(&mut Ui, &mut Keep, bool)) {
        if self.had.is_none() && !v.config.keeps.contains(&self.keep) {
            // (An admin took that time away while this was being filled in.)
            self.keep = v.config.usual_keep;
        }
        let until = v.words.with("until", &[&v.words.when(self.had.map_or(crate::net::now() + self.keep, |h| h.end(self.keep, crate::net::now())))]);
        setting(ui, if self.kind == Kind::Ask { v.t("openFor") } else { v.t("availableFor") }, &until);
        let one = |k: Keep| (Some(k), v.words.keep(k));
        let mut choices: Vec<(Option<Keep>, String)> = times(v).0.iter().map(|k| one(*k)).collect();
        if self.below == Below::Shut && choices.iter().all(|(k, _)| *k != Some(self.keep)) {
            // (A longer one that was chosen, or that an admin allowed for this one.)
            choices.push(one(self.keep));
        }
        let mut chosen = Some(self.keep).filter(|_| self.below != Below::Wished);
        let picked = segments(ui, &mut chosen, &choices);
        if let Some(keep) = chosen {
            self.keep = keep;
        }
        under(ui, &mut self.keep, picked);
    }

    fn who(&mut self, ui: &mut Ui, v: &View, id: &str) {
        let more = match self.who {
            WhoKind::Anyone => v.t("anyoneMore"),
            WhoKind::SignedIn => v.t("signedInMore"),
            WhoKind::Named => v.t("byNameMore"),
        };
        setting(ui, v.t("whoCanOpen"), more);
        if v.me.is_none() {
            return;
        }
        let mut choices = vec![(WhoKind::Anyone, v.t("anyone").to_string()), (WhoKind::Named, v.t("byName").into())];
        if self.signed_in {
            choices.insert(1, (WhoKind::SignedIn, v.t("signedIn").into()));
        }
        let chosen = segments(ui, &mut self.who, &choices);
        if self.who == WhoKind::Named {
            ui.add_space(8.0);
            let mut away = None;
            for (n, w) in self.chosen.iter().enumerate() {
                let small = if let Whom::Known(c) = w { about(c) } else { String::new() };
                if person_line(ui, w.words(), &small, &v.words.with("takePersonAway", &[w.words()])) {
                    away = Some(n);
                }
            }
            if !self.chosen.is_empty() {
                ui.add_space(4.0);
            }
            if let Some(n) = away {
                self.chosen.remove(n);
            }
            if directory(v) {
                return self.search(ui, v, id, chosen);
            }
            let wrong = self.pressed && self.nameless(v);
            let r = Field::new((id, "names")).hint(v.t("names")).most(20_000).wrong(wrong).show(ui, &mut self.names);
            if chosen {
                r.request_focus();
            }
            if wrong {
                ui.add_space(4.0);
                text(ui, v.t("names"), font(FINE), pal().bad);
            } else if names(&self.names).iter().any(|n| n.contains(' ')) {
                ui.add_space(4.0);
                fine(ui, v.t("fullName"));
            }
        }
    }

    /// Someone is searched for in the directory, and chosen: with the mouse, or with the arrows and Enter.
    fn search(&mut self, ui: &mut Ui, v: &View, id: &str, new: bool) {
        use egui::{Key, Modifiers};
        if self.chosen.len() >= MOST_NAMED {
            self.names.clear();
            fine(ui, v.t("noMorePeople"));
            return;
        }
        let mut f = self.finder.borrow_mut();
        let list: Vec<Colleague> = match &f.got {
            Some((_, Ok(c))) if self.names.trim().chars().count() >= LEAST_SEARCHED => c.people.iter().filter(|c| !self.chosen.iter().any(|w| matches!(w, Whom::Known(o) if o.id == c.id))).cloned().collect(),
            _ => Vec::new(),
        };
        let field = Field::new((id, "names")).hint(v.t("searchPeople")).most(100);
        // (Before the field sees them: there they go to the begin and the end of the text.)
        if !list.is_empty() && ui.memory(|m| m.has_focus(field.id())) {
            let (up, down) = ui.input_mut(|i| (i.consume_key(Modifiers::NONE, Key::ArrowUp), i.consume_key(Modifiers::NONE, Key::ArrowDown)));
            f.at = if up { f.at.saturating_sub(1) } else { f.at + down as usize };
        }
        f.at = f.at.min(list.len().saturating_sub(1));
        let wrong = self.pressed && (self.chosen.is_empty() || !self.names.trim().is_empty());
        let r = field.wrong(wrong).show(ui, &mut self.names);
        if new {
            r.request_focus();
        }
        let (text_now, time) = (self.names.trim().to_string(), ui.input(|i| i.time));
        if r.changed() {
            f.typed = time;
        }
        if text_now.chars().count() < LEAST_SEARCHED {
            (f.asked, f.got) = (String::new(), None);
        } else if f.asked != text_now {
            let wait = f.typed + STILL - time;
            if wait <= 0.0 {
                f.asked = text_now.clone();
                net::spawn(find(v.clone(), self.finder.clone(), text_now.clone()));
            } else {
                ui.ctx().request_repaint_after_secs(wait as f32);
            }
        }
        let mut picked = None;
        if !list.is_empty() {
            ui.add_space(4.0);
            egui::Frame::new().fill(pal().card).stroke(egui::Stroke::new(1.0, pal().line)).corner_radius(ROUND_SMALL).inner_margin(egui::Margin::same(4)).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for (n, c) in list.iter().enumerate() {
                    if person_item(ui, &c.name, &about(c), n == f.at) {
                        picked = Some(n);
                    }
                }
            });
        }
        let mut say = |words: &str, color| {
            ui.add_space(4.0);
            text(ui, words, font(FINE), color);
        };
        match &f.got {
            Some((_, Err(no))) => say(v.said(*no), pal().bad),
            Some((of, Ok(c))) if *of == text_now => {
                if c.people.is_empty() {
                    say(v.t("nobodyFound"), pal().soft);
                } else if c.more {
                    say(v.t("morePeople"), pal().soft);
                }
            }
            _ if wrong => say(v.t("choosePerson"), pal().bad),
            _ => {}
        }
        if entered(ui, &r) {
            // (Only out of the answer to what stands there: not someone of a moment ago.)
            picked = picked.or(Some(f.at).filter(|n| *n < list.len() && f.got.as_ref().is_some_and(|(of, _)| *of == text_now)));
            r.request_focus();
        }
        if let Some(n) = picked {
            self.chosen.push(Whom::Known(list[n].clone()));
            self.names.clear();
            *f = Finder::default();
            r.request_focus();
        }
    }

    fn how_often(&mut self, ui: &mut Ui, v: &View) {
        let more = match self.limit {
            None => v.t("noLimitMore"),
            Some(1) => v.t("onceMore"),
            Some(_) => v.t("timesMore"),
        };
        setting(ui, v.t("downloads"), more);
        // (One that was set to something else keeps that as its last choice.)
        let many = self.limit.filter(|n| *n > 1).unwrap_or(5);
        let choices = [(None, v.t("noLimit").into()), (Some(1), v.t("once").into()), (Some(many), v.words.with("times", &[&many.to_string()]))];
        segments(ui, &mut self.limit, &choices);
    }

    fn with_password(&mut self, ui: &mut Ui, v: &View, id: &str) {
        if switch_line(ui, v.t("password"), &mut self.with_password) {
            if v.config.password_required {
                self.with_password = true;
            }
            if self.password.is_empty() {
                self.password = send::password(v);
            }
        }
        if self.with_password {
            ui.add_space(8.0);
            let wrong = self.pressed && self.no_password();
            let (_, new) = Field::new((id, "password")).mono().most(200).wrong(wrong).beside(ui, &mut self.password, |ui| Button::new(v.t("newOne")).show(ui).clicked());
            if new {
                self.password = send::password(v);
            }
        }
    }
}

/// A line of fine words with an underlined question, as under "Available for".
pub fn question(ui: &mut Ui, words: &str) -> bool {
    ui.add_space(8.0);
    link(ui, words, FINE).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{me, painted, pressed};
    use crate::lang::Lang;
    use std::rc::Rc;

    #[test]
    fn names_however_they_are_typed() {
        assert_eq!(names(" a@x.nl, b@x.nl;c\n A@X.nl d@x.nl"), ["a@x.nl", "b@x.nl", "c", "d@x.nl"]);
        assert_eq!(names("Noor Bakker, c"), ["Noor Bakker", "c"]);
        assert!(names(" , ;").is_empty());
    }

    fn noor(id: &str, mail: &str) -> Colleague {
        Colleague { id: id.into(), name: "Noor Bakker".into(), mail: mail.into(), department: "Inkoop".into() }
    }

    fn with_directory(v: &View) -> View {
        let mut v = v.clone();
        v.me = Some(Rc::new(transflop_shared::api::Me { directory: true, ..me() }));
        v
    }

    fn searched(v: &View, text: &str, got: Result<Colleagues, No>) -> Form {
        let mut f = Form::new(v, Kind::Send);
        (f.who, f.names) = (WhoKind::Named, text.into());
        *f.finder.borrow_mut() = Finder { asked: text.into(), got: Some((text.into(), got)), ..Default::default() };
        f
    }

    #[test]
    fn someone_is_chosen_out_of_the_directory() {
        let two = Colleagues { people: vec![noor("a:1", "noor@x.nl"), noor("a:2", "noor2@x.nl")], more: true };
        let mut form = None;
        // Searched for but not chosen: it isn't sent to nobody, or to everybody of that name.
        pressed(420.0, &["noor2@x.nl · Inkoop"], |ui, v| {
            let v = with_directory(v);
            let f = form.get_or_insert_with(|| {
                let f = searched(&v, "noor", Ok(two.clone()));
                assert!(f.nameless(&v) && f.terms(&v).who == Who::Named(vec![]));
                f
            });
            f.who(ui, &v, "t");
        });
        let f = form.unwrap();
        assert!(f.chosen == [Whom::Known(noor("a:2", "noor2@x.nl"))] && f.names.is_empty());
        painted(Lang::Nl, 420.0, |ui, v| {
            let v = with_directory(v);
            assert!(!f.nameless(&v) && f.terms(&v).who == Who::Named(f.chosen.clone()));
            // Someone chosen isn't offered again; and who was typed before there was a directory stays.
            let mut again = searched(&v, "noor", Ok(two.clone()));
            again.chosen = vec!["noor.oud".into(), Whom::Known(noor("a:2", "noor2@x.nl"))];
            again.who(ui, &v, "t");
        });
        let said = |lang, wide, got: Result<Colleagues, No>| {
            painted(lang, wide, |ui, v| {
                let v = with_directory(v);
                let mut f = searched(&v, "noor", got.clone());
                f.chosen = vec!["noor.oud".into(), Whom::Known(Colleague { name: "Een heel lange naam van iemand ".repeat(5), ..noor("a:2", "noor2@x.nl") })];
                f.who(ui, &v, "t");
            })
        };
        for lang in Lang::ALL {
            let all = said(lang, 390.0, Ok(two.clone()));
            assert!(all.contains("noor.oud") && all.contains("noor@x.nl") && all.matches("Noor Bakker").count() == 1, "{all}");
        }
        assert!(said(Lang::Nl, 390.0, Ok(two.clone())).contains("Typ verder") && said(Lang::Nl, 390.0, Ok(Default::default())).contains("Niemand gevonden"));
        assert!(said(Lang::Nl, 390.0, Err(No::Why(transflop_shared::Why::NoDirectory))).contains("niet bereikbaar"));
    }

    #[test]
    fn typed_names_without_a_directory() {
        painted(Lang::Nl, 420.0, |ui, v| {
            let t = Terms { title: String::new(), message: String::new(), keep: 60, limit: None, who: Who::Named(vec!["a@x.nl".into(), Whom::Known(noor("a:1", "")), "Sam de Boer".into()]), password: None };
            let mut f = Form::of(v, Kind::Send, &t);
            assert_eq!((f.names.as_str(), f.chosen.len()), ("a@x.nl, Sam de Boer", 1));
            f.names += ", c";
            assert_eq!(f.named(v).iter().map(Whom::words).collect::<Vec<_>>(), ["Noor Bakker", "a@x.nl", "Sam de Boer", "c"]);
            f.who(ui, v, "t");
            assert_eq!(Form::of(&with_directory(v), Kind::Send, &t).chosen.len(), 3);
        });
    }
}
