//! `/d/<transfer>/<file>`, and `all.zip` or `all.tar.gz` for everything. Each is checked by itself: only who may
//! open the transfer gets a file. A download that broke off goes on where it was (`Range`), except of a file with a
//! limit: that is always sent from its start, and counts once, when all of it was sent and not before. (Counted by its
//! last byte alone, someone could have the rest of it as often as they like.)
//!
//! What a ticket stands for (tickets.rs) is sent from here too, zips with a password among them. Everything is opened
//! while it is sent: nothing of it is ever readable on the disk, or whole in memory.

use crate::http::{asked, header, plain, query, respond, Answer, App};
use crate::store::{Note, Sent, Taken, Transfer};
use crate::users::Person;
use transflop_shared::api::Did;
use transflop_shared::{preview, Why, ONCE};
use std::cell::Cell;
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom, Write};
use std::rc::Rc;
use std::sync::Arc;
use tiny_http::{Header, Method, Request, StatusCode};
use zeroize::Zeroizing;

fn encoded(name: &str) -> String {
    name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn attachment(name: &str) -> String {
    let safe: String = name.chars().map(|c| if c.is_ascii() && !c.is_control() && !"\"\\%".contains(c) { c } else { '_' }).collect();
    format!("attachment; filename=\"{safe}\"; filename*=UTF-8''{}", encoded(name))
}

/// As many downloads as are left are on their way to others.
fn busy(req: &Request, app: &App) -> Answer {
    plain(409, crate::sessions::language(req, app).pick(["De laatste downloads hiervan zijn onderweg naar anderen. Probeer het later nog eens.", "The last downloads of this are on their way to others. Try again later.",
        "Die letzten Downloads laufen bereits. Versuchen Sie es später erneut.",
        "Les derniers téléchargements sont en cours. Réessayez plus tard.",
        "Las últimas descargas están en curso. Vuelva a intentarlo más tarde."]))
}

/// Files that may be sent to who asks: those in the note.
pub struct Getting {
    pub t: Arc<Transfer>,
    pub note: Note,
    pub who: Option<Person>,
}

/// How one file is asked for.
#[derive(Clone, Copy, PartialEq)]
pub enum Way {
    Address,
    Look,
    /// Only once, so there is no going on where it was.
    Ticket,
}

pub fn send(req: Request, app: &App, path: &str) {
    let mut parts = path.trim_start_matches("/d/").split('/');
    let (Some(id), Some(what), None) = (parts.next(), parts.next(), parts.next()) else {
        respond(req, plain(404, "not found"));
        return;
    };
    let looking = query(&req, "preview").is_some();
    let Ok((t, note, who)) = crate::api::files_of(&req, app, id) else {
        // (The transfer's own page asks for the password or to sign in, or says that it is gone.)
        let known = id.bytes().all(|b| b.is_ascii_alphanumeric());
        if looking || !known {
            respond(req, plain(404, "not found"));
        } else {
            respond(req, plain(303, "").with_header(header("Location", &format!("/{id}"))));
        }
        return;
    };
    let all = |kind| Pack { kind, name: name_of(&note, kind, &app.branding().name), password: None };
    match what {
        "all.zip" => {
            let pack = all(Kind::Zip);
            archive(req, app, Getting { t, note, who }, &pack)
        }
        "all.tar.gz" => {
            let pack = all(Kind::TarGz);
            archive(req, app, Getting { t, note, who }, &pack)
        }
        key => match note.files.iter().find(|f| f.key == key).cloned() {
            Some(f) => one(req, app, Getting { t, note, who }, f, if looking { Way::Look } else { Way::Address }),
            None if looking => {
                respond(req, plain(404, "not found"));
            }
            None => {
                respond(req, plain(303, "").with_header(header("Location", &format!("/{id}"))));
            }
        },
    }
}

/// The part of `len` bytes that `Range` asks for: from, and how many. What isn't understood gets everything.
fn part(range: &str, len: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some((from, to)) = range.strip_prefix("bytes=").and_then(|r| r.split_once('-')) else { return Ok(None) };
    let number = |s: &str| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<u64>().ok()).flatten();
    let (first, last) = match (number(from), number(to)) {
        (Some(a), Some(b)) if a <= b => (a, b),
        (Some(a), None) if to.is_empty() => (a, u64::MAX),
        (None, Some(n)) if from.is_empty() => (if n == 0 { len } else { len.saturating_sub(n) }, u64::MAX),
        _ => return Ok(None),
    };
    if first >= len {
        return Err(());
    }
    Ok(Some((first, last.min(len - 1) - first + 1)))
}

/// Starts an answer that is written here, not by the library: that keeps quiet about a browser that went away, and
/// such a download must not count.
fn begin(req: Request, status: u16, headers: &[Header]) -> std::io::Result<Box<dyn Write + Send>> {
    let mut out = req.into_writer();
    let mut head = format!("HTTP/1.1 {status} {}\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\n", StatusCode(status).default_reason_phrase());
    for h in headers {
        head += &format!("{}: {}\r\n", h.field, h.value);
    }
    out.write_all((head + "\r\n").as_bytes())?;
    out.flush()?;
    Ok(out)
}

/// What is said and counted when all of it went out.
fn sent(app: &App, note: &Note, who: Option<Person>, taken: Vec<Taken>, name: &str) {
    for one in taken {
        app.store.done(one);
    }
    app.log.add(who.as_ref().map_or("", |p| &p.name), Did::Downloaded, &note.title);
    app.hooks.downloaded(&note.id, name);
    if !note.is_owner(who.as_ref()) && app.store.get(&note.id).is_some_and(|t| t.fetched(note)) {
        crate::mail::tell(app, &note.owner, crate::mail::News::Fetched(note));
    }
}

pub fn one(req: Request, app: &App, g: Getting, f: Sent, way: Way) {
    let Getting { t, note, who } = g;
    let limited = note.limit.is_some();
    let looking = way == Way::Look;
    let head = *req.method() == Method::Head;
    // (A look isn't counted: of a file with a limit there is none.)
    if looking && preview(&f.name, &f.kind, f.size, if limited { ONCE } else { note.keep }, app.settings.page.max_preview).is_none() {
        respond(req, plain(404, "not found"));
        return;
    }
    let taken = if head || looking { Ok(None) } else { app.store.take(&t, &f.key).map(Some) };
    let file = taken.and_then(|taken| Ok((taken, app.store.read(&app.people, &t, &f.key)?)));
    let (taken, mut file) = match file {
        Ok(both) => both,
        Err(why) => {
            let a = match why {
                Why::Busy => busy(&req, app),
                Why::Gone => plain(404, "not found"),
                _ => plain(500, "failed"),
            };
            respond(req, a);
            return;
        }
    };
    let mark = format!("\"{}\"", f.key);
    let parts = !limited && way != Way::Ticket;
    let mut headers = vec![
        header("Content-Type", "application/octet-stream"),
        header("Content-Disposition", &attachment(&f.name)),
        header("Cache-Control", "private, no-store"),
        header("Accept-Ranges", if parts { "bytes" } else { "none" }),
    ];
    let range = asked(&req, "Range").filter(|_| parts && asked(&req, "If-Range").is_none_or(|m| m == mark));
    let (mut status, mut first, mut len) = (200, 0, f.size);
    match range.map_or(Ok(None), |r| part(r, f.size)) {
        Ok(None) => {}
        Ok(Some((from, n))) => {
            (status, first, len) = (206, from, n);
            headers.push(header("Content-Range", &format!("bytes {from}-{}/{}", from + n - 1, f.size)));
        }
        Err(()) => {
            respond(req, plain(416, "").with_header(header("Content-Range", &format!("bytes */{}", f.size))));
            return;
        }
    }
    if parts {
        headers.push(header("ETag", &mark));
    }
    if file.seek(SeekFrom::Start(first)).is_err() {
        respond(req, plain(500, "failed"));
        return;
    }
    headers.push(header("Content-Length", &len.to_string()));
    let went = begin(req, status, &headers).and_then(|mut out| {
        let mut buf = vec![0u8; if head { 0 } else { PIECE }];
        let mut left = if head { 0 } else { len };
        while left > 0 {
            let n = file.read(&mut buf[..left.min(PIECE as u64) as usize])?;
            if n == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            out.write_all(&buf[..n])?;
            left -= n as u64;
        }
        out.flush()
    });
    // Counted when the end of the file went out.
    let Some(taken) = taken else { return };
    if went.is_err() {
        app.store.broken_off(taken);
    } else if first + len == f.size {
        sent(app, &note, who, vec![taken], &f.name);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Zip,
    TarGz,
}

/// An archive to be made.
#[derive(Clone)]
pub struct Pack {
    pub kind: Kind,
    pub name: String,
    /// Only a zip has one: its files are encrypted with it (AES-256). Their names and sizes stay readable, as in
    /// every zip.
    pub password: Option<Zeroizing<String>>,
}

/// What an archive of a transfer is called: its title, without what a disk doesn't take in a name.
pub fn name_of(note: &Note, kind: Kind, fallback: &str) -> String {
    let title: String = note.title.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c }).take(100).collect();
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let title = title.trim_matches(['.', ' ']);
    format!("{}.{}", if title.is_empty() { fallback } else { title }, if kind == Kind::Zip { "zip" } else { "tar.gz" })
}

/// The answer while it is being made, in pieces ("chunked").
struct Pieces {
    out: Box<dyn Write + Send>,
    buf: Vec<u8>,
    framed: bool,
    /// It went wrong: nothing more goes out. (What makes an archive writes a proper end when it is dropped, and that
    /// would make half an archive look like a whole one.)
    stopped: Rc<Cell<bool>>,
    /// Bytes that came in, and those that went out.
    came: Rc<Cell<u64>>,
    went: Rc<Cell<u64>>,
}

const PIECE: usize = 64 * 1024;

impl Pieces {
    fn send(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        if self.framed {
            write!(self.out, "{:x}\r\n", self.buf.len())?;
        }
        let mut at = 0;
        while at < self.buf.len() {
            // (In small parts: of one that fails nobody knows how much went out.)
            match self.out.write(&self.buf[at..self.buf.len().min(at + 8 * 1024)]) {
                Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
                Ok(n) => {
                    at += n;
                    self.went.set(self.went.get() + n as u64);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        if self.framed {
            self.out.write_all(b"\r\n")?;
        }
        self.buf.clear();
        self.out.flush()
    }

    fn end(&mut self) -> std::io::Result<()> {
        if self.stopped.get() {
            return Err(std::io::ErrorKind::BrokenPipe.into());
        }
        self.send()?;
        if self.framed {
            self.out.write_all(b"0\r\n\r\n")?;
        }
        self.out.flush()
    }

    /// Instead of the mark of the end, something that can't be read: the browser drops the download, rather than
    /// keep an archive that ends too soon.
    fn fail(mut self) {
        if self.framed {
            let _ = self.out.write_all(b"stop\r\n").and_then(|_| self.out.flush());
        }
    }
}

impl Write for Pieces {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.stopped.get() {
            return Ok(data.len());
        }
        self.buf.extend_from_slice(data);
        self.came.set(self.came.get() + data.len() as u64);
        if self.buf.len() >= PIECE {
            self.send().inspect_err(|_| self.stopped.set(true))?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Names for in an archive, with their folders: two files of the same name in one folder become "a.txt" and
/// "a (2).txt". (Large and small letters are the same: on many disks they are.)
fn names(files: &[Sent]) -> Vec<String> {
    // (A file can't have the name of a folder beside it either.)
    let mut taken = HashSet::new();
    for path in files.iter().map(|f| f.path.to_lowercase()) {
        taken.extend(path.match_indices('/').map(|(i, _)| path[..i].to_string()));
        taken.insert(path);
    }
    let mut free = |path: &str, name: &str| {
        let within = if path.is_empty() { String::new() } else { format!("{path}/") };
        let (stem, ending) = match name.rfind('.') {
            Some(i) if i > 0 => name.split_at(i),
            _ => (name, ""),
        };
        let mut all = std::iter::once(format!("{within}{name}")).chain((2..).map(|n| format!("{within}{stem} ({n}){ending}")));
        all.find(|n| taken.insert(n.to_lowercase())).unwrap_or_default()
    };
    files.iter().map(|f| free(&f.path, &f.name)).collect()
}

/// Seconds since 1970 as a zip has its dates (in UTC); from 1980 on.
pub fn zip_date(seconds: u64) -> zip::DateTime {
    // (The days counted in eras of 400 years that start on 1 March: then the leap day is the last of its year.)
    let days = seconds / 86400 + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let m = (5 * day + 2) / 153;
    let (month, day) = (if m < 10 { m + 3 } else { m - 9 }, day - (153 * m + 2) / 5 + 1);
    let year = year + era * 400 + u64::from(month <= 2);
    let (h, min, s) = (seconds / 3600 % 24, seconds / 60 % 60, seconds % 60);
    zip::DateTime::from_date_and_time(year as u16, month as u8, day as u8, h as u8, min as u8, s as u8).unwrap_or_default()
}

/// How hard an archive is packed: the lowest that leaves what can't be made smaller (almost) as large as it was.
const LEVEL: u32 = 3;

/// `ends`: where in the archive each file ended, as far as it got.
fn pack(app: &App, how: &Pack, t: &Transfer, created: u64, files: &[Sent], out: &mut Pieces, ends: &mut Vec<u64>) -> std::io::Result<()> {
    let came = out.came.clone();
    let names = names(files);
    let stopped = out.stopped.clone();
    // (Said before what makes the archive is dropped.)
    let stop = |e| {
        stopped.set(true);
        e
    };
    let open = |f: &Sent| app.store.read(&app.people, t, &f.key).map_err(|_| std::io::Error::other("a file can't be opened"));
    match how.kind {
        Kind::Zip => {
            let mut zip = zip::ZipWriter::new_stream(out);
            let plain = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).compression_level(Some(LEVEL.into())).last_modified_time(zip_date(created));
            let options = match &how.password {
                Some(p) => plain.with_aes_encryption(zip::AesMode::Aes256, p),
                None => plain,
            };
            for (n, (f, name)) in files.iter().zip(names).enumerate() {
                let add = || {
                    // (This writes the last of the file before it too.)
                    zip.start_file(name, options.large_file(f.size > 0xF000_0000)).map_err(std::io::Error::other)?;
                    if n > 0 {
                        ends.push(came.get());
                    }
                    std::io::copy(&mut open(f)?, &mut zip)
                };
                add().map_err(stop)?;
            }
            zip.finish().map_err(std::io::Error::other).map_err(stop)?;
        }
        Kind::TarGz => {
            let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(out, flate2::Compression::new(LEVEL)));
            for (f, name) in files.iter().zip(names) {
                let mut h = tar::Header::new_gnu();
                h.set_size(f.size);
                h.set_mode(0o644);
                h.set_mtime(created);
                open(f).and_then(|r| tar.append_data(&mut h, name, r.take(f.size))).map_err(stop)?;
                ends.push(came.get());
            }
            tar.into_inner().and_then(|gz| gz.finish()).map_err(stop)?;
        }
    }
    Ok(())
}

pub fn archive(req: Request, app: &App, g: Getting, how: &Pack) {
    let Getting { t, mut note, who } = g;
    let head = *req.method() == Method::Head;
    let mut taken = Vec::new();
    if !head {
        // (A file whose last downloads are on their way to others is left out.)
        note.files.retain(|f| app.store.take(&t, &f.key).map(|one| taken.push(one)).is_ok());
        if note.files.is_empty() {
            let a = busy(&req, app);
            respond(req, a);
            return;
        }
    }
    let (kind_said, ending) = if how.kind == Kind::Zip { ("application/zip", "zip") } else { ("application/gzip", "tar.gz") };
    // (HTTP/1.0 knows no pieces: there the end of the connection is the end of the file.)
    let framed = *req.http_version() > (1, 0);
    let headers = [
        header("Content-Type", kind_said),
        header("Content-Disposition", &attachment(&how.name)),
        header("Cache-Control", "private, no-store"),
        if framed { header("Transfer-Encoding", "chunked") } else { header("Connection", "close") },
    ];
    let Ok(out) = begin(req, 200, &headers) else { return };
    if head {
        return;
    }
    let mut out = Pieces { out, buf: Vec::with_capacity(PIECE * 2), framed, stopped: Rc::default(), came: Rc::default(), went: Rc::default() };
    let (went, mut ends) = (out.went.clone(), Vec::new());
    let packed = pack(app, how, &t, note.created, &note.files, &mut out, &mut ends);
    let whole = packed.is_ok();
    let ended = match packed {
        Ok(()) => out.end().is_ok(),
        Err(_) => false,
    };
    if ended {
        // (The webhook gets the name it always got.)
        let name = format!("{}.{ending}", note.id);
        sent(app, &note, who, taken, &name);
        return;
    }
    // Most often the browser went away. What went out whole was had: else "once" would be as often as one likes. The rest is
    // given back, and that before anything is said: whoever tries again at once may have it.
    if note.limit.is_some() {
        let had = ends.iter().filter(|end| **end <= went.get()).count();
        let mut rest = taken.into_iter();
        for one in rest.by_ref().take(had) {
            app.store.done(one);
        }
        if let Some(half) = rest.next() {
            app.store.broken_off(half);
        }
        if had > 0 {
            app.log.add(who.as_ref().map_or("", |p| &p.name), Did::Downloaded, &note.title);
        }
    } else {
        drop(taken);
    }
    if !whole {
        out.fail();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_part_asked_for() {
        for (range, wanted) in [
            ("bytes=0-", Ok(Some((0, 100)))),
            ("bytes=10-19", Ok(Some((10, 10)))),
            ("bytes=90-500", Ok(Some((90, 10)))),
            ("bytes=-5", Ok(Some((95, 5)))),
            ("bytes=-500", Ok(Some((0, 100)))),
            ("bytes=100-", Err(())),
            ("bytes=-0", Err(())),
            ("bytes=20-10", Ok(None)),
            ("bytes=0-1,5-6", Ok(None)),
            ("bytes=-", Ok(None)),
            ("lines=1-2", Ok(None)),
        ] {
            assert_eq!(part(range, 100), wanted, "{range}");
        }
    }

    #[test]
    fn the_same_name_twice() {
        let f = |n: &str| Sent { key: n.into(), name: n.rsplit('/').next().unwrap().into(), path: n.rsplit_once('/').map_or("", |(p, _)| p).into(), size: 0, kind: String::new(), comment: String::new(), downloads: 0, last_download: None, lock: crate::sealed::Locked(String::new()) };
        assert_eq!(names(&[f("a.txt"), f("A.txt"), f("a (2).txt"), f(".env"), f(".env")]), ["a.txt", "A (2).txt", "a (2) (2).txt", ".env", ".env (2)"]);
        // In another folder it is another name, but for large and small letters. A folder's name is taken.
        assert_eq!(names(&[f("Foto's/a.txt"), f("a.txt"), f("foto's/A.txt"), f("foto's"), f("x/y/b"), f("x/y"), f("X")]), ["Foto's/a.txt", "a.txt", "foto's/A (2).txt", "foto's (2)", "x/y/b", "x/y (2)", "X (2)"]);
    }

    #[test]
    fn a_name_cannot_add_to_the_header() {
        assert_eq!(attachment("jaar\"verslag é.pdf"), "attachment; filename=\"jaar_verslag _.pdf\"; filename*=UTF-8''jaar%22verslag%20%C3%A9.pdf");
    }
}
