//! "Ask for files" (`Ask`), and the other side of it, where someone sends them (`Answer`).

use crate::app::{Route, Screen, Shared, View};
use crate::download::{card, name, through, Gate};
use crate::link::Ready;
use crate::net::{self, Picked};
use crate::terms::{Form, Kind, Label};
use crate::text::{ready, Done};
use crate::theme::*;
use crate::uploads::{Stage, Uploads};
use crate::widgets::*;
use transflop_shared::api::{Asked, Link, Terms, What};
use egui::Ui;

struct State {
    form: Form,
    more: crate::send::Ask,
    busy: bool,
    done: Option<Done>,
}

pub struct Ask {
    state: Shared<State>,
}

async fn create(state: Shared<State>, v: View, terms: Terms, password: Option<String>) {
    let got = v.ask::<Link>("/api/ask", &terms).await;
    let mut s = state.borrow_mut();
    s.busy = false;
    match got {
        Ok(link) => {
            s.done = Some(Done { link, terms, password });
            v.me_again();
        }
        Err(no) => v.failed(no),
    }
}

impl Ask {
    pub fn new(v: &View) -> Ask {
        Ask { state: Shared::new(State { form: Form::new(v, Kind::Ask), more: Default::default(), busy: false, done: None }.into()) }
    }
}

/// What was typed, or the words for when nothing was.
fn or(typed: &str, else_: &str) -> String {
    if typed.trim().is_empty() { else_.into() } else { typed.trim().into() }
}

impl Screen for Ask {
    fn show(&mut self, ui: &mut Ui, v: &View) {
        let mut guard = self.state.borrow_mut();
        let s = &mut *guard;
        if let Some(d) = &s.done {
            let until = v.words.when(d.link.expires);
            let facts = [(v.t("screens.openUntil"), until.as_str()), (v.t("screens.whoSends"), v.t("screens.whoAnyone")), (v.t("screens.whoReads"), v.t("screens.onlyYou"))];
            let title = name(&v.words, What::Request, &d.terms.title, &[]);
            let r = Ready { to: Route::Answer(d.link.id.clone()), title: &title, message: &d.terms.message, password: d.password.as_deref(), facts: &facts, invite: crate::mail::Invite { what: What::Request, terms: &d.terms, until: d.link.expires, has_password: d.password.is_some() } };
            if ready(ui, v, r, v.t("screens.newRequest")) {
                s.done = None;
                (s.form, s.more) = (Form::new(v, Kind::Ask), Default::default());
            }
            return;
        }
        let State { form, more, busy, .. } = &mut *s;
        let busy = *busy;
        let (name, message) = (or(&form.title, v.t("screens.pleaseSend")), or(&form.message, v.t("screens.messageHere")));
        let left = |ui: &mut Ui, high: f32| {
            let top = ui.cursor().min.y;
            headed(ui, v.t("screens.askTitle"), v.t("screens.askLead"));
            ui.add_space(16.0);
            sheet(ui, |ui| {
                sheet_head(ui, v.t("screens.theySee"), "", |_| {});
                let rest = high - (ui.cursor().min.y - top) - 20.0;
                pad(ui, 20.0, 0.0, |ui| picture(ui, &name, &message, v.t("send.chooseFiles"), rest));
                ui.add_space(20.0);
            });
        };
        let right = |ui: &mut Ui| {
            let l = Label { go: v.t("screens.createRequest"), on: !busy, hint: v.t("screens.inMine") };
            form.below = more.below();
            form.show(ui, v, l, |ui, keep, picked| crate::send::longer(ui, v, more, keep, picked, false))
        };
        if two_even(ui, left, right).1 {
            s.busy = true;
            net::spawn(create(self.state.clone(), v.clone(), s.form.terms(v), s.form.password().map(String::from)));
        }
    }

    fn unsaved(&self) -> bool {
        let s = self.state.borrow();
        s.done.is_none() && s.form.typed()
    }
}

/// The drop area as the other will see it. Nothing in it can be pressed: it is only a picture of it.
fn picture(ui: &mut Ui, name: &str, message: &str, button: &str, high: f32) {
    let ground = ui.painter().add(egui::Shape::Noop);
    let r = ui.scope(|ui| {
        pad(ui, 28.0, 28.0, |ui| {
            let high = ui.cursor().min.y + (high - 56.0).max(174.0);
            text(ui, name, house(26.0), pal().deep);
            lead(ui, message);
            ui.add_space(24.0);
            let words = ui.painter().layout_no_wrap(button.into(), bold(USUAL), pal().on_primary);
            let (rect, _) = ui.allocate_exact_size(egui::vec2(words.size().x + 34.0, 42.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, ROUND_SMALL, pal().sky);
            ui.painter().galley(rect.center() - words.size() / 2.0, words, pal().on_primary);
            ui.add_space((high - ui.cursor().min.y).max(0.0));
        });
    });
    let rect = r.response.rect;
    let edge = rounded(rect.shrink(1.0), ROUND as f32 - 1.0);
    let mut shapes = vec![egui::Shape::rect_filled(rect, ROUND, pal().pale)];
    shapes.extend(egui::Shape::dashed_line(&edge, egui::Stroke::new(2.0, pal().dashes), 6.0, 4.0));
    ui.painter().set(ground, egui::Shape::Vec(shapes));
}

struct Way {
    gate: Gate,
    asked: Option<(Asked, Uploads)>,
}

pub struct Answer {
    state: Shared<Way>,
}

async fn open(state: Shared<Way>, v: View) {
    if let Some(a) = through::<_, Asked>(&state, &v, "/api/asked", |s| &mut s.gate).await {
        let mut s = state.borrow_mut();
        let o = s.gate.now();
        s.asked = Some((a, Uploads::new(Some((o.id, o.password)))));
        v.repaint();
    }
}

impl Answer {
    pub fn new(v: &View, id: String) -> Answer {
        let state = Shared::new(Way { gate: Gate::new(id), asked: None }.into());
        net::spawn(open(state.clone(), v.clone()));
        Answer { state }
    }
}

impl Screen for Answer {
    fn show(&mut self, ui: &mut Ui, v: &View) {
        let mut guard = self.state.borrow_mut();
        let s = &mut *guard;
        let Some((a, uploads)) = &mut s.asked else {
            if s.gate.show(ui, v) {
                net::spawn(open(self.state.clone(), v.clone()));
            }
            return;
        };
        let stage = uploads.stage();
        if let Stage::Done(_) = stage {
            // (Not a list of what was sent: whoever has the link would see it.)
            if card(ui, v.t("screens.sentTitle"), &v.words.with("screens.sentMore", &[&a.from]), |ui| Button::new(v.t("screens.sendMore")).show(ui).clicked()) {
                let o = s.gate.now();
                *uploads = Uploads::new(Some((o.id, o.password)));
            }
            return;
        }
        let (name, message) = (or(&a.title, v.t("screens.pleaseSend")), or(&a.message, v.t("screens.dropHere")));
        middle(ui, 940.0, |ui| {
            let until = v.words.when(a.expires);
            rich(ui, &[(&a.from, bold(USUAL), pal().ink), (" ", font(USUAL), pal().ink), (&v.words.with("screens.asksYou", &[&until]), font(USUAL), pal().soft)]);
            ui.add_space(14.0);
            if matches!(stage, Stage::Empty) {
                return uploads.show(ui, v, &name, &message, 0.0);
            }
            title(ui, &name);
            lead(ui, &message);
            ui.add_space(20.0);
            uploads.show(ui, v, &name, &message, 0.0);
            ui.add_space(20.0);
            let ending = matches!(stage, Stage::Ending);
            middle(ui, 400.0, |ui| {
                if Button::new(v.t(if ending { "screens.sending" } else { "screens.sendNow" })).go().on(!ending && uploads.can_finish()).show(ui).clicked() {
                    uploads.finish(v, None);
                }
                ui.add_space(10.0);
                if ending {
                    progress(ui, uploads.part(), 10.0, Tone::Plain);
                    ui.add_space(10.0);
                }
                ui.vertical_centered(|ui| {
                    fine(ui, uploads.hint(v));
                    fine(ui, v.words.with("screens.onlyFor", &[&a.from]));
                    if ending {
                        ui.add_space(6.0);
                        if flat(ui, v.t("send.changeFirst")).clicked() {
                            uploads.not_yet();
                        }
                    }
                });
            });
        });
    }

    fn takes_files(&self) -> bool {
        self.state.borrow().asked.as_ref().is_some_and(|(_, u)| u.takes_files())
    }

    fn files(&mut self, v: &View, files: Vec<Picked>) {
        if let Some((_, u)) = &self.state.borrow().asked {
            u.add(v, files);
        }
    }

    fn unsaved(&self) -> bool {
        self.state.borrow().asked.as_ref().is_some_and(|(_, u)| u.unsaved())
    }

    fn again(&mut self, v: &View) {
        let s = self.state.borrow();
        if s.asked.is_none() && s.gate.stuck() {
            net::spawn(open(self.state.clone(), v.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::painted;
    use crate::lang::Lang;

    #[test]
    fn what_the_other_will_see_is_drawn_while_typing() {
        let said = |title: &str, message: &str| {
            painted(Lang::Nl, 390.0, |ui, v| {
                let mut a = Ask::new(v);
                (a.state.borrow_mut().form.title, a.state.borrow_mut().form.message) = (title.into(), message.into());
                a.show(ui, v);
            })
        };
        let empty = said("", " ");
        assert!(empty.contains("Stuur mij uw bestanden") && empty.contains("Hier komt uw bericht te staan."));
        let typed = said("Getekende formulieren", "Voor vrijdag graag.");
        assert_eq!((typed.matches("Getekende formulieren").count(), typed.matches("Voor vrijdag graag.").count()), (2, 2), "on the label and as they see it");
    }

    #[test]
    fn the_other_side() {
        let asked = |title: &str| Asked { title: title.into(), message: String::new(), from: "Noor Bakker".into(), expires: 0 };
        for wide in [360.0, 728.0, 1400.0] {
            let mut a = Answer { state: Shared::new(Way { gate: Gate::new("k7".into()), asked: None }.into()) };
            assert!(!a.takes_files() && !a.unsaved(), "not before it is open");
            a.state.borrow_mut().asked = Some((asked(""), Uploads::new(None)));
            assert!(a.takes_files());
            let said = painted(Lang::Nl, wide, |ui, v| a.show(ui, v));
            assert!(said.contains("Noor Bakker") && said.contains("vraagt u om bestanden") && said.contains("Stuur mij uw bestanden") && !said.contains("Versturen\n"));
            a.state.borrow_mut().asked = Some((asked("Formulieren"), crate::uploads::tests::busy()));
            let said = painted(Lang::Nl, wide, |ui, v| a.show(ui, v));
            assert!(said.contains("Formulieren") && said.contains("Alleen Noor Bakker kan ze openen") && said.contains("Versturen"));
            a.state.borrow_mut().asked = Some((asked("Formulieren"), crate::uploads::tests::finished()));
            let said = painted(Lang::Nl, wide, |ui, v| a.show(ui, v));
            assert!(said.contains("Verstuurd") && said.contains("Noor Bakker kan uw bestanden nu openen") && !said.contains("IMG_2041.jpg"), "no list of what was sent");
        }
    }
}
