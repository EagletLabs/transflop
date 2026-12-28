//! Runtime assets, decoded on first use and cached for this page.
use crate::branding;
use egui::{Color32, Rect, TextureHandle};
use std::collections::HashMap;

#[derive(Default)]
pub struct Pictures {
    held: HashMap<(String, bool), TextureHandle>,
}

impl Pictures {
    pub fn draw(&mut self, p: &egui::Painter, file: &str, invert: bool, rect: Rect) {
        let t = self.held.entry((file.into(), invert)).or_insert_with(|| {
            let bytes = branding().bytes(file).expect("missing branding image");
            let mut img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
                .expect("validated PNG")
                .to_rgba8();
            if invert {
                for pixel in img.pixels_mut() {
                    let [r, g, b, a] = pixel.0;
                    pixel.0 = [255 - r, 255 - g, 255 - b, a];
                }
            }
            let pixels = egui::ColorImage::from_rgba_unmultiplied(
                [img.width() as usize, img.height() as usize],
                &img,
            );
            let smooth = egui::TextureOptions {
                mipmap_mode: Some(egui::TextureFilter::Linear),
                ..egui::TextureOptions::LINEAR
            };
            p.ctx()
                .load_texture(format!("{file}-{invert}"), pixels, smooth)
        });
        let size = t.size_vec2();
        let scale = (rect.width() / size.x).min(rect.height() / size.y);
        let at = Rect::from_center_size(rect.center(), size * scale);
        p.image(
            t.id(),
            at,
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    pub fn icon(
        &mut self,
        ui: &egui::Ui,
        file: Option<&str>,
        invert: bool,
        rect: Rect,
        fallback: &str,
        color: Color32,
    ) {
        if let Some(file) = file {
            self.draw(ui.painter(), file, invert, rect);
        } else {
            let font =
                egui::FontId::new(rect.height() * 0.8, egui::FontFamily::Name("solid".into()));
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                fallback,
                font,
                color,
            );
        }
    }
}

/// The default favicon without its background, drawn at the display's resolution.
pub fn plane(p: &egui::Painter, rect: Rect) {
    let scale = rect.width() / 106.0;
    let at = |x: f32, y: f32| rect.center() + egui::vec2(x - 63.0, y - 64.0) * scale;
    let fold = |points, color| {
        p.add(egui::Shape::convex_polygon(
            points,
            color,
            egui::Stroke::NONE,
        ));
    };
    let tip = at(113.0, 25.0);
    let tail = at(46.0, 103.0);
    let left = at(43.0, 70.0);
    let right = at(56.0, 77.0);
    p.circle_filled(
        at(74.0, 58.0),
        39.0 * scale,
        Color32::from_rgb(255, 129, 25),
    );
    fold(
        vec![tail, tip, at(87.0, 75.0)],
        Color32::from_rgb(9, 37, 103),
    );
    fold(vec![tail, left, tip], Color32::from_rgb(114, 156, 250));
    fold(vec![at(12.0, 60.0), tip, left], Color32::WHITE);
    fold(vec![right, tip, at(77.0, 103.0)], Color32::WHITE);
    fold(vec![left, tip, right], Color32::from_rgb(189, 213, 255));
}
