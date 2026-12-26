//! What the screens are made of, drawn as in the mock. Each is a function that takes the `Ui` first; colours and
//! sizes are in `theme.rs`. Nothing puts room around itself: `ui.add_space(…)` between things does. All of them can be
//! reached with Tab and pressed with Enter or Space, and show a ring then. `/widgets` in a page built with
//! `scripts/web.sh dev` shows them all at once (`gallery.rs`, which is also the example of how to call them).
//!
//! **The page's build**
//! - `phone(ui)`, `narrow(ui)`: at most 600 and 900 wide, the two places where the mock changes.
//! - `two(ui, left, right)`: a wide column and one of 400 beside it; below each other when narrow. `two_even`: the left
//!   one is told how high the right one is, so both can end at the same height.
//! - `middle(ui, 940.0, …)`: one column in the middle, no wider than this.
//! - `columns(ui, gap, &[Col::Part(1.0), Col::Wide(340.0)], |ui, n| …)`: next to each other, in the middle of the height.
//! - `sides(ui, least, left, right)`: `right` at the right edge, or under `left` when that would be under `least` wide.
//! - `row(ui, gap, …)`: things in a row, going on on the next line where they don't fit.
//! - `pad(ui, x, y, …)`: room around something.
//!
//! **Words**
//! - `title`, `lead`: a screen's heading and what is said under it. `heading`: smaller, in a sheet.
//! - `text(ui, words, font, colour)`: any text, broken where it doesn't fit; `usual`, `strong`, `fine`: the common ones.
//! - `rich(ui, &[(words, font, colour)])`: several kinds in one paragraph. `key_cap`: a key of the keyboard.
//! - `facts(ui, &[(what, value)])`: small words with a bold value under each.
//!
//! **Boxes**
//! - `sheet(ui, …)`: the white box. In it: `sheet_head` (title, small words, buttons at the right), `part` (a
//!   line above and room around), `FileRow`, `sheet_foot`.
//! - `label(ui, …)`: the label with its shadow. In it: `label_head` with `label_words` or `label_fields`, `pad(ui, 22.0,
//!   20.0, …)`, and `perforation`, the dashed line with its two notches. The label with all settings is `terms.rs`.
//! - `notice(ui, Tone::Warn, words, buttons)`: something to know, with what can be done about it.
//! - `encrypted(ui, words, more)`: the green line with the lock that folds open.
//! - `drop_area(ui, high, release, body, foot)`: the dashed box; its answer is `clicked()` when it was pressed anywhere.
//!
//! **To press and fill in**
//! - `Button::new(words)` with `.blue()`, `.go()` (large, accented), `.danger()`, `.small()`, `.on(false)`,
//!   `.full()`, then `.show(ui)`. `flat`: a button without an edge. `cross`: the ✕. `link`: underlined words.
//! - `segments(ui, &mut value, &[(value, words)])`: one of a few; true when it changed. `options`: the same as large
//!   cards with an explanation.
//! - `setting(ui, bold, small)`: the line above a field; `switch_line(ui, bold, &mut on)`: with a switch in it.
//! - `Field::new(id)` with `.hint(…)`, `.mono()`, `.secret()`, `.wrong(…)`, `.most(…)`, `.on(false)`, then
//!   `.show(ui, &mut value)`, or `.beside(ui, &mut value, buttons)`. `area`: many lines.
//! - `menu(&response, wide, …)` with `menu_item` (or `in_menu` for what you draw yourself): opens under what was pressed.
//! - `ask_first(ui.ctx(), id, &Question { … })`: a question over the page; Some(true) for yes, Some(false) for no.
//! - `ask_password`: the box that asks for a password.
//!
//! **Files and figures**
//! - `Tile::File("a.docx")`, `Tile::Folder`, `Tile::Picture(&texture)`: what a file is, 46 by 46 (`tile`).
//! - `FileRow { … }.show(ui, buttons, below)`: a file in a sheet, with its line of progress.
//! - `bar(ui, part, low)`: how much is left or used. `progress(ui, part, high, tone)`: how far something is. `donut`: what a whole is made of.
//! - `tabs(ui, &mut value, &[(value, words)])`: the parts of a screen. `slider(ui, words, &mut step, steps)`.
//!
//! A short message at the bottom is not here: `v.toast(…)` in `app.rs`.

use crate::theme::*;
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{pos2, vec2, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Galley, Id, Layout, Margin, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, TextureHandle, Ui, UiBuilder, Vec2, WidgetInfo, Role};
use std::sync::Arc;

/// Font Awesome's icons, by what they show.
pub mod icon {
    /// For a file without an ending.
    pub const FILE: &str = "\u{f15b}";
}

pub const NARROW: f32 = 900.0;
pub const PHONE: f32 = 600.0;

pub fn narrow(ui: &Ui) -> bool {
    ui.ctx().content_rect().width() <= NARROW
}

pub fn phone(ui: &Ui) -> bool {
    ui.ctx().content_rect().width() <= PHONE
}

// ---------------------------------------------------------------------------------------------------------------
// Small things the others use.

/// The ring around what has the keyboard; and what gets it is scrolled into view.
pub fn ring(ui: &Ui, r: &Response, round: u8, color: Color32) {
    if r.has_focus() {
        ui.painter().rect_stroke(r.rect.expand(2.0), round + 2, Stroke::new(3.0, color), StrokeKind::Outside);
        if r.gained_focus() {
            ui.scroll_to_rect(r.rect.expand(24.0), None);
        }
    }
}

fn press(on: bool) -> Sense {
    if on { Sense::click() } else { Sense::hover() }
}

fn hand(r: Response) -> Response {
    r.on_hover_cursor(CursorIcon::PointingHand)
}

/// Tells what a widget is, for who doesn't see it.
fn tell(r: &Response, kind: Role, on: bool, words: &str) {
    r.widget_info(|| WidgetInfo::labeled(kind, on, words));
}

/// One line that ends in "…" where it doesn't fit.
pub fn one_line(ui: &Ui, words: &str, font: FontId, color: Color32, wide: f32) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(words.to_string(), font, color);
    job.wrap = TextWrapping::truncate_at_width(wide.max(8.0));
    ui.painter().layout_job(job)
}

fn width_of(ui: &Ui, words: &str, font: FontId) -> f32 {
    ui.painter().layout_no_wrap(words.to_string(), font, pal().ink).size().x
}

fn put(ui: &Ui, at: Pos2, align: Align2, galley: Arc<Galley>) {
    let rect = align.anchor_size(at, galley.size());
    ui.painter().galley(rect.min, galley, pal().ink);
}

/// Words that are painted, and can be selected and copied like those of a label. (What is on a button can't.)
fn put_said(ui: &mut Ui, at: Pos2, align: Align2, galley: Arc<Galley>) -> Response {
    let rect = align.anchor_size(at, galley.size());
    // (On a phone a finger scrolls the page: the same as egui's own labels.)
    let sense = if ui.input(|i| i.has_touch_screen()) { Sense::click() } else { Sense::click_and_drag() };
    let id = ui.next_auto_id();
    ui.skip_ahead_auto_ids(1);
    let r = ui.interact(rect, id, sense - Sense::FOCUSABLE);
    egui::text_selection::LabelSelectionState::label_text_selection(ui, &r, rect.min, galley, pal().ink, Stroke::NONE);
    r
}

/// What was measured the last time. When it turns out different now, this frame is drawn again before it's shown.
fn measured<T: Clone + PartialEq + Send + Sync + 'static>(ui: &Ui, id: Id) -> Option<T> {
    ui.data(|d| d.get_temp::<T>(id))
}

fn remember<T: Clone + PartialEq + Send + Sync + 'static>(ui: &Ui, id: Id, before: Option<T>, now: T) {
    if before.as_ref() != Some(&now) {
        ui.data_mut(|d| d.insert_temp(id, now));
        ui.ctx().request_discard("something has another size");
    }
}

fn whole(size: Vec2) -> [i32; 2] {
    [size.x.ceil() as i32, size.y.ceil() as i32]
}

// ---------------------------------------------------------------------------------------------------------------
// The page's build.

pub fn pad<R>(ui: &mut Ui, x: f32, y: f32, body: impl FnOnce(&mut Ui) -> R) -> R {
    let wide = ui.available_width();
    Frame::new()
        .inner_margin(Margin::symmetric(x as i8, y as i8))
        .show(ui, |ui| {
            ui.set_width(wide - 2.0 * x);
            body(ui)
        })
        .inner
}

pub fn row<R>(ui: &mut Ui, gap: f32, body: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        body(ui)
    })
    .inner
}

pub fn middle<R>(ui: &mut Ui, most: f32, body: impl FnOnce(&mut Ui) -> R) -> R {
    let all = ui.available_width();
    let wide = all.min(most);
    let place = Rect::from_min_size(ui.cursor().min + vec2((all - wide) / 2.0, 0.0), vec2(wide, f32::INFINITY));
    ui.scope_builder(UiBuilder::new().max_rect(place).layout(Layout::top_down(Align::Min)), |ui| {
        ui.set_width(wide);
        body(ui)
    })
    .inner
}

fn cell<R>(ui: &mut Ui, at: Pos2, wide: f32, salt: usize, body: impl FnOnce(&mut Ui) -> R) -> (Rect, R) {
    let place = Rect::from_min_size(at, vec2(wide, f32::INFINITY));
    let mut child = ui.new_child(UiBuilder::new().id_salt(salt).max_rect(place).layout(Layout::top_down(Align::Min)));
    let r = body(&mut child);
    (child.min_rect(), r)
}

pub fn two<A, B>(ui: &mut Ui, left: impl FnOnce(&mut Ui) -> A, right: impl FnOnce(&mut Ui) -> B) -> (A, B) {
    let (at, wide) = (ui.cursor().min, ui.available_width());
    let side = 400.0;
    let ((a, l), (b, r)) = if narrow(ui) {
        let (a, l) = cell(ui, at, wide, 0, left);
        ((a, l), cell(ui, pos2(at.x, a.max.y + 32.0), wide, 1, right))
    } else {
        let first = cell(ui, at, wide - side - 32.0, 0, left);
        (first, cell(ui, pos2(at.x + wide - side, at.y), side, 1, right))
    };
    ui.allocate_rect(Rect::from_min_max(at, pos2(at.x + wide, a.max.y.max(b.max.y))), Sense::hover());
    (l, r)
}

/// `left` gets how high the right one is (0 when they are below each other), to be as high itself.
pub fn two_even<A, B>(ui: &mut Ui, left: impl FnOnce(&mut Ui, f32) -> A, right: impl FnOnce(&mut Ui) -> B) -> (A, B) {
    let id = ui.next_auto_id().with("even");
    let before = measured::<i32>(ui, id);
    let high = if narrow(ui) { 0.0 } else { before.unwrap_or(0) as f32 };
    let mut now = 0;
    let both = two(ui, |ui| left(ui, high), |ui| {
        let b = right(ui);
        now = ui.min_rect().height().round() as i32;
        b
    });
    remember(ui, id, before, now);
    both
}

/// How wide a column is: so much, or its part of what is left.
#[derive(Clone, Copy)]
pub enum Col {
    Wide(f32),
    Part(f32),
}

pub fn columns(ui: &mut Ui, gap: f32, cols: &[Col], mut body: impl FnMut(&mut Ui, usize)) {
    let id = ui.next_auto_id().with("columns");
    let before = measured::<Vec<i32>>(ui, id).filter(|h| h.len() == cols.len());
    let (at, wide) = (ui.cursor().min, ui.available_width());
    let fixed: f32 = cols.iter().map(|c| if let Col::Wide(w) = c { *w } else { 0.0 }).sum();
    let parts: f32 = cols.iter().map(|c| if let Col::Part(p) = c { *p } else { 0.0 }).sum();
    let free = (wide - fixed - gap * cols.len().saturating_sub(1) as f32).max(0.0);
    let high = before.iter().flatten().max().copied().unwrap_or(0) as f32;
    let (mut x, mut now, mut bottom) = (at.x, Vec::new(), at.y);
    for (n, c) in cols.iter().enumerate() {
        let w = match c {
            Col::Wide(w) => *w,
            Col::Part(p) => free * p / parts.max(0.001),
        };
        let own = before.as_ref().map_or(high, |h| h[n] as f32);
        let (rect, ()) = cell(ui, pos2(x, at.y + ((high - own) / 2.0).floor()), w, n, |ui| body(ui, n));
        now.push(rect.height().ceil() as i32);
        bottom = bottom.max(rect.max.y);
        x += w + gap;
    }
    ui.allocate_rect(Rect::from_min_max(at, pos2(at.x + wide, bottom)), Sense::hover());
    remember(ui, id, before, now);
}

pub fn sides<A, B>(ui: &mut Ui, least: f32, left: impl FnOnce(&mut Ui) -> A, right: impl FnOnce(&mut Ui) -> B) -> (A, B) {
    let gap = 10.0;
    let id = ui.next_auto_id().with("sides");
    let before = measured::<[[i32; 2]; 2]>(ui, id);
    let (at, wide) = (ui.cursor().min, ui.available_width());
    let [[_, lh], [rw, rh]] = before.unwrap_or_default().map(|s| s.map(|n| n as f32));
    let beside = rw == 0.0 || rw + gap + least <= wide;
    let high = lh.max(rh);
    let (l_wide, l_y) = if beside { (wide - rw - if rw > 0.0 { gap } else { 0.0 }, at.y + ((high - lh) / 2.0).floor()) } else { (wide, at.y) };
    let (l, a) = cell(ui, pos2(at.x, l_y), l_wide, 0, left);
    let r_at = if beside { pos2(at.x + wide - rw, at.y + ((high - rh) / 2.0).floor()) } else { pos2(at.x, l.max.y + gap) };
    let (r, b) = cell(ui, r_at, wide, 1, |ui| row(ui, gap, right));
    ui.allocate_rect(Rect::from_min_max(at, pos2(at.x + wide, l.max.y.max(r.max.y))), Sense::hover());
    remember(ui, id, before, [whole(l.size()), whole(r.size())]);
    (a, b)
}

// ---------------------------------------------------------------------------------------------------------------
// Words.

/// How high a line is: half as much again as its letters.
fn line_high(font: &FontId) -> f32 {
    (font.size * 1.5).round()
}

pub fn text(ui: &mut Ui, words: impl Into<String>, font: FontId, color: Color32) -> Response {
    let high = line_high(&font);
    ui.add(egui::Label::new(RichText::new(words).font(font).color(color).line_height(Some(high))).wrap())
}

pub fn usual(ui: &mut Ui, words: impl Into<String>) -> Response {
    text(ui, words, font(USUAL), pal().ink)
}

pub fn strong(ui: &mut Ui, words: impl Into<String>) -> Response {
    text(ui, words, bold(USUAL), pal().ink)
}

pub fn fine(ui: &mut Ui, words: impl Into<String>) -> Response {
    text(ui, words, font(FINE), pal().soft)
}

pub fn title(ui: &mut Ui, words: impl Into<String>) -> Response {
    let size = if phone(ui) { 29.0 } else { 38.0 };
    let words = RichText::new(words).font(house(size)).color(pal().deep).line_height(Some((size * 1.15f32).round()));
    ui.add(egui::Label::new(words).wrap())
}

/// The title of a page with what there is to say about it, small and next to it. Below it where there is too little room.
pub fn headed(ui: &mut Ui, words: &str, small: &str) {
    let size = 38.0;
    let (at, wide) = (ui.cursor().min, ui.available_width());
    let left = width_of(ui, words, house(size)).ceil() + 20.0;
    let room = wide - left;
    let one = width_of(ui, small, font(FINE)) <= room;
    if narrow(ui) || (!one && room < 340.0) {
        title(ui, words);
        ui.add_space(4.0);
        fine(ui, small);
        return;
    }
    let (a, _) = cell(ui, at, left, 0, |ui| title(ui, words));
    // (On the line the title stands on; more lines than one beside the middle of it.)
    let (b, _) = cell(ui, at + vec2(left, if one { 19.0 } else { 2.0 }), room, 1, |ui| fine(ui, small));
    ui.allocate_rect(Rect::from_min_max(at, pos2(at.x + wide, a.max.y.max(b.max.y))), Sense::hover());
}

pub fn heading(ui: &mut Ui, words: impl Into<String>) -> Response {
    text(ui, words, house(21.0), pal().deep)
}

pub fn lead(ui: &mut Ui, words: impl Into<String>) {
    ui.add_space(8.0);
    ui.scope(|ui| {
        ui.set_max_width(ui.available_width().min(467.0));
        text(ui, words, font(USUAL), pal().soft);
    });
}

pub fn rich(ui: &mut Ui, parts: &[(&str, FontId, Color32)]) -> Response {
    let mut job = LayoutJob::default();
    let high = parts.iter().map(|(_, f, _)| line_high(f)).fold(0.0, f32::max);
    for (words, font, color) in parts {
        job.append(words, 0.0, TextFormat { font_id: font.clone(), color: *color, line_height: Some(high), valign: Align::Center, ..Default::default() });
    }
    ui.add(egui::Label::new(job).wrap())
}

pub fn key_cap(ui: &mut Ui, key: &str) {
    let galley = ui.painter().layout_no_wrap(key.into(), mono(13.0), pal().ink);
    let (rect, _) = ui.allocate_exact_size(vec2(galley.size().x + 14.0, 20.0), Sense::hover());
    ui.painter().rect(rect, 4, pal().card, Stroke::new(1.0, pal().line), StrokeKind::Inside);
    put(ui, rect.center(), Align2::CENTER_CENTER, galley);
}

pub fn facts(ui: &mut Ui, all: &[(&str, &str)]) {
    let beside = if phone(ui) { 2 } else { 4 };
    for (n, some) in all.chunks(beside).enumerate() {
        if n > 0 {
            ui.add_space(18.0);
        }
        columns(ui, 18.0, &vec![Col::Part(1.0); beside], |ui, n| {
            if let Some((what, value)) = some.get(n) {
                fine(ui, *what);
                ui.add_space(2.0);
                strong(ui, *value);
            }
        });
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Boxes.

pub fn sheet<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    let wide = ui.available_width();
    let ground = ui.painter().add(Shape::Noop);
    let r = ui.scope(|ui| {
        ui.set_width(wide);
        body(ui)
    });
    let own = r.response.rect.height();
    // (`beside` wants to know how high the first sheet of a column is by itself, and says how high it has to be.)
    let least = ui.data_mut(|d| d.get_temp::<Even>(Even::id()).filter(|e| e.own.is_none()).map(|e| {
        d.insert_temp(Even::id(), Even { own: Some(own), ..e });
        e.least
    }));
    let rect = Rect::from_min_size(r.response.rect.min, vec2(wide, own.max(least.unwrap_or(0.0))));
    if rect.height() > own {
        ui.add_space(rect.height() - own);
    }
    ui.painter().set(ground, Shape::rect_filled(rect, ROUND, pal().card));
    ui.painter().rect_stroke(rect, ROUND, Stroke::new(1.0, pal().line), StrokeKind::Inside);
    r.inner
}

/// What `beside` and the sheets in it tell each other.
#[derive(Clone, Copy, Default)]
struct Even {
    least: f32,
    own: Option<f32>,
}

impl Even {
    fn id() -> Id {
        Id::unique("sheets of the same height")
    }
}

/// Next to each other, each from the top; sheets all end at the same height. (`columns` puts what is in them in the
/// middle of the height.) Gives where they are.
pub fn beside(ui: &mut Ui, gap: f32, parts: &[f32], mut body: impl FnMut(&mut Ui, usize)) -> Rect {
    let id = ui.next_auto_id().with("sheets");
    let before = measured::<i32>(ui, id);
    let (at, wide) = (ui.cursor().min, ui.available_width());
    let free = wide - gap * parts.len().saturating_sub(1) as f32;
    let (mut x, mut bottom, mut high) = (at.x, at.y, 0.0f32);
    for (n, part) in parts.iter().enumerate() {
        let own = free * part / parts.iter().sum::<f32>();
        let place = Rect::from_min_size(pos2(x, at.y), vec2(own, f32::INFINITY));
        let mut child = ui.new_child(UiBuilder::new().id_salt(n).max_rect(place).layout(Layout::top_down(Align::Min)));
        child.set_width(own);
        let outer = ui.data_mut(|d| {
            let outer = d.get_temp::<Even>(Even::id());
            d.insert_temp(Even::id(), Even { least: before.unwrap_or(0) as f32, own: None });
            outer
        });
        body(&mut child, n);
        ui.data_mut(|d| {
            high = high.max(d.get_temp::<Even>(Even::id()).and_then(|e| e.own).unwrap_or(0.0));
            match outer {
                Some(e) => drop(d.insert_temp(Even::id(), e)),
                None => d.remove::<Even>(Even::id()),
            };
        });
        bottom = bottom.max(child.min_rect().max.y);
        x += own + gap;
    }
    remember(ui, id, before, high.round() as i32);
    let all = Rect::from_min_max(at, pos2(at.x + wide, bottom));
    ui.allocate_rect(all, Sense::hover());
    all
}

/// The line between two parts of a sheet.
pub fn part_line(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect.shrink2(vec2(1.0, 0.0)), 0.0, pal().part_line);
}

pub fn part<R>(ui: &mut Ui, x: f32, y: f32, body: impl FnOnce(&mut Ui) -> R) -> R {
    part_line(ui);
    pad(ui, x, y, body)
}

/// `buttons`: at the right. With nothing there: `|_| {}`.
pub fn sheet_head<R>(ui: &mut Ui, words: &str, small: &str, buttons: impl FnOnce(&mut Ui) -> R) -> R {
    let least = width_of(ui, words, house(21.0)) + if small.is_empty() { 0.0 } else { 12.0 + width_of(ui, small, font(FINE)) };
    pad(ui, 20.0, 16.0, |ui| {
        let left = |ui: &mut Ui| {
            row(ui, 10.0, |ui| {
                heading(ui, words);
                if !small.is_empty() {
                    fine(ui, small);
                }
            })
        };
        let least = least.min(ui.available_width());
        sides(ui, least, left, buttons).1
    })
}

pub fn sheet_foot(ui: &mut Ui, words: &str) {
    let ground = ui.painter().add(Shape::Noop);
    let r = ui.scope(|ui| part(ui, 20.0, 14.0, |ui| fine(ui, words))).response.rect;
    let mut rect = r.shrink2(vec2(1.0, 0.0));
    (rect.min.y, rect.max.y) = (r.min.y + 1.0, r.max.y - 1.0);
    let low = ROUND - 1;
    ui.painter().set(ground, Shape::rect_filled(rect, CornerRadius { nw: 0, ne: 0, sw: low, se: low }, pal().ground));
}

pub fn label<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    let wide = ui.available_width();
    let ground = ui.painter().add(Shape::Noop);
    let r = ui.scope(|ui| {
        ui.set_width(wide);
        body(ui)
    });
    let rect = Rect::from_min_size(r.response.rect.min, vec2(wide, r.response.rect.height()));
    // (The mock's shadow is 18 smaller than the label on every side, which only shows it below.)
    let shadow = egui::Shadow { offset: [0, 14], blur: 68, spread: 0, color: pal().panel.gamma_multiply(0.33) };
    let shapes = vec![
        shadow.as_shape(rect.shrink(18.0), ROUND).into(),
        Shape::rect_filled(rect, ROUND, pal().card),
        Shape::rect_stroke(rect, ROUND, Stroke::new(1.0, pal().line), StrokeKind::Outside),
    ];
    ui.painter().set(ground, Shape::Vec(shapes));
    r.inner
}

pub fn label_head<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    let ground = ui.painter().add(Shape::Noop);
    let r = ui.scope(|ui| {
        ui.visuals_mut().text_cursor.stroke.color = WHITE;
        ui.visuals_mut().selection.bg_fill = pal().sky;
        // (The colour of a field's hint: egui takes no other.)
        ui.visuals_mut().weak_text_color = Some(pal().on_deep_hint);
        ui.add_space(18.0);
        let inner = pad(ui, 22.0, 0.0, body);
        ui.add_space(20.0);
        inner
    });
    ui.painter().set(ground, Shape::rect_filled(r.response.rect, CornerRadius { nw: ROUND, ne: ROUND, sw: 0, se: 0 }, pal().panel));
    r.inner
}

pub fn label_words(ui: &mut Ui, name: &str, message: &str) {
    ui.add(egui::Label::new(RichText::new(name).font(house(25.0)).color(WHITE).line_height(Some(30.0))).wrap());
    if !message.is_empty() {
        ui.add_space(4.0);
        text(ui, message, font(USUAL), pal().on_deep);
    }
}

/// The two fields on a label's head; the message grows with what is in it. `most`: letters in each.
pub fn label_fields(ui: &mut Ui, id: &str, name: (&mut String, &str), message: (&mut String, &str), most: (usize, usize)) {
    on_deep(ui, Id::unique((id, "name")), name.0, name.1, house(25.0), 34.0, most.0, false);
    ui.add_space(10.0);
    on_deep(ui, Id::unique((id, "message")), message.0, message.1, font(USUAL), 32.0, most.1, true);
}

#[allow(clippy::too_many_arguments)]
fn on_deep(ui: &mut Ui, id: Id, value: &mut String, hint: &str, letters: FontId, high: f32, most: usize, lines: bool) {
    let wide = ui.available_width();
    let edit = if lines { egui::TextEdit::multiline(value).desired_rows(1) } else { egui::TextEdit::singleline(value) };
    let text_high = ui.fonts_mut(|f| f.row_height(&letters));
    let edit = edit
        .id(id)
        .frame(Frame::NONE.inner_margin(Margin { top: (high - text_high - if lines { 7.0 } else { 3.0 }).max(0.0) as i8, ..Margin::ZERO }))
        .desired_width(wide)
        .min_size(vec2(wide, high))
        .font(letters.clone())
        .text_color(WHITE)
        .hint_text(RichText::new(hint).font(letters))
        .char_limit(most);
    let r = ui.add(edit);
    tell(&r, Role::TextInput, true, hint);
    let (rect, _) = ui.allocate_exact_size(vec2(wide, 1.0), Sense::hover());
    let focus = r.has_focus();
    let line = Rect::from_min_max(rect.min - vec2(0.0, if focus { 1.0 } else { 0.0 }), rect.max);
    ui.painter().rect_filled(line, 0.0, if focus { WHITE } else { Color32::from_white_alpha(0x55) });
}

pub fn perforation(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 2.0), Sense::hover());
    let p = ui.painter();
    let y = rect.center().y;
    p.extend(Shape::dashed_line(&[pos2(rect.min.x + 16.0, y), pos2(rect.max.x - 16.0, y)], Stroke::new(2.0, pal().line), 6.0, 4.0));
    // (Half a round hole at each edge, over the label's own edge.)
    for (x, side) in [(rect.min.x - 1.0, 0.0), (rect.max.x + 1.0, -12.0)] {
        let half = p.with_clip_rect(Rect::from_min_size(pos2(x + side, y - 12.0), vec2(12.0, 24.0)).intersect(p.clip_rect()));
        half.circle(pos2(x, y), 9.5, pal().ground, Stroke::new(1.0, pal().line));
    }
}

/// How something to know is meant.
#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    /// Pale blue: only something to know.
    Plain,
    Warn,
    Good,
    Bad,
}

pub fn notice<A, B>(ui: &mut Ui, tone: Tone, words: impl FnOnce(&mut Ui) -> A, buttons: impl FnOnce(&mut Ui) -> B) -> (A, B) {
    let (fill, edge) = match tone {
        Tone::Plain => (pal().pale, pal().pale),
        Tone::Warn => (pal().warn, pal().warn_line),
        Tone::Good => (pal().good_pale, pal().good_line),
        Tone::Bad => (pal().bad_pale, pal().bad_line),
    };
    let wide = ui.available_width();
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, edge))
        .corner_radius(ROUND_SMALL)
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(wide - 30.0);
            sides(ui, 220.0, words, buttons)
        })
        .inner
}

/// Something went wrong, in one sentence.
pub fn wrong(ui: &mut Ui, words: &str) {
    notice(ui, Tone::Bad, |ui| text(ui, words, bold(USUAL), pal().bad), |_| {});
}

/// An arrow that points down, or up when open.
fn fold_mark(ui: &Ui, at: Pos2, open: bool, color: Color32) {
    let d = if open { -2.5 } else { 2.5 };
    ui.painter().add(Shape::line(vec![at + vec2(-5.0, -d), at + vec2(0.0, d), at + vec2(5.0, -d)], Stroke::new(1.5, color)));
}

pub fn encrypted(ui: &mut Ui, words: &str, more: &str) {
    let id = ui.next_auto_id().with("folded open");
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let wide = ui.available_width();
    let galley = ui.painter().layout(words.into(), font(USUAL), pal().good_deep, wide - 37.0 - 32.0);
    let (rect, r) = ui.allocate_exact_size(vec2(wide, galley.size().y.max(17.0) + 23.0), Sense::click());
    let r = hand(r);
    tell(&r, Role::DisclosureTriangle, true, words);
    ui.painter().rect_filled(rect, ROUND_SMALL, if r.hovered() { pal().good_over } else { pal().good_pale });
    let lock = pos2(rect.min.x + 12.0, rect.center().y - 9.0);
    let bow = (0..=12).map(|n| std::f32::consts::PI * n as f32 / 12.0).map(|a| lock + vec2(7.5 - 3.5 * a.cos(), 5.0 - 3.5 * a.sin()));
    let mut line = vec![lock + vec2(4.0, 8.0)];
    line.extend(bow);
    line.push(lock + vec2(11.0, 8.0));
    ui.painter().add(Shape::line(line, Stroke::new(2.0, pal().good)));
    ui.painter().rect_filled(Rect::from_min_size(lock + vec2(1.0, 8.0), vec2(13.0, 9.0)), 2, pal().good);
    put(ui, pos2(rect.min.x + 37.0, rect.center().y), Align2::LEFT_CENTER, galley);
    fold_mark(ui, pos2(rect.max.x - 19.0, rect.center().y), open, pal().good);
    ring(ui, &r, ROUND_SMALL, pal().sky);
    if r.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    if open {
        ui.add_space(8.0);
        Frame::new().stroke(Stroke::new(1.0, pal().good_line)).corner_radius(ROUND_SMALL).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
            ui.set_width(wide - 30.0);
            fine(ui, more);
        });
    }
}

/// How high the foot of a drop area is: its words stand where the foot of a list of files has them.
const DROP_FOOT: f32 = 48.0;

/// The box files are dropped on, its body in the middle. `high`: the least it is. `release`: what to do, while files hang
/// above the page (`v.hovering()`); that takes the place of the body, which keeps its room. `foot`: at the bottom; not on
/// a phone, where nothing is dropped.
pub fn drop_area<R>(ui: &mut Ui, high: f32, release: Option<&str>, body: impl FnOnce(&mut Ui) -> R, foot: impl FnOnce(&mut Ui)) -> (Response, R) {
    let small = phone(ui);
    let side = if small { 26.0 } else if narrow(ui) { 34.0 } else { 50.0 };
    let id = ui.next_auto_id().with("drop area");
    let before = measured::<i32>(ui, id);
    let inner = before.unwrap_or(0) as f32;
    let (at, wide) = (ui.cursor().min, ui.available_width());
    let high = high.max(inner + side + if small { side } else { side.max(DROP_FOOT + 12.0) });
    // (Not reached with Tab: the buttons in it are.)
    let (rect, r) = ui.allocate_exact_size(vec2(wide, high), Sense::CLICK);
    ui.painter().rect_filled(rect, ROUND, if release.is_some() { pal().pale_over } else { pal().pale });
    if release.is_some() {
        ui.painter().rect_stroke(rect, ROUND, Stroke::new(2.0, pal().sky), StrokeKind::Inside);
    } else if !small {
        let edge = rounded(rect.shrink(1.0), ROUND as f32 - 1.0);
        ui.painter().extend(Shape::dashed_line(&edge, Stroke::new(2.0, if r.contains_pointer() { pal().sky } else { pal().dashes }), 6.0, 4.0));
    }
    // (In the middle, but no lower than in a box of the usual height: it stays where it is when what is beside it grows.)
    let top = if small { side } else { ((high - DROP_FOOT - inner) / 2.0).floor().clamp(side, 206.0) };
    let hidden = |ui: &mut Ui| {
        if release.is_some() {
            ui.set_opacity(0.0);
        }
    };
    let (now, a) = cell(ui, at + vec2(side, top), wide - 2.0 * side, 0, |ui| {
        hidden(ui);
        body(ui)
    });
    if !small {
        cell(ui, pos2(at.x + side, rect.max.y - DROP_FOOT / 2.0 - 10.0), wide - 2.0 * side, 1, |ui| {
            hidden(ui);
            foot(ui);
        });
    }
    if let Some(words) = release {
        let mark = pos2(rect.center().x, at.y + top + 34.0);
        paint_upload(ui.painter(), mark, pal().sky, pal().on_primary);
        let words = one_line(ui, words, house(30.0), pal().deep, wide - 2.0 * side);
        put(ui, mark + vec2(0.0, 34.0 + 20.0 + 17.0), Align2::CENTER_CENTER, words);
    }
    remember(ui, id, before, now.height().ceil() as i32);
    (hand(r), a)
}

/// A row in the middle of the width.
pub fn row_middle<R>(ui: &mut Ui, gap: f32, body: impl FnOnce(&mut Ui) -> R) -> R {
    let id = ui.next_auto_id().with("row in the middle");
    let before = measured::<i32>(ui, id);
    let all = ui.available_width();
    let mut wide = 0;
    let r = middle(ui, before.map_or(all, |w| w as f32), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            let r = body(ui);
            wide = ui.min_rect().width().ceil() as i32;
            r
        })
        .inner
    });
    remember(ui, id, before, wide);
    r
}

/// The way around a rectangle with round corners, back to where it began.
pub fn rounded(rect: Rect, r: f32) -> Vec<Pos2> {
    use std::f32::consts::FRAC_PI_2;
    let corners = [(rect.right_top() + vec2(-r, r), 3.0), (rect.right_bottom() + vec2(-r, -r), 0.0), (rect.left_bottom() + vec2(r, -r), 1.0), (rect.left_top() + vec2(r, r), 2.0)];
    let mut points: Vec<Pos2> = corners.iter().flat_map(|(c, turn)| (0..=8).map(move |n| (turn + n as f32 / 8.0) * FRAC_PI_2).map(move |a| *c + r * vec2(a.cos(), a.sin()))).collect();
    points.push(points[0]);
    points
}

// ---------------------------------------------------------------------------------------------------------------
// To press.

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Plain,
    Blue,
    Go,
    Danger,
}

#[must_use = "`.show(ui)` draws it"]
pub struct Button<'a> {
    words: &'a str,
    kind: Kind,
    small: bool,
    on: bool,
    full: bool,
}

impl<'a> Button<'a> {
    pub fn new(words: &'a str) -> Button<'a> {
        Button { words, kind: Kind::Plain, small: false, on: true, full: false }
    }

    /// What someone most likely wants here.
    pub fn blue(self) -> Self {
        Button { kind: Kind::Blue, ..self }
    }

    /// The one large primary button of a screen; as wide as there is room.
    pub fn go(self) -> Self {
        Button { kind: Kind::Go, full: true, ..self }
    }

    /// It throws something away.
    pub fn danger(self) -> Self {
        Button { kind: Kind::Danger, ..self }
    }

    pub fn small(self) -> Self {
        Button { small: true, ..self }
    }

    pub fn full(self) -> Self {
        Button { full: true, ..self }
    }

    pub fn on(self, on: bool) -> Self {
        Button { on, ..self }
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let (side, high) = if self.small { (12.0, 34.0) } else { (17.0, if self.kind == Kind::Go { 54.0 } else { 42.0 }) };
        let letters = match self.kind {
            Kind::Go => house(21.0),
            Kind::Blue => bold(if self.small { FINE } else { USUAL }),
            _ => font(if self.small { FINE } else { USUAL }),
        };
        let room = ui.max_rect().width().min(ui.clip_rect().width());
        let galley = one_line(ui, self.words, letters, Color32::PLACEHOLDER, room - 2.0 * side);
        let wide = if self.full { ui.available_width() } else { galley.size().x + 2.0 * side };
        let (rect, r) = ui.allocate_exact_size(vec2(wide, high), press(self.on));
        tell(&r, Role::Button, self.on, self.words);
        let over = self.on && r.hovered();
        let (fill, edge, color) = match self.kind {
            _ if !self.on => (pal().off, pal().off, pal().off_text),
            Kind::Blue if over => (pal().sky_over, pal().sky, pal().on_primary),
            Kind::Blue => (pal().sky, pal().sky, pal().on_primary),
            Kind::Go if over => (pal().accent_over, pal().accent, pal().on_primary),
            Kind::Go => (pal().accent, pal().accent, pal().on_primary),
            Kind::Danger => (pal().card, if over { pal().bad } else { pal().line }, pal().bad),
            Kind::Plain if over => (pal().card, pal().sky, pal().sky),
            Kind::Plain => (pal().card, pal().line, pal().ink),
        };
        ui.painter().rect(rect, ROUND_SMALL, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
        ring(ui, &r, ROUND_SMALL, pal().sky);
        if self.on { hand(r) } else { r }
    }
}

/// Without an edge: for what matters less, and in a row of a list.
pub fn flat(ui: &mut Ui, words: &str) -> Response {
    let galley = ui.painter().layout_no_wrap(words.into(), font(USUAL), Color32::PLACEHOLDER);
    let (rect, r) = ui.allocate_exact_size(vec2((galley.size().x + 18.0).max(36.0), 36.0), Sense::click());
    tell(&r, Role::Button, true, words);
    if r.hovered() {
        ui.painter().rect_filled(rect, 6, pal().pale);
    }
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, if r.hovered() { pal().deep } else { pal().ink });
    ring(ui, &r, 6, pal().sky);
    hand(r)
}

/// The ✕ that takes something away. `words`: what it does ("Remove notes.md").
pub fn cross(ui: &mut Ui, words: &str) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::click());
    tell(&r, Role::Button, true, words);
    if r.hovered() {
        ui.painter().rect_filled(rect, 6, pal().pale);
    }
    let stroke = Stroke::new(1.5, if r.hovered() { pal().deep } else { pal().ink });
    for d in [vec2(5.0, 5.0), vec2(5.0, -5.0)] {
        ui.painter().line_segment([rect.center() - d, rect.center() + d], stroke);
    }
    ring(ui, &r, 6, pal().sky);
    hand(r).on_hover_text(words)
}

/// Underlined words that do something. `size`: `USUAL` or `FINE`.
pub fn link(ui: &mut Ui, words: &str, size: f32) -> Response {
    let galley = ui.painter().layout(words.into(), font(size), pal().sky_over, ui.available_width());
    let (rect, r) = ui.allocate_exact_size(galley.size(), Sense::click());
    tell(&r, Role::Link, true, words);
    for row in &galley.rows {
        let row = row.rect().translate(rect.min.to_vec2());
        ui.painter().hline(row.x_range(), row.max.y - 1.0, Stroke::new(1.0, pal().sky_over));
    }
    ui.painter().galley(rect.min, galley, pal().sky_over);
    ring(ui, &r, 3, pal().sky);
    hand(r)
}

/// How wide each choice is: as wide as the others, or as its words need. None: they don't fit next to each other.
fn shares(wide: f32, needs: &[f32]) -> Option<Vec<f32>> {
    let mut out = needs.to_vec();
    let mut wider = vec![false; needs.len()];
    loop {
        let taken: f32 = needs.iter().zip(&wider).filter(|(_, w)| **w).map(|(n, _)| n).sum();
        let others = wider.iter().filter(|w| !**w).count();
        if others == 0 {
            return (taken <= wide).then_some(out);
        }
        let each = (wide - taken) / others as f32;
        let more: Vec<usize> = (0..needs.len()).filter(|n| !wider[*n] && needs[*n] > each).collect();
        if more.is_empty() {
            (0..needs.len()).filter(|n| !wider[*n]).for_each(|n| out[n] = each);
            return Some(out);
        }
        more.iter().for_each(|n| wider[*n] = true);
    }
}

pub fn segments<T: Clone + PartialEq>(ui: &mut Ui, now: &mut T, choices: &[(T, String)]) -> bool {
    let wide = ui.available_width();
    let needs: Vec<f32> = choices.iter().map(|(_, s)| (width_of(ui, s, bold(FINE)) + 10.0).ceil()).collect();
    // (Where they don't fit next to each other: as few rows as they need, with choices of the same width.)
    let widest = needs.iter().copied().fold(0.0, f32::max);
    let rows = (2..choices.len()).find(|rows| widest <= (wide - 8.0) / choices.len().div_ceil(*rows) as f32).unwrap_or(choices.len()).max(1);
    let (beside, lines) = match shares(wide - 8.0, &needs) {
        Some(all) => (all, 1),
        None => (vec![(wide - 8.0) / choices.len().div_ceil(rows) as f32; choices.len()], rows),
    };
    let in_row = choices.len().div_ceil(lines);
    let (rect, _) = ui.allocate_exact_size(vec2(wide, 34.0 * lines as f32 + 8.0), Sense::hover());
    ui.painter().rect(rect, ROUND_SMALL, pal().ground, Stroke::new(1.0, pal().line), StrokeKind::Inside);
    let mut at = rect.min + vec2(4.0, 4.0);
    let mut changed = false;
    for (n, (value, words)) in choices.iter().enumerate() {
        let one = Rect::from_min_size(at, vec2(beside[n], 34.0));
        at = if (n + 1) % in_row == 0 { pos2(rect.min.x + 4.0, at.y + 34.0) } else { at + vec2(one.width(), 0.0) };
        let r = ui.allocate_rect_in(one);
        let chosen = value == now;
        r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, words));
        if chosen {
            ui.painter().rect_filled(one, 6, pal().sky);
        }
        let color = if chosen { pal().on_primary } else if r.hovered() { pal().ink } else { pal().soft };
        put(ui, one.center(), Align2::CENTER_CENTER, one_line(ui, words, if chosen { bold(FINE) } else { font(FINE) }, color, one.width() - 6.0));
        ring(ui, &r, 6, pal().sky);
        if hand(r).clicked() && !chosen {
            *now = value.clone();
            changed = true;
        }
    }
    changed
}

trait Within {
    fn allocate_rect_in(&mut self, rect: Rect) -> Response;
}
impl Within for Ui {
    /// Something to press inside what was allocated already.
    fn allocate_rect_in(&mut self, rect: Rect) -> Response {
        let id = self.next_auto_id();
        self.skip_ahead_auto_ids(1);
        self.interact(rect, id, Sense::click())
    }
}

/// Large cards: the value, what it is, and what that means.
pub fn options<T: Clone + PartialEq>(ui: &mut Ui, now: &mut T, choices: &[(T, &str, &str)]) -> bool {
    let mut changed = false;
    let mut card = |ui: &mut Ui, (value, words, small): &(T, &str, &str), high: f32| -> f32 {
        let wide = ui.available_width();
        let chosen = value == now;
        let back = ui.painter().add(Shape::Noop);
        let id = ui.next_auto_id();
        ui.skip_ahead_auto_ids(1);
        let at = ui.cursor().min;
        let need = ui
            .scope(|ui| {
                pad(ui, 14.0, 12.0, |ui| {
                    strong(ui, *words);
                    fine(ui, *small);
                })
            })
            .response
            .rect
            .height();
        let rect = Rect::from_min_size(at, vec2(wide, need.max(high)));
        let r = ui.interact(rect, id, Sense::click());
        r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, chosen, *words));
        let edge = if chosen { Stroke::new(2.0, pal().sky) } else { Stroke::new(1.0, if r.hovered() { pal().sky } else { pal().line }) };
        let shapes = vec![Shape::rect_filled(rect, ROUND_SMALL, if chosen { pal().pale } else { pal().card }), Shape::rect_stroke(rect, ROUND_SMALL, edge, StrokeKind::Inside)];
        ui.painter().set(back, Shape::Vec(shapes));
        ring(ui, &r, ROUND_SMALL, pal().sky);
        if hand(r).clicked() && !chosen {
            *now = value.clone();
            changed = true;
        }
        need
    };
    if narrow(ui) {
        for (n, c) in choices.iter().enumerate() {
            if n > 0 {
                ui.add_space(10.0);
            }
            card(ui, c, 0.0);
        }
    } else {
        let id = ui.next_auto_id().with("cards");
        let before = measured::<i32>(ui, id);
        let mut high = 0.0f32;
        columns(ui, 10.0, &vec![Col::Part(1.0); choices.len()], |ui, n| high = high.max(card(ui, &choices[n], before.unwrap_or(0) as f32)));
        remember(ui, id, before, high.ceil() as i32);
    }
    changed
}

pub fn setting(ui: &mut Ui, words: &str, small: &str) {
    let least = width_of(ui, words, bold(USUAL)) + 2.0;
    sides(ui, least, |ui| strong(ui, words), |ui| fine(ui, small));
    ui.add_space(8.0);
}

/// A question with a short answer: the field, for a number, is at its right. `small`: under the question.
pub fn short_field(ui: &mut Ui, words: &str, small: &str, field: Field, value: &mut String) -> Response {
    let least = width_of(ui, words, bold(USUAL)).max(width_of(ui, small, font(FINE))) + 2.0;
    let left = |ui: &mut Ui| {
        strong(ui, words);
        fine(ui, small);
    };
    sides(ui, least, left, |ui| {
        ui.scope(|ui| {
            ui.set_max_width(96.0);
            field.show(ui, value)
        })
        .inner
    })
    .1
}

/// True when it was switched.
pub fn switch(ui: &mut Ui, words: &str, on: &mut bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(44.0, 25.0), Sense::click());
    r.widget_info(|| WidgetInfo::selected(Role::Switch, true, *on, words));
    let r = hand(r);
    if r.clicked() {
        *on = !*on;
    }
    let way = ui.ctx().animate_bool(r.id.with("way"), *on);
    ui.painter().rect_filled(rect, 13, if *on { pal().sky } else { pal().switch_off });
    ui.painter().circle_filled(pos2(rect.min.x + 12.5 + 19.0 * way, rect.center().y), 9.5, WHITE);
    ring(ui, &r, 13, pal().sky);
    r.clicked()
}

pub fn switch_line(ui: &mut Ui, words: &str, on: &mut bool) -> bool {
    sides(ui, width_of(ui, words, bold(USUAL)), |ui| strong(ui, words), |ui| switch(ui, words, on)).1
}

// ---------------------------------------------------------------------------------------------------------------
// To fill in.

#[must_use = "`.show(ui, &mut value)` draws it"]
pub struct Field<'a> {
    id: Id,
    hint: &'a str,
    mono: bool,
    secret: bool,
    wrong: bool,
    on: bool,
    most: usize,
}

impl<'a> Field<'a> {
    /// `id`: another one for each field of the page.
    pub fn new(id: impl std::hash::Hash + std::fmt::Debug) -> Field<'a> {
        Field { id: Id::unique(id), hint: "", mono: false, secret: false, wrong: false, on: true, most: 1000 }
    }

    pub fn id(&self) -> Id {
        self.id
    }

    pub fn hint(self, hint: &'a str) -> Self {
        Field { hint, ..self }
    }

    /// For passwords and codes: every letter as wide, so none is mistaken for another.
    pub fn mono(self) -> Self {
        Field { mono: true, ..self }
    }

    /// Dots instead of letters.
    pub fn secret(self, secret: bool) -> Self {
        Field { secret, ..self }
    }

    /// What is in it isn't right: a red edge.
    pub fn wrong(self, wrong: bool) -> Self {
        Field { wrong, ..self }
    }

    pub fn on(self, on: bool) -> Self {
        Field { on, ..self }
    }

    /// Letters it takes at most.
    pub fn most(self, most: usize) -> Self {
        Field { most, ..self }
    }

    /// As wide as there is room. `entered(ui, &response)`: Enter was pressed in it.
    pub fn show(self, ui: &mut Ui, value: &mut String) -> Response {
        let wide = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(vec2(wide, 42.0), Sense::hover());
        let edge = if self.wrong { pal().bad } else { pal().line };
        ui.painter().rect(rect, ROUND_SMALL, if self.on { pal().card } else { pal().ground }, Stroke::new(1.0, edge), StrokeKind::Inside);
        let inner = rect.shrink2(vec2(13.0, 1.0));
        let mut child = ui.new_child(UiBuilder::new().max_rect(inner).layout(Layout::left_to_right(Align::Center)));
        child.set_clip_rect(ui.clip_rect().intersect(rect.shrink(1.0)));
        // (A password that was made is to be read whole: a long one gets smaller letters, down to where they can't be read.)
        let whole = |size: f32| ui.painter().layout_no_wrap(value.clone(), mono(size), pal().ink).size().x <= inner.width() - 2.0;
        let small = if self.mono && !self.secret { (0..4).map(|n| FINE - n as f32).find(|s| whole(*s)).unwrap_or(FINE - 3.0) } else { FINE };
        let letters = if self.mono { mono(small) } else { font(USUAL) };
        let edit = egui::TextEdit::singleline(value)
            .id(self.id)
            .frame(Frame::NONE)
            .min_size(inner.size())
            .desired_width(inner.width())
            .align(Align2::LEFT_CENTER)
            .font(letters)
            .text_color(if self.on { pal().ink } else { pal().soft })
            .hint_text(RichText::new(self.hint).font(font(USUAL)))
            .password(self.secret)
            .char_limit(self.most)
            .interactive(self.on);
        let mut r = child.add(edit);
        tell(&r, Role::TextInput, self.on, self.hint);
        r.rect = rect;
        ring(ui, &r, ROUND_SMALL, pal().sky);
        r
    }

    /// With buttons at its right: `(the field's answer, that of the buttons)`.
    pub fn beside<R>(self, ui: &mut Ui, value: &mut String, buttons: impl FnOnce(&mut Ui) -> R) -> (Response, R) {
        let id = ui.next_auto_id().with("beside");
        let before = measured::<i32>(ui, id);
        let (at, wide) = (ui.cursor().min, ui.available_width());
        let side = before.unwrap_or(0) as f32;
        // (Where that leaves the field too little, the buttons go under it.)
        let under = wide - side - 6.0 < 150.0;
        let (a, r) = cell(ui, at, if under { wide } else { wide - side - 6.0 }, 0, |ui| self.show(ui, value));
        let place = if under { pos2(at.x, a.max.y + 6.0) } else { pos2(at.x + wide - side, at.y) };
        let (b, inner) = cell(ui, place, wide, 1, |ui| row(ui, 6.0, buttons));
        ui.allocate_rect(Rect::from_min_max(at, pos2(at.x + wide, a.max.y.max(b.max.y))), Sense::hover());
        remember(ui, id, before, b.width().ceil() as i32);
        (r, inner)
    }
}

/// Whether Enter was pressed in a field.
pub fn entered(ui: &Ui, r: &Response) -> bool {
    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
}

/// Many lines, without an edge of its own: it fills a sheet. It grows with what is in it.
pub fn area(ui: &mut Ui, id: &str, value: &mut String, hint: &str, high: f32, most: usize) -> Response {
    let wide = ui.available_width();
    let mut r = ui.add(
        egui::TextEdit::multiline(value)
            .id(Id::unique(id))
            .frame(Frame::NONE.inner_margin(Margin::same(22)))
            .desired_width(wide)
            .min_size(vec2(wide, high))
            .font(font(USUAL))
            .text_color(pal().ink)
            .hint_text(RichText::new(hint).font(font(USUAL)))
            .char_limit(most),
    );
    tell(&r, Role::TextInput, true, hint);
    r.rect = Rect::from_min_size(r.rect.min, vec2(wide, r.rect.height().max(high)));
    ring(ui, &r, ROUND, pal().sky);
    r
}

// ---------------------------------------------------------------------------------------------------------------
// Over the page.

fn floating() -> Frame {
    let shadow = egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: pal().panel.gamma_multiply(0.25) };
    Frame::new().fill(pal().card).stroke(Stroke::new(1.0, pal().line)).corner_radius(10).shadow(shadow)
}

/// What opens under something that is pressed; it closes when something in it is, or beside it, or with Escape.
pub fn menu(from: &Response, wide: f32, body: impl FnOnce(&mut Ui)) {
    let open = Id::unique("menu open");
    let shown = egui::Popup::menu(from).align(egui::RectAlign::BOTTOM_END).gap(6.0).frame(floating().inner_margin(Margin::same(6))).width(wide).show(|ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.set_width(wide);
        if ui.data(|d| d.get_temp::<Id>(open)) != Some(from.id) {
            ui.data_mut(|d| d.insert_temp(open, from.id));
            ui.data_mut(|d| d.insert_temp(open, true));
        }
        body(ui);
    });
    if from.ctx.data(|d| d.get_temp::<Id>(open)) == Some(from.id) {
        if from.ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            from.request_focus();
        }
        if shown.is_none() {
            from.ctx.data_mut(|d| d.remove::<Id>(open));
        }
    }
}

/// For each thing to press in a `menu` (`menu_item` does it itself): the first one gets the keyboard, once a key is
/// used. Without this Tab goes on in the page under the menu.
pub fn in_menu(ui: &Ui, r: &Response) {
    use egui::Key::{ArrowDown, Enter, Space, Tab};
    let open = Id::unique("menu open");
    if ui.data(|d| d.get_temp::<bool>(open)) == Some(true) && ui.input(|i| [ArrowDown, Enter, Space, Tab].iter().any(|k| i.key_pressed(*k))) {
        ui.data_mut(|d| d.insert_temp(open, false));
        r.request_focus();
    }
}

pub fn menu_item(ui: &mut Ui, words: &str) -> bool {
    let wide = ui.available_width();
    let (rect, r) = ui.allocate_exact_size(vec2(wide, 40.0), Sense::click());
    tell(&r, Role::Button, true, words);
    in_menu(ui, &r);
    if r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, 6, pal().pale);
    }
    put(ui, rect.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, one_line(ui, words, font(USUAL), pal().ink, wide - 24.0));
    if r.has_focus() {
        ui.painter().rect_stroke(rect, 6, Stroke::new(3.0, pal().sky), StrokeKind::Inside);
    }
    hand(r).clicked()
}

/// Someone's name with small words under it. Gives the height it took.
fn person(ui: &Ui, at: Rect, name: &str, small: &str) {
    if small.is_empty() {
        put(ui, at.left_center(), Align2::LEFT_CENTER, one_line(ui, name, font(USUAL), pal().ink, at.width()));
        return;
    }
    put(ui, at.left_center() + vec2(0.0, 1.0), Align2::LEFT_BOTTOM, one_line(ui, name, font(USUAL), pal().ink, at.width()));
    put(ui, at.left_center() + vec2(0.0, 2.0), Align2::LEFT_TOP, one_line(ui, small, font(FINE), pal().soft, at.width()));
}

/// Someone to choose out of a list. `now`: Enter takes this one.
pub fn person_item(ui: &mut Ui, name: &str, small: &str, now: bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
    tell(&r, Role::Button, true, &format!("{name}, {small}"));
    if now || r.hovered() || r.has_focus() {
        ui.painter().rect_filled(rect, ROUND_SMALL, pal().pale);
    }
    ring(ui, &r, ROUND_SMALL, pal().sky);
    person(ui, rect.shrink2(vec2(9.0, 0.0)), name, small);
    hand(r).clicked()
}

/// Someone who was chosen, with a cross to take them away again. `away`: what that does, in words.
pub fn person_line(ui: &mut Ui, name: &str, small: &str, away: &str) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), if small.is_empty() { 40.0 } else { 46.0 }), Sense::hover());
    ui.painter().rect_filled(rect, ROUND_SMALL, pal().pale);
    person(ui, Rect::from_min_max(rect.min + vec2(13.0, 0.0), rect.max - vec2(46.0, 0.0)), name, small);
    let place = Rect::from_min_max(pos2(rect.right() - 44.0, rect.top()), rect.max);
    let gone = ui.scope_builder(UiBuilder::new().max_rect(place).layout(Layout::centered_and_justified(egui::Direction::LeftToRight)), |ui| cross(ui, away).clicked()).inner;
    ui.add_space(6.0);
    gone
}

/// A question that has to be answered before something is done that can't be undone.
pub struct Question<'a> {
    pub title: &'a str,
    /// What happens then; names what goes.
    pub words: &'a str,
    pub yes: &'a str,
    pub no: &'a str,
    /// Something is thrown away: the button for yes is red.
    pub danger: bool,
}

/// A box over the page, at most so wide. True: Escape was pressed, or beside it.
pub fn over(ctx: &egui::Context, id: &str, wide: f32, body: impl FnOnce(&mut Ui)) -> bool {
    let wide = (ctx.content_rect().width() - 32.0).min(wide);
    let r = egui::Modal::new(Id::unique(("over", id))).frame(floating().corner_radius(ROUND)).backdrop_color(pal().ink.gamma_multiply(0.45)).show(ctx, |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.set_width(wide);
        pad(ui, 24.0, 22.0, body);
    });
    r.should_close()
}

/// Call it in every frame in which the question stands. Some: it was answered (Escape and beside it are no).
pub fn ask_first(ctx: &egui::Context, id: &str, q: &Question) -> Option<bool> {
    let id = Id::unique(("question", id));
    let wide = (ctx.content_rect().width() - 32.0).min(460.0);
    let mut answer = None;
    let r = egui::Modal::new(id).frame(floating().corner_radius(ROUND)).backdrop_color(pal().ink.gamma_multiply(0.45)).show(ctx, |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.set_width(wide);
        pad(ui, 24.0, 22.0, |ui| {
            text(ui, q.title, house(25.0), pal().deep);
            ui.add_space(8.0);
            usual(ui, q.words);
            ui.add_space(20.0);
            row(ui, 10.0, |ui| {
                // (Not the button that does it: Enter alone must never throw something away.)
                let no = Button::new(q.no).show(ui);
                if ui.data(|d| d.get_temp::<bool>(id)).is_none() {
                    ui.data_mut(|d| d.insert_temp(id, true));
                    no.request_focus();
                }
                if no.clicked() {
                    answer = Some(false);
                }
                let yes = Button::new(q.yes);
                if if q.danger { yes.danger() } else { yes.blue() }.show(ui).clicked() {
                    answer = Some(true);
                }
            });
        });
    });
    if r.should_close() {
        answer = Some(false);
    }
    if answer.is_some() {
        ctx.data_mut(|d| d.remove::<bool>(id));
    }
    answer
}

/// What the box that asks for a password says.
pub struct Ask<'a> {
    pub title: &'a str,
    pub words: &'a str,
    pub wrong: Option<&'a str>,
    pub button: &'a str,
    /// It was sent; the answer isn't there yet.
    pub busy: bool,
}

/// True: it was sent (with the button or Enter).
pub fn ask_password(ui: &mut Ui, id: &str, value: &mut String, ask: Ask) -> bool {
    sheet(ui, |ui| {
        pad(ui, 24.0, 22.0, |ui| {
            text(ui, ask.title, house(25.0), pal().deep);
            if !ask.words.is_empty() {
                ui.add_space(4.0);
                fine(ui, ask.words);
            }
            ui.add_space(14.0);
            let full = !value.is_empty() && !ask.busy;
            let field = Field::new(id).secret(true).mono().wrong(ask.wrong.is_some()).on(!ask.busy);
            let (r, pressed) = field.beside(ui, value, |ui| Button::new(ask.button).blue().on(full).show(ui).clicked());
            let known = Id::unique((id, "asked"));
            // (At first, and again after each try: a wrong password can be typed over at once.)
            if ask.busy {
                ui.data_mut(|d| d.insert_temp(known, false));
            } else if !ui.data(|d| d.get_temp::<bool>(known)).unwrap_or(false) {
                ui.data_mut(|d| d.insert_temp(known, true));
                r.request_focus();
            }
            if let Some(w) = ask.wrong {
                ui.add_space(8.0);
                text(ui, w, font(FINE), pal().bad);
            }
            // (Looked at again: the letters and Enter can come in the same frame.)
            !ask.busy && !value.is_empty() && (pressed || entered(ui, &r))
        })
    })
}

/// The short message at the bottom of the page; `v.toast` in `app.rs` calls for it. `strength`: from 0 to 1.
pub fn toast(ctx: &egui::Context, words: &str, strength: f32) {
    let page = ctx.content_rect();
    let layer = egui::LayerId::new(egui::Order::Tooltip, Id::unique("toast"));
    let p = ctx.layer_painter(layer);
    let galley = p.layout(words.into(), font(USUAL), WHITE.gamma_multiply(strength), (page.width() * 0.9 - 36.0).min(560.0));
    let size = galley.size() + vec2(36.0, 24.0);
    let rect = Rect::from_min_size(pos2(page.center().x - size.x / 2.0, page.max.y - 18.0 - size.y), size);
    p.rect_filled(rect, ROUND_SMALL, pal().panel.gamma_multiply(strength));
    p.galley(rect.min + vec2(18.0, 12.0), galley, WHITE);
}

// ---------------------------------------------------------------------------------------------------------------
// Files and figures.

#[derive(Clone, Copy)]
pub enum Tile<'a> {
    /// By its name: the ending is on it.
    File(&'a str),
    Folder,
    Picture(&'a TextureHandle),
}

/// What is on a file's tile: its ending when that is one, else nothing.
fn ending(name: &str) -> String {
    let e = name.rsplit_once('.').filter(|(before, _)| !before.is_empty()).map(|(_, e)| e.to_uppercase()).unwrap_or_default();
    if e.chars().count() <= 5 && e.chars().all(char::is_alphanumeric) { e } else { String::new() }
}

fn paint_tile(ui: &Ui, rect: Rect, tile: Tile) {
    let p = ui.painter();
    match tile {
        Tile::Picture(t) => {
            // (The middle of it, as large as fills the tile.)
            let size = t.size_vec2();
            let part = vec2(size.y.min(size.x) / size.x.max(1.0), size.x.min(size.y) / size.y.max(1.0)) / 2.0;
            let uv = Rect::from_min_max(pos2(0.5 - part.x, 0.5 - part.y), pos2(0.5 + part.x, 0.5 + part.y));
            p.add(egui::epaint::RectShape::filled(rect, ROUND_SMALL, WHITE).with_texture(t.id(), uv));
        }
        Tile::Folder => {
            p.rect_filled(rect, ROUND_SMALL, pal().pale);
            let at = rect.center() - vec2(12.0, 10.0);
            p.rect_filled(Rect::from_min_size(at + vec2(0.0, 1.0), vec2(10.0, 8.0)), 2, pal().sky);
            p.add(Shape::convex_polygon(vec![at + vec2(8.0, 1.0), at + vec2(9.2, 1.2), at + vec2(12.2, 4.2), at + vec2(8.0, 4.2)], pal().sky, Stroke::NONE));
            p.rect_filled(Rect::from_min_size(at + vec2(0.0, 4.0), vec2(24.0, 15.0)), 2, pal().sky);
        }
        Tile::File(name) => {
            let e = ending(name);
            let sheet = ["XLS", "XLSX", "ODS", "CSV"].contains(&e.as_str());
            let (fill, color) = if sheet { (pal().good_tile, pal().good_deep) } else { (pal().pale, pal().deep) };
            p.rect_filled(rect, ROUND_SMALL, fill);
            if e.is_empty() {
                p.text(rect.center(), Align2::CENTER_CENTER, icon::FILE, outline(20.0), color);
            } else {
                let small = width_of(ui, &e, bold(12.0)) > 42.0;
                put(ui, rect.center(), Align2::CENTER_CENTER, one_line(ui, &e, bold(if small { 10.0 } else { 12.0 }), color, 44.0));
            }
        }
    }
}

pub struct FileRow<'a> {
    pub tile: Tile<'a>,
    pub name: &'a str,
    /// Its size, and how far it is.
    pub small: &'a str,
    /// The small words are good news (green), or bad (red).
    pub tone: Tone,
    /// How much of it is there, from 0 to 1: a bar under its name. None: no bar.
    pub part: Option<f32>,
}

impl FileRow<'_> {
    /// `buttons`: at the right (`flat`, `cross`, a small `Button`). `below`: under the name, a note for example.
    pub fn show<A, B>(self, ui: &mut Ui, buttons: impl FnOnce(&mut Ui) -> A, below: impl FnOnce(&mut Ui) -> B) -> (A, B) {
        let (x, y, gap) = if phone(ui) { (14.0, 12.0, 10.0) } else { (20.0, 13.0, 14.0) };
        let wide = ui.available_width();
        part(ui, x, y, |ui| {
            let name = |ui: &mut Ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
                paint_tile(ui, Rect::from_min_size(rect.min, vec2(46.0, 46.0)), self.tile);
                let left = rect.min.x + 46.0 + gap;
                let color = match self.tone {
                    Tone::Good => pal().good,
                    Tone::Bad => pal().bad,
                    _ => pal().soft,
                };
                let words = one_line(ui, self.name, bold(USUAL), pal().ink, rect.max.x - left);
                let cut = words.elided;
                let r = put_said(ui, pos2(left, rect.min.y + 12.5), Align2::LEFT_CENTER, words);
                put_said(ui, pos2(left, rect.min.y + 34.0), Align2::LEFT_CENTER, one_line(ui, self.small, font(FINE), color, rect.max.x - left));
                if cut {
                    r.on_hover_text(self.name);
                }
            };
            let ((), a) = sides(ui, 170.0, name, |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                buttons(ui)
            });
            if let Some(part) = self.part {
                let at = ui.cursor().min + vec2(46.0 + gap, 7.0);
                let (rect, ()) = cell(ui, at, wide - 2.0 * x - 46.0 - gap, 1, |ui| progress(ui, part, 6.0, Tone::Plain));
                ui.allocate_rect(rect, Sense::hover());
                ui.add_space(4.0);
            }
            let at = ui.cursor().min + vec2(46.0 + gap, 0.0);
            let (rect, b) = cell(ui, at, wide - 2.0 * x - 46.0 - gap, 0, below);
            if rect.height() > 0.5 {
                ui.allocate_rect(rect, Sense::hover());
            }
            (a, b)
        })
    }
}

/// What a whole is made of: a ring with a part for each (what it is, how much, its colour), from the top around. What is
/// left of `whole` stays pale. `big` and `small` are in the middle. The mouse on a part says what it is.
pub fn donut(ui: &mut Ui, wide: f32, whole: f64, parts: &[(String, f64, Color32)], big: &str, small: &str) {
    use std::f32::consts::{FRAC_PI_2, TAU};
    let (rect, r) = ui.allocate_exact_size(vec2(wide, wide), Sense::hover());
    let all: Vec<&str> = parts.iter().map(|p| p.0.as_str()).collect();
    tell(&r, Role::Image, true, &format!("{big} {small}: {}", all.join(", ")));
    let thick = (wide * 0.13).round();
    let (c, radius) = (rect.center(), (wide - thick) / 2.0);
    let whole = parts.iter().map(|p| p.1).sum::<f64>().max(whole).max(1.0);
    let arc = |from: f32, to: f32| -> Vec<Pos2> {
        let steps = ((to - from) * 40.0).ceil().max(2.0) as usize;
        (0..=steps).map(|n| from + (to - from) * n as f32 / steps as f32).map(|a| c + radius * vec2(a.cos(), a.sin())).collect()
    };
    ui.painter().add(Shape::closed_line(arc(0.0, TAU).split_off(1), Stroke::new(thick, pal().track)));
    let gap = 2.0 / radius;
    let mut from = -FRAC_PI_2;
    let mut over = None;
    let mouse = r.hover_pos().map(|p| p - c).filter(|d| (d.length() - radius).abs() <= thick / 2.0 + 4.0).map(|d| (d.angle() + FRAC_PI_2).rem_euclid(TAU) - FRAC_PI_2);
    for (what, much, color) in parts.iter().filter(|p| p.1 > 0.0) {
        // (Something small is still to be seen.)
        let turn = ((much / whole) as f32 * TAU).max(3.0 / radius);
        let to = (from + turn).min(TAU - FRAC_PI_2);
        let end = if to - from > 3.0 * gap { to - gap } else { to };
        if end > from {
            ui.painter().add(Shape::line(arc(from, end), Stroke::new(thick, *color)));
        }
        if mouse.is_some_and(|a| a >= from && a < to) {
            over = Some(what.clone());
        }
        from = to;
    }
    let p = ui.painter();
    let (big, small) = (p.layout_no_wrap(big.into(), house((wide * 0.2).round()), pal().deep), p.layout_no_wrap(small.into(), font(13.0), pal().soft));
    put_said(ui, c - vec2(0.0, 7.0), Align2::CENTER_CENTER, big);
    put_said(ui, c + vec2(0.0, wide * 0.12), Align2::CENTER_CENTER, small);
    if let Some(what) = over {
        r.on_hover_text(what);
    }
}

/// An arrow up in a round: where files go.
pub fn upload_mark(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(68.0, 68.0), Sense::hover());
    paint_upload(ui.painter(), rect.center(), pal().card, pal().sky);
}

fn paint_upload(p: &egui::Painter, c: Pos2, round: Color32, arrow: Color32) {
    let line = Stroke::new(3.0, arrow);
    p.circle_filled(c, 34.0, round);
    p.add(Shape::line(vec![c + vec2(0.0, 8.0), c + vec2(0.0, -14.0)], line));
    p.add(Shape::line(vec![c + vec2(-9.0, -5.0), c + vec2(0.0, -14.0), c + vec2(9.0, -5.0)], line));
    p.add(Shape::line(vec![c + vec2(-15.0, 6.0), c + vec2(-15.0, 15.0), c + vec2(15.0, 15.0), c + vec2(15.0, 6.0)], line));
}

/// A round mark in front of words; they say the same as its colour.
pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(10.0, 20.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 5.0, color);
}

/// A square in the colour of a part, and what it is.
pub fn legend(ui: &mut Ui, color: Color32, words: &str, value: &str) {
    let wide = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(wide, 24.0), Sense::hover());
    let y = rect.center().y;
    ui.painter().rect_filled(Rect::from_center_size(pos2(rect.min.x + 5.0, y), vec2(10.0, 10.0)), 3, color);
    let value = ui.painter().layout_no_wrap(value.into(), bold(FINE), pal().ink);
    let left = one_line(ui, words, font(FINE), pal().soft, wide - 28.0 - value.size().x);
    put_said(ui, pos2(rect.min.x + 18.0, y), Align2::LEFT_CENTER, left);
    put_said(ui, pos2(rect.max.x, y), Align2::RIGHT_CENTER, value);
}

/// The parts of a screen, in a row (or more rows where they don't fit). True: another was chosen.
pub fn tabs<T: Clone + PartialEq>(ui: &mut Ui, now: &mut T, all: &[(T, String)]) -> bool {
    let mut changed = false;
    row(ui, 8.0, |ui| {
        for (value, words) in all {
            let chosen = value == now;
            let galley = ui.painter().layout_no_wrap(words.clone(), if chosen { bold(USUAL) } else { font(USUAL) }, Color32::PLACEHOLDER);
            let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x + 32.0, 40.0), Sense::click());
            r.widget_info(|| WidgetInfo::selected(Role::Tab, true, chosen, words));
            let (fill, edge, color) = match (chosen, r.hovered()) {
                (true, _) => (pal().panel, pal().panel, WHITE),
                (_, true) => (pal().pale, pal().sky, pal().deep),
                _ => (pal().card, pal().line, pal().ink),
            };
            ui.painter().rect(rect, 20, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
            ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
            ring(ui, &r, 20, pal().sky);
            if hand(r).clicked() && !chosen {
                *now = value.clone();
                changed = true;
            }
        }
    });
    changed
}

/// One of so many steps, with the mouse or the arrow keys. True: it was moved.
pub fn slider(ui: &mut Ui, words: &str, now: &mut usize, steps: usize) -> bool {
    let last = steps.saturating_sub(1).max(1);
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click_and_drag());
    let before = *now;
    let (left, wide) = (rect.min.x + 11.0, (rect.width() - 22.0).max(1.0));
    if let Some(p) = r.interact_pointer_pos().filter(|_| r.dragged() || r.clicked()) {
        *now = (((p.x - left) / wide).clamp(0.0, 1.0) * last as f32).round() as usize;
    }
    if r.has_focus() {
        // (The arrows move it, and not the keyboard to something else.)
        ui.memory_mut(|m| m.set_focus_lock_filter(r.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        let (less, more) = ui.input(|i| (i.num_presses(egui::Key::ArrowLeft), i.num_presses(egui::Key::ArrowRight)));
        *now = (*now + more).saturating_sub(less).min(last);
    }
    r.widget_info(|| WidgetInfo::slider(true, *now as f64, words));
    let y = rect.center().y;
    let x = left + wide * (*now).min(last) as f32 / last as f32;
    let track = Rect::from_min_max(pos2(left, y - 3.0), pos2(left + wide, y + 3.0));
    ui.painter().rect_filled(track, 3, pal().track);
    ui.painter().rect_filled(Rect::from_min_max(track.min, pos2(x, track.max.y)), 3, pal().sky);
    ui.painter().circle(pos2(x, y), 10.0, pal().card, Stroke::new(if r.hovered() || r.dragged() { 4.0 } else { 3.0 }, pal().sky));
    if r.has_focus() {
        ui.painter().circle_stroke(pos2(x, y), 13.0, Stroke::new(3.0, pal().sky));
    }
    hand(r);
    *now != before
}

/// How far something is that goes on by itself, from 0 to 1: a round bar from dark to light blue, which slides to where
/// it is now. Green for `Tone::Good`; grey, for what stands still, for `Tone::Warn`.
pub fn progress(ui: &mut Ui, part: f32, high: f32, tone: Tone) {
    let id = ui.next_auto_id().with("how far");
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::hover());
    r.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, format!("{}%", (part * 100.0) as u32)));
    let part = ui.ctx().animate_value_with_time(id, part.clamp(0.0, 1.0), 0.4);
    let (p, half) = (ui.painter(), high / 2.0);
    p.rect_filled(rect, half, pal().track);
    if part <= 0.0 {
        return;
    }
    let (from, to) = match tone {
        Tone::Good => (pal().good, pal().good),
        Tone::Warn | Tone::Bad => (pal().grey, pal().grey),
        Tone::Plain => (pal().deep, pal().name_to),
    };
    let (left, right) = (rect.min.x + half, rect.min.x + (rect.width() * part).max(high) - half);
    // (The ends are drawn as circles, because those have smooth edges and a mesh hasn't.)
    p.circle_filled(pos2(left, rect.center().y), half, from);
    p.circle_filled(pos2(right, rect.center().y), half, to);
    let mut mesh = egui::Mesh::default();
    for (x, color) in [(left, from), (right, to)] {
        mesh.colored_vertex(pos2(x, rect.min.y), color);
        mesh.colored_vertex(pos2(x, rect.max.y), color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    p.add(mesh);
}

/// `low`: nearly gone, or nearly full: accented.
pub fn bar(ui: &mut Ui, part: f32, low: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.0), Sense::hover());
    ui.painter().rect_filled(rect, 3, pal().track);
    let done = Rect::from_min_size(rect.min, vec2(rect.width() * part.clamp(0.0, 1.0), 5.0));
    if done.width() >= 1.0 {
        ui.painter().rect_filled(done, 3, if low { pal().accent } else { pal().sky });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_share_the_width() {
        assert_eq!(shares(300.0, &[50.0, 60.0, 70.0]), Some(vec![100.0; 3]));
        // One that needs more gets it, the others share the rest.
        assert_eq!(shares(300.0, &[50.0, 160.0, 70.0]), Some(vec![70.0, 160.0, 70.0]));
        assert_eq!(shares(300.0, &[100.0, 160.0, 70.0]), None);
        assert_eq!(shares(330.0, &[100.0, 160.0, 70.0]), Some(vec![100.0, 160.0, 70.0]));
    }

    #[test]
    fn what_is_on_a_tile() {
        let all = ["Report open day.docx", "a.tar.gz", "README", ".gitignore", "a.b c", "x.numbers", "é.jpg"].map(ending);
        assert_eq!(all, ["DOCX", "GZ", "", "", "", "", "JPG"]);
    }
}
