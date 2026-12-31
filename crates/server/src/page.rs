//! The page's own files, as `scripts/web.sh` makes them: packed when the browser takes that, and asked again
//! each time whether they are still the same (a few bytes instead of all of it).

use crate::http::{asked, header, plain, respond, App};
use sha2::{Digest, Sha256};
use std::path::Path;
use tiny_http::{Request, Response};

// Serve the scheduler even when TRANSFER_WEB points at a separately packaged canvas application.
const MAINTENANCE: &str = include_str!("../../web/static/maintenance.js");

const AUTOMATIC: &str = include_str!("automatic.js");
const WORKER: &str = include_str!("automatic-worker.js");

const CSP: &str = "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'";

fn content_type(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "ico" => "image/x-icon",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn stamp(path: &Path) -> Option<String> {
    let md = std::fs::metadata(path).ok()?;
    let at = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    Some(format!("{:x}-{at:x}", md.len()))
}

/// What marks the page as it is now: another once one of its parts is another.
fn mark(web: &Path, branding: &str, language: &str) -> String {
    let mut all = Sha256::new();
    all.update(branding);
    all.update(MAINTENANCE);
    all.update(language);
    for name in ["index.html", "start.js", "transflop_web.js", "transflop_web_bg.wasm"] {
        all.update(stamp(&web.join(name)).unwrap_or_default());
        all.update(b"/");
    }
    all.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect()
}

// Keep the diagnostic independent of the canvas and any existing sign-in.
// Only fixed bundled translations go into markup. Identity fields are text nodes.
fn sign_in_test(req: Request, app: &App, script: bool) {
    let language = crate::sessions::language(&req, app);
    let labels: std::collections::BTreeMap<&str, [&str; 5]> =
        serde_json::from_str(include_str!("sign-in-test.json")).expect("bundled sign-in test labels");
    let words: std::collections::BTreeMap<_, _> = labels.into_iter().map(|(key, values)| (key, language.pick(values))).collect();
    let enabled = crate::oidc::test_enabled(app);
    let response = if script && enabled {
        let js = format!("const words = {};\n{}", serde_json::to_string(&words).unwrap(), include_str!("sign-in-test.js"));
        Response::from_string(js).with_header(header("Content-Type", content_type("test.js")))
    } else {
        let origin = |url: &str| url::Url::parse(url).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
        let oidc = app.settings.oidc.as_ref();
        let provider = oidc.map(|o| origin(&o.issuer)).unwrap_or_default();
        let adfs = oidc.and_then(|o| o.passive_adfs.as_deref()).map(origin).unwrap_or_default();
        let policy = if enabled {
            format!("{}; frame-src 'self' {provider} {adfs}", CSP.replace("connect-src 'self'", &format!("connect-src 'self' {provider} {adfs}")))
        } else {
            CSP.to_owned()
        };
        let mut html = include_str!("sign-in-test.html").replace("{lang}", language.code())
            .replace("{provider}", &provider).replace("{adfs}", &adfs)
            .replace("{script}", if enabled { r#"<script type="module" src="/sign-in-test.js"></script>"# } else { "" })
            .replace("{initial}", words[if enabled { "initial" } else { "disabled" }]);
        for key in ["title", "note", "hint", "login", "home"] {
            html = html.replace(&format!("{{{key}}}"), words[key]);
        }
        Response::from_string(html).with_status_code(if enabled { 200 } else { 404 })
            .with_header(header("Content-Type", content_type("test.html"))).with_header(header("Content-Security-Policy", &policy))
    };
    respond(req, response.with_header(header("Cache-Control", "no-store")));
}

/// Sends a file of the page. An address that is no file is a transfer's (`/k3v9…`) or `/admin`: the page itself,
/// which finds out what to show.
pub fn send(req: Request, app: &App, path: &str) {
    if app.settings.page.anonymous_uploads && matches!(path, "/sign-in-test" | "/sign-in-test.js") {
        return sign_in_test(req, app, path.ends_with(".js"));
    }
    let automatic = app.settings.page.anonymous_uploads && app.settings.oidc.is_some();
    if automatic && matches!(path, "/automatic.js" | "/automatic-worker.js") {
        let worker = path == "/automatic-worker.js";
        let mut response = Response::from_string(if worker { WORKER } else { AUTOMATIC })
            .with_header(header("Content-Type", content_type(path))).with_header(header("Cache-Control", "no-store"));
        if worker {
            let origin = app.sessions.flow.authorization_origin().unwrap_or_default();
            response = response.with_header(header("Content-Security-Policy", &format!("default-src 'none'; connect-src 'self' {origin}")));
        }
        respond(req, response);
        return;
    }
    let automatic = automatic && path.trim_end_matches('/').is_empty();
    if path == "/maintenance.js" {
        respond(req, Response::from_string(MAINTENANCE).with_header(header("Content-Type", content_type(path))).with_header(header("Cache-Control", "no-store")));
        return;
    }
    let brand = app.branding();
    if matches!(path, "/branding.json" | "/favicon.ico") {
        let (bytes, mime) = match (path, &brand.favicon) {
            ("/branding.json", _) => (brand.json.clone(), "application/json"),
            (_, Some(icon)) => (icon.clone(), "image/x-icon"),
            _ => (include_bytes!("../../web/static/favicon.svg").to_vec(), "image/svg+xml"),
        };
        respond(req, Response::from_data(bytes).with_header(header("Content-Type", mime)).with_header(header("Cache-Control", "no-store")));
        return;
    }
    let name = path.trim_start_matches('/');
    // (A request's page is `/ask/<id>`.)
    let name = name.strip_prefix("ask/").filter(|n| !n.contains('.')).unwrap_or(name);
    let named = name.contains('.');
    if name.contains('/') || name.starts_with('.') || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        respond(req, plain(404, "not found"));
        return;
    }
    let name = if named { name } else { "index.html" };
    let file = app.settings.web.join(name);
    let Some(own) = stamp(&file) else {
        let r = if named { plain(404, "not found") } else { plain(503, "The page isn't here: build it first (scripts/web.sh), or set TRANSFER_WEB.") };
        respond(req, r);
        return;
    };
    let index = name == "index.html";
    let language = app.settings.pinned_language.map_or("", |lang| lang.code());
    let mut policy = CSP.to_string();
    if let Some(oidc) = app.settings.oidc.as_ref().filter(|_| automatic) {
        if let Some(endpoint) = &oidc.passive_adfs {
            let origin = |url: &str| url::Url::parse(url).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
            policy.push_str(&format!("; frame-src 'self' {} {}", origin(&oidc.issuer), origin(endpoint)));
        }
    }
    let suffix = if automatic { "-automatic" } else { "" };
    let tag = format!("\"{}{suffix}\"", if index { mark(&app.settings.web, &brand.stamp, language) } else { own });
    let same = asked(&req, "If-None-Match").is_some_and(|m| m.split(',').any(|t| t.trim().trim_start_matches("W/") == tag));
    let dress = |r: Response<Box<dyn std::io::Read + Send>>| {
        let r = r.with_header(header("ETag", &tag)).with_header(header("Cache-Control", "no-cache")).with_header(header("Vary", "Accept-Encoding"));
        if index { r.with_header(header("Content-Security-Policy", &policy)) } else { r }
    };
    if same {
        respond(req, dress(Response::empty(304).boxed()));
        return;
    }
    if index {
        let html = std::fs::read_to_string(&file).unwrap_or_default()
            .replace("/start.js?v=page", if automatic { "/automatic.js?v=page" } else { "/start.js?v=page" })
            .replace("{initial-language}", app.settings.pinned_language.unwrap_or_default().code())
            .replace("{pinned-language}", language)
            .replace("</body>", r#"<script type="module" src="/maintenance.js?v=page"></script></body>"#)
            .replace("?v=page", &format!("?v={}", tag.trim_matches('"')))
            .replace("{brand}", &brand.html_name());
        respond(req, dress(Response::from_data(html).boxed()).with_header(header("Content-Type", content_type(name))));
        return;
    }
    let brotli = asked(&req, "Accept-Encoding").is_some_and(|a| a.split(',').any(|w| w.trim().split(';').next() == Some("br")));
    let packed = brotli.then(|| std::fs::File::open(app.settings.web.join(format!("{name}.br"))).ok()).flatten();
    let small = packed.is_some();
    let Some(from) = packed.or_else(|| std::fs::File::open(&file).ok()) else {
        respond(req, plain(404, "not found"));
        return;
    };
    let mut r = dress(Response::from_file(from).boxed()).with_header(header("Content-Type", content_type(name)));
    if small {
        r = r.with_header(header("Content-Encoding", "br"));
    }
    respond(req, r);
}
