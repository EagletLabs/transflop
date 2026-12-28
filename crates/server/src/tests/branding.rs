use super::*;
use crate::branding::Branding;
use std::fs;
use transflop_shared::branding::Bundle;

#[test]
fn the_default_install_has_no_external_links_or_assets() {
    let server = serve(&[]);
    let package: Bundle = server.get("/branding.json").json();
    assert_eq!(package.brand.name, "Transflop");
    assert!(package.assets.is_empty());
    assert!(package.brand.shortcuts.is_empty() && package.brand.menu.is_empty());
    assert!(package.brand.logo.is_none() && package.brand.font.is_none());
    assert_eq!(
        server.get("/favicon.ico").header("Content-Type"),
        ["image/svg+xml"]
    );
    assert!(String::from_utf8_lossy(&server.get("/").body).contains("<title>Transflop</title>"));
}

#[test]
fn only_declared_assets_are_served_and_updates_change_the_live_page() {
    let dir = Scratch::new();
    let path = dir.0.join("branding.json");
    let settings = [("BRANDING_DIR", dir.0.to_str().unwrap())];
    fs::write(&path, r##"{
        "name":"A & B","accent":"#004488","logo":"logo.png",
        "menu":[{"label":{"en":"News","nl":"Nieuws"},"url":"https://news.example.org","icon":"logo.png"}]
    }"##).unwrap();
    let img = image::RgbaImage::new(8, 8);
    img.save(dir.0.join("logo.png")).unwrap();
    fs::write(dir.0.join("private.txt"), "not a public asset").unwrap();
    let s = serve(&settings);
    let response = s.get("/branding.json");
    let package: Bundle = response.json();
    assert_eq!(response.header("Cache-Control"), ["no-store"]);
    assert_eq!(package.brand.menu[0].label.nl, "Nieuws");
    assert_eq!(package.assets.len(), 1);
    assert_eq!(
        package.bytes("logo.png").unwrap(),
        fs::read(dir.0.join("logo.png")).unwrap()
    );
    assert_eq!(s.get("/private.txt").status, 404);
    assert_eq!(s.get("/branding/private.txt").status, 404);
    let first = s.get("/ask/example");
    assert!(String::from_utf8_lossy(&first.body).contains("<title>A &amp; B</title>"));
    let headers = [("If-None-Match", first.header("ETag")[0])];
    assert_eq!(s.ask("GET", "/", &headers, b"").status, 304);
    fs::write(&path, r#"{"name":"Next"}"#).unwrap();
    let next = s.ask("GET", "/", &headers, b"");
    assert_eq!(next.status, 200);
    assert!(String::from_utf8_lossy(&next.body).contains("<title>Next</title>"));
}

#[test]
fn invalid_packages_stop_startup() {
    let dir = Scratch::new();
    let load = || Branding::load(Some(&dir.0));
    assert!(load().is_err());
    for bad in [
        r#"{"title":"unknown"}"#,
        r#"{"name":"bad\nname"}"#,
        r#"{"accent":"red"}"#,
        r#"{"colors":{"panel":"invalid"}}"#,
        r##"{"colors":{"unknown":"#123456"}}"##,
        r#"{"font":"../file.ttf"}"#,
        r#"{"logo":"bad.png"}"#,
        r#"{"logo":"/tmp/test.png"}"#,
        r#"{"logo":"outside.png"}"#,
        r#"{"menu":[{"label":{"en":"Link","nl":"Link"},"url":"javascript:alert(1)"}]}"#,
        r#"{"shortcuts":[{"label":{"en":"Link","nl":"Link"},"url":"https://user:pass@example.com/"}]}"#,
    ] {
        fs::write(dir.0.join("branding.json"), bad).unwrap();
        fs::write(dir.0.join("bad.png"), b"broken").unwrap();
        assert!(load().is_err(), "{bad}");
    }
    let outside = Scratch::new();
    let file = outside.0.join("valid.png");
    image::RgbaImage::new(1, 1).save(&file).unwrap();
    std::os::unix::fs::symlink(&file, dir.0.join("outside.png")).unwrap();
    fs::write(dir.0.join("branding.json"), r#"{"logo":"outside.png"}"#).unwrap();
    assert!(load().is_err());
}

#[test]
fn empty_mount_can_be_installed_updated_and_removed() {
    let dir = Scratch::new();
    let path = dir.0.join("branding.json");
    let server = serve(&[("BRANDING_DIR", dir.0.to_str().unwrap())]);
    let read = || -> Bundle { server.get("/branding.json").json() };
    assert!(!read().custom);
    fs::write(&path, r#"{"name":"Cloudpost"}"#).unwrap();
    assert!(read().custom);
    fs::write(&path, r#"{"name":"Incomplete","logo":"missing.png"}"#).unwrap();
    assert_eq!(read().brand.name, "Cloudpost");
    fs::remove_file(path).unwrap();
    assert!(!read().custom);
}

#[test]
fn optional_configmap_can_start_and_end_with_an_empty_projection() {
    use std::os::unix::fs::symlink;
    let dir = Scratch::new();
    let data = dir.0.join("..data");
    let manifest = dir.0.join("branding.json");
    for name in ["..empty", "..first", "..second"] {
        fs::create_dir(dir.0.join(name)).unwrap();
    }
    let project = |name| {
        let next = dir.0.join("..next");
        symlink(name, &next).unwrap();
        fs::rename(next, &data).unwrap();
    };
    project("..empty");
    let server = serve(&[("BRANDING_DIR", dir.0.to_str().unwrap())]);
    let read = || -> Bundle { server.get("/branding.json").json() };
    assert!(!read().custom);
    fs::write(dir.0.join("..first/branding.json"), r#"{"name":"Cloudpost"}"#).unwrap();
    fs::write(dir.0.join("..second/branding.json"), r#"{"name":"Post"}"#).unwrap();
    project("..first");
    symlink("..data/branding.json", &manifest).unwrap();
    assert_eq!(read().brand.name, "Cloudpost");
    project("..second");
    assert_eq!(read().brand.name, "Post");
    project("..empty");
    fs::remove_file(manifest).unwrap();
    assert!(!read().custom);
}

#[test]
fn separate_canvas_pages_get_the_scheduler_from_the_server() {
    let s = serve(&[]);
    fs::write(s.data.0.join("web/index.html"), "<body><canvas id=page></canvas></body>").unwrap();
    let page = s.get("/admin");
    let html = String::from_utf8(page.body).unwrap();
    assert!(html.contains("/maintenance.js?v=") && !html.contains("?v=page"));
    let script = s.get("/maintenance.js");
    assert_eq!(script.header("Content-Type"), ["text/javascript; charset=utf-8"]);
    assert!(String::from_utf8(script.body).unwrap().contains("/api/admin/maintenance"));
}

#[test]
fn pin_changes_the_cached_page_and_overrides_a_saved_choice_on_public_links() {
    let s = serve(&[]);
    fs::write(s.data.0.join("web/index.html"), include_str!("../../../web/static/index.html")).unwrap();
    let original = s.get("/");
    let etag = original.header("ETag")[0];
    assert!(std::str::from_utf8(&original.body).unwrap().contains(r#"data-pinned-language="""#));
    let pinned = serve_on(s.data.clone(), &[("PINNED_LANGUAGE", "DE")]);
    let response = pinned.ask("GET", "/ask/abc", &[("Cookie", "lang=en"), ("If-None-Match", etag)], b"");
    assert_eq!(response.status, 200);
    assert_ne!(response.header("ETag"), [etag]);
    assert!(response.header("Set-Cookie").is_empty());
    assert!(String::from_utf8(response.body).unwrap().contains(r#"<html lang="de" data-pinned-language="de">"#));
}
