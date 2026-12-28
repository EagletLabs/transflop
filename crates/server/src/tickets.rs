//! Downloads that were got ready, zips with a password among them. `POST /api/ticket` looks at everything that is
//! asked and gives a word; `GET /t/<word>` is the download, once, within a minute, for the browser that asked. So no
//! password is ever in an address. The password is only in memory, and goes with the ticket.
//!
//! Also here: the password someone always uses for their zips. It is kept with their profile, sealed, and never sent
//! back to anyone.

use crate::api::{files_of, json, read, signed};
use crate::download::{name_of, Getting, Kind, Pack, Way};
use crate::http::{plain, respond, Answer, App};
use crate::store::{digest, lock, word};
use transflop_shared::api::{Ask, How, Ticket, ZipPassword, ZIP_PASSWORD_LEAST, ZIP_PASSWORD_MOST};
use transflop_shared::Why;
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use tiny_http::{Method, Request};
use zeroize::Zeroizing;

/// How long a ticket waits, in seconds.
const WAITS: u64 = 60;
/// Tickets of one transfer that wait at once: anyone with its link can ask for them.
const MOST_WAITING: usize = 100;
/// The cookie that says which browser asked. (Its own: who isn't signed in has no other, and the one of a given
/// password doesn't come along to `/t/`.)
const BROWSER: &str = "ticket";
const LETTERS: usize = 32;

/// (No `Debug`: it has a password in it.)
#[derive(Clone)]
struct Waiting {
    id: String,
    keys: HashSet<String>,
    /// None: one file, as it is.
    pack: Option<Pack>,
    /// The hash of the transfer's password when this was asked: whoever asked had given it.
    hash: Option<String>,
    who: Option<String>,
    /// Digest of the browser's word.
    browser: String,
    until: Instant,
}

/// By the digest of their word.
static WAITING: LazyLock<Mutex<HashMap<String, Waiting>>> = LazyLock::new(Default::default);

/// Forgets those whose time is over, and their passwords.
pub fn sweep() {
    let t = Instant::now();
    lock(&WAITING).retain(|_, w| w.until > t);
}

/// Answers its own routes under `/api/`; None: not one of them. (`api.rs` asked for a `POST` with `HEADER` already.)
pub fn answer(req: &mut Request, app: &App, path: &str) -> Option<Result<Answer, Why>> {
    match path {
        "/api/ticket" => Some(ticket(req, app)),
        "/api/zip-password" => Some(zip_password(req, app)),
        _ => None,
    }
}

fn is_fit(password: &str) -> bool {
    (ZIP_PASSWORD_LEAST..=ZIP_PASSWORD_MOST).contains(&password.chars().count()) && !password.chars().any(char::is_control)
}

/// 20 letters that don't look alike, in fours so that they can be typed over: 100 bits.
fn made() -> String {
    [(); 5].map(|_| word(4)).join("-")
}

fn zip_password(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    let new: Option<String> = read(req)?;
    if new.as_deref().is_some_and(|p| !is_fit(p)) {
        return Err(Why::Bad);
    }
    app.people.change(&who.id, |p| p.zip_password = new).map_err(|_| Why::Failed)?;
    Ok(json(200, &true))
}

fn ticket(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let a: Ask = read(req)?;
    let (t, note, who) = files_of(req, app, &a.id)?;
    let keys: HashSet<String> = match a.keys {
        None => note.files.iter().map(|f| f.key.clone()).collect(),
        Some(keys) => keys.into_iter().collect(),
    };
    if keys.is_empty() {
        return Err(Why::Bad);
    }
    let files: Vec<_> = note.files.iter().filter(|f| keys.contains(&f.key)).collect();
    // (One that was fetched for the last time since the page was opened, or never was there.)
    if files.len() < keys.len() {
        return Err(Why::Gone);
    }
    let left_out = files.iter().filter(|f| app.store.all_taken(&t, f, note.limit)).count();
    if left_out == files.len() {
        return Err(Why::Busy);
    }
    let mut told = None;
    let (kind, password) = match a.how {
        How::Plain => (Kind::Zip, None),
        How::TarGz => (Kind::TarGz, None),
        How::Locked(ZipPassword::Mine) => (Kind::Zip, Some(signed(req, app)?.1.zip_password.ok_or(Why::Bad)?)),
        How::Locked(ZipPassword::Make) => {
            told = Some(made());
            (Kind::Zip, told.clone())
        }
        How::Locked(ZipPassword::Typed(p)) if is_fit(&p) => (Kind::Zip, Some(p)),
        How::Locked(ZipPassword::Typed(_)) => return Err(Why::Bad),
    };
    let password = password.map(Zeroizing::new);
    let (pack, name) = match (&files[..], kind) {
        ([f], Kind::Zip) if password.is_none() => (None, f.name.clone()),
        (files, kind) => {
            let name = match (files, kind) {
                ([f], Kind::Zip) => format!("{}.zip", f.name),
                _ => name_of(&note, kind, &app.branding().name),
            };
            (Some(Pack { kind, name: name.clone(), password }), name)
        }
    };
    // (The same for all of a browser's tickets: with a new one each time, two at once would be in each other's way.)
    let is_ours = |w: &&str| w.len() == LETTERS && w.bytes().all(|b| b.is_ascii_alphanumeric());
    let browser = app.sessions.word(req, BROWSER).filter(is_ours).map_or_else(|| word(LETTERS), str::to_string);
    let ticket = word(LETTERS);
    sweep();
    {
        let mut all = lock(&WAITING);
        if all.values().filter(|w| w.id == note.id).count() >= MOST_WAITING {
            return Err(Why::Busy);
        }
        let until = Instant::now() + Duration::from_secs(WAITS);
        all.insert(digest(&ticket), Waiting { id: note.id, keys, pack, hash: note.password, who: who.map(|p| p.id), browser: digest(&browser), until });
    }
    Ok(json(200, &Ticket { ticket, name, password: told, left_out }).with_header(app.sessions.cookie(req, BROWSER, &browser, WAITS)))
}

/// `GET /t/<ticket>`. Gives the request back when it isn't one.
pub fn send(req: Request, app: &App, path: &str) -> Option<Request> {
    let Some(ticket) = path.strip_prefix("/t/") else { return Some(req) };
    let Some((g, pack)) = redeemed(&req, app, ticket) else {
        // (The same for one that never was, was used, waited too long or is another browser's.)
        let said = crate::sessions::language(&req, app).pick(["Deze download is niet meer beschikbaar. Ga terug en begin hem opnieuw.", "This download is no longer available. Go back and start it again.",
            "Dieser Download ist nicht mehr verfügbar. Gehen Sie zurück und starten Sie ihn erneut.",
            "Ce téléchargement n’est plus disponible. Revenez en arrière et relancez-le.",
            "Esta descarga ya no está disponible. Vuelva atrás e iníciela de nuevo."]);
        respond(req, plain(404, said));
        return None;
    };
    match pack {
        Some(pack) => crate::download::archive(req, app, g, &pack),
        None => {
            let f = g.note.files[0].clone();
            crate::download::one(req, app, g, f, Way::Ticket);
        }
    }
    None
}

/// Uses a ticket up, and looks once more whether it may still be had: that may have changed in the meantime.
fn redeemed(req: &Request, app: &App, ticket: &str) -> Option<(Getting, Option<Pack>)> {
    let who = app.sessions.person(req);
    let browser = digest(app.sessions.word(req, BROWSER)?);
    let w = {
        let mut all = lock(&WAITING);
        let at = digest(ticket);
        // (Another browser doesn't use it up for the one it is for.)
        let w = all.get(&at).filter(|w| w.browser == browser && w.who == who.as_ref().map(|p| p.id.clone()))?;
        // (Asking only what it is doesn't either.)
        let w = if *req.method() == Method::Head { w.clone() } else { all.remove(&at)? };
        Some(w).filter(|w| w.until > Instant::now())?
    };
    let t = app.store.get(&w.id)?;
    let mut note = t.note();
    note.may_open(who.as_ref(), note.password == w.hash).ok()?;
    note.files.retain(|f| w.keys.contains(&f.key));
    (!note.files.is_empty()).then_some((Getting { t, note, who }, w.pack))
}

/// As if this ticket had waited its whole time.
#[cfg(test)]
pub fn too_late(ticket: &str) {
    if let Some(w) = lock(&WAITING).get_mut(&digest(ticket)) {
        w.until = Instant::now();
    }
}
