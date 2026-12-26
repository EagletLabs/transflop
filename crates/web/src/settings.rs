//! "My settings": the fixed password for locked zips, when downloads are locked, the usual time, and the person's key.

use crate::app::{Screen, Shared, View};
use crate::net::{self, No};
use crate::theme::*;
use crate::widgets::*;
use transflop_shared::api::{LockDownloads, MySettings, ZIP_PASSWORD_LEAST, ZIP_PASSWORD_MOST};
use transflop_shared::Keep;
use egui::Ui;

struct State {
    chosen: MySettings,
    /// How many choices are on their way: only then the page knows better than the server.
    saving: u32,
    /// The fixed password is being typed.
    typing: bool,
    password: String,
    shown: bool,
    short: bool,
    /// The password or the key is on its way.
    busy: bool,
    replacing: bool,
}

pub struct Settings {
    state: Shared<State>,
}

/// A saved choice; when that fails the page goes back to what the server has.
async fn save(state: Shared<State>, v: View, new: MySettings) {
    let got = v.ask::<bool>("/api/settings", &new).await;
    state.borrow_mut().saving -= 1;
    match got {
        Ok(_) => v.toast(v.t("saved")),
        Err(no) => {
            if let Some(me) = &v.me {
                state.borrow_mut().chosen = me.settings.clone();
            }
            v.failed(no);
        }
    }
    v.me_again();
}

async fn zip_password(state: Shared<State>, v: View, new: Option<String>) {
    let got = v.ask::<bool>("/api/zip-password", &new).await;
    let mut s = state.borrow_mut();
    s.busy = false;
    match got {
        Ok(_) => {
            (s.typing, s.shown) = (false, false);
            s.password.clear();
            v.toast(v.t(if new.is_some() { "zipPasswordSaved" } else { "zipPasswordGone" }));
            v.me_again();
        }
        // (What was typed stays, to try again.)
        Err(no) => v.failed(no),
    }
}

async fn new_key(state: Shared<State>, v: View) {
    let got: Result<bool, No> = v.ask("/api/new-key", &()).await;
    state.borrow_mut().busy = false;
    match got {
        Ok(_) => v.toast(v.t("keyReplaced")),
        Err(no) => v.failed(no),
    }
    v.me_again();
}

impl Settings {
    pub fn new(v: &View) -> Settings {
        let chosen = v.me.as_ref().map(|m| m.settings.clone()).unwrap_or_default();
        let state = State { chosen, saving: 0, typing: false, password: String::new(), shown: false, short: false, busy: false, replacing: false };
        Settings { state: Shared::new(state.into()) }
    }

    fn line(ui: &mut Ui, first: bool, title: &str, more: &str, right: impl FnOnce(&mut Ui)) {
        if !first {
            part_line(ui);
        }
        pad(ui, 24.0, 20.0, |ui| {
            let words = |ui: &mut Ui| {
                strong(ui, title);
                fine(ui, more);
            };
            if narrow(ui) {
                words(ui);
                ui.add_space(20.0);
                right(ui);
            } else {
                let mut right = Some(right);
                columns(ui, 20.0, &[Col::Part(1.0), Col::Wide(340.0)], |ui, n| match right.take_if(|_| n == 1) {
                    Some(right) => right(ui),
                    None => words(ui),
                });
            }
        });
    }

    fn password(&self, ui: &mut Ui, v: &View, s: &mut State, set: bool) {
        if set && !s.typing {
            // (The server never says it: these dots stand for whatever it is.)
            let mut dots = "notarealone".to_string();
            let (_, pressed) = Field::new("zip password set").mono().secret(true).on(false).beside(ui, &mut dots, |ui| Button::new(v.t("change")).show(ui).clicked());
            if pressed {
                s.typing = true;
                ui.ctx().memory_mut(|m| m.request_focus(egui::Id::unique("zip password")));
            }
            return;
        }
        let least = ZIP_PASSWORD_LEAST.to_string();
        let hint = v.words.with("zipPasswordHint", &[&least]);
        let ok = !s.password.is_empty() && !s.busy;
        let field = Field::new("zip password").mono().hint(&hint).secret(!s.shown).most(ZIP_PASSWORD_MOST).wrong(s.short).on(!s.busy);
        let (r, pressed) = field.beside(ui, &mut s.password, |ui| Button::new(v.t("save")).blue().on(ok).show(ui).clicked());
        if r.changed() {
            s.short = false;
        }
        if !s.busy && !s.password.is_empty() && (pressed || entered(ui, &r)) {
            s.short = s.password.chars().count() < ZIP_PASSWORD_LEAST;
            if s.short {
                r.request_focus();
            } else {
                s.busy = true;
                net::spawn(zip_password(self.state.clone(), v.clone(), Some(s.password.clone())));
            }
        }
        if s.short {
            ui.add_space(6.0);
            text(ui, v.words.with("zipPasswordShort", &[&least]), font(FINE), pal().bad);
        }
        if set || !s.password.is_empty() {
            ui.add_space(8.0);
            row(ui, 16.0, |ui| {
                if !s.password.is_empty() && link(ui, if s.shown { v.t("hide") } else { v.t("show") }, FINE).clicked() {
                    s.shown = !s.shown;
                }
                if set && link(ui, v.t("cancel"), FINE).clicked() {
                    (s.typing, s.short, s.shown) = (false, false, false);
                    s.password.clear();
                }
                if set && link(ui, v.t("removeIt"), FINE).clicked() && !s.busy {
                    s.busy = true;
                    net::spawn(zip_password(self.state.clone(), v.clone(), None));
                }
            });
        }
    }
}

impl Screen for Settings {
    fn show(&mut self, ui: &mut Ui, v: &View) {
        let Some(me) = v.me.clone() else { return };
        let mut guard = self.state.borrow_mut();
        let s = &mut *guard;
        if s.saving == 0 {
            s.chosen = me.settings.clone();
        }
        headed(ui, v.t("mySettings"), &v.words.with("signedInAs", &[if me.email.is_empty() { &me.name } else { &me.email }]));
        ui.add_space(16.0);
        let before = s.chosen.clone();
        sheet(ui, |ui| {
            Self::line(ui, true, v.t("zipPassword"), v.t("zipPasswordMore"), |ui| self.password(ui, v, s, me.zip_password_set));
            Self::line(ui, false, v.t("lockDownloads"), v.t("lockDownloadsMore"), |ui| {
                let choices = [(LockDownloads::Never, v.t("lockNever").into()), (LockDownloads::Zips, v.t("lockZips").into()), (LockDownloads::Always, v.t("lockAlways").into())];
                segments(ui, &mut s.chosen.lock, &choices);
            });
            Self::line(ui, false, v.t("usualKeep"), v.t("usualKeepMore"), |ui| {
                let choices: Vec<(Keep, String)> = v.config.keeps.iter().map(|k| (*k, v.words.keep(*k))).collect();
                // (One that an admin took away counts as not chosen, as on the server.)
                let mut keep = s.chosen.keep.filter(|k| v.config.keeps.contains(k)).unwrap_or(v.config.usual_keep);
                if segments(ui, &mut keep, &choices) {
                    s.chosen.keep = Some(keep);
                }
            });
            if me.mail.is_some() {
                Self::line(ui, false, v.t("notices"), v.t("noticesMore"), |ui| {
                    let mut on = s.chosen.mail.unwrap_or(true);
                    if switch_line(ui, v.t("noticesOn"), &mut on) {
                        s.chosen.mail = Some(on);
                    }
                });
            }
            Self::line(ui, false, v.t("yourKey"), &v.words.with("yourKeyMore", &[&v.words.day(me.key_made)]), |ui| {
                if Button::new(v.t("replaceKey")).on(!s.busy).show(ui).clicked() {
                    s.replacing = true;
                }
            });
        });
        if s.chosen != before {
            s.saving += 1;
            net::spawn(save(self.state.clone(), v.clone(), s.chosen.clone()));
        }
        if s.replacing {
            let q = Question { title: v.t("replaceKeyTitle"), words: v.t("replaceKeyWarning"), yes: v.t("replaceKey"), no: v.t("cancel"), danger: false };
            if let Some(yes) = ask_first(ui.ctx(), "new key", &q) {
                s.replacing = false;
                if yes {
                    s.busy = true;
                    net::spawn(new_key(self.state.clone(), v.clone()));
                }
            }
        }
    }

    fn unsaved(&self) -> bool {
        !self.state.borrow().password.is_empty()
    }

    fn again(&mut self, v: &View) {
        v.me_again();
    }
}
