//! The page uses a light theme and the accent colors from the deployment.

use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId};
use std::sync::Arc;

const fn c(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const WHITE: Color32 = Color32::WHITE;
/// Words.
pub const INK: Color32 = c(0x12263a);
/// Words that matter less.
pub const SOFT: Color32 = c(0x52677a);
/// Headings, and the ground of a label's head.
pub const DEEP: Color32 = c(0x154273);
/// What is chosen, what can be pressed, the ring around what has the keyboard.
pub const SKY: Color32 = c(0x007bc7);
pub const SKY_OVER: Color32 = c(0x0068a8);
pub const PALE: Color32 = c(0xe9f3fa);
pub const PALE_OVER: Color32 = c(0xdcecf7);
/// Behind everything.
pub const GROUND: Color32 = c(0xf5f8fb);
/// The edge of what is on the ground, and the thinner line between the parts of one sheet.
pub const LINE: Color32 = c(0xcfdce7);
pub const PART_LINE: Color32 = c(0xe4ecf3);
pub const DASHES: Color32 = c(0x8fbedd);
fn color(hex: &str) -> Color32 {
    c(u32::from_str_radix(&hex[1..], 16).expect("validated brand color"))
}

pub fn accent() -> Color32 { color(&crate::branding().brand.accent) }
pub fn accent_over() -> Color32 { color(&crate::branding().brand.hover) }
pub fn bar_over() -> Color32 { color(&crate::branding().brand.bar_hover) }

pub const GOOD: Color32 = c(0x1f7a4d);
pub const GOOD_DEEP: Color32 = c(0x1c5c3b);
pub const GOOD_PALE: Color32 = c(0xe8f5ee);
pub const GOOD_OVER: Color32 = c(0xd9eee2);
pub const GOOD_LINE: Color32 = c(0xa9d6bd);
/// The ground of a spreadsheet's tile.
pub const GOOD_TILE: Color32 = c(0xe3f1e8);
pub const WARN: Color32 = c(0xfff4e5);
pub const WARN_LINE: Color32 = c(0xf0c48c);
pub const BAD: Color32 = c(0xb3261e);
pub const BAD_PALE: Color32 = c(0xfdeeec);
pub const BAD_LINE: Color32 = c(0xe9b3ae);
/// A button that can't be pressed yet.
pub const OFF: Color32 = c(0xe3eaf0);
pub const OFF_TEXT: Color32 = c(0x5d7082);
/// The second colour of a chart, after `SKY` (told apart by who sees no red or green too), and what doesn't count much.
pub const VIOLET: Color32 = c(0x8e5bb5);
pub const GREY: Color32 = SWITCH_OFF;
/// A switch that is off, and what is left of a bar.
pub const SWITCH_OFF: Color32 = c(0x8da0b1);
pub const TRACK: Color32 = c(0xdfe8ef);
/// On a label's head: the hints in its fields, its message.
pub const ON_DEEP_HINT: Color32 = c(0xc4d7e8);
pub const ON_DEEP: Color32 = c(0xd5e4f1);
/// The name of the page runs from the one to the other.
pub const NAME_FROM: Color32 = DEEP;
pub const NAME_TO: Color32 = c(0x0494dc);

/// How round a sheet or a label is, and a button, field or box in it.
pub const ROUND: u8 = 14;
pub const ROUND_SMALL: u8 = 8;

/// The usual letters are 15 high, those that matter less 14.
pub const USUAL: f32 = 15.0;
pub const FINE: f32 = 14.0;

/// Font Awesome's outlined icons.
pub fn outline(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("regular".into()))
}

pub fn font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// The display font for headings, the navigation bar and primary actions.
pub fn house(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("house".into()))
}

pub fn fonts() -> FontDefinitions {
    let mut f = FontDefinitions::empty();
    let mut add = |name: &str, bytes: &'static [u8]| {
        f.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
    };
    add("sans", include_bytes!("../../../assets/fonts/LiberationSans-Regular.ttf"));
    add("sans-bold", include_bytes!("../../../assets/fonts/LiberationSans-Bold.ttf"));
    add("mono", include_bytes!("../../../assets/fonts/LiberationMono-Regular.ttf"));
    add("solid", include_bytes!("../../../assets/fonts/fa-solid-900.ttf"));
    add("regular", include_bytes!("../../../assets/fonts/fa-regular-400.ttf"));
    let bundle = crate::branding();
    let display = if let Some(bytes) = bundle.brand.font.as_deref().and_then(|file| bundle.bytes(file)) {
        f.font_data.insert("house".into(), Arc::new(FontData::from_owned(bytes)));
        "house"
    } else {
        "sans-bold"
    };
    let mut family = |family: FontFamily, names: &[&str]| {
        f.families.insert(family, names.iter().map(|n| n.to_string()).collect());
    };
    family(FontFamily::Proportional, &["sans"]);
    family(FontFamily::Monospace, &["mono", "sans"]);
    family(FontFamily::Name("bold".into()), &["sans-bold"]);
    family(FontFamily::Name("house".into()), &[display, "sans"]);
    family(FontFamily::Name("solid".into()), &["solid"]);
    family(FontFamily::Name("regular".into()), &["regular"]);
    f
}

/// Sets the page's fonts and measures: nothing gets room around it by itself, every screen says how much.
pub fn dress(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Light);
    ctx.set_fonts(fonts());
    ctx.all_styles_mut(|s| {
        s.visuals = egui::Visuals::light();
        s.spacing.item_spacing = egui::Vec2::ZERO;
        s.spacing.interact_size = egui::Vec2::ZERO;
        s.interaction.selectable_labels = true;
        s.text_styles.insert(egui::TextStyle::Body, font(USUAL));
        // (Also the colour of a field's hint: egui takes no other.)
        s.visuals.weak_text_color = Some(OFF_TEXT);
        s.visuals.selection.bg_fill = c(0xb8dcf3);
        s.visuals.selection.stroke.color = INK;
        s.visuals.text_cursor.stroke = egui::Stroke::new(1.5, INK);
        s.visuals.window_stroke = egui::Stroke::new(1.0, LINE);
    });
}
