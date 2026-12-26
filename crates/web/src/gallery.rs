//! Every widget at once, at `/widgets` of a page built with `scripts/web.sh dev`: to look at beside the mock, and as
//! an example of how each is called. Not in the page that people get.

use crate::app::{Route, Screen, View};
use crate::link::{self, Ready};
use crate::terms::{question, Form, Kind, Label};
use crate::theme::*;
use crate::widgets::*;
use egui::{TextureHandle, Ui};

pub struct Gallery {
    form: Form,
    picture: TextureHandle,
    note: String,
    card: u8,
    field: String,
    password: String,
    on: bool,
    asked: Option<bool>,
}

impl Gallery {
    pub fn new(v: &View) -> Gallery {
        let mut pixels = egui::ColorImage::filled([80, 60], egui::Color32::from_rgb(0x9f, 0xcd, 0xea));
        for y in 27..60 {
            for x in 0..80 {
                pixels[(x, y)] = if y > 42 { egui::Color32::from_rgb(0x38, 0x68, 0x4a) } else { egui::Color32::from_rgb(0x4f, 0x8a, 0x5b) };
            }
        }
        let picture = v.ctx.load_texture("gallery", pixels, egui::TextureOptions::LINEAR);
        let mut form = Form::new(v, Kind::Send);
        form.title = "Open day: photos and report".into();
        Gallery { form, picture, note: "Page 3 is still a draft".into(), card: 0, field: "Noor Bakker, Robin Smit".into(), password: String::new(), on: true, asked: None }
    }

    fn files(&mut self, ui: &mut Ui, v: &View) {
        sheet(ui, |ui| {
            sheet_head(ui, "4 items", "221.3 MB", |ui| {
                Button::new("Add files").small().show(ui);
                Button::new("Add folder").small().show(ui);
            });
            pad(ui, 20.0, 0.0, |ui| {
                let words = |ui: &mut Ui| rich(ui, &[("13 photos show where they were taken.", bold(USUAL), pal().ink), (" Anyone with the link could read the location.", font(USUAL), pal().ink)]);
                notice(ui, Tone::Warn, words, |ui| {
                    Button::new("Remove location").small().show(ui);
                    flat(ui, "Keep");
                });
            });
            ui.add_space(16.0);
            let all = [
                (Tile::File("Report open day.docx"), "Report open day.docx", "2.4 MB, uploaded and encrypted", Tone::Good, None),
                (Tile::Folder, "Photos", "38 files, 212 MB, 64% uploaded", Tone::Plain, Some(0.64)),
                (Tile::Picture(&self.picture), "IMG_2041.jpg", "6.1 MB, uploaded and encrypted", Tone::Good, None),
                (Tile::File("Budget 2027.xlsx"), "Budget 2027.xlsx", "0.8 MB, uploaded and encrypted", Tone::Good, None),
                (Tile::File("README"), "A file without an ending and with a name that is much too long to fit in this row, whatever its width is", "This file was changed", Tone::Bad, None),
            ];
            for (n, (tile, name, small, tone, part)) in all.into_iter().enumerate() {
                let buttons = |ui: &mut Ui| {
                    if !phone(ui) {
                        flat(ui, "Add note");
                    }
                    cross(ui, &format!("Remove {name}"));
                };
                FileRow { tile, name, small, tone, part }.show(ui, buttons, |ui| {
                    if n == 3 {
                        ui.add_space(4.0);
                        Field::new("gallery note").hint("Note for the recipient").show(ui, &mut self.note);
                    }
                });
            }
            sheet_foot(ui, "Drop more files anywhere on the page, or paste them.");
        });
        ui.add_space(24.0);
        crate::send::drop_box(ui, v, v.t("send.dropHere"), v.t("send.dropHereMore"), 300.0);
    }

    fn rest(&mut self, ui: &mut Ui, v: &View) {
        sheet(ui, |ui| {
            sheet_head(ui, "Buttons and fields", "", |ui| flat(ui, "Flat"));
            pad(ui, 20.0, 4.0, |ui| {
                row(ui, 10.0, |ui| {
                    if Button::new("Plain: puts a message at the bottom").show(ui).clicked() {
                        v.toast("A short message");
                    }
                    Button::new("Blue").blue().show(ui);
                    if Button::new("Stop sharing now").danger().show(ui).clicked() {
                        self.asked = None;
                        self.on = false;
                    }
                    Button::new("Off").on(false).show(ui);
                    Button::new("Small").small().show(ui);
                    Button::new("Delete").small().danger().show(ui);
                    link(ui, "See what the recipient sees", USUAL);
                });
                ui.add_space(16.0);
                options(ui, &mut self.card, &[(0, "My fixed password", "The one from your settings"), (1, "Make one for me", "A new password, shown once"), (2, "Type one", "At least 8 characters")]);
                ui.add_space(16.0);
                Field::new("gallery field").show(ui, &mut self.field);
                ui.add_space(16.0);
                Field::new("gallery wrong").hint("Something is missing here").wrong(true).show(ui, &mut self.password.clone());
                ui.add_space(16.0);
                switch_line(ui, "A switch", &mut self.on);
                ui.add_space(16.0);
                facts(ui, &[("Available until", "Sun 27 Dec, 14:40"), ("Downloads", "No limit"), ("Who can open it", "Anyone with the link"), ("Opened", "Not yet")]);
                ui.add_space(16.0);
                columns(ui, 18.0, &[Col::Part(1.0), Col::Part(1.0)], |ui, n| {
                    fine(ui, ["2 days left", "5 hours left"][n]);
                    ui.add_space(6.0);
                    bar(ui, [0.7, 0.2][n], n == 1);
                });
                ui.add_space(16.0);
                notice(ui, Tone::Good, |ui| usual(ui, "The photos no longer show where they were taken."), |_| {});
                ui.add_space(16.0);
                wrong(ui, "The server doesn't have enough room for this.");
                ui.add_space(16.0);
            });
        });
        ui.add_space(24.0);
        middle(ui, 460.0, |ui| {
            let ask = Ask { title: "Password", words: "The sender gave this a password.", wrong: Some("That password isn't right."), button: "Open", busy: false };
            ask_password(ui, "gallery password", &mut self.password, ask);
        });
        ui.add_space(24.0);
        middle(ui, 940.0, |ui| {
            let facts = [("Available until", "Sun 27 Dec, 14:40"), ("Downloads", "No limit"), ("Who can open it", "Anyone with the link"), ("Opened", "Not yet")];
            let terms = self.form.terms(v);
            let ready = Ready { to: Route::Link("k7fmx2qh".into()), title: "Open day: photos and report", message: "Here is everything from Saturday. The report is a draft.", password: Some("anchor-tulip-mist-42"), facts: &facts, invite: crate::mail::Invite { what: transflop_shared::api::What::Files, terms: &terms, until: 1_800_000_000, has_password: true } };
            link::show(ui, v, &ready, |ui| {
                Button::new("Ask for longer").small().show(ui);
                Button::new("Stop sharing now").small().danger().show(ui);
            });
        });
    }
}

impl Screen for Gallery {
    fn show(&mut self, ui: &mut Ui, v: &View) {
        // (`two` takes both halves at once, so the label's part is taken out for that long.)
        let mut form = std::mem::replace(&mut self.form, Form::new(v, Kind::Send));
        let right = |ui: &mut Ui| {
            let l = Label { go: "Create link", on: true, hint: "Your files are already uploading. No need to wait." };
            if form.show(ui, v, l, |ui, _, _| {
                question(ui, "Need it longer than a week?");
            }) {
                v.toast(format!("{} letters in the password", form.terms(v).password.unwrap_or_default().len()));
            }
        };
        two(ui, |ui| self.files(ui, v), right);
        self.form = form;
        ui.add_space(24.0);
        self.rest(ui, v);
        if !self.on {
            let q = Question { title: "Stop sharing now?", words: "\"Open day: photos and report\" is deleted, and its link stops working.", yes: "Stop sharing now", no: "Cancel", danger: true };
            if let Some(yes) = ask_first(ui.ctx(), "gallery", &q) {
                (self.on, self.asked) = (true, Some(yes));
            }
        }
    }
}
