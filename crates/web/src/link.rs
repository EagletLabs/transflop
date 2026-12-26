//! "Your link is ready": the label with the link, for "Send files", "Send text" and "Ask for files".

use crate::app::{Route, View};
use crate::mail::Invite;
use crate::net;
use crate::qr;
use crate::theme::*;
use crate::widgets::*;
use egui::{pos2, vec2, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo};

pub struct Ready<'a> {
    /// `Route::Link(id)`, or `Route::Answer(id)` for a request.
    pub to: Route,
    pub title: &'a str,
    pub message: &'a str,
    pub password: Option<&'a str>,
    /// Until when, how often, who: small words and a value each.
    pub facts: &'a [(&'a str, &'a str)],
    /// What a mail with it says.
    pub invite: Invite<'a>,
}

/// `buttons`: what can be done with it, along the bottom.
pub fn show(ui: &mut Ui, v: &View, r: &Ready, buttons: impl FnOnce(&mut Ui)) {
    show_with(ui, v, r, |_| {}, |ui| part(ui, 28.0, 16.0, |ui| row(ui, 10.0, buttons)));
}

/// The same with more in it. `beside`: under the link, at the right of the code. `under`: everything under the facts;
/// it draws its own line above it (`part`).
pub fn show_with(ui: &mut Ui, v: &View, r: &Ready, beside: impl FnOnce(&mut Ui), under: impl FnOnce(&mut Ui)) {
    let side = if phone(ui) { 20.0 } else { 28.0 };
    label(ui, |ui| {
        label_head(ui, |ui| label_words(ui, r.title, r.message));
        let url = v.url(&r.to);
        pad(ui, side, side, |ui| {
            let code = qr::texture(ui.ctx(), &url);
            match code {
                Some(t) if phone(ui) => {
                    draw_code(ui, v, &t, 190.0);
                    ui.add_space(22.0);
                    words(ui, v, r, &url, beside);
                }
                Some(t) => {
                    let (wide, gap) = if narrow(ui) { (190.0, 22.0) } else { (260.0, 32.0) };
                    let mut beside = Some(beside);
                    columns(ui, gap, &[Col::Wide(wide), Col::Part(1.0)], |ui, n| match (n, beside.take()) {
                        (0, b) => {
                            beside = b;
                            draw_code(ui, v, &t, wide);
                        }
                        (_, Some(b)) => words(ui, v, r, &url, b),
                        _ => {}
                    });
                }
                None => words(ui, v, r, &url, beside),
            }
        });
        perforation(ui);
        pad(ui, side, 18.0, |ui| {
            encrypted(ui, v.t("send.encrypted"), v.t("encryptedMore"));
            ui.add_space(20.0);
            facts(ui, r.facts);
        });
        under(ui);
    });
}

fn draw_code(ui: &mut Ui, v: &View, code: &egui::TextureHandle, wide: f32) {
    let (rect, r) = ui.allocate_exact_size(vec2(wide, wide), Sense::hover());
    r.widget_info(|| WidgetInfo::labeled(Role::Image, true, v.t("send.qrCode")));
    ui.painter().rect(rect, 10, WHITE, Stroke::new(1.0, pal().line), StrokeKind::Inside);
    ui.painter().image(code.id(), rect.shrink(2.0), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), WHITE);
}

fn words(ui: &mut Ui, v: &View, r: &Ready, url: &str, beside: impl FnOnce(&mut Ui)) {
    let short = url.split_once("://").map_or(url, |(_, rest)| rest);
    // (On one line where smaller letters make that possible; else in two, on a phone.)
    let fits = |size: &f32| ui.painter().layout_no_wrap(short.into(), bold(*size), pal().deep).size().x <= ui.available_width();
    let size = [21.0, 20.0, 19.0, 18.0, 17.0].into_iter().find(fits).unwrap_or(17.0);
    text(ui, short, bold(size), pal().deep);
    ui.add_space(16.0);
    row(ui, 10.0, |ui| {
        if Button::new(v.t("send.copyLink")).blue().show(ui).clicked() {
            v.copy(url);
        }
        if Button::new(v.t("send.mail")).show(ui).clicked() {
            net::go(&crate::mail::local(v, url, &r.invite));
        }
        if let Route::Link(id) | Route::Answer(id) = &r.to {
            if crate::mail::there(v) && Button::new(v.t("send.mailDirect")).show(ui).clicked() {
                crate::mail::open(v, id, &crate::mail::addresses(r.invite.terms), r.invite.has_password);
            }
        }
        if Button::new(v.t("send.saveCode")).show(ui).clicked() {
            if let Some(png) = qr::png(url) {
                net::save(&code_name(v, r.title), "image/png", &png);
            }
        }
    });
    if let Some(password) = r.password {
        ui.add_space(16.0);
        let words = |ui: &mut Ui| {
            fine(ui, v.t("send.passwordApart"));
            text(ui, password, mono(FINE), pal().ink);
        };
        notice(ui, Tone::Plain, words, |ui| {
            if Button::new(v.t("send.copyPassword")).small().show(ui).clicked() {
                v.copy(password);
            }
        });
    }
    beside(ui);
}

/// What the saved picture is called: after the transfer, without what can't be in a file's name.
fn code_name(v: &View, title: &str) -> String {
    let title: String = title.chars().filter(|c| !c.is_control() && !r#"\/:*?"<>|"#.contains(*c)).take(80).collect();
    format!("{} {}", v.t("send.qrCode"), title.trim()).trim().to_string() + ".png"
}
