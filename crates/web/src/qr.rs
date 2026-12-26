//! The link as a QR code, made in the page (`qrcodegen`); no service sees the link. `link.rs` draws it and gives it to
//! the person as a picture.

use crate::theme::WHITE;
use egui::{Color32, ColorImage, Context, Id, TextureHandle, TextureOptions};
use qrcodegen::{QrCode, QrCodeEcc};

/// The white around it that a camera needs, in squares.
const AROUND: usize = 4;
/// The least a saved code is wide, in dots: enough for on paper.
const SAVED: usize = 1000;

/// One dot for each square, with so much white around it. None: that is more than fits in a code.
fn squares(text: &str, around: usize) -> Option<ColorImage> {
    let code = QrCode::encode_text(text, QrCodeEcc::Medium).ok()?;
    let size = code.size() as usize;
    let mut image = ColorImage::filled([size + 2 * around; 2], WHITE);
    for y in 0..size {
        for x in 0..size {
            if code.get_module(x as i32, y as i32) {
                image[(x + around, y + around)] = Color32::from_rgb(15, 23, 42);
            }
        }
    }
    Some(image)
}

/// To draw, as large as one likes. It is made once for each link, and kept.
pub fn texture(ctx: &Context, text: &str) -> Option<TextureHandle> {
    let id = Id::unique(("QR code", text));
    if let Some(t) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return Some(t);
    }
    // (The edge around it is white too: half of what is needed has to be in the drawing itself.)
    let t = ctx.load_texture("QR code", squares(text, AROUND / 2)?, TextureOptions::NEAREST);
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    Some(t)
}

/// As a picture to keep, a PNG.
pub fn png(text: &str) -> Option<Vec<u8>> {
    let small = squares(text, AROUND)?;
    let wide = small.size[0];
    let large = SAVED.div_ceil(wide);
    let dot = |x: u32, y: u32| -> Color32 { small[(x as usize / large, y as usize / large)] };
    let picture = image::RgbImage::from_fn((wide * large) as u32, (wide * large) as u32, |x, y| {
        let c = dot(x, y);
        image::Rgb([c.r(), c.g(), c.b()])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read by a program that isn't ours, from the picture people get.
    #[test]
    fn the_code_says_the_link() {
        for link in ["https://transfer.example.nl/k7fmx2qhk7fmx2qhk7fmx2qhk7fm", "https://transfer.example.nl/ask/k7fmx2qhk7fmx2qhk7fmx2qhk7fmx2qh"] {
            let picture = image::load_from_memory_with_format(&png(link).unwrap(), image::ImageFormat::Png).unwrap().to_luma8();
            assert!(picture.width() as usize >= SAVED && picture.width() == picture.height());
            let mut found = rqrr::PreparedImage::prepare_from_greyscale(picture.width() as usize, picture.height() as usize, |x, y| picture.get_pixel(x as u32, y as u32).0[0]);
            let codes = found.detect_grids();
            assert_eq!(codes.len(), 1);
            assert_eq!(codes[0].decode().unwrap().1, link);
        }
        assert!(png(&"x".repeat(5000)).is_none(), "too much for a code: then there is none");
    }
}
