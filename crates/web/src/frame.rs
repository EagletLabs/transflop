//! What is around every screen: the emblem, the navigation bar with the other apps and the person, and the row with the
//! page's name, its tabs and the choice of language. (No foot.)

use crate::app::{Route, View};
use crate::lang::{Lang, Words};
use crate::net;
use crate::pictures::Pictures;
use crate::theme::*;
use crate::widgets::{self, menu, menu_item, one_line, phone};
use transflop_shared::api::Me;
use egui::{pos2, vec2, Align2, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, WidgetInfo, Role};
use std::sync::Arc;

/// The page's column, with the room at its sides.
pub const WIDEST: f32 = 1180.0;
/// The tabs at their highest, with the line under them.
pub const TABS_HIGH: f32 = 68.0;
const EMBLEM: f32 = 92.0;
const BAR: f32 = 56.0;

const TABS: [(Route, &str); 5] = [(Route::Send, "tabSend"), (Route::Text, "tabText"), (Route::Ask, "tabAsk"), (Route::Mine, "tabMine"), (Route::Admin, "tabAdmin")];

pub enum Who<'a> {
    /// The server hasn't said it yet.
    Unknown,
    Nobody,
    Me(&'a Me),
}

pub enum Pressed {
    Go(Route),
    Speak(Lang),
    SignIn,
    SignOut,
}

/// Text whose colour runs from left to right, its left middle at `at`.
fn gradient_text(ui: &Ui, at: Pos2, words: &str, size: f32, width: f32) {
    let format = egui::TextFormat { font_id: bold(size), color: pal().name_from, extra_letter_spacing: -0.6, ..Default::default() };
    let mut job = egui::text::LayoutJob::single_section(words.into(), format);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(8.0));
    let mut galley = (*ui.painter().layout_job(job)).clone();
    let wide = galley.size().x.max(1.0);
    for placed in &mut galley.rows {
        let x0 = placed.pos.x;
        for v in &mut Arc::make_mut(&mut placed.row).visuals.mesh.vertices {
            v.color = pal().name_from.lerp_to_gamma(pal().name_to, ((x0 + v.pos.x) / wide).clamp(0.0, 1.0));
        }
    }
    let high = galley.size().y;
    ui.painter().galley(pos2(at.x, at.y - high / 2.0), Arc::new(galley), pal().name_from);
}

/// Follows a link to elsewhere, always in a tab of its own: something here may not be finished.
fn follow(r: &Response, url: &str) {
    if r.clicked() || r.middle_clicked() {
        net::open_tab(url);
    }
}

/// Something in the navigation bar that can be pressed: darker under the mouse.
fn on_bar(ui: &mut Ui, rect: Rect, words: &str) -> Response {
    pressable(ui, rect, words, pal().bar_over, pal().on_primary)
}

fn pressable(ui: &mut Ui, rect: Rect, words: &str, over: egui::Color32, focus: egui::Color32) -> Response {
    let r = ui.interact(rect, ui.scope_id().with(("bar", words)), Sense::click());
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, words));
    if r.hovered() {
        ui.painter().rect_filled(rect, ROUND_SMALL, over);
    }
    if r.has_focus() {
        ui.painter().rect_stroke(rect, ROUND_SMALL, Stroke::new(3.0, focus), StrokeKind::Inside);
    }
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn apps(r: &Response, words: &Words, pics: &mut Pictures) {
    let wide = (r.ctx.content_rect().width() - 40.0).min(330.0);
    menu(r, wide, |ui| {
        for three in crate::branding().brand.menu.chunks(3) {
            ui.horizontal(|ui| {
                for item in three {
                    let name = words.lang().label(&item.label);
                    let (rect, r) = ui.allocate_exact_size(vec2(wide / 3.0, 88.0), Sense::click());
                    r.widget_info(|| WidgetInfo::labeled(Role::Link, true, name));
                    widgets::in_menu(ui, &r);
                    if r.hovered() {
                        ui.painter().rect_filled(rect, 6, pal().pale);
                    }
                    if r.has_focus() {
                        ui.painter().rect_stroke(rect, 6, Stroke::new(3.0, pal().sky), StrokeKind::Inside);
                    }
                    pics.icon(ui, item.icon.as_deref(), item.invert, Rect::from_center_size(rect.center() - vec2(0.0, 12.0), vec2(32.0, 32.0)), "\u{f35d}", pal().ink);
                    let said = one_line(ui, name, font(13.0), pal().ink, rect.width() - 6.0);
                    ui.painter().galley(pos2(rect.center().x - said.size().x / 2.0, rect.max.y - 28.0), said, pal().ink);
                    follow(&r.on_hover_cursor(egui::CursorIcon::PointingHand), &item.url);
                }
            });
        }
    });
}

/// "SB" for "Sam de Boer", and for `sam.deboer@example.nl` "SD".
fn initials(name: &str) -> String {
    let name = name.split('@').next().unwrap_or("");
    let mut parts = name.split([' ', '.', '_', '-']).filter_map(|p| p.chars().find(|c| c.is_alphanumeric()));
    let first = parts.next();
    first.into_iter().chain(parts.next_back()).flat_map(char::to_uppercase).collect()
}

fn person(ui: &mut Ui, v: &View, me: &Me, right: f32, mid: f32) -> (f32, Option<Pressed>) {
    let short = phone(ui);
    let name = if me.name.is_empty() { &me.email } else { &me.name };
    let said = one_line(ui, name, font(USUAL), pal().on_primary, 220.0);
    let wide = if short { 44.0 } else { 8.0 + 32.0 + 9.0 + said.size().x + 8.0 };
    let rect = Rect::from_center_size(pos2(right - wide / 2.0, mid), vec2(wide, 44.0));
    let r = on_bar(ui, rect, name);
    let round = pos2(rect.min.x + if short { 22.0 } else { 24.0 }, mid);
    ui.painter().circle_filled(round, 16.0, pal().card);
    ui.painter().text(round, Align2::CENTER_CENTER, initials(name), bold(13.0), pal().deep);
    if !short {
        ui.painter().galley(pos2(round.x + 25.0, mid - said.size().y / 2.0), said, pal().on_primary);
    }
    let mut pressed = None;
    menu(&r, 250.0, |ui| {
        widgets::pad(ui, 12.0, 8.0, |ui| {
            let wide = ui.available_width();
            for (words, letters, color) in [(name, bold(USUAL), pal().ink), (&me.email, font(FINE), pal().soft)] {
                let galley = one_line(ui, words, letters, color, wide);
                let (rect, _) = ui.allocate_exact_size(vec2(wide, 21.0), Sense::hover());
                ui.painter().galley(pos2(rect.min.x, rect.center().y - galley.size().y / 2.0), galley, color);
            }
        });
        widgets::part_line(ui);
        ui.add_space(6.0);
        if menu_item(ui, v.t("mySettings")) {
            pressed = Some(Pressed::Go(Route::Settings));
        }
        if menu_item(ui, v.t("signOut")) {
            pressed = Some(Pressed::SignOut);
        }
    });
    (rect.min.x, pressed)
}

const LANGUAGES: f32 = 72.0;
const PICKER: f32 = 44.0;

fn themes(ui: &mut Ui, v: &View, left: Pos2) {
    let rect = Rect::from_center_size(left + vec2(20.0, 0.0), vec2(40.0, 40.0));
    let r = pressable(ui, rect, v.t("theme"), pal().pale, pal().sky);
    let solid = |size| egui::FontId::new(size, egui::FontFamily::Name("solid".into()));
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, "\u{f53f}", solid(18.0), pal().sky);
    menu(&r, 234.0, |ui| {
        let height = (ui.ctx().content_rect().height() - 145.0).clamp(90.0, 410.0);
        egui::ScrollArea::vertical().max_height(height).show(ui, |ui| {
            let auto = ("auto", v.t("system"), resolve("auto", net::system_dark()).swatches);
            let options = crate::themes::THEMES.iter().map(|t| (t.id, t.name, t.swatches));
            for (id, name, dots) in std::iter::once(auto).chain(options) {
                let active = id == choice();
                let (row, item) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
                item.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, active, name));
                widgets::in_menu(ui, &item);
                let p = ui.painter();
                if item.hovered() || item.has_focus() || active {
                    p.rect_filled(row, 6, pal().pale);
                }
                if item.has_focus() {
                    p.rect_stroke(row, 6, Stroke::new(2.0, pal().sky), StrokeKind::Inside);
                }
                for (i, dot) in dots.into_iter().enumerate() {
                    p.circle(row.left_center() + vec2(15.0 + i as f32 * 13.0, 0.0), 6.5, rgb(dot), Stroke::new(1.0, pal().line));
                }
                p.text(row.left_center() + vec2(58.0, 0.0), Align2::LEFT_CENTER, name, if active { bold(FINE) } else { font(FINE) }, pal().ink);
                if active {
                    p.text(row.right_center() - vec2(18.0, 0.0), Align2::CENTER_CENTER, "\u{f00c}", solid(13.0), pal().sky);
                }
                if item.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    choose(ui.ctx(), id);
                }
            }
        });
    });
    r.on_hover_text(v.t("theme"));
}


fn languages(ui: &mut Ui, v: &View, left: Pos2) -> Option<Lang> {
    if v.words.pinned { return None; }
    let now = v.words.lang();
    let rect = Rect::from_min_size(left + vec2(0.0, -20.0), vec2(LANGUAGES, 40.0));
    let r = pressable(ui, rect, v.t("language"), pal().pale, pal().sky);
    let p = ui.painter();
    let icon = |x, size, glyph: &str| p.text(left + vec2(x, 0.0), Align2::CENTER_CENTER, glyph, egui::FontId::new(size, egui::FontFamily::Name("solid".into())), pal().soft);
    icon(13.0, 15.0, "\u{f0ac}");
    p.text(rect.center(), Align2::CENTER_CENTER, now.code().to_uppercase(), bold(FINE), pal().deep);
    icon(59.0, 10.0, "\u{f078}");
    let mut chosen = None;
    menu(&r, 160.0, |ui| {
        for lang in Lang::ALL {
            if menu_item(ui, lang.name()) && lang != now { chosen = Some(lang); }
        }
    });
    r.on_hover_text(v.t("language"));
    chosen
}

fn bar(ui: &mut Ui, v: &View, pics: &mut Pictures, who: &Who) -> Option<Pressed> {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAR), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, pal().accent);
    let side = if phone(ui) { 16.0 } else { 24.0 };
    let (mid, left) = (rect.center().y, rect.min.x + side);
    let mut pressed = None;

    let right = rect.max.x - side;
    let start = match who {
        Who::Unknown => right,
        Who::Nobody => right - ui.painter().layout_no_wrap(v.t("signIn").into(), bold(USUAL), pal().on_primary).size().x - 28.0,
        Who::Me(_) if phone(ui) => right - 44.0,
        Who::Me(me) => right - 57.0 - one_line(ui, if me.name.is_empty() { &me.email } else { &me.name }, font(USUAL), pal().on_primary, 220.0).size().x,
    };
    let start = start - if phone(ui) { 4.0 } else { 14.0 };
    let brand = &crate::branding().brand;
    let lang = v.words.lang();
    let label = brand.home.as_ref().map(|l| lang.label(l)).unwrap_or(v.t("home"));
    let step = if phone(ui) { 44.0 } else { 48.0 };
    let menu_space = if brand.menu.is_empty() { 0.0 } else { step };
    let title = one_line(ui, label, house(24.0), pal().on_primary, start - left - 40.0 - menu_space);
    let home = Rect::from_min_max(pos2(left - 6.0, mid - 22.0), pos2(left + 40.0 + title.size().x, mid + 22.0));
    if on_bar(ui, home, label).clicked() {
        pressed = Some(Pressed::Go(Route::Send));
    }
    let rect = Rect::from_center_size(pos2(left + 12.0, mid), vec2(24.0, 24.0));
    if crate::branding().custom {
        pics.icon(ui, brand.home_icon.as_deref(), false, rect, "\u{f1d8}", pal().on_primary);
    } else {
        crate::pictures::plane(ui.painter(), rect.expand(2.0));
    }
    ui.painter().galley(pos2(left + 32.0, mid - title.size().y / 2.0), title, pal().on_primary);

    // Keep the launcher visible first, then as many shortcuts as fit.
    let count = ((start - home.max.x - menu_space) / step).floor() as usize;
    let shown = &brand.shortcuts[..count.min(brand.shortcuts.len())];
    let mut x = start - step * shown.len() as f32 - menu_space + step / 2.0;
    for link in shown.iter().map(Some).chain((!brand.menu.is_empty()).then_some(None)) {
        let (label, icon, fallback) = match link {
            Some(item) => (&item.label, item.icon.as_deref(), "\u{f35d}"),
            None => (&brand.menu_label, brand.menu_icon.as_deref(), "\u{f00a}"),
        };
        let name = lang.label(label);
        let r = on_bar(ui, Rect::from_center_size(pos2(x, mid), vec2(40.0, 44.0)), name);
        pics.icon(ui, icon, link.is_some_and(|l| l.invert), Rect::from_center_size(pos2(x, mid), vec2(24.0, 24.0)), fallback, pal().on_primary);
        match link {
            Some(item) => follow(&r, &item.url),
            None => apps(&r, &v.words, pics),
        }
        r.on_hover_text(name);
        x += step;
    }
    match who {
        Who::Unknown => {}
        Who::Nobody => {
            let wide = ui.painter().layout_no_wrap(v.t("signIn").into(), bold(USUAL), pal().on_primary).size().x + 28.0;
            let place = Rect::from_min_max(pos2(right - wide, mid - 19.0), pos2(right, mid + 19.0));
            if on_bar(ui, place, v.t("signIn")).clicked() {
                pressed = Some(Pressed::SignIn);
            }
            ui.painter().rect_stroke(place, ROUND_SMALL, Stroke::new(1.0, pal().on_primary), StrokeKind::Inside);
            ui.painter().text(place.center(), Align2::CENTER_CENTER, v.t("signIn"), bold(USUAL), pal().on_primary);
        }
        Who::Me(me) => {
            let (_, p) = person(ui, v, me, right + if phone(ui) { 6.0 } else { 0.0 }, mid);
            pressed = p.or(pressed);
        }
    }
    pressed
}

/// One tab: its words, and a count behind them when there is something to count.
struct Tab {
    route: Route,
    words: String,
    count: u32,
    wide: f32,
}

fn tabs(ui: &mut Ui, all: &[Tab], now: &Route, high: f32, side: f32) -> Option<Route> {
    let mut pressed = None;
    for t in all {
        let (rect, r) = ui.allocate_exact_size(vec2(t.wide, high), Sense::click());
        let here = t.route == *now;
        r.widget_info(|| WidgetInfo::selected(Role::Tab, true, here, &t.words));
        if r.hovered() {
            ui.painter().rect_filled(rect, 0.0, pal().pale);
        }
        if here {
            ui.painter().rect_filled(Rect::from_min_max(pos2(rect.min.x, rect.max.y - 3.0), rect.max), 0.0, pal().accent);
            // (On a phone the tab in view can be past the edge.)
            let id = ui.scope_id().with("shown");
            if ui.data(|d| d.get_temp::<Route>(id)).as_ref() != Some(now) {
                ui.data_mut(|d| d.insert_temp(id, now.clone()));
                ui.scroll_to_rect(rect.expand2(vec2(30.0, 0.0)), None);
            }
        }
        let color = if here { pal().deep } else if r.hovered() { pal().ink } else { pal().soft };
        let letters = if here { bold(USUAL) } else { font(USUAL) };
        let words = ui.painter().layout_no_wrap(t.words.clone(), letters, color);
        let y = rect.center().y;
        let x = rect.min.x + side;
        let after = x + words.size().x + 5.0;
        ui.painter().galley(pos2(x, y - words.size().y / 2.0), words, color);
        if t.count > 0 {
            let n = ui.painter().layout_no_wrap(t.count.to_string(), if here { bold(13.0) } else { font(13.0) }, pal().deep);
            let place = Rect::from_min_size(pos2(after, y - 9.0), vec2(n.size().x + 16.0, 19.0));
            ui.painter().rect_filled(place, 10, pal().pale);
            ui.painter().galley(place.center() - n.size() / 2.0, n, pal().deep);
        }
        if r.has_focus() {
            ui.painter().rect_stroke(rect.shrink(1.0), 4, Stroke::new(3.0, pal().sky), StrokeKind::Inside);
            if r.gained_focus() {
                ui.scroll_to_rect(rect.expand2(vec2(30.0, 0.0)), None);
            }
        }
        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            pressed = Some(t.route.clone());
        }
    }
    pressed
}

/// The row with the page's name, the tabs and the choice of language; the tabs go under the name where they don't fit
/// beside it.
fn names(ui: &mut Ui, v: &View, now: &Route, who: &Who) -> Option<Pressed> {
    let page = ui.available_width();
    let small = phone(ui);
    let side = if small { 16.0 } else { 24.0 };
    let wide = page.min(WIDEST) - 2.0 * side;
    let left = ui.cursor().min.x + (page - wide) / 2.0;
    let inside = if small { 11.0 } else { 14.0 };
    let all: Vec<Tab> = match who {
        Who::Me(me) => TABS
            .iter()
            .filter(|(r, _)| *r != Route::Admin || me.admin)
            .map(|(route, key)| {
                let count = match route {
                    Route::Mine => me.transfers,
                    Route::Admin => me.waiting,
                    _ => 0,
                };
                let measure = |s: &str, f| ui.painter().layout_no_wrap(s.into(), f, pal().ink).size().x;
                let here = route == now;
                let more = if count > 0 { 21.0 + measure(&count.to_string(), if here { bold(13.0) } else { font(13.0) }) } else { 0.0 };
                let wide = 2.0 * inside + measure(v.t(key), if here { bold(USUAL) } else { font(USUAL) }) + more;
                Tab { route: route.clone(), words: v.t(key).into(), count, wide }
            })
            .collect(),
        _ => Vec::new(),
    };
    let need: f32 = all.iter().map(|t| t.wide + 2.0).sum();
    let name = &crate::branding().brand.name;
    let title_width = ui.painter().layout_no_wrap(name.clone(), bold(26.0), pal().name_from).size().x;
    let language_width = if v.words.pinned { 0.0 } else { LANGUAGES };
    let picker = if crate::branding().custom { 0.0 } else { PICKER };
    let under = !all.is_empty() && (widgets::narrow(ui) || need + 32.0 + title_width + 16.0 + language_width + picker > wide);
    let high = if under { 100.0 } else { TABS_HIGH };
    let (rect, _) = ui.allocate_exact_size(vec2(page, high), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, pal().card);
    ui.painter().rect_filled(Rect::from_min_max(pos2(rect.min.x, rect.max.y - 1.0), rect.max), 0.0, pal().line);
    let mid = rect.min.y + if under { 31.0 } else { 33.5 };
    gradient_text(ui, pos2(left, mid), name, 26.0, wide - language_width - picker - 12.0);
    let speak = pos2(left + wide - language_width + 7.0, mid);
    if picker > 0.0 {
        themes(ui, v, speak - vec2(picker, 0.0));
    }
    if all.is_empty() {
        return languages(ui, v, speak).map(Pressed::Speak);
    }
    let place = if under {
        Rect::from_min_max(pos2(left - 14.0, rect.min.y + 51.0), pos2(left + wide + 14.0, rect.max.y - 1.0))
    } else {
        Rect::from_min_max(pos2(speak.x - picker - 16.0 - need + 2.0, rect.min.y), pos2(speak.x - picker - 16.0, rect.max.y - 1.0))
    };
    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(egui::Layout::left_to_right(egui::Align::Min)));
    row.set_clip_rect(row.clip_rect().intersect(place));
    let bars = egui::scroll_area::ScrollBarVisibility::AlwaysHidden;
    let went = egui::ScrollArea::horizontal().scroll_bar_visibility(bars).auto_shrink([false, false]).show(&mut row, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            tabs(ui, &all, now, place.height(), inside)
        })
        .inner
    });
    went.inner.map(Pressed::Go).or(languages(ui, v, speak).map(Pressed::Speak))
}

pub fn head(ui: &mut Ui, v: &View, pics: &mut Pictures, now: &Route, who: Who) -> Option<Pressed> {
    if let Some(logo) = crate::branding().brand.logo.as_deref().filter(|_| !phone(ui)) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), EMBLEM), Sense::hover());
        ui.painter().rect_filled(rect, 0.0, pal().card);
        pics.draw(ui.painter(), logo, false, Rect::from_min_size(pos2(rect.center().x - 212.0, rect.min.y), vec2(424.0, EMBLEM)));
    }
    let pressed = bar(ui, v, pics, &who);
    names(ui, v, now, &who).or(pressed)
}

#[cfg(test)]
mod tests {
    use super::initials;

    #[test]
    fn the_first_letters_of_a_name() {
        let all = ["Sam de Boer", "Noor", "sam.deboer@example.nl", "", "  ", "émile van-Dijk", "J. (Jan) Smit"].map(initials);
        assert_eq!(all, ["SB", "N", "SD", "", "", "ÉD", "JS"]);
    }
}
