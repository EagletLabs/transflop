//! Load the mounted package once. Never serve a directory or take filenames from HTTP.
use base64::{engine::general_purpose::STANDARD, Engine};
use transflop_shared::branding::{Brand, Bundle, Label};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};

pub struct Branding {
    pub name: String,
    pub json: Vec<u8>,
    pub favicon: Option<Vec<u8>>,
    pub stamp: String,
}

fn read(dir: &Path, file: &str, extensions: &[&str], limit: usize) -> Result<Vec<u8>, String> {
    if file.starts_with('.')
        || !file
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        || !extensions.iter().any(|ext| file.ends_with(ext))
    {
        return Err(format!(
            "invalid branding filename {file:?}, expected {extensions:?}"
        ));
    }
    // Projected Kubernetes volumes use symlinks inside the mount.
    let path = dir
        .join(file)
        .canonicalize()
        .map_err(|e| format!("{file}: {e}"))?;
    if !path.starts_with(dir) || !path.is_file() {
        return Err(format!(
            "{file} must be a regular file inside the branding directory"
        ));
    }
    let mut bytes = vec![];
    std::fs::File::open(&path)
        .and_then(|f| f.take(limit as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| format!("{file}: {e}"))?;
    if bytes.is_empty() || bytes.len() > limit {
        return Err(format!("{file} must contain 1 to {limit} bytes"));
    }
    Ok(bytes)
}

fn validate(b: &Brand) -> Result<(), String> {
    let text = |s: &str| {
        !s.trim().is_empty() && s.chars().count() <= 100 && !s.chars().any(char::is_control)
    };
    let label = |l: &Label| text(&l.en) && text(&l.nl);
    if !text(&b.name)
        || b.name.chars().count() > 40
        || b.name.contains("%%")
        || b.name.trim_matches([' ', '.']).is_empty()
        || b.name
            .contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
    {
        return Err("invalid product name (1–40 characters, safe for filenames)".into());
    }
    for color in [&b.accent, &b.hover, &b.bar_hover] {
        if color.len() != 7
            || !color.starts_with('#')
            || !color[1..].bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err(format!("invalid color {color:?}, expected #RRGGBB"));
        }
    }
    if !label(&b.menu_label)
        || b.home.as_ref().is_some_and(|l| !label(l))
        || b.signed_in_as.as_ref().is_some_and(|l| {
            !label(l) || [&l.en, &l.nl].iter().any(|s| s.matches("%%").count() != 1)
        })
    {
        return Err("invalid label or missing %% in signed_in_as".into());
    }
    if b.shortcuts.len() > 2 || b.menu.len() > 12 {
        return Err("at most 2 shortcuts and 12 menu links are supported".into());
    }
    for item in b.shortcuts.iter().chain(&b.menu) {
        if !label(&item.label)
            || item.url.chars().any(char::is_control)
            || !url::Url::parse(&item.url).is_ok_and(|u| {
                u.scheme() == "https"
                    && u.has_host()
                    && u.username().is_empty()
                    && u.password().is_none()
            })
        {
            return Err(
                "each link needs labels and an absolute HTTPS URL without credentials".into(),
            );
        }
    }
    Ok(())
}

impl Branding {
    pub fn load(directory: Option<&Path>) -> Result<Self, String> {
        let mut bundle = Bundle::default();
        let mut favicon = None;
        if let Some(dir) = directory {
            let dir = dir
                .canonicalize()
                .map_err(|e| format!("{}: {e}", dir.display()))?;
            let b: Brand = serde_json::from_slice(&read(&dir, "branding.json", &[".json"], 65536)?)
                .map_err(|e| format!("branding.json: {e}"))?;
            validate(&b)?;
            let images = [&b.logo, &b.home_icon, &b.menu_icon]
                .into_iter()
                .chain(b.shortcuts.iter().chain(&b.menu).map(|l| &l.icon));
            for file in images.flatten() {
                if bundle.assets.contains_key(file) {
                    continue;
                }
                let png = read(&dir, file, &[".png"], 256 * 1024)?;
                let mut reader = image::ImageReader::with_format(
                    std::io::Cursor::new(&png),
                    image::ImageFormat::Png,
                );
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(2048);
                limits.max_image_height = Some(2048);
                reader.limits(limits);
                reader.decode().map_err(|e| format!("{file}: {e}"))?;
                bundle.assets.insert(file.clone(), STANDARD.encode(png));
            }
            if let Some(file) = &b.font {
                let font = read(&dir, file, &[".ttf", ".otf"], 2 * 1024 * 1024)?;
                ttf_parser::Face::parse(&font, 0).map_err(|e| format!("{file}: {e}"))?;
                bundle.assets.insert(file.clone(), STANDARD.encode(font));
            }
            if let Some(file) = &b.favicon {
                let icon = read(&dir, file, &[".ico"], 256 * 1024)?;
                if !icon.starts_with(&[0, 0, 1, 0]) {
                    return Err(format!("{file}: expected an ICO file"));
                }
                favicon = Some(icon);
            }
            bundle.brand = b;
        }
        let json = serde_json::to_vec(&bundle).map_err(|e| e.to_string())?;
        let mut hash = Sha256::new();
        hash.update(&json);
        hash.update(favicon.as_deref().unwrap_or_default());
        Ok(Self {
            name: bundle.brand.name,
            json,
            favicon,
            stamp: format!("{:x}", hash.finalize()),
        })
    }

    pub fn html_name(&self) -> String {
        self.name
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }
}
