//! `/api/…`: sending, asking, opening, and what someone does with their own transfers. The table of routes is in
//! `shared/src/api.rs`; those of signing in, downloads and admins are answered by their own files.

use crate::mail::{tell, News};
use crate::http::{asked, header, plain, query, App};
use crate::store::{Decided, Most, Note, Sent, Transfer};
use crate::users::{Person, Place, Profile};
use transflop_shared::api::*;
use transflop_shared::{Have, Keep, NewFile, Open, Problem, Why, HEADER, PIECE_MOST, TOKEN_HEADER};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::io::Read;
use std::sync::Arc;
use tiny_http::{Method, Request, Response};

/// A request's words (never a file's bytes), at most.
const MOST_JSON: u64 = 4 << 20;
/// Bytes of a password someone types, at most.
const MOST_PASSWORD: usize = 1000;
/// Letters of a reason, or of a name of someone who may open it.
pub const MOST_WORDS: usize = 1000;

type Answer = crate::http::Answer;

pub fn json<T: Serialize>(status: u16, value: &T) -> Answer {
    Response::from_data(serde_json::to_vec(value).unwrap_or_default())
        .with_status_code(status)
        .with_header(header("Content-Type", "application/json"))
        .with_header(header("Cache-Control", "no-store"))
}

pub fn no(why: Why) -> Answer {
    crate::mattermost::blocked(why);
    let status = match why {
        Why::Bad => 400,
        Why::Gone => 404,
        Why::PasswordNeeded | Why::WrongPassword | Why::SignIn => 401,
        Why::TooManyTries => 429,
        Why::FileTooBig | Why::TransferTooBig | Why::AnonymousSessionTooBig => 413,
        Why::NoRoom | Why::OverQuota => 507,
        Why::NotForYou => 403,
        Why::Busy => 409,
        Why::NotKnown => 400,
        // (Not 503: a proxy may have its own page for that.)
        Why::Failed | Why::NoDirectory => 500,
    };
    json(status, &Problem { why })
}

pub fn read<T: DeserializeOwned>(req: &mut Request) -> Result<T, Why> {
    let mut body = Vec::new();
    req.as_reader().take(MOST_JSON + 1).read_to_end(&mut body).map_err(|_| Why::Bad)?;
    if body.len() as u64 > MOST_JSON {
        return Err(Why::Bad);
    }
    serde_json::from_slice(&body).map_err(|_| Why::Bad)
}

fn yes() -> Result<Answer, Why> {
    Ok(json(200, &true))
}

pub fn answer(req: &mut Request, app: &App, path: &str) -> Answer {
    if *req.method() == Method::Get {
        match path {
            "/api/maintenance" => return crate::maintenance::public(app),
            "/api/config" => return json(200, &config(app)),
            "/api/me" => return me(req, app).unwrap_or_else(no),
            _ => {}
        }
    }
    if *req.method() != Method::Post {
        return plain(405, "not allowed");
    }
    if asked(req, HEADER).is_none() {
        return no(Why::Bad);
    }
    if let Some(done) = crate::oidc::answer(req, app, path).or_else(|| crate::admin::answer(req, app, path)).or_else(|| crate::tickets::answer(req, app, path)) {
        return done.unwrap_or_else(no);
    }
    let done = match path {
        "/api/draft" => draft(req, app),
        "/api/heartbeat" if app.settings.page.anonymous_uploads => heartbeat(req, app),
        "/api/files" => files(req, app),
        "/api/have" => have(req, app),
        "/api/piece" => piece(req, app),
        "/api/remove-file" => remove_file(req, app),
        "/api/finish" => finish(req, app),
        "/api/text" => text(req, app),
        "/api/ask" => ask(req, app),
        "/api/asked" => request(req, app),
        "/api/mine" => mine(req, app),
        "/api/publish-draft" => publish_draft(req, app),
        "/api/discard-draft" => discard_draft(req, app),
        "/api/change" => change(req, app),
        "/api/more" => more(req, app),
        "/api/longer" => longer(req, app),
        "/api/stop" => stop(req, app),
        "/api/mail" => crate::mail::send(req, app),
        "/api/open" => open(req, app),
        "/api/read-text" => read_text(req, app),
        "/api/settings" => settings(req, app),
        "/api/more-room" => crate::room::ask(req, app),
        "/api/new-key" => new_key(req, app),
        "/api/people" => people(req, app),
        _ => Err(Why::Gone),
    };
    done.unwrap_or_else(no)
}

// ---- What can be chosen

/// Every time there is, to choose or to ask for, shortest first. (An admin's `Limits.longest` is one of these.)
pub fn offered(app: &App) -> Vec<Keep> {
    let page = &app.settings.page;
    let mut all: Vec<Keep> = page.keeps.iter().chain(&page.longer).copied().collect();
    all.sort_unstable();
    all.dedup();
    all
}

/// What the page is told, with the limits as they are now.
pub fn config(app: &App) -> Config {
    let longest = app.store.limits().longest;
    let (mut keeps, mut longer): (Vec<_>, Vec<_>) = offered(app).into_iter().partition(|k| *k <= longest);
    if keeps.is_empty() && !longer.is_empty() {
        keeps.push(longer.remove(0));
    }
    let usual = app.settings.page.usual_keep;
    let usual_keep = if keeps.contains(&usual) { usual } else { keeps.last().copied().unwrap_or(usual) };
    Config { keeps, usual_keep, longer, ..app.settings.page.clone() }
}

/// Words someone typed, without what isn't one. (Lines stay lines.)
pub fn words(text: &str, most: usize) -> Result<String, Why> {
    let text: String = text.trim().chars().filter(|c| crate::store::seen(*c) || matches!(c, '\n' | '\t')).collect();
    if text.chars().count() > most { Err(Why::Bad) } else { Ok(text) }
}

fn line(text: &str, most: usize) -> Result<String, Why> {
    words(&text.replace(['\n', '\r', '\t'], " "), most)
}

/// Looks terms over, and hashes the password. `was`: what they change.
fn decided(app: &App, what: What, t: Terms, was: Option<&Note>) -> Result<Decided, Why> {
    let config = config(app);
    // (A time an admin allowed stays, though it can't be chosen.)
    if !config.keeps.contains(&t.keep) && was.is_none_or(|n| !n.finished || n.keep != t.keep) {
        return Err(Why::Bad);
    }
    if t.limit == Some(0) {
        return Err(Why::Bad);
    }
    let who = match t.who {
        Who::Named(names) => {
            let clean = |n| Ok(match n {
                Whom::Typed(n) => Whom::Typed(line(&n, MOST_WORDS)?),
                known => known,
            });
            let names = names.into_iter().map(clean).collect::<Result<Vec<_>, _>>()?;
            let names: Vec<Whom> = names.into_iter().filter(|n| !matches!(n, Whom::Typed(t) if t.is_empty())).collect();
            // (What came in has nobody in it: it is only its owner's, whatever is said here.)
            if names.is_empty() && what != What::Received || names.len() > MOST_NAMED {
                return Err(Why::Bad);
            }
            let before = match was.map(|n| &n.who) {
                Some(Who::Named(all)) => &all[..],
                _ => &[],
            };
            Who::Named(crate::directory::settled(app.directory.as_ref(), names, before)?)
        }
        // (Only what was for them already stays so.)
        Who::SignedIn if was.is_none_or(|n| n.who != Who::SignedIn) => return Err(Why::Bad),
        who => who,
    };
    let had = was.is_some_and(|n| n.password.is_some());
    let has = t.password.as_ref().map_or(had, |p| !p.is_empty());
    if config.password_required && !has && matches!(what, What::Files | What::Text) {
        return Err(Why::PasswordNeeded);
    }
    let (title, message) = (line(&t.title, MOST_TITLE)?, words(&t.message, MOST_MESSAGE)?);
    let password = match t.password {
        None => None,
        Some(p) if p.is_empty() => Some(None),
        Some(p) if p.len() > MOST_PASSWORD => return Err(Why::Bad),
        Some(p) => Some(Some(crate::secrets::hash(&p)?)),
    };
    Ok(Decided { title, message, keep: t.keep, limit: t.limit, who, password })
}

// ---- Who asks

/// Who is signed in, with what is kept about them (made when this is the first time they are seen).
pub fn signed(req: &Request, app: &App) -> Result<(Person, Profile), Why> {
    let mut who = app.sessions.person(req).ok_or(Why::SignIn)?;
    // A previous session must not overwrite profile details from a more recent sign-in.
    let profile = app.people.get(&who.id).map_or_else(|| app.people.came(&who), Ok).map_err(|e| {
        error!("a profile couldn't be written: {}", e.kind());
        Why::Failed
    })?;
    if who.directory_names && matches!(who.place, Place::Linked(_)) {
        who.name.clone_from(&profile.name);
    }
    Ok((who, profile))
}

fn name_of(app: &App, id: &str) -> String {
    app.people.get(id).map(|p| p.name).unwrap_or_default()
}

fn named(who: &Option<Person>) -> &str {
    who.as_ref().map_or("", |p| &p.name)
}

/// Something that may be opened, by who asks now.
pub struct LetIn {
    pub t: Arc<Transfer>,
    pub note: Note,
    pub who: Option<Person>,
    /// Its password was given just now: the browser is to remember that.
    given: bool,
}

/// Whether this browser gave its password before.
fn gave(req: &Request, app: &App, note: &Note) -> bool {
    let Some(hash) = &note.password else { return false };
    let (name, pass) = (format!("transfer_{}", note.id), app.secrets.pass(&note.id, hash));
    let cookies = req.headers().iter().filter(|h| h.field.equiv("Cookie"));
    cookies.flat_map(|h| h.value.as_str().split(';')).filter_map(|c| c.trim().split_once('=')).any(|(n, v)| n == name && v == pass)
}

/// The way in to everything that is given away. `kinds`: what may be meant here; any other is `Gone`.
fn let_in(req: &Request, app: &App, id: &str, password: &str, kinds: &[What]) -> Result<LetIn, Why> {
    let t = app.store.get(id).ok_or(Why::Gone)?;
    let note = t.note();
    if !kinds.contains(&note.what) {
        return Err(Why::Gone);
    }
    let mut who = app.sessions.person(req);
    if let (Some(d), Some(p), Who::Named(_)) = (&app.directory, &mut who, &note.who) {
        // (The directory couldn't be asked when they signed in. Perhaps it can now.)
        if let Place::Unasked(value) = &p.place {
            // The session keeps the display name chosen at sign-in.
            (p.place, _) = d.place(value.clone());
            app.sessions.placed(req, &p.place);
            if matches!(p.place, Place::Unasked(_)) && note.may_open(Some(p), true) == Err(Why::NotForYou) {
                return Err(Why::NoDirectory);
            }
        }
    }
    let given = match (note.may_open(who.as_ref(), gave(req, app, &note)), &note.password) {
        (Err(Why::PasswordNeeded), Some(hash)) => {
            app.secrets.transfer(&note.id, &app.from(req), password, hash)?;
            note.may_open(who.as_ref(), true)?;
            true
        }
        (may, _) => {
            may?;
            false
        }
    };
    Ok(LetIn { t, note, who, given })
}

/// A transfer whose files this browser may have. (Its password was given to `/api/open` before.)
pub fn files_of(req: &Request, app: &App, id: &str) -> Result<(Arc<Transfer>, Note, Option<Person>), Why> {
    let l = let_in(req, app, id, "", &[What::Files, What::Received])?;
    Ok((l.t, l.note, l.who))
}

impl LetIn {
    /// From now on this browser may have it without the password: a cookie only its downloads and `/api` carry.
    fn remembered(&self, req: &Request, app: &App, a: Answer) -> Answer {
        let Some(hash) = self.note.password.as_ref().filter(|_| self.given) else { return a };
        let secure = if app.sessions.https(req) { "; Secure" } else { "" };
        let pass = app.secrets.pass(&self.note.id, hash);
        let cookie = |path: &str| header("Set-Cookie", &format!("transfer_{}={pass}; Path={path}; HttpOnly; SameSite=Strict{secure}", self.note.id));
        a.with_header(cookie(&format!("/d/{}", self.note.id))).with_header(cookie("/api/"))
    }

    fn is_mine(&self) -> bool {
        self.note.is_owner(self.who.as_ref())
    }
}

// ---- Sending

fn draft(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let new: NewDraft = read(req)?;
    let (id, token) = match &new.request {
        Some(id) => {
            let l = let_in(req, app, id, &new.password, &[What::Request])?;
            app.store.answer(&app.people, &l.note, l.who.map(|p| p.name), &app.from(req))?
        }
        None => match signed(req, app) {
            Ok((who, _)) => app.store.draft(&app.people, &who.id)?,
            Err(Why::SignIn) if app.settings.page.anonymous_uploads && query(req, "personal").is_none() => {
                let owner = crate::store::ANONYMOUS;
                if app.people.get(owner).is_none() {
                    app.people.came(&Person { id: owner.into(), ..Default::default() }).map_err(|_| Why::Failed)?;
                }
                if app.settings.page.max_anonymous_session.is_some() {
                    const NAME: &str = "transfer_guest";
                    let guest = app.sessions.word(req, NAME).filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
                        .map(str::to_owned).unwrap_or_else(|| crate::store::word(32));
                    let (id, token) = app.store.start_draft(&app.people, owner, Some(crate::store::digest(&guest)))?;
                    return Ok(json(200, &Draft { id, token })
                        .with_header(app.sessions.cookie(req, NAME, &guest, crate::sessions::LONGEST)));
                }
                app.store.draft(&app.people, owner)?
            }
            Err(why) => return Err(why),
        },
    };
    Ok(json(200, &Draft { id, token }))
}

fn senders(req: &Request) -> Result<(String, String), Why> {
    Ok((query(req, "id").ok_or(Why::Bad)?, asked(req, TOKEN_HEADER).ok_or(Why::Gone)?.to_string()))
}

fn heartbeat(req: &Request, app: &App) -> Result<Answer, Why> {
    let (id, token) = senders(req)?;
    app.store.heartbeat(&id, &token)?;
    yes()
}

fn files(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (id, token) = senders(req)?;
    let new: Vec<NewFile> = read(req)?;
    let page = &app.settings.page;
    Ok(json(200, &app.store.add_files(&app.people, &id, &token, &new, Most { file: page.max_file, transfer: page.max_transfer, session: page.max_anonymous_session })?))
}

fn have(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (id, token) = senders(req)?;
    let key = query(req, "key").ok_or(Why::Bad)?;
    Ok(json(200, &Have { have: app.store.have(&id, &token, &key)? }))
}

fn piece(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (id, token) = senders(req)?;
    let key = query(req, "key").ok_or(Why::Bad)?;
    let at = query(req, "at").and_then(|a| a.parse().ok()).ok_or(Why::Bad)?;
    let len = req.body_length().ok_or(Why::Bad)? as u64;
    if len > PIECE_MOST {
        return Err(Why::Bad);
    }
    let have = app.store.add(&app.people, &id, &token, &key, at, len, req.as_reader())?;
    Ok(json(200, &Have { have }))
}

fn remove_file(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (id, token) = senders(req)?;
    app.store.remove_file(&id, &token, &query(req, "key").ok_or(Why::Bad)?)?;
    yes()
}

fn finish(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (id, token) = senders(req)?;
    let f: Finish = read(req)?;
    let was = app.store.senders_note(&id, &token)?;
    if was.owner == crate::store::ANONYMOUS && f.terms.as_ref().is_some_and(|t| t.who != Who::Anyone) {
        return Err(Why::SignIn);
    }
    // (Who answers a request can't set its terms.)
    if f.terms.is_some() && was.request.is_some() {
        return Err(Why::Bad);
    }
    let terms = f.terms.map(|t| decided(app, was.what, t, Some(&was))).transpose()?;
    finished(app, app.store.finish(&id, &token, terms, &f.comments)?)
}

fn publish_draft(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    let d: PublishDraft = read(req)?;
    let terms = decided(app, What::Files, d.terms, None)?;
    finished(app, app.store.publish_draft(&who, &d.id, &d.keys, terms)?)
}

fn discard_draft(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    let Id { id } = read(req)?;
    app.store.discard_draft(&who, &id)?;
    yes()
}

fn finished(app: &App, done: crate::store::Finished) -> Result<Answer, Why> {
    let n = &done.note;
    if !done.new.is_empty() {
        app.hooks.uploaded(n, &done.new);
        match n.what {
            What::Received => {
                app.log.add(n.sender.as_deref().unwrap_or(""), Did::Received, &n.title);
                tell(app, &n.owner, News::Came(n, done.new.len()));
            }
            _ => app.log.add(&name_of(app, &n.owner), if done.first { Did::Sent } else { Did::Changed }, &n.title),
        }
    }
    Ok(json(200, &Link { id: n.id.clone(), expires: n.expires }))
}

fn text(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    let new: NewText = read(req)?;
    if new.text.trim().is_empty() || new.text.chars().count() > MOST_TEXT {
        return Err(Why::Bad);
    }
    let note = app.store.text(&app.people, &who.id, decided(app, What::Text, new.terms, None)?, &new.text)?;
    app.log.add(&who.name, Did::Sent, &note.title);
    Ok(json(200, &Link { id: note.id, expires: note.expires }))
}

// ---- Asking for files

fn ask(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    let terms: Terms = read(req)?;
    let note = app.store.ask(&app.people, &who.id, decided(app, What::Request, terms, None)?)?;
    app.log.add(&who.name, Did::Asked, &note.title);
    Ok(json(200, &Link { id: note.id, expires: note.expires }))
}

fn request(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let o: Open = read(req)?;
    let l = let_in(req, app, &o.id, &o.password, &[What::Request])?;
    if !l.is_mine() {
        l.t.opened();
    }
    let n = &l.note;
    let a = json(200, &Asked { title: n.title.clone(), message: n.message.clone(), from: name_of(app, &n.owner), expires: n.expires });
    Ok(l.remembered(req, app, a))
}

// ---- Opening

fn shown(f: &Sent, mine: bool) -> FileShown {
    FileShown {
        key: f.key.clone(),
        name: f.name.clone(),
        path: f.path.clone(),
        size: f.size,
        kind: f.kind.clone(),
        comment: f.comment.clone(),
        downloads: f.downloads,
        // (When someone else fetched it is for its owner to know.)
        last_download: f.last_download.filter(|_| mine),
    }
}

fn open(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let o: Open = read(req)?;
    let l = let_in(req, app, &o.id, &o.password, &[What::Files, What::Received, What::Text])?;
    let (n, mine) = (&l.note, l.is_mine());
    // (Of a text is noted when it was read.)
    if !mine && n.what != What::Text {
        l.t.opened();
    }
    let opened = Opened {
        what: n.what,
        title: n.title.clone(),
        message: n.message.clone(),
        from: if n.what == What::Received { n.sender.clone().unwrap_or_default() } else { name_of(app, &n.owner) },
        expires: n.expires,
        limit: n.limit,
        files: if n.what == What::Text { Vec::new() } else { n.files.iter().map(|f| shown(f, mine)).collect() },
        mine,
    };
    Ok(l.remembered(req, app, json(200, &opened)))
}

fn read_text(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let o: Open = read(req)?;
    let l = let_in(req, app, &o.id, &o.password, &[What::Text])?;
    let key = &l.note.files.first().ok_or(Why::Gone)?.key;
    // (Two at once: one gets it.)
    let taken = app.store.take(&l.t, key)?;
    let mut text = String::new();
    app.store.read(&app.people, &l.t, key)?.read_to_string(&mut text).map_err(|e| {
        warning!("a text couldn't be read: {}", e.kind());
        Why::Failed
    })?;
    app.store.done(taken);
    app.log.add(named(&l.who), Did::ReadText, &l.note.title);
    if !l.is_mine() && l.t.fetched(&l.note) {
        tell(app, &l.note.owner, News::Fetched(&l.note));
    }
    Ok(json(200, &text))
}

// ---- Someone's own

fn me(req: &Request, app: &App) -> Result<Answer, Why> {
    let (who, p) = signed(req, app)?;
    let p = crate::room::settle_one(app, &who.id, crate::store::now()).unwrap_or(p);
    let p = crate::mail::heard(app, &who.id, p, crate::sessions::language(req, app));
    let keeps = config(app).keeps;
    let limits = app.store.limits();
    Ok(json(
        200,
        &Me {
            transfers: app.store.live_count(&who) as u32,
            waiting: if who.admin { (app.store.wishes().len() + crate::room::waiting(app).len()) as u32 } else { 0 },
            used: app.store.used_by(&who.id),
            most: crate::room::most(&limits, Some(&p)),
            room: crate::room::shown(&limits, &p),
            name: who.name,
            email: who.email,
            admin: who.admin,
            // (A usual time that can't be chosen any more is none.)
            settings: MySettings { keep: p.settings.keep.filter(|k| keeps.contains(k)), ..p.settings },
            zip_password_set: p.zip_password.is_some(),
            key_made: p.key_made,
            mail: app.mail.shown(),
            directory: app.directory.is_some(),
        },
    ))
}

fn mine(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    let one = |n: Note| MyTransfer {
        what: n.what,
        terms: n.terms(),
        has_password: n.password.is_some(),
        created: n.created,
        expires: n.expires,
        files: if n.what == What::Text { Vec::new() } else { n.files.iter().chain(&n.gone).map(|f| shown(f, true)).collect() },
        opened: n.opened,
        wish: n.wish.map(|w| (w.keep, w.state)),
        request: n.request,
        sender: n.sender,
        id: n.id,
    };
    let (live, drafts) = app.store.mine(&who);
    let drafts = drafts.into_iter().map(|d| UploadDraft {
        id: d.id,
        files: d.files.iter().map(|f| shown(f, true)).collect(),
        arrived: d.arrived,
        delete_at: d.delete_at,
    }).collect();
    Ok(json(200, &Mine { drafts, transfers: live.into_iter().map(one).collect() }))
}

fn change(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    let c: Change = read(req)?;
    let t = app.store.owned(&c.id, &who)?;
    let was = t.note();
    app.store.change(&t, decided(app, was.what, c.terms, Some(&was))?)?;
    app.log.add(&who.name, Did::Changed, &t.note().title);
    yes()
}

fn more(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    let id = query(req, "id").ok_or(Why::Bad)?;
    let token = app.store.more(&*app.store.owned(&id, &who)?)?;
    Ok(json(200, &Draft { id, token }))
}

fn longer(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    let l: Longer = read(req)?;
    let t = app.store.owned(&l.id, &who)?;
    if !config(app).longer.contains(&l.keep) {
        return Err(Why::Bad);
    }
    app.store.ask_longer(&t, l.keep, words(&l.reason, MOST_WORDS)?)?;
    app.log.add(&who.name, Did::AskedLonger, &t.note().title);
    crate::mattermost::request("Longer retention requested");
    crate::mail::ask_admins(app, &who, "een langere bewaartijd");
    yes()
}

fn stop(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    let Id { id } = read(req)?;
    app.store.owned(&id, &who)?;
    let note = app.store.delete(&id)?;
    app.log.add(&who.name, Did::Stopped, &note.title);
    yes()
}

fn settings(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    let new: MySettings = read(req)?;
    if new.keep.is_some_and(|k| !config(app).keeps.contains(&k)) {
        return Err(Why::Bad);
    }
    app.people.change(&who.id, |p| {
        // (A page from before there was e-mail doesn't say it: then it stays.)
        let mail = new.mail.or(p.settings.mail);
        p.settings = MySettings { mail, ..new };
    }).map_err(|_| Why::Failed)?;
    yes()
}

fn people(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    let Some(d) = &app.directory else { return Err(Why::Gone) };
    let Search { text } = read(req)?;
    Ok(json(200, &d.search(&who.id, &line(&text, MOST_WORDS)?)?))
}

fn new_key(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    app.store.new_key(&app.people, &who.id)?;
    yes()
}
