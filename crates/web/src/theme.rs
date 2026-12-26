//! The WebAssembly instance draws one page on one UI thread. All widgets use the same palette.
use crate::themes::{ThemeDef, THEMES};
use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId};
use std::cell::Cell;
use std::sync::Arc;

const fn c(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const WHITE: Color32 = Color32::WHITE;

pub const DEFAULT: &str = "harbour";

#[derive(Clone, Copy)]
pub struct Palette {
    pub ink: Color32,
    pub soft: Color32,
    pub deep: Color32,
    pub sky: Color32,
    pub sky_over: Color32,
    pub pale: Color32,
    pub pale_over: Color32,
    pub ground: Color32,
    pub line: Color32,
    pub part_line: Color32,
    pub dashes: Color32,
    pub good: Color32,
    pub good_deep: Color32,
    pub good_pale: Color32,
    pub good_over: Color32,
    pub good_line: Color32,
    pub good_tile: Color32,
    pub warn: Color32,
    pub warn_line: Color32,
    pub bad: Color32,
    pub bad_pale: Color32,
    pub bad_line: Color32,
    pub off: Color32,
    pub off_text: Color32,
    pub violet: Color32,
    pub grey: Color32,
    pub switch_off: Color32,
    pub track: Color32,
    pub on_deep_hint: Color32,
    pub on_deep: Color32,
    pub name_from: Color32,
    pub name_to: Color32,
    pub card: Color32,
    pub panel: Color32,
    pub on_primary: Color32,
    pub accent: Color32,
    pub accent_over: Color32,
    pub bar_over: Color32,
}

pub fn rgb([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

impl Palette {
    fn package(brand: &transflop_shared::branding::Brand) -> Self {
        let color = |hex: &str| {
            hex.strip_prefix('#')
                .and_then(|s| u32::from_str_radix(s, 16).ok())
                .map(c)
                .unwrap_or_default()
        };
        use transflop_shared::branding::ColorRole;
        let mut p = Self::from_theme(resolve(DEFAULT, false));
        p.accent = color(&brand.accent);
        p.accent_over = color(&brand.hover);
        p.bar_over = color(&brand.bar_hover);
        for (role, hex) in &brand.colors {
            let slot = match role {
                ColorRole::Ink => &mut p.ink,
                ColorRole::Soft => &mut p.soft,
                ColorRole::Deep => &mut p.deep,
                ColorRole::Sky => &mut p.sky,
                ColorRole::SkyOver => &mut p.sky_over,
                ColorRole::Pale => &mut p.pale,
                ColorRole::PaleOver => &mut p.pale_over,
                ColorRole::Ground => &mut p.ground,
                ColorRole::Line => &mut p.line,
                ColorRole::PartLine => &mut p.part_line,
                ColorRole::Dashes => &mut p.dashes,
                ColorRole::Good => &mut p.good,
                ColorRole::GoodDeep => &mut p.good_deep,
                ColorRole::GoodPale => &mut p.good_pale,
                ColorRole::GoodOver => &mut p.good_over,
                ColorRole::GoodLine => &mut p.good_line,
                ColorRole::GoodTile => &mut p.good_tile,
                ColorRole::Warn => &mut p.warn,
                ColorRole::WarnLine => &mut p.warn_line,
                ColorRole::Bad => &mut p.bad,
                ColorRole::BadPale => &mut p.bad_pale,
                ColorRole::BadLine => &mut p.bad_line,
                ColorRole::Off => &mut p.off,
                ColorRole::OffText => &mut p.off_text,
                ColorRole::Violet => &mut p.violet,
                ColorRole::Grey => &mut p.grey,
                ColorRole::SwitchOff => &mut p.switch_off,
                ColorRole::Track => &mut p.track,
                ColorRole::OnDeepHint => &mut p.on_deep_hint,
                ColorRole::OnDeep => &mut p.on_deep,
                ColorRole::NameFrom => &mut p.name_from,
                ColorRole::NameTo => &mut p.name_to,
                ColorRole::Panel => &mut p.panel,
                ColorRole::Card => &mut p.card,
                ColorRole::OnPrimary => &mut p.on_primary,
            };
            *slot = color(hex);
        }
        p
    }

    fn from_theme(t: &ThemeDef) -> Self {
        let card = rgb(t.surface);
        let tint = |color, amount| card.lerp_to_gamma(color, amount);
        let primary = rgb(t.primary);
        let hover = if t.dark {
            rgb(t.primary_light)
        } else {
            rgb(t.primary_dark)
        };
        let good = rgb(t.success);
        let bad = rgb(t.error);
        // Label headers always have white text, including in bright and dark themes.
        let panel =
            rgb(t.primary_dark).lerp_to_gamma(Color32::BLACK, if t.dark { 0.55 } else { 0.28 });
        Self {
            ink: rgb(t.text),
            soft: rgb(t.text_secondary),
            deep: if t.dark {
                rgb(t.text)
            } else {
                rgb(t.primary_dark)
            },
            sky: primary,
            sky_over: hover,
            pale: tint(primary, 0.12),
            pale_over: tint(primary, 0.21),
            ground: rgb(t.bg),
            line: rgb(t.border_strong),
            part_line: rgb(t.border),
            dashes: tint(primary, 0.54),
            good,
            good_deep: good,
            good_pale: tint(good, 0.1),
            good_over: tint(good, 0.2),
            good_line: tint(good, 0.44),
            good_tile: tint(good, 0.15),
            warn: tint(rgb(t.warning), 0.14),
            warn_line: tint(rgb(t.warning), 0.54),
            bad,
            bad_pale: tint(bad, 0.1),
            bad_line: tint(bad, 0.45),
            off: rgb(t.sunken),
            off_text: rgb(t.text_secondary),
            violet: rgb(t.accent),
            grey: rgb(t.text_muted),
            switch_off: rgb(t.text_muted),
            track: rgb(t.border),
            on_deep_hint: panel.lerp_to_gamma(WHITE, 0.78),
            on_deep: panel.lerp_to_gamma(WHITE, 0.9),
            name_from: rgb(t.text),
            name_to: primary,
            card,
            panel,
            on_primary: rgb(t.on_primary),
            accent: primary,
            accent_over: hover,
            bar_over: hover,
        }
    }
}

thread_local! {
    static ACTIVE: Cell<Palette> = Cell::new(Palette::from_theme(resolve(DEFAULT, false)));
    static CHOICE: Cell<&'static str> = const { Cell::new(DEFAULT) };
    static DARK: Cell<bool> = const { Cell::new(false) };
}

pub fn pal() -> Palette {
    ACTIVE.get()
}
pub fn choice() -> &'static str {
    CHOICE.get()
}

pub fn resolve(id: &str, dark: bool) -> &'static ThemeDef {
    let name = if id == "auto" {
        if dark {
            "ember"
        } else {
            "sand"
        }
    } else {
        id
    };
    THEMES
        .iter()
        .find(|t| t.id == name)
        .unwrap_or_else(|| THEMES.iter().find(|t| t.id == DEFAULT).unwrap())
}

pub fn choose(ctx: &egui::Context, id: &'static str) {
    crate::net::keep_theme(id);
    apply(ctx, id);
    ctx.request_discard("theme changed");
}

pub fn follow_system(ctx: &egui::Context) {
    if choice() == "auto" {
        if DARK.get() != crate::net::system_dark() {
            apply(ctx, "auto");
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(1));
    }
}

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
        f.font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
    };
    add(
        "sans",
        include_bytes!("../../../assets/fonts/LiberationSans-Regular.ttf"),
    );
    add(
        "sans-bold",
        include_bytes!("../../../assets/fonts/LiberationSans-Bold.ttf"),
    );
    add(
        "mono",
        include_bytes!("../../../assets/fonts/LiberationMono-Regular.ttf"),
    );
    add(
        "solid",
        include_bytes!("../../../assets/fonts/fa-solid-900.ttf"),
    );
    add(
        "regular",
        include_bytes!("../../../assets/fonts/fa-regular-400.ttf"),
    );
    let bundle = crate::branding();
    let display = if let Some(bytes) = bundle
        .brand
        .font
        .as_deref()
        .and_then(|file| bundle.bytes(file))
    {
        f.font_data
            .insert("house".into(), Arc::new(FontData::from_owned(bytes)));
        "house"
    } else {
        "sans-bold"
    };
    let mut family = |family: FontFamily, names: &[&str]| {
        f.families
            .insert(family, names.iter().map(|n| n.to_string()).collect());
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
    ctx.set_fonts(fonts());
    let saved = crate::net::theme();
    apply(
        ctx,
        if saved == "auto" {
            "auto"
        } else {
            resolve(&saved, false).id
        },
    );
}

fn apply(ctx: &egui::Context, id: &'static str) {
    let bundle = crate::branding();
    let t = resolve(id, crate::net::system_dark());
    let dark = !bundle.custom && t.dark;
    CHOICE.set(if bundle.custom { "custom" } else { id });
    DARK.set(dark);
    ACTIVE.set(if bundle.custom {
        Palette::package(&bundle.brand)
    } else {
        Palette::from_theme(t)
    });
    ctx.set_theme(if dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    ctx.all_styles_mut(|s| {
        s.visuals = if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        s.visuals.window_fill = pal().card;
        s.visuals.override_text_color = Some(pal().ink);
        s.spacing.item_spacing = egui::Vec2::ZERO;
        s.spacing.interact_size = egui::Vec2::ZERO;
        s.interaction.selectable_labels = true;
        s.text_styles.insert(egui::TextStyle::Body, font(USUAL));
        // (Also the colour of a field's hint: egui takes no other.)
        s.visuals.weak_text_color = Some(pal().off_text);
        s.visuals.selection.bg_fill = pal().pale_over;
        s.visuals.selection.stroke.color = pal().ink;
        s.visuals.text_cursor.stroke = egui::Stroke::new(1.5, pal().ink);
        s.visuals.window_stroke = egui::Stroke::new(1.0, pal().line);
    });
}
