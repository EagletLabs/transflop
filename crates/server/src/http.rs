//! The web server: takes every request, hands each to a thread of its own (at most `MOST` at once), and the
//! small things every answer needs. The health check is answered at once, also when all threads are taken.

use crate::config::Settings;
use crate::directory::Directory;
use crate::hooks::Hooks;
use crate::log::Log;
use crate::mail::Mail;
use crate::sealed::Keys;
use crate::secrets::Secrets;
use crate::sessions::Sessions;
use crate::store::{digest, lock, Store};
use crate::usage::Usage;
use crate::users::{People, Person};
use transflop_shared::api::Limits;
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
use tiny_http::{Header, Method, Request, Response, Server};

/// Requests worked on at once, and those of one visitor.
const MOST: usize = 1024;
const MOST_EACH: usize = 128;

pub type Answer = Response<std::io::Cursor<Vec<u8>>>;

pub struct App {
    pub settings: Settings,
    branding: crate::branding::Packages,
    pub store: Store,
    pub secrets: Secrets,
    pub hooks: Hooks,
    pub keys: Arc<Keys>,
    pub people: People,
    pub sessions: Sessions,
    pub log: Log,
    pub usage: Usage,
    pub mail: Mail,
    /// None: there is none.
    pub directory: Option<Directory>,
}

impl App {
    pub fn branding(&self) -> Arc<crate::branding::Branding> {
        self.branding.current(self.settings.branding_dir.as_deref())
    }

    pub fn new(settings: Settings) -> Result<App, String> {
        let branding = crate::branding::Packages::new(settings.branding_dir.as_deref()).map_err(|why| format!("TRANSFER_BRANDING_DIR: {why}"))?;
        std::fs::create_dir_all(&settings.data).map_err(|e| format!("{} can't be made: {e}", settings.data.display()))?;
        let dev = settings.dev_user.clone().map(|(name, admin)| Person {
            id: digest(&format!("dev {name}")),
            email: format!("{name}@example.com"),
            login: name.clone(),
            name,
            admin,
            directory_names: settings.ldap.as_ref().is_some_and(|d| d.use_display_name),
            ..Default::default()
        });
        let keys = Arc::new(Keys::open(&settings.data, settings.key_file.as_deref(), settings.old_key_file.as_deref(), dev.is_some())?);
        let again = settings.old_key_file.is_some();
        let first = Limits { longest: settings.page.keeps.iter().copied().max().unwrap_or(0), per_person: settings.per_person, warn_at: 80, remove_old: true, double_after: Some(600) };
        let app = App {
            branding,
            people: People::open(&settings.data, keys.clone())?,
            log: Log::open(&settings.data, keys.clone())?,
            usage: Usage::open(&settings.data, keys.clone())?,
            mail: Mail::open(&settings.data, keys.clone(), settings.smtp.clone(), again)?,
            sessions: Sessions::new(dev, settings.oidc.as_ref().is_some_and(|o| o.public_url.starts_with("https://"))),
            store: Store::open(&settings.data, keys.clone(), first, settings.min_free, again, settings.page.anonymous_uploads)?,
            directory: settings.ldap.clone().map(Directory::new).transpose()?,
            secrets: Secrets::open(&settings.data, &keys, again)?,
            keys,
            hooks: Hooks { uploaded: settings.uploaded_hook.clone(), downloaded: settings.downloaded_hook.clone() },
            settings,
        };
        if app.store.old() > 0 {
            warning!("{} transfer(s) of the version before are still on the disk; they can't be opened, and go when their time is over, unless an admin wants to keep them", app.store.old());
        }
        // Whose key was being replaced when the server stopped. (Until it is done, both keys are there.)
        for (id, _) in app.people.all().iter().filter(|(_, p)| p.old_key.is_some()) {
            if app.store.end_new_key(&app.people, id).is_err() {
                warning!("someone's new key isn't on all of their files yet; tried again at the next start");
            }
        }
        // (Everything else was sealed with the new master key when it was opened.)
        if app.keys.moving() {
            app.keys.move_people(&app.people).map_err(|e| format!("the people couldn't be moved to the new master key: {e}"))?;
            if app.store.unread == 0 {
                app.keys.moved()?;
            } else {
                warning!("{} transfer(s) can't be read, so the old master key is still needed: put them back from a backup or take them away, and start again", app.store.unread);
            }
        }
        Ok(app)
    }

    /// The visitor's address, to count by: requests at once, sign-ins that were begun, wrong passwords.
    pub fn from(&self, req: &Request) -> String {
        // (The last one named is the one the proxy itself saw; those before it anyone can make up.)
        let named = asked(req, "X-Forwarded-For").filter(|_| self.settings.trust_proxy).and_then(|f| f.rsplit(',').next()).map(|f| f.trim().to_string());
        named.or_else(|| req.remote_addr().map(|a| a.ip().to_string())).unwrap_or_default()
    }
}

/// The value of something after the "?". (Only words of plain letters and numbers are ever asked for there.)
pub fn query(req: &Request, name: &str) -> Option<String> {
    req.url().split_once('?')?.1.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
}

pub fn header(name: &str, value: &str) -> Header {
    // (Only a value with a line end or such in it is refused; those are never put in one.)
    Header::from_bytes(name.as_bytes(), value.as_bytes()).unwrap_or_else(|_| Header::from_bytes(&b"X-Left-Out"[..], &b"1"[..]).expect("a plain header"))
}

/// A refusal or a short word, as plain text.
pub fn plain(status: u16, text: &str) -> Answer {
    Response::from_data(text.as_bytes().to_vec()).with_status_code(status).with_header(header("Content-Type", "text/plain; charset=utf-8")).with_header(header("Cache-Control", "no-store"))
}

pub fn respond<R: Read>(req: Request, r: Response<R>) -> bool {
    if r.status_code().0 >= 500 && !req.url().starts_with("/api/") {
        crate::mattermost::issue("HTTP", match r.status_code().0 {
            503 => "Service unavailable or overloaded (503)",
            502 => "Upstream failure (502)",
            _ => "Server failed to handle a request (5xx)",
        });
    }
    let r = r
        .with_header(header("X-Content-Type-Options", "nosniff"))
        .with_header(header("Referrer-Policy", "no-referrer"))
        .with_header(header("X-Frame-Options", "DENY"));
    req.respond(r).is_ok()
}

pub fn asked<'a>(req: &'a Request, name: &'static str) -> Option<&'a str> {
    req.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str().trim())
}

fn address() -> String {
    std::env::var("TRANSFER_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into())
}

/// The health check of the image: asks this machine's server for /healthz.
pub fn healthy() -> bool {
    use std::io::Write;
    use std::time::Duration;
    let port = address().rsplit(':').next().and_then(|p| p.parse::<u16>().ok()).unwrap_or(8080);
    let Ok(mut s) = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_secs(2)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    if s.write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n").is_err() {
        return false;
    }
    let mut answer = String::new();
    let _ = s.read_to_string(&mut answer);
    answer.split(' ').nth(1) == Some("200")
}

pub fn serve() -> Result<(), String> {
    // A failure inside the server says only where it was: its words could hold what a request carried.
    std::panic::set_hook(Box::new(|info| {
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        error!("something went wrong inside the server ({at})");
    }));
    let addr = address();
    let settings = crate::config::read(|n| std::env::var(n).ok())?;
    let collector = settings.otel.clone().map(crate::otel::Collector::new).transpose()?.map(Arc::new);
    if let Some(to) = &collector {
        crate::otel::begin(to.clone())?;
    }
    crate::oidc::check(&settings)?;
    let app = Arc::new(App::new(settings)?);
    if let Some(to) = collector {
        crate::otel::audit(&app, to)?;
    }
    let looks = app.clone();
    // (Beside the start: without it everything else goes on.)
    std::thread::spawn(move || looks.directory.as_ref().map(|d| d.check()));
    more_open_files();
    let server = Server::http(&addr).map_err(|e| format!("can't listen on {addr}: {e}"))?;
    info!("version {}, listening on {addr}, data in {}", env!("CARGO_PKG_VERSION"), app.settings.data.display());
    let sweeping = app.clone();
    std::thread::spawn(move || loop {
        let n = sweeping.store.sweep(crate::store::now());
        if n > 0 {
            info!("{n} transfer(s) had their time and are removed");
        }
        crate::tickets::sweep();
        crate::room::settle(&sweeping, crate::store::now());
        sweeping.mail.settle(crate::store::now());
        crate::usage::measure(&sweeping);
        crate::mattermost::disk(&sweeping.store);
        std::thread::sleep(std::time::Duration::from_secs(60));
    });
    take(&server, &app);
    // (It never ends by itself: whoever started it has to know, and start it again.)
    Err("the server stopped taking requests".into())
}

/// Requests being answered now, in all and by visitor.
#[derive(Default)]
struct Busy {
    all: usize,
    each: HashMap<String, usize>,
}

/// One of those places, until dropped.
struct Place {
    busy: Arc<Mutex<Busy>>,
    from: String,
}

impl Place {
    /// None: there is none left, or none for this visitor.
    fn take(busy: &Arc<Mutex<Busy>>, from: String) -> Option<Place> {
        let mut b = lock(busy);
        let theirs = b.each.get(&from).copied().unwrap_or(0);
        if b.all >= MOST || theirs >= MOST_EACH {
            return None;
        }
        b.all += 1;
        b.each.insert(from.clone(), theirs + 1);
        Some(Place { busy: busy.clone(), from })
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut b = lock(&self.busy);
        b.all -= 1;
        match b.each.get_mut(&self.from) {
            Some(n) if *n > 1 => *n -= 1,
            _ => drop(b.each.remove(&self.from)),
        }
    }
}

/// Takes requests until the server is stopped.
pub fn take(server: &Server, app: &Arc<App>) {
    let busy = Arc::<Mutex<Busy>>::default();
    while let Ok(req) = server.recv() {
        let (app, busy) = (app.clone(), busy.clone());
        // (Nothing is answered here: whoever is slow to take an answer, or to send what they said would come, would stop
        // everyone. A thread that can't be started drops the request: it is answered with an error.)
        if std::thread::Builder::new().name("request".into()).spawn(move || {
            // (Also when the server is as busy as it can be.)
            if req.url() == "/healthz" {
                let _ = req.respond(plain(200, "ok"));
                return;
            }
            let Some(_place) = Place::take(&busy, app.from(&req)) else {
                crate::mattermost::issue("HTTP", "Service unavailable or overloaded (503)");
                respond(req, plain(503, "busy").with_header(header("Retry-After", "5")));
                return;
            };
            // A failure ends only this request.
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(req, &app))).is_err() {
                error!("a request failed inside the server");
            }
        }).is_err() {
            error!("cannot start a request worker");
        }
    }
}

/// Each request being answered needs a few open files: a connection, what is read or written. Systems often start a
/// program with room for 1024 at most, and let it have more when it asks.
fn more_open_files() {
    use rustix::process::{getrlimit, setrlimit, Resource, Rlimit};
    const WANTED: u64 = MOST as u64 * 8;
    let now = getrlimit(Resource::Nofile);
    if now.current.is_none_or(|n| n >= WANTED) {
        return;
    }
    let most = now.maximum.map_or(WANTED, |m| m.min(WANTED));
    if setrlimit(Resource::Nofile, Rlimit { current: Some(most), maximum: now.maximum }).is_err() || most < WANTED {
        warning!("this system lets the server have few files open at once: with many visitors some are refused");
    }
}

fn handle(mut req: Request, app: &App) {
    let path = req.url().split('?').next().unwrap_or("").to_string();
    if path.starts_with("/api/") {
        let a = crate::api::answer(&mut req, app, &path);
        let status = a.status_code().0;
        // (Never the transfer: who has its address can open it.)
        if status >= 400 && !matches!(status, 401 | 404) {
            // api::no already sent the fixed, non-identifying problem category.
            crate::otel::say(crate::otel::Level::Warning, format!("{} {path} answered {status}", req.method()));
        }
        respond(req, a);
    } else if !matches!(req.method(), Method::Get | Method::Head) {
        respond(req, plain(405, "not allowed"));
    } else if path.starts_with("/t/") {
        if let Some(req) = crate::tickets::send(req, app, &path) {
            respond(req, plain(404, "not found"));
        }
    } else if matches!(path.as_str(), "/sign-in" | "/oidc-callback") {
        if let Some(req) = crate::oidc::page(req, app, &path) {
            respond(req, plain(404, "not found"));
        }
    } else if path.starts_with("/d/") {
        crate::download::send(req, app, &path);
    } else if let Some(response) = crate::oidc::before_page(&req, app, &path) {
        respond(req, response);
    } else {
        crate::page::send(req, app, &path);
    }
}
