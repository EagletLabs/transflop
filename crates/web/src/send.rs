//! "Send files": the drop area, the files, and the label with the settings; and then the link, with what can still be
//! done with it. The files themselves are `uploads.rs`, the link is `link.rs`.

use crate::app::{Route, Screen, Shared, View};
use crate::lang::Lang;
use crate::link::{self, Ready};
use crate::net::{self, No, Picked};
use crate::terms::{by_approval, Below, question, times, Form, Kind, Label};
use crate::theme::*;
use crate::uploads::{Stage, Uploads};
use crate::widgets::*;
use transflop_shared::api::{Id, Link, Longer, Mine, MyTransfer, Who, Wish};
use transflop_shared::Keep;
use egui::{Frame, Margin, Stroke, Ui};

const DUTCH: &str = include_str!("../lang/send/words-nl.txt");
const ENGLISH: &str = include_str!("../lang/send/words-en.txt");
/// The number at the end of a password, from and to: always four digits.
const NUMBERS: (u32, u32) = (1000, 10000);

/// A new password for on a label, to be read out loud: three words and a number, in the language of the page. Empty
/// when this browser can't make one safely; then the person has to type one.
pub fn password(v: &View) -> String {
    let words = if v.words.lang() == Lang::Nl { DUTCH } else { ENGLISH };
    made(words, &net::random(256).unwrap_or_default()).unwrap_or_default()
}

fn made(words: &str, chance: &[u8]) -> Option<String> {
    let words: Vec<&str> = words.split_whitespace().collect();
    let mut chance = chance.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b));
    // (The last few numbers there are would make the first words a little more likely: those aren't used.)
    let mut pick = |n: u32| chance.find(|c| *c < u32::MAX - u32::MAX % n).map(|c| c % n);
    let mut parts = Vec::new();
    for _ in 0..3 {
        parts.push(words[pick(words.len() as u32)? as usize].to_string());
    }
    parts.push((NUMBERS.0 + pick(NUMBERS.1 - NUMBERS.0)?).to_string());
    Some(parts.join("-"))
}

/// Taking more time, or asking an admin for it.
#[derive(Default)]
pub struct Ask {
    open: bool,
    keep: Keep,
    reason: String,
    /// It was pressed. (Before there is a link it is asked as soon as there is one.)
    asked: bool,
    /// The server has it.
    there: bool,
}

pub struct Send {
    recovery: Option<crate::mine::Mine>,
    form: Form,
    uploads: Uploads,
    ask: Shared<Ask>,
    /// This transfer as the server has it now. Some(None): it isn't there any more.
    news: Shared<Option<Option<MyTransfer>>>,
    /// Which link was seen already.
    seen: Option<String>,
    /// Files that were dropped beside a finished transfer.
    dropped: Vec<Picked>,
    stopping: bool,
    stopped: Shared<bool>,
}

/// Asks how it is with a transfer: whether it was opened, and until when it is there.
async fn learn(v: View, news: Shared<Option<Option<MyTransfer>>>, id: String) {
    if let Ok(mine) = v.ask::<Mine>("/api/mine", &()).await {
        *news.borrow_mut() = Some(mine.transfers.into_iter().find(|t| t.id == id));
        v.repaint();
    }
}

pub(super) async fn ask_longer(v: View, ask: Shared<Ask>, id: String) {
    let what = {
        let a = ask.borrow();
        Longer { id, keep: a.keep, reason: a.reason.trim().into() }
    };
    let got = v.ask::<bool>("/api/longer", &what).await;
    let mut a = ask.borrow_mut();
    match got {
        Ok(_) => {
            (a.there, a.open) = (true, false);
            v.toast(v.t("send.askedAdmins"));
        }
        Err(no) => {
            (a.asked, a.there, a.open) = (false, false, true);
            v.failed(no);
        }
    }
    v.repaint();
}

async fn stop(v: View, stopped: Shared<bool>, id: String) {
    match v.ask::<bool>("/api/stop", &Id { id }).await {
        Ok(_) | Err(No::Why(transflop_shared::Why::Gone)) => {
            *stopped.borrow_mut() = true;
            v.toast(v.t("send.stopped"));
            v.me_again();
        }
        Err(no) => v.failed(no),
    }
}

impl Ask {
    /// What the row of times above it has to know.
    pub fn below(&self) -> Below {
        match (self.asked || self.open, self.keep) {
            (false, _) => Below::Shut,
            (true, 0) => Below::Open,
            (true, _) => Below::Wished,
        }
    }

    /// Nothing more is wished than what is chosen above.
    fn drop(&mut self) {
        (self.asked, self.open, self.keep) = (false, false, 0);
    }
}

/// How long, why, and the button. `free`: the times nobody has to approve; one of those counts at once, in `now`. The
/// others are only wished (`a.keep`). True: the button to ask an admin was pressed.
fn ask_box(ui: &mut Ui, v: &View, a: &mut Ask, now: &mut Keep, free: &[Keep], asks: &[Keep]) -> bool {
    if !asks.contains(&a.keep) {
        // (Where there is nothing else to choose, the first is chosen already.)
        a.keep = if free.is_empty() { asks.first().copied().unwrap_or(0) } else { 0 };
    }
    let wide = ui.available_width();
    let mut pressed = false;
    Frame::new().fill(pal().ground).stroke(Stroke::new(1.0, pal().line)).corner_radius(ROUND_SMALL).inner_margin(Margin::same(12)).show(ui, |ui| {
        ui.set_width(wide - 26.0);
        let mut chosen = if a.keep == 0 { *now } else { a.keep };
        if by_approval(ui, v, &mut chosen, free, asks) {
            if free.contains(&chosen) {
                (*now, a.keep) = (chosen, 0);
            } else {
                a.keep = chosen;
            }
            ui.ctx().request_repaint();
        }
        ui.add_space(8.0);
        if a.keep == 0 {
            if flat(ui, v.t("close")).clicked() {
                a.open = false;
            }
            return;
        }
        Field::new("why longer").hint(v.t("send.whyLonger")).show(ui, &mut a.reason);
        ui.add_space(8.0);
        row(ui, 6.0, |ui| {
            pressed = Button::new(v.t("send.askAdmin")).small().show(ui).clicked();
            if flat(ui, v.t("cancel")).clicked() {
                a.drop();
            }
        });
    });
    pressed
}

/// Under "Available for", before there is a link. `picked`: a time was just chosen there, and that takes the place of
/// what was chosen here. `can_ask`: also the times an admin has to approve.
pub fn longer(ui: &mut Ui, v: &View, a: &mut Ask, now: &mut Keep, picked: bool, can_ask: bool) {
    let (row, free) = times(v);
    let asks: &[Keep] = if can_ask { &v.config.longer } else { &[] };
    let Some(longest) = row.iter().max().filter(|_| !free.is_empty() || !asks.is_empty()) else { return };
    if picked {
        a.drop();
    }
    if a.asked {
        ui.add_space(8.0);
        rich(ui, &[(&v.words.with("send.asksFor", &[&v.words.keep(a.keep)]), bold(FINE), pal().ink), (" ", font(FINE), pal().soft), (&v.words.with("send.untilThen", &[&v.words.keep(*now)]), font(FINE), pal().soft)]);
        if link(ui, v.t("send.askNot"), FINE).clicked() {
            a.drop();
        }
    } else if a.open {
        ui.add_space(10.0);
        if ask_box(ui, v, a, now, &free, asks) {
            (a.open, a.asked) = (false, true);
        }
    } else if question(ui, &v.words.with("send.needLonger", &[&v.words.keep(*longest)])) {
        (a.open, a.keep) = (true, 0);
    }
}

/// The same sharing choices apply when publishing a draft after a reload.
pub(super) fn sharing(ui: &mut Ui, v: &View, form: &mut Form, ask: &mut Ask, label: Label) -> bool {
    form.below = ask.below();
    let go = form.show(ui, v, label, |ui, keep, picked| longer(ui, v, ask, keep, picked, v.me.is_some()));
    if go && ask.below() == Below::Wished {
        // A time chosen in the box without its button still counts as a request.
        (ask.open, ask.asked) = (false, true);
    }
    go
}

/// The dashed box with its two buttons; `ask.rs` has it too, for who answers a request.
/// `high`: at least so high.
pub fn drop_box(ui: &mut Ui, v: &View, title: &str, lead: &str, high: f32) {
    let small = phone(ui);
    let high = if small { 0.0 } else { high.max(if narrow(ui) { 340.0 } else { 474.0 }) };
    let words = |ui: &mut Ui| {
        let size = if small { 26.0 } else { 30.0 };
        ui.add(egui::Label::new(egui::RichText::new(title).font(house(size)).color(pal().deep).line_height(Some((size * 1.17).round()))).wrap());
        ui.add_space(8.0);
        text(ui, lead, font(USUAL), pal().soft);
    };
    let body = |ui: &mut Ui| {
        // (On a phone there are no folders to choose, and nothing to drop or paste.)
        if small {
            words(ui);
            ui.add_space(20.0);
            let files = Button::new(v.t("send.chooseFiles")).blue().full().show(ui).clicked();
            if files {
                net::pick();
            }
            return files;
        }
        ui.vertical_centered(|ui| {
            upload_mark(ui);
            ui.add_space(20.0);
        });
        middle(ui, 560.0, |ui| ui.vertical_centered(words));
        ui.add_space(24.0);
        row_middle(ui, 10.0, |ui| {
            let files = Button::new(v.t("send.chooseFiles")).blue().show(ui).clicked();
            let folder = Button::new(v.t("send.chooseFolder")).show(ui).clicked();
            if folder {
                net::pick_folder();
            } else if files {
                net::pick();
            }
            files || folder
        })
    };
    let foot = |ui: &mut Ui| {
        row_middle(ui, 5.0, |ui| {
            fine(ui, v.t("send.orDrop"));
            key_cap(ui, if ui.ctx().os().is_mac() { "Cmd" } else { "Ctrl" });
            key_cap(ui, "V");
        });
    };
    let (r, pressed) = drop_area(ui, high, v.hovering().then(|| v.t("send.release")), body, foot);
    if r.clicked() && !pressed {
        net::pick();
    }
}

impl Send {
    pub fn new(v: &View) -> Send {
        Send {
            recovery: None,
            form: Form::new(v, Kind::Send),
            uploads: Uploads::new(None),
            ask: Shared::default(),
            news: Shared::default(),
            seen: None,
            dropped: Vec::new(),
            stopping: false,
            stopped: Shared::default(),
        }
    }

    /// Choosing, and waiting for the last bytes.
    fn sending(&mut self, ui: &mut Ui, v: &View, ending: bool) {
        let Send { form, uploads, ask, .. } = self;
        let left = |ui: &mut Ui, high: f32| uploads.show(ui, v, v.t("send.dropHere"), v.t("send.dropHereMore"), high);
        let right = |ui: &mut Ui| {
            if uploads.is_adding() {
                return adding(ui, v, form, uploads, ending);
            }
            if ending {
                return waiting(ui, v, form, uploads);
            }
            let hint = uploads.hint(v);
            let l = Label { go: v.t("send.createLink"), on: uploads.can_finish(), hint: &hint };
            if sharing(ui, v, form, &mut ask.borrow_mut(), l) {
                uploads.finish(v, Some(form.terms(v)));
            }
        };
        two_even(ui, left, right);
    }

    fn done(&mut self, ui: &mut Ui, v: &View, l: &Link) {
        if v.me.is_some() && self.seen.as_ref() != Some(&l.id) {
            self.seen = Some(l.id.clone());
            net::spawn(learn(v.clone(), self.news.clone(), l.id.clone()));
        }
        {
            let mut a = self.ask.borrow_mut();
            if a.asked && !a.there {
                // (Asked while there was no link yet; or just now.)
                a.there = true;
                net::spawn(ask_longer(v.clone(), self.ask.clone(), l.id.clone()));
            }
        }
        let news = self.news.borrow().clone();
        if matches!(news, Some(None)) {
            headed(ui, v.t("send.noLonger"), v.t("send.noLongerMore"));
            ui.add_space(18.0);
            if Button::new(v.t("send.new")).blue().show(ui).clicked() {
                *self = Send::new(v);
            }
            return;
        }
        let news = news.flatten();
        headed(ui, v.t("send.ready"), v.t(if v.me.is_some() { "send.readyMore" } else { "anonymousReady" }));
        ui.add_space(18.0);
        if !self.dropped.is_empty() && self.what_with_these(ui, v) {
            return;
        }

        let (rows, size) = self.uploads.count();
        let items = if rows == 1 { v.t("send.item").to_string() } else { v.words.with("send.items", &[&rows.to_string()]) };
        let t = self.form.terms(v);
        let message = if t.message.is_empty() { format!("{items}, {}", v.words.size(size)) } else { t.message.clone() };
        let until = v.words.when(news.as_ref().map_or(l.expires, |n| n.expires));
        let often = match t.limit {
            None => v.t("noLimit").into(),
            Some(1) => v.t("once").into(),
            Some(n) => v.words.with("times", &[&n.to_string()]),
        };
        let who = match &t.who {
            Who::Anyone => v.t("send.anyone").into(),
            Who::SignedIn => v.t("send.colleagues").into(),
            Who::Named(names) => names.iter().map(|n| n.words()).collect::<Vec<_>>().join(", "),
        };
        let opened = news.as_ref().and_then(|n| n.opened).map_or(v.t("send.notYet").into(), |at| v.words.when(at));
        let facts = [(v.t("send.until"), until.as_str()), (v.t("downloads"), &often), (v.t("whoCanOpen"), &who), (v.t("send.opened"), &opened)];
        let ready = Ready { to: Route::Link(l.id.clone()), title: if t.title.is_empty() { &items } else { &t.title }, message: &message, password: self.form.password(), facts: if v.me.is_some() { &facts } else { &facts[..3] }, invite: crate::mail::Invite { what: transflop_shared::api::What::Files, terms: &t, until: news.as_ref().map_or(l.expires, |n| n.expires), has_password: self.form.password().is_some() } };

        let beside = |ui: &mut Ui| {
            ui.add_space(16.0);
            if crate::widgets::link(ui, v.t("send.asRecipient"), USUAL).clicked() {
                v.go(Route::Link(l.id.clone()));
            }
        };
        let wish = news.as_ref().and_then(|n| n.wish);
        let mut again = false;
        let Send { uploads, ask, stopping, .. } = self;
        let under = |ui: &mut Ui| {
            part(ui, if phone(ui) { 20.0 } else { 28.0 }, 16.0, |ui| {
                if v.me.is_none() {
                    again = Button::new(v.t("send.new")).small().show(ui).clicked();
                    return;
                }
                let mut a = ask.borrow_mut();
                if let Some((keep, how)) = wish.or(a.there.then_some((a.keep, Wish::Waiting))) {
                    let keep = v.words.keep(keep);
                    let said = match how {
                        Wish::Waiting => v.words.with("send.wishWaiting", &[&keep]),
                        Wish::Allowed => v.words.with("send.wishAllowed", &[&keep]),
                        Wish::Refused => v.words.with("send.wishRefused", &[&keep]),
                    };
                    fine(ui, said);
                    ui.add_space(12.0);
                }
                if a.open {
                    if ask_box(ui, v, &mut a, &mut 0, &[], &v.config.longer) {
                        (a.asked, a.there) = (true, false);
                    }
                    ui.add_space(12.0);
                }
                let left = |ui: &mut Ui| {
                    row(ui, 10.0, |ui| {
                        if !v.config.longer.is_empty() && !a.there && Button::new(v.t("send.longer")).small().show(ui).clicked() {
                            a.open = !a.open;
                        }
                        if Button::new(v.t("send.addFiles")).small().show(ui).clicked() {
                            uploads.more();
                            net::pick();
                        }
                        if Button::new(v.t("send.stop")).small().danger().show(ui).clicked() {
                            *stopping = true;
                        }
                    });
                };
                sides(ui, 380.0, left, |ui| again = Button::new(v.t("send.new")).small().show(ui).clicked());
            });
        };
        link::show_with(ui, v, &ready, beside, under);

        if self.stopping {
            let name = ready.title;
            let q = Question { title: v.t("send.stopTitle"), words: &v.words.with("send.stopWarning", &[name]), yes: v.t("send.stop"), no: v.t("cancel"), danger: true };
            if let Some(yes) = ask_first(ui.ctx(), "stop sharing", &q) {
                self.stopping = false;
                if yes {
                    net::spawn(stop(v.clone(), self.stopped.clone(), l.id.clone()));
                }
            }
        }
        if again || std::mem::take(&mut *self.stopped.borrow_mut()) {
            *self = Send::new(v);
        }
    }

    /// Files were dropped while the link is in view: they can go with it, or make a new one. True: something was chosen.
    fn what_with_these(&mut self, ui: &mut Ui, v: &View) -> bool {
        let n = self.dropped.len();
        let said = if n == 1 { v.t("send.oneDropped").to_string() } else { v.words.with("send.dropped", &[&n.to_string()]) };
        let pressed = |ui: &mut Ui| {
            let add = v.me.is_some() && Button::new(v.t("send.toThis")).small().show(ui).clicked();
            let new = Button::new(v.t("send.new")).small().show(ui).clicked();
            let away = cross(ui, v.t("cancel")).clicked();
            (add, new, away)
        };
        let (add, new, away) = notice(ui, Tone::Plain, |ui| usual(ui, said), pressed).1;
        ui.add_space(20.0);
        if !(add || new || away) {
            return false;
        }
        let files = std::mem::take(&mut self.dropped);
        if new {
            *self = Send::new(v);
        }
        if add {
            self.uploads.more();
        }
        if add || new {
            self.uploads.add(v, files);
        }
        true
    }
}

/// The label while it waits for the last bytes: the settings stand, unless the person goes back to them.
fn waiting(ui: &mut Ui, v: &View, form: &Form, uploads: &Uploads) {
    label(ui, |ui| {
        let name = if form.title.trim().is_empty() { v.t("tabSend") } else { form.title.trim() };
        label_head(ui, |ui| label_words(ui, name, form.message.trim()));
        pad(ui, 22.0, 20.0, |ui| {
            strong(ui, v.t("send.comes"));
            ui.add_space(4.0);
            fine(ui, uploads.hint(v));
            ui.add_space(12.0);
            progress(ui, uploads.part(), 10.0, Tone::Plain);
            ui.add_space(12.0);
            fine(ui, v.t("send.comesMore"));
        });
        perforation(ui);
        pad(ui, 22.0, 20.0, |ui| {
            if Button::new(v.t("send.changeFirst")).full().show(ui).clicked() {
                uploads.not_yet();
            }
        });
    });
}

/// The label while files are added to a link that is there already.
fn adding(ui: &mut Ui, v: &View, form: &Form, uploads: &Uploads, ending: bool) {
    label(ui, |ui| {
        let name = if form.title.trim().is_empty() { v.t("tabSend") } else { form.title.trim() };
        label_head(ui, |ui| label_words(ui, name, form.message.trim()));
        pad(ui, 22.0, 20.0, |ui| {
            strong(ui, v.t("send.adding"));
            ui.add_space(4.0);
            fine(ui, v.t("send.addingMore"));
            if ending {
                ui.add_space(12.0);
                progress(ui, uploads.part(), 10.0, Tone::Plain);
            }
        });
        perforation(ui);
        pad(ui, 22.0, 20.0, |ui| {
            if Button::new(v.t("send.addThese")).go().on(uploads.can_finish() && !ending).show(ui).clicked() {
                uploads.finish(v, None);
            }
            ui.add_space(10.0);
            ui.vertical_centered(|ui| fine(ui, uploads.hint(v)));
            ui.add_space(10.0);
            if Button::new(v.t("send.backToLink")).full().show(ui).clicked() {
                uploads.no_more();
            }
        });
    });
}

impl Screen for Send {
    fn show(&mut self, ui: &mut Ui, v: &View) {
        if v.me.is_none() {
            self.recovery = None;
        }
        if let Some(mine) = self.recovery.as_ref().filter(|m| !v.session_ended && m.reviewing()) {
            return mine.review_on_send(ui, v);
        }
        match self.uploads.stage() {
            Stage::Done(l) => middle(ui, 940.0, |ui| {
                ui.add_space(if phone(ui) { 0.0 } else { 26.0 });
                self.done(ui, v, &l);
            }),
            stage => {
                if v.me.is_none() {
                    fine(ui, v.t("anonymousHint"));
                    ui.add_space(12.0);
                }
                self.sending(ui, v, matches!(stage, Stage::Ending));
                if v.me.is_some() && !v.session_ended {
                    let mine = self.recovery.get_or_insert_with(|| crate::mine::Mine::new(v));
                    mine.drafts_on_send(ui, v, self.uploads.draft_id().as_deref());
                }
            }
        }
    }

    fn takes_files(&self) -> bool {
        !self.recovery.as_ref().is_some_and(|m| m.reviewing())
            && (self.uploads.takes_files() || matches!(self.uploads.stage(), Stage::Done(_)))
    }

    fn files(&mut self, v: &View, files: Vec<Picked>) {
        if self.uploads.takes_files() {
            self.uploads.add(v, files);
        } else {
            self.dropped.extend(files);
        }
    }

    fn draft_id(&self) -> Option<String> {
        self.uploads.draft_id()
    }

    fn unsaved(&self) -> bool {
        self.recovery.as_ref().is_some_and(Screen::unsaved)
            || self.uploads.unsaved()
            || !self.dropped.is_empty()
            || !matches!(self.uploads.stage(), Stage::Done(_)) && !self.uploads.is_adding() && self.form.typed()
    }

    fn again(&mut self, v: &View) {
        if v.me.is_none() { return }
        if let Stage::Done(l) = self.uploads.stage() {
            net::spawn(learn(v.clone(), self.news.clone(), l.id));
        } else if let Some(mine) = &mut self.recovery {
            mine.again(v);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::app::tests::drawn;
    use crate::uploads::tests::{busy, finished};
    use transflop_shared::api::{Terms, What};

    pub fn sending(v: &View, uploads: Uploads) -> Send {
        Send { uploads, ..Send::new(v) }
    }

    #[test]
    fn recover_from_the_upload_page() {
        use crate::app::tests::{painted, pressed};
        use crate::lang::{Lang, Words};
        use transflop_shared::api::{FileShown, UploadDraft};

        let draft = |name: &str, delete_at| UploadDraft {
            id: name.into(), arrived: 42, delete_at,
            files: vec![FileShown {
                key: name.into(), name: name.into(), path: String::new(), size: 42,
                kind: String::new(), comment: String::new(), downloads: 0, last_download: None,
            }],
        };
        let live = draft("backup.zip", net::now() + 6 * 3600);
        let expired = draft("old.zip", net::now());
        let make = |v: &View, drafts| Send { recovery: Some(crate::mine::Mine::with_drafts(drafts)), ..Send::new(v) };
        for lang in Lang::ALL {
            let w = Words::new(lang);
            for wide in [360.0, 1400.0] {
                let page = painted(lang, wide, |ui, v| make(v, vec![live.clone(), expired.clone()]).show(ui, v));
                assert!(page.contains(w.t("send.createLink")) && page.contains(w.t("screens.drafts")));
                assert!(page.contains("backup.zip") && !page.contains("old.zip"));
                assert!(page.contains(w.t("screens.resumeDraft")));
            }
        }
        let w = Words::new(Lang::Nl);
        let hidden = |drafts: Vec<UploadDraft>, anonymous, ended| {
            let page = painted(Lang::Nl, 1024.0, |ui, v| {
                let mut v = v.clone();
                if anonymous { v.me = None; }
                v.session_ended = ended;
                make(&v, drafts.clone()).show(ui, &v);
            });
            assert!(!page.contains(w.t("screens.drafts")) && !page.contains("backup.zip"));
        };
        hidden(vec![], false, false);
        hidden(vec![expired], false, false);
        hidden(vec![live.clone()], true, false);
        hidden(vec![live.clone()], false, true);

        let current = painted(Lang::Nl, 1024.0, |ui, v| {
            crate::mine::Mine::with_drafts(vec![live.clone()]).drafts_on_send(ui, v, Some(&live.id));
        });
        assert!(!current.contains(w.t("screens.drafts")));

        let mut send = None;
        pressed(1024.0, &[w.t("screens.resumeDraft")], |ui, v| {
            send.get_or_insert_with(|| make(v, vec![live.clone()])).show(ui, v);
        });
        let mut send = send.unwrap();
        assert!(!send.takes_files());
        let review = painted(Lang::Nl, 1024.0, |ui, v| send.show(ui, v));
        assert!(review.contains(w.t("screens.backToSend")) && review.contains(w.t("send.createLink")));
        pressed(1024.0, &[w.t("screens.backToSend")], |ui, v| send.show(ui, v));
        assert!(send.takes_files());
    }

    #[test]
    fn strong_enough_and_easy_to_say() {
        for (words, dutch) in [(DUTCH, true), (ENGLISH, false)] {
            let all: Vec<&str> = words.split_whitespace().collect();
            let mut once = all.clone();
            once.sort_unstable();
            once.dedup();
            assert_eq!(once.len(), all.len(), "a word that is there twice counts once");
            let bits = 3.0 * (all.len() as f64).log2() + ((NUMBERS.1 - NUMBERS.0) as f64).log2();
            assert!(bits >= 40.0, "{bits}");
            assert!(all.iter().all(|w| (3..=9).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_lowercase())));
            // (What sounds the same and is written in two ways isn't in the Dutch ones.)
            assert!(!dutch || all.iter().all(|w| !["ei", "ij", "au", "ou"].iter().any(|s| w.contains(s))));
        }
    }

    #[test]
    fn made_by_chance() {
        let chance = |seed: u8| (0..=255u8).map(|n| n.wrapping_mul(167).wrapping_add(seed).rotate_left(3)).collect::<Vec<_>>();
        let (a, b) = (made(DUTCH, &chance(1)).unwrap(), made(DUTCH, &chance(2)).unwrap());
        assert_ne!(a, b);
        let parts: Vec<&str> = a.split('-').collect();
        assert!(parts.len() == 4 && parts[3].len() == 4 && parts[..3].iter().all(|w| DUTCH.split_whitespace().any(|d| d == *w)), "{a}");
        assert_eq!(made(DUTCH, &[]), None, "without chance there is none");
        assert_eq!(made("a b c", &[0xff; 64]), None, "what would favour the first words isn't used");
        assert_eq!(made("a b c", &[0; 16]).unwrap(), "a-a-a-1000");
    }

    /// Each step of it, in both languages and at every width: all words are there, and nothing sticks out.
    #[test]
    fn every_step_can_be_drawn() {
        for lang in [Lang::Nl, Lang::En] {
            for wide in [360.0, 390.0, 728.0, 901.0, 1400.0] {
                let has = |said: &str, nl: &str, en: &str| assert!(said.contains(if lang == Lang::Nl { nl } else { en }), "{nl:?} at {wide}: {said}");
                let ready = drawn(lang, wide, |v| {
                    let mut s = sending(v, finished());
                    let terms = Terms { title: "Open day".into(), message: "All of it".into(), keep: 86400, limit: Some(5), who: Who::Named(vec!["noor@example.nl".into()]), password: None };
                    s.form = Form::of(v, Kind::Send, &terms);
                    s.dropped = vec![Picked { file: net::make_file(&[], "", ""), name: "a".into(), path: String::new(), size: 1, kind: String::new(), changed: 0, pasted: false }];
                    s.ask.borrow_mut().open = true;
                    let mine = MyTransfer { id: String::new(), what: What::Files, terms, has_password: false, created: 0, expires: 9, files: Vec::new(), opened: Some(8), wish: Some((1_209_600, Wish::Refused)), request: None, sender: None };
                    *s.news.borrow_mut() = Some(Some(mine));
                    s.seen = Some("k7fmx2qhk7fmx2qhk7fmx2qh".into());
                    Box::new(s)
                });
                has(&ready, "Uw link is klaar", "Your link is ready");
                has(&ready, "transfer.example.nl/k7fmx2qh", "transfer.example.nl/k7fmx2qh");
                has(&ready, "noor@example.nl", "noor@example.nl");
                has(&ready, "afgewezen", "didn't approve");
                has(&ready, "Aanvragen bij een beheerder", "Ask an admin");
                has(&ready, "Wat wilt u met dit bestand", "What do you want to do with this");

                let gone = drawn(lang, wide, |v| {
                    let s = sending(v, finished());
                    *s.news.borrow_mut() = Some(None);
                    Box::new(s)
                });
                has(&gone, "bestaat niet meer", "no longer there");

                let more = drawn(lang, wide, |v| {
                    let u = finished();
                    u.more();
                    Box::new(sending(v, u))
                });
                has(&more, "Terug naar de link", "Back to the link");
                has(&more, "al eerder verstuurd", "sent before");

                let asked = drawn(lang, wide, |v| {
                    let s = sending(v, busy());
                    *s.ask.borrow_mut() = Ask { asked: true, keep: 2_419_200, ..Ask::default() };
                    Box::new(s)
                });
                has(&asked, "U vraagt 4 weken aan", "You ask for 4 weeks");

                // Up to a week is always there; what is longer is behind the question, with or without an admin.
                let weeks = |open: bool, keep: Keep, chosen: Keep| {
                    crate::app::tests::painted(lang, wide, |ui, v| {
                        let config = transflop_shared::api::Config { keeps: vec![259_200, 604_800, 1_209_600, 2_419_200], longer: vec![5_270_400], ..(*v.config).clone() };
                        let mut own = v.clone();
                        own.config = std::rc::Rc::new(config);
                        let v = &own;
                        let (mut f, mut a) = (Form::new(v, Kind::Send), Ask { open, keep, ..Ask::default() });
                        f.keep = chosen;
                        f.below = a.below();
                        f.show(ui, v, Label { go: "", on: true, hint: "" }, |ui, keep, picked| longer(ui, v, &mut a, keep, picked, true));
                    })
                };
                let shut = weeks(false, 0, 259_200);
                has(&shut, "Langer nodig dan 1 week?", "Need it longer than 1 week?");
                assert!(!shut.contains("2 we") && !shut.contains("4 we"), "{shut}");
                has(&weeks(false, 0, 1_209_600), "2 weken", "2 weeks");
                has(&weeks(true, 0, 1_209_600), "Zonder goedkeuring", "No approval needed");
                has(&weeks(true, 5_270_400, 259_200), "Met goedkeuring van een beheerder", "An admin has to approve");
            }
        }
    }

    /// Of all times, above and in the box, only one is chosen.
    #[test]
    fn one_time_is_chosen() {
        let after = |words: &[&str]| {
            let (mut f, mut a) = (None, Ask::default());
            crate::app::tests::pressed(900.0, words, |ui, v| {
                let config = transflop_shared::api::Config { keeps: vec![259_200, 604_800, 1_209_600, 2_419_200], usual_keep: 604_800, longer: vec![5_270_400], ..(*v.config).clone() };
                let mut own = v.clone();
                own.config = std::rc::Rc::new(config);
                let f = f.get_or_insert_with(|| Form::new(&own, Kind::Send));
                f.below = a.below();
                f.show(ui, &own, Label { go: "", on: true, hint: "" }, |ui, keep, picked| longer(ui, &own, &mut a, keep, picked, true));
            });
            (f.map(|f| f.keep), a.below(), a.keep, a.asked)
        };
        let (week, open) = (Some(604_800), "Langer nodig dan 1 week?");
        assert!(after(&[open]) == (week, Below::Open, 0, false));
        assert!(after(&[open, "2 weken"]) == (Some(1_209_600), Below::Open, 0, false), "it counts at once");
        assert!(after(&[open, "2 weken", "Sluiten"]) == (Some(1_209_600), Below::Shut, 0, false));
        assert!(after(&[open, "2 weken", "1 week"]) == (week, Below::Shut, 0, false));
        assert!(after(&[open, "2 maanden"]) == (week, Below::Wished, 5_270_400, false));
        assert!(after(&[open, "2 maanden", "1 week"]) == (week, Below::Shut, 0, false), "the one above can be chosen again");
        assert!(after(&[open, "2 maanden", "4 weken"]) == (Some(2_419_200), Below::Open, 0, false));
        assert!(after(&[open, "2 maanden", "Annuleren"]) == (week, Below::Shut, 0, false));
        assert!(after(&[open, "2 maanden", "Aanvragen bij een beheerder"]) == (week, Below::Wished, 5_270_400, true));
        assert!(after(&[open, "2 maanden", "Aanvragen bij een beheerder", "3 dagen"]) == (Some(259_200), Below::Shut, 0, false));
    }
}
