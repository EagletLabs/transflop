//! "Send text": something to read once (`Text`), and the other side of its link (`Reading`, which `download.rs` shows).

use crate::app::{Route, Screen, Shared, View};
use crate::download::name;
use crate::link::{self, Ready};
use crate::net::{self, No};
use crate::terms::{Form, Kind, Label};
use crate::theme::*;
use crate::widgets::*;
use transflop_shared::api::{Link, NewText, Opened, Terms, What, Who, MOST_TEXT};
use transflop_shared::Why;
use egui::{Id, Ui};

/// A link that was just made, for a text or a request, with what was decided about it.
pub struct Done {
    pub link: Link,
    pub terms: Terms,
    /// As it is on the label: the server never says it.
    pub password: Option<String>,
}

/// Who can open it, in a few words.
pub fn who(v: &View, who: &Who) -> String {
    match who {
        Who::Anyone => v.t("screens.whoAnyone").into(),
        Who::SignedIn => v.t("screens.whoSignedIn").into(),
        Who::Named(all) => all.iter().map(|n| n.words()).collect::<Vec<_>>().join(", "),
    }
}

struct State {
    form: Form,
    more: crate::send::Ask,
    text: String,
    busy: bool,
    done: Option<Done>,
}

pub struct Text {
    state: Shared<State>,
}

async fn create(state: Shared<State>, v: View, new: NewText, password: Option<String>) {
    let got = v.ask::<Link>("/api/text", &new).await;
    let mut s = state.borrow_mut();
    s.busy = false;
    match got {
        Ok(link) => {
            // (It is read once, so it doesn't stay behind here either.)
            s.text.clear();
            s.done = Some(Done { link, terms: new.terms, password });
            v.me_again();
        }
        Err(no) => v.failed(no),
    }
}

impl Text {
    pub fn new(v: &View) -> Text {
        Text { state: Shared::new(State { form: Form::new(v, Kind::Text), more: Default::default(), text: String::new(), busy: false, done: None }.into()) }
    }
}

/// The page with the link that is ready. `again`: the words on the button for another one, which gives true.
pub fn ready(ui: &mut Ui, v: &View, r: Ready, again: &str) -> bool {
    middle(ui, 940.0, |ui| {
        headed(ui, v.t("screens.readyTitle"), v.t("screens.readyLead"));
        ui.add_space(18.0);
        let mut new = false;
        link::show(ui, v, &r, |ui| {
            new = Button::new(again).small().show(ui).clicked();
            if Button::new(v.t("tabMine")).small().show(ui).clicked() {
                v.go(Route::Mine);
            }
        });
        new
    })
}

impl Screen for Text {
    fn show(&mut self, ui: &mut Ui, v: &View) {
        let mut guard = self.state.borrow_mut();
        let s = &mut *guard;
        if let Some(d) = &s.done {
            let (until, who) = (v.words.when(d.link.expires), who(v, &d.terms.who));
            let facts = [(v.t("screens.untilFact"), until.as_str()), (v.t("screens.readFact"), v.t("once")), (v.t("whoCanOpen"), &who)];
            let title = name(&v.words, What::Text, &d.terms.title, &[]);
            let r = Ready { to: Route::Link(d.link.id.clone()), title: &title, message: &d.terms.message, password: d.password.as_deref(), facts: &facts, invite: crate::mail::Invite { what: What::Text, terms: &d.terms, until: d.link.expires, has_password: d.password.is_some() } };
            if ready(ui, v, r, v.t("screens.newText")) {
                s.done = None;
                (s.form, s.more) = (Form::new(v, Kind::Text), Default::default());
            }
            return;
        }
        let State { form, more, text, busy, .. } = &mut *s;
        // (The button is drawn after the text, on every width.)
        let written = std::cell::Cell::new(false);
        let left = |ui: &mut Ui, high: f32| {
            let top = ui.cursor().min.y;
            headed(ui, v.t("screens.textTitle"), v.t("screens.textLead"));
            ui.add_space(16.0);
            let rest = high - (ui.cursor().min.y - top);
            sheet(ui, |ui| area(ui, "text to send", text, v.t("screens.textHint"), rest.max(270.0), MOST_TEXT));
            written.set(!text.trim().is_empty());
        };
        let right = |ui: &mut Ui| {
            let l = Label { go: v.t("send.createLink"), on: written.get() && !*busy, hint: v.t(if written.get() { "screens.textOnce" } else { "screens.textFirst" }) };
            form.below = more.below();
            form.show(ui, v, l, |ui, keep, picked| crate::send::longer(ui, v, more, keep, picked, false))
        };
        if two_even(ui, left, right).1 {
            s.busy = true;
            let (terms, password) = (s.form.terms(v), s.form.password().map(String::from));
            net::spawn(create(self.state.clone(), v.clone(), NewText { terms, text: s.text.clone() }, password));
        }
    }

    fn unsaved(&self) -> bool {
        let s = self.state.borrow();
        s.done.is_none() && (!s.text.is_empty() || s.form.typed())
    }
}

/// Reading a text. Asking for it deletes it, so that is said first and it only happens with the button.
#[derive(Default)]
pub struct Reading {
    busy: bool,
    text: Option<String>,
    no: Option<No>,
    copied: bool,
}

impl Reading {
    pub fn heard(&mut self, got: Result<String, No>) {
        self.busy = false;
        match got {
            Ok(text) => (self.text, self.no) = (Some(text), None),
            Err(no) => self.no = Some(no),
        }
    }

    /// It is nowhere but on this page.
    pub fn unsaved(&self) -> bool {
        self.busy || self.text.is_some() && !self.copied
    }

    /// True: get the text.
    pub fn show(&mut self, ui: &mut Ui, v: &View, o: &Opened) -> bool {
        let mut read = false;
        label(ui, |ui| {
            label_head(ui, |ui| {
                label_words(ui, &name(&v.words, o.what, &o.title, &[]), &o.message);
                if !o.from.is_empty() {
                    ui.add_space(8.0);
                    text(ui, v.words.with("screens.from", &[&o.from]), bold(FINE), WHITE);
                }
            });
            pad(ui, 24.0, 22.0, |ui| {
                if let Some(whole) = &self.text {
                    notice(ui, Tone::Warn, |ui| usual(ui, v.t("screens.textGone")), |ui| {
                        if Button::new(v.t("screens.copyText")).small().show(ui).clicked() {
                            v.copy(whole.as_str());
                            self.copied = true;
                        }
                    });
                    ui.add_space(16.0);
                    // (A field nothing can be typed in: what is in it can be selected. Every letter as wide, as it is
                    // often a password.)
                    let mut shown = whole.as_str();
                    let wide = ui.available_width();
                    let field = egui::TextEdit::multiline(&mut shown).id(Id::unique("text to read")).font(mono(USUAL)).text_color(pal().ink).desired_width(wide).desired_rows(3);
                    ui.add(field.frame(egui::Frame::new().fill(pal().ground).stroke(egui::Stroke::new(1.0, pal().line)).corner_radius(ROUND_SMALL).inner_margin(14)));
                    return;
                }
                if matches!(self.no, Some(No::Why(Why::Gone | Why::Busy))) {
                    strong(ui, v.t("screens.textReadTitle"));
                    usual(ui, v.t("screens.textReadMore"));
                    return;
                }
                strong(ui, v.t("screens.showTitle"));
                usual(ui, v.t("screens.showMore"));
                if o.mine {
                    ui.add_space(10.0);
                    notice(ui, Tone::Warn, |ui| usual(ui, v.t("screens.showOwn")), |_| {});
                }
                ui.add_space(16.0);
                row(ui, 14.0, |ui| {
                    read = Button::new(v.t("screens.showText")).blue().on(!self.busy).show(ui).clicked();
                });
                ui.add_space(12.0);
                fine(ui, v.words.with("screens.availableUntil", &[&v.words.when(o.expires)]));
                if let Some(no) = self.no {
                    ui.add_space(12.0);
                    // (Not "this page keeps trying": it doesn't, as this can be done once.)
                    wrong(ui, if no == No::Unreachable { v.t("screens.textFailed") } else { v.said(no) });
                }
            });
        });
        if read {
            (self.busy, self.no) = (true, None);
        }
        read
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::painted;
    use crate::lang::Lang;

    #[test]
    fn reading_says_first_what_it_does() {
        let mut o = Opened { what: What::Text, title: String::new(), message: String::new(), from: "Noor Bakker".into(), expires: 0, limit: Some(1), files: vec![], mine: false };
        for wide in [360.0, 728.0, 1400.0] {
            let mut r = Reading::default();
            o.mine = false;
            let said = |r: &mut Reading, o: &Opened| {
                painted(Lang::Nl, wide, |ui, v| {
                    r.show(ui, v, o);
                })
            };
            let before = said(&mut r, &o);
            assert!(before.contains("Notitie") && before.contains("één keer lezen") && before.contains("Notitie tonen") && !before.contains("zelf verstuurd"));
            o.mine = true;
            assert!(said(&mut r, &o).contains("U hebt deze notitie zelf verstuurd."));
            r.heard(Err(No::Unreachable));
            assert!(said(&mut r, &o).contains("Notitie tonen") && !r.unsaved(), "it can be tried again");
            r.heard(Err(No::Why(Why::Gone)));
            let gone = said(&mut r, &o);
            assert!(gone.contains("al gelezen") && !gone.contains("Notitie tonen"));
            r.heard(Ok(format!("wachtwoord: {}", "x".repeat(300))));
            assert!(said(&mut r, &o).contains("wachtwoord: xxx") && r.unsaved());
            r.copied = true;
            assert!(!r.unsaved());
        }
    }

    #[test]
    fn the_link_of_a_text() {
        for wide in [360.0, 1400.0] {
            let said = painted(Lang::Nl, wide, |ui, v| {
                let terms = Terms { password: None, ..Form::new(v, Kind::Text).terms(v) };
                let done = Done { link: Link { id: "k7fmx2qh".into(), expires: 0 }, terms, password: Some("anker-tulp".into()) };
                let mut t = Text::new(v);
                assert!(!t.unsaved());
                t.state.borrow_mut().done = Some(done);
                t.show(ui, v);
            });
            assert!(said.contains("Uw link is klaar") && said.contains("transfer.example.nl/k7fmx2qh") && said.contains("anker-tulp"));
        }
    }
}
