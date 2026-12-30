//! The transfers. Each is a folder `<data>/transfers/<digest of its id>` with a sealed note (`note`) and its sealed
//! files, named by their keys. The id and the names people gave are only in the note: whoever has a copy of the disk
//! doesn't have the links. All notes are also in memory.
//!
//! A transfer starts as a draft: files are named (`coming`), go up in pieces added at the end of what is there, and
//! belong to it once it is finished (`files`). So how much of a file is on the disk says how much has arrived: that is
//! all there is to going on where it stopped, also after a restart. A finished one can be added to the same way: what
//! was there can be downloaded all the while. Personal drafts expire after six hours, anonymous drafts after ten minutes without contact.
//!
//! Locks are taken in this order, and never the other way around: a person's turn, a note, what is held or taken.
//! The list of all is never locked together with a note.

use crate::sealed::{self, FileKey, Keys, Locked, Reader};
use crate::users::{People, Person, Profile};
use transflop_shared::api::{Limits, Terms, What, Who, Whom, Wish, BLOCK};
use transflop_shared::{Keep, NewFile, Why, MOST_COMMENT, MOST_FILES, MOST_NAME};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

const NOTE: &str = "note";
/// The note of the version before, which sealed nothing.
const OLD_NOTE: &str = "transfer.json";
/// A reserved encryption profile, never a session or an OIDC subject (those ids are hex digests).
pub const ANONYMOUS: &str = "anonymous";
const ANONYMOUS_LIFETIME: u64 = 600;
/// A personal upload without a link. Replies and additions retain their existing grace period.
const DRAFT_LIFETIME: u64 = 6 * 3600;
const UNFINISHED: u64 = 24 * 3600;
/// Unfinished answers to one request at once: whoever has its link can't fill the disk with empty folders.
const MOST_ANSWERS: usize = if cfg!(test) { 20 } else { 200 };
/// An answer of which nothing arrived goes sooner: nobody who really sends waits this long.
const NOTHING: u64 = 3600;
/// Bytes of names, folders and notes: of one transfer, of all answers to a request, and of all of one person's. (The
/// notes are in memory, all of them.)
const MOST_TEXT: u64 = 512 * 1024;
const MOST_TEXT_ANSWERS: u64 = if cfg!(test) { 1 << 20 } else { 8 << 20 };
const MOST_TEXT_EACH: u64 = 32 << 20;
/// Downloads of a limited file that were broken off on the way and don't count. Those after it do: or it could be had
/// again and again, but for its last bytes.
const BROKEN_OFF: u32 = 5;
/// Bytes of the folders a file is in, at most.
const MOST_PATH: usize = 1000;
/// No letters that look alike.
const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";

#[derive(Serialize, Deserialize, Clone)]
pub struct Note {
    pub id: String,
    pub what: What,
    /// The id of whose it is. What answers a request belongs to who asked.
    pub owner: String,
    /// Which of its owner's keys locks the keys of its files (`Profile.key_made`).
    key_made: u64,
    /// When it was started, and from then on when it was finished.
    pub created: u64,
    pub keep: Keep,
    /// Only means something once it is finished.
    pub expires: u64,
    pub title: String,
    pub message: String,
    pub limit: Option<u32>,
    pub who: Who,
    /// An argon2 hash.
    pub password: Option<String>,
    /// SHA-256 of the word its sender has; empty: nobody has one.
    token: String,
    /// Quota only. Never grants access to a draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    guest: Option<String>,
    pub finished: bool,
    /// Files can be added, by who has the word.
    open: bool,
    /// What can be downloaded.
    pub files: Vec<Sent>,
    /// What is still going up.
    pub coming: Vec<Sent>,
    /// What had its last download (or was read): the bytes are gone, its owner still sees that it was fetched.
    pub gone: Vec<Sent>,
    pub opened: Option<u64>,
    pub wish: Option<WishNote>,
    /// The request this answers, and who sent it when that is known.
    pub request: Option<String>,
    pub sender: Option<String>,
    /// Its owner was told that someone else had it. None: from before that was noted.
    #[serde(default)]
    told: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct WishNote {
    pub keep: Keep,
    pub reason: String,
    pub state: Wish,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Sent {
    pub key: String,
    pub name: String,
    /// The folders it is in ("Photos/2026"), or empty.
    pub path: String,
    pub size: u64,
    pub kind: String,
    pub comment: String,
    pub downloads: u32,
    pub last_download: Option<u64>,
    /// The key of its bytes, locked with its owner's.
    pub lock: Locked,
}

/// Terms that were looked at: the texts cleaned, the password hashed.
pub struct Decided {
    pub title: String,
    pub message: String,
    pub keep: Keep,
    pub limit: Option<u32>,
    pub who: Who,
    /// None: as it was. Some(None): none.
    pub password: Option<Option<String>>,
}

/// What one transfer may hold.
#[derive(Clone, Copy, Default)]
pub struct Most {
    pub file: Option<u64>,
    pub transfer: Option<u64>,
    pub session: Option<u64>,
}

pub struct Finished {
    pub note: Note,
    /// The files that came with it just now. (None when it was finished already, and this was said twice.)
    pub new: Vec<Sent>,
    /// The first time: from now on it can be opened.
    pub first: bool,
}

/// Owner-visible files that have not been shared yet.
pub struct Unpublished {
    pub id: String,
    pub files: Vec<Sent>,
    pub arrived: u64,
    pub delete_at: u64,
}

fn size(w: &Whom) -> usize {
    match w {
        Whom::Typed(t) => t.len(),
        Whom::Known(c) => c.id.len() + c.name.len() + c.mail.len() + c.department.len(),
    }
}

impl Note {
    fn personal_draft(&self) -> bool {
        !self.finished && self.what == What::Files && self.request.is_none()
    }

    pub fn is_owner(&self, who: Option<&Person>) -> bool {
        self.owner != ANONYMOUS && who.is_some_and(|p| p.id == self.owner || p.other_owners.contains(&self.owner))
    }

    /// Who may open it: the one place that decides, for everything that is given away. `given`: whether this
    /// browser gave its password. An admin is a person like any other here.
    pub fn may_open(&self, who: Option<&Person>, given: bool) -> Result<(), Why> {
        if self.is_owner(who) {
            return Ok(());
        }
        // (What came in through a request is only its owner's: not even who sent it gets it back.)
        if self.what == What::Received {
            return Err(if who.is_some() { Why::Gone } else { Why::SignIn });
        }
        match (&self.who, who) {
            (Who::Anyone, _) | (Who::SignedIn, Some(_)) => {}
            (Who::SignedIn | Who::Named(_), None) => return Err(Why::SignIn),
            (Who::Named(names), Some(p)) => {
                // (An address is only compared with the address the provider vouches for: at some providers people choose
                // their own login name, and could choose someone's address. For the same reason someone's own name only
                // counts when it is typed in full, with a space: one word is always a login name.)
                let same = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
                let (email, login) = (same(&p.email), same(&p.login));
                // A directory display name is never an identifier.
                let name = (!p.directory_names).then(|| same(&p.name));
                let typed = |n: &str| {
                    let n = same(n);
                    if n.is_empty() {
                        false
                    } else if n.contains('@') {
                        n == email
                    } else if n.contains(' ') {
                        name.as_ref() == Some(&n)
                    } else {
                        n == login
                    }
                };
                let is = |n: &Whom| match n {
                    Whom::Typed(n) => typed(n),
                    // (Only the directory's own id: whatever they are called, now or then.)
                    Whom::Known(c) => p.place.includes(&c.id),
                };
                if !names.iter().any(is) {
                    return Err(Why::NotForYou);
                }
            }
        }
        if self.password.is_some() && !given {
            return Err(Why::PasswordNeeded);
        }
        Ok(())
    }

    /// What it takes of the disk, or will once everything arrived.
    pub fn size(&self) -> u64 {
        self.files.iter().chain(&self.coming).fold(0, |n, f| n.saturating_add(f.size))
    }

    /// The bytes of what was typed and named in it.
    fn text(&self) -> u64 {
        let own = self.title.len() + self.message.len() + if let Who::Named(names) = &self.who { names.iter().map(size).sum() } else { 0 };
        let files = self.files.iter().chain(&self.coming).chain(&self.gone);
        // (What is written about each file besides.)
        files.fold(own as u64, |n, f| n + (f.name.len() + f.path.len() + f.kind.len() + f.comment.len()) as u64 + 300)
    }

    /// Finished, and its time isn't over.
    pub fn live(&self) -> bool {
        self.finished && self.expires > now()
    }

    /// What its owner decides about it, as the page has it.
    pub fn terms(&self) -> Terms {
        Terms { title: self.title.clone(), message: self.message.clone(), keep: self.keep, limit: self.limit, who: self.who.clone(), password: None }
    }

    /// Gives the keys of files that had as many downloads as are allowed from now on.
    fn decide(&mut self, d: Decided, longest: Keep) -> Vec<String> {
        let t = now();
        if !self.finished {
            self.expires = t.saturating_add(d.keep);
        } else if d.keep != self.keep {
            // (Counted from now, but changing it again and again never makes it longer than one can choose at once.)
            self.expires = t.saturating_add(d.keep).min(self.expires.max(self.created.saturating_add(longest)));
        }
        (self.title, self.message, self.keep) = (d.title, d.message, d.keep);
        // (A text is read once; what came in is only its owner's.)
        self.limit = if self.what == What::Text { Some(1) } else { d.limit };
        if self.what != What::Received {
            self.who = d.who;
            if let Some(p) = d.password {
                self.password = p;
            }
        }
        let limit = self.limit;
        let (over, left) = std::mem::take(&mut self.files).into_iter().partition(|f| limit.is_some_and(|l| f.downloads >= l));
        self.files = left;
        let over: Vec<Sent> = over;
        let keys = over.iter().map(|f| f.key.clone()).collect();
        self.gone.extend(over);
        keys
    }
}

pub struct Transfer {
    dir: PathBuf,
    keys: Arc<Keys>,
    note: Mutex<Note>,
    /// Files being added to.
    held: Mutex<HashSet<String>>,
    /// Downloads on their way, by file.
    taken: Mutex<HashMap<String, u32>>,
    /// Downloads of limited files that were broken off, by file.
    broken: Mutex<HashMap<String, u32>>,
    draft_lifetime: u64,
    touched: AtomicU64,
    /// Bytes that arrived of what is still going up.
    arrived: AtomicU64,
    /// The address of who began it, while the server runs; or empty.
    from: String,
}

/// A file only this request adds to, until dropped.
struct Hold<'a> {
    of: &'a Transfer,
    key: &'a str,
}

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        lock(&self.of.held).remove(self.key);
    }
}

/// One download of a file, set apart. `Store::done` counts it; dropped, it is as if it never was.
pub struct Taken {
    of: Arc<Transfer>,
    pub file: Sent,
}

impl Drop for Taken {
    fn drop(&mut self) {
        let mut taken = lock(&self.of.taken);
        if let Some(n) = taken.get_mut(&self.file.key) {
            *n -= 1;
            if *n == 0 {
                taken.remove(&self.file.key);
            }
        }
    }
}

// Keep the original limits at the top level so earlier data directories work unchanged.
#[derive(Clone, Serialize, Deserialize)]
struct Policy {
    #[serde(flatten)]
    limits: Limits,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    maintenance: Option<crate::maintenance::Notice>,
}

pub struct Store {
    dir: PathBuf,
    limits_at: PathBuf,
    keys: Arc<Keys>,
    min_free: u64,
    anonymous_uploads: bool,
    /// Cookie digest -> (declared bytes accepted, expiry). Updated under the anonymous owner's turn.
    guests: Mutex<HashMap<String, (u64, u64)>>,
    policy: Mutex<Policy>,
    all: Mutex<HashMap<String, Arc<Transfer>>>,
    /// Each person's: what counts towards their storage, and which key is theirs, changes one at a time.
    turns: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Transfers of the version before, and when their time is over (None: their note can't be read).
    old: Mutex<Vec<(PathBuf, Option<u64>)>>,
    /// Transfers whose note couldn't be read. They may still need a key of before: while there are any, none goes.
    pub unread: usize,
}

/// (A request that failed while it held a lock is no reason to stop all others.)
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Letters in a link: 160 bits. Links from before have 16, and keep working.
pub const LINK: usize = 32;

/// A word nobody can guess: 5 bits a letter.
pub fn word(letters: usize) -> String {
    let mut bytes = vec![0u8; letters];
    // (Without chance there are no secrets: better no answer than a word someone can guess.)
    getrandom::fill(&mut bytes).expect("the system gives random numbers");
    bytes.iter().map(|b| LETTERS[(b & 31) as usize] as char).collect()
}

pub fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// What a transfer's folder is called, and how admins name it: from this nobody finds its id, which is its link.
pub fn folder(id: &str) -> String {
    digest(&format!("folder {id}"))
}

/// `on_their_way`: downloads that have begun and aren't counted yet.
fn none_left(f: &Sent, limit: Option<u32>, on_their_way: u32) -> bool {
    limit.is_some_and(|l| f.downloads.saturating_add(on_their_way) >= l)
}

fn is_folder(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_word(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| LETTERS.contains(&b))
}

/// Writes a file so that it's either the old one or the new one, whole.
pub fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let part = path.with_extension("part");
    let mut f = File::create(&part)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&part, path)?;
    // (Or a power cut could still bring the old one back, while something written later counts on the new one.)
    File::open(path.parent().unwrap_or(Path::new(".")))?.sync_all()
}

/// Says what went wrong, for who runs the server, and answers that it did.
fn failed(what: &str) -> impl Fn(std::io::Error) -> Why + '_ {
    move |e| {
        error!("{what}: {}", e.kind());
        if e.kind() == std::io::ErrorKind::StorageFull { Why::NoRoom } else { Why::Failed }
    }
}

impl Transfer {
    fn new(dir: PathBuf, keys: Arc<Keys>, note: Note, from: String) -> Transfer {
        let draft_lifetime = if note.owner == ANONYMOUS { ANONYMOUS_LIFETIME } else { DRAFT_LIFETIME };
        Transfer { dir, keys, draft_lifetime, note: Mutex::new(note), held: Default::default(), taken: Default::default(), broken: Default::default(), touched: AtomicU64::new(now()), arrived: AtomicU64::new(0), from }
    }

    pub fn note(&self) -> Note {
        lock(&self.note).clone()
    }

    fn path(&self, key: &str) -> PathBuf {
        self.dir.join(key)
    }

    /// Counts again what arrived.
    fn count(&self) {
        let coming = lock(&self.note).coming.clone();
        self.arrived.store(coming.iter().map(|f| sealed::have(&self.path(&f.key), f.size)).fold(0, u64::saturating_add), Ordering::Relaxed);
    }

    /// What it takes of its owner's storage. What others send counts as it arrives: naming a large file takes nothing.
    fn takes(&self) -> u64 {
        let n = lock(&self.note);
        let coming = if n.request.is_some() { self.arrived.load(Ordering::Relaxed) } else { n.coming.iter().fold(0u64, |n, f| n.saturating_add(f.size)) };
        n.files.iter().fold(coming, |n, f| n.saturating_add(f.size))
    }

    fn save(&self, note: &Note) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(note).map_err(std::io::Error::other)?;
        write_whole(&self.dir.join(NOTE), &self.keys.seal(&format!("transfer {}", folder(&note.id)), &bytes)?)
    }

    /// Changes the note on the disk and then in memory, or neither.
    fn change<T>(&self, how: impl FnOnce(&mut Note) -> Result<T, Why>) -> Result<T, Why> {
        let mut note = lock(&self.note);
        let mut new = note.clone();
        let done = how(&mut new)?;
        self.save(&new).map_err(failed("a transfer's note couldn't be written"))?;
        *note = new;
        Ok(done)
    }

    fn hold<'a>(&'a self, key: &'a str) -> Option<Hold<'a>> {
        // (Made only when it is ours: one that is made and dropped lets go of what another request holds.)
        let ours = lock(&self.held).insert(key.to_string());
        ours.then(|| Hold { of: self, key })
    }

    fn delete_at(&self) -> u64 {
        self.touched.load(Ordering::Relaxed).saturating_add(self.draft_lifetime)
    }

    /// The note changes when the file list changes, and each upload writes directly to its file.
    /// Recover the last activity on restart, including for drafts created by older servers.
    fn restore_activity(&self) {
        let n = lock(&self.note);
        if n.personal_draft() {
            let modified = |key: &str| {
                self.path(key).metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs())
            };
            let last = n.coming.iter().filter_map(|f| modified(&f.key)).chain(modified(NOTE)).chain([n.created]).max().unwrap_or(n.created);
            self.touched.store(last.min(now()), Ordering::Relaxed);
        }
    }

    fn touch(&self) {
        self.touched.store(now(), Ordering::Relaxed);
    }

    /// Whether this word is its sender's.
    fn is_senders(&self, token: &str) -> bool {
        // (Digests are compared: how long that takes says nothing about the word.)
        lock(&self.note).token == digest(token)
    }

    fn unlink(&self, key: &str) {
        match std::fs::remove_file(self.path(key)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => warning!("a file couldn't be removed: {}", e.kind()),
            _ => {}
        }
    }

    /// Someone else had it: whether that was the first time. `before`: how it was when they asked.
    pub fn fetched(&self, before: &Note) -> bool {
        if lock(&self.note).told == Some(true) {
            return false;
        }
        let first = self.change(|n| {
            let had = before.files.iter().chain(&before.gone).any(|f| f.downloads > 0);
            Ok(!n.told.replace(true).unwrap_or(had))
        });
        first.unwrap_or(false)
    }

    /// Remembers that its page was opened by someone else, the first time.
    pub fn opened(&self) {
        if lock(&self.note).opened.is_none() {
            let _ = self.change(|n| {
                n.opened.get_or_insert(now());
                Ok(())
            });
        }
    }
}

/// Not one that does something, or turns the letters after it around: "factuur…fdp.exe" would look like a PDF.
pub fn seen(c: char) -> bool {
    !c.is_control() && !matches!(c, '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// A name without anything that means something to a file system or a header.
fn clean_name(name: &str) -> Option<String> {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let name: String = last.chars().filter(|c| seen(*c)).collect();
    let name = name.trim();
    (!name.is_empty() && name != "." && name != ".." && name.len() <= MOST_NAME).then(|| name.to_string())
}

/// The folders a file is in, without any part that leads somewhere else: no "..", no disk, no start at the root.
fn clean_path(path: &str) -> Option<String> {
    let is_disk = |p: &str| p.len() == 2 && p.ends_with(':') && p.as_bytes()[0].is_ascii_alphabetic();
    let mut parts = Vec::new();
    for part in path.split(['/', '\\']) {
        let part: String = part.chars().filter(|c| seen(*c)).collect();
        let part = part.trim();
        if part.is_empty() || part == "." || part == ".." || is_disk(part) {
            continue;
        }
        if part.len() > MOST_NAME {
            return None;
        }
        parts.push(part.to_string());
    }
    Some(parts.join("/")).filter(|p| p.len() <= MOST_PATH)
}

fn clean_comment(words: &str) -> String {
    words.trim().chars().filter(|c| seen(*c)).take(MOST_COMMENT).collect()
}

/// The person's key that locks the files of a note.
fn key_of(p: &Profile, made: u64) -> Option<&Locked> {
    if made == p.key_made { Some(&p.key) } else { p.old_key.as_ref() }
}

/// When a transfer of the version before is over: it kept them a week at most, also what was for one download.
fn old_expires(at: &Path) -> Option<u64> {
    const WEEK: u64 = 7 * 24 * 3600;
    let note: serde_json::Value = serde_json::from_slice(&std::fs::read(at.join(OLD_NOTE)).ok()?).ok()?;
    let keep = note["retention"].as_u64().filter(|k| *k > 0 && note["finished"] == true).unwrap_or(WEEK);
    note["created"].as_u64()?.checked_add(keep)
}

impl Store {
    /// `first`: the limits until an admin changes them. `again`: seal every note once more (the master key was
    /// replaced, and what the one before sealed should not need it any longer).
    pub fn open(data: &Path, keys: Arc<Keys>, first: Limits, min_free: u64, again: bool, anonymous_uploads: bool) -> Result<Store, String> {
        let dir = data.join("transfers");
        std::fs::create_dir_all(&dir).map_err(|e| format!("{} can't be made: {e}", dir.display()))?;
        let limits_at = data.join("limits");
        let limits = match std::fs::read(&limits_at) {
            Ok(b) => keys.unseal("limits", &b).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())).map_err(|e| format!("{} can't be read: {e}", limits_at.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Policy { limits: first, maintenance: None },
            Err(e) => return Err(format!("{} can't be read: {e}", limits_at.display())),
        };
        let mut all = HashMap::new();
        let (mut old, mut unread) = (Vec::new(), 0);
        for entry in std::fs::read_dir(&dir).map_err(|e| format!("{} can't be read: {e}", dir.display()))? {
            let entry = entry.map_err(|e| format!("{} can't be read: {e}", dir.display()))?;
            let name = entry.file_name().to_string_lossy().to_string();
            let at = entry.path();
            // (A folder of the version before is called after its id.)
            if !(is_folder(&name) || is_word(&name)) || !at.is_dir() {
                continue;
            }
            let bytes = match std::fs::read(at.join(NOTE)) {
                Ok(b) => b,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    if at.join(OLD_NOTE).exists() {
                        old.push((at.clone(), old_expires(&at)));
                    } else {
                        // (One that was only just being started when the server stopped: goes if it is empty.)
                        let _ = std::fs::remove_file(at.join(NOTE).with_extension("part"));
                        if std::fs::remove_dir(&at).is_err() {
                            warning!("a transfer has no note; left alone");
                        }
                    }
                    continue;
                }
                Err(e) => {
                    warning!("a transfer's note can't be read, left alone: {}", e.kind());
                    unread += 1;
                    continue;
                }
            };
            // (One that can't be opened is left alone, and said: it may be a disk with a problem.)
            let note = keys.unseal(&format!("transfer {name}"), &bytes).ok().and_then(|b| serde_json::from_slice::<Note>(&b).ok()).filter(|n| folder(&n.id) == name);
            let Some(note) = note else {
                warning!("a transfer's note can't be opened; left alone");
                unread += 1;
                continue;
            };
            let t = Transfer::new(at.clone(), keys.clone(), note, String::new());
            t.tidy();
            t.restore_activity();
            t.count();
            if again {
                t.save(&t.note()).map_err(|e| format!("a transfer's note can't be written: {e}"))?;
            }
            let id = t.note().id;
            all.insert(id, Arc::new(t));
        }
        let s = Store { dir, limits_at, keys, min_free, anonymous_uploads, guests: Default::default(), policy: Mutex::new(limits), all: Mutex::new(all), turns: Default::default(), old: Mutex::new(old), unread };
        s.remove_rest();
        if again && s.limits_at.exists() {
            s.save_policy(&lock(&s.policy)).map_err(|e| format!("{} can't be written: {e}", s.limits_at.display()))?;
        }
        Ok(s)
    }

    fn everything(&self) -> Vec<Arc<Transfer>> {
        lock(&self.all).values().cloned().collect()
    }

    fn turn(&self, person: &str) -> Arc<Mutex<()>> {
        lock(&self.turns).entry(person.to_string()).or_default().clone()
    }

    // ---- The limits, and what is used

    pub fn limits(&self) -> Limits {
        lock(&self.policy).limits.clone()
    }

    fn save_policy(&self, l: &Policy) -> std::io::Result<()> {
        write_whole(&self.limits_at, &self.keys.seal("limits", &serde_json::to_vec(l).map_err(std::io::Error::other)?)?)
    }

    /// (That `longest` is one of the times there are, is for the caller to check: `api::offered`.)
    pub fn set_limits(&self, new: Limits) -> Result<(), Why> {
        if new.longest == 0 || !(1..=100).contains(&new.warn_at) {
            return Err(Why::Bad);
        }
        self.change_policy(|p| p.limits = new)
    }

    pub fn maintenance(&self) -> Option<crate::maintenance::Notice> {
        lock(&self.policy).maintenance.clone()
    }

    pub fn set_maintenance(&self, notice: Option<crate::maintenance::Notice>) -> Result<(), Why> {
        self.change_policy(|p| p.maintenance = notice)
    }

    fn change_policy(&self, change: impl FnOnce(&mut Policy)) -> Result<(), Why> {
        let mut policy = lock(&self.policy);
        let mut next = policy.clone();
        change(&mut next);
        self.save_policy(&next).map_err(failed("the settings couldn't be written"))?;
        *policy = next;
        Ok(())
    }

    /// Bytes of everything together, drafts too.
    pub fn used(&self) -> u64 {
        self.everything().iter().map(|t| t.takes()).fold(0, u64::saturating_add)
    }

    /// Bytes of one person's, drafts and what others sent them too.
    pub fn used_by(&self, person: &str) -> u64 {
        self.everything().iter().filter(|t| lock(&t.note).owner == person).map(|t| t.takes()).fold(0, u64::saturating_add)
    }

    /// The size of the disk, and what is free of it.
    pub fn disk(&self) -> std::io::Result<(u64, u64)> {
        let s = rustix::fs::statvfs(&self.dir)?;
        Ok((s.f_blocks * s.f_frsize, s.f_bavail * s.f_frsize))
    }

    fn room_for(&self, bytes: u64) -> bool {
        self.disk().map_or(true, |(_, free)| free >= bytes.saturating_add(self.min_free))
    }

    /// Whether this much more text fits: in the transfer, among the answers to its request, and with all of its owner's.
    fn text_fits(&self, note: &Note, more: u64) -> Result<(), Why> {
        if note.text() + more > MOST_TEXT {
            return Err(Why::Bad);
        }
        let (mut all, mut answers) = (0, 0);
        for t in self.everything() {
            let n = lock(&t.note);
            if n.owner == note.owner {
                all += n.text();
                answers += if note.request.is_some() && n.request == note.request { n.text() } else { 0 };
            }
        }
        if all + more > MOST_TEXT_EACH || note.request.is_some() && answers + more > MOST_TEXT_ANSWERS { Err(Why::OverQuota) } else { Ok(()) }
    }

    /// Whether this much more fits. (Asked in the person's turn, or two at once could each take the last of it.)
    fn fits(&self, people: &People, owner: &str, more: u64) -> Result<(), Why> {
        if owner != ANONYMOUS && crate::room::most(&self.limits(), people.get(owner).as_ref()).is_some_and(|most| self.used_by(owner).saturating_add(more) > most) {
            return Err(Why::OverQuota);
        }
        if self.room_for(more) { Ok(()) } else { Err(Why::NoRoom) }
    }

    // ---- Making one

    fn blank(owner: &str, key_made: u64, what: What) -> Note {
        Note {
            id: word(LINK),
            what,
            owner: owner.into(),
            key_made,
            created: now(),
            keep: 0,
            expires: 0,
            title: String::new(),
            message: String::new(),
            limit: None,
            who: Who::Anyone,
            password: None,
            token: String::new(),
            guest: None,
            finished: false,
            open: false,
            files: Vec::new(),
            coming: Vec::new(),
            gone: Vec::new(),
            opened: None,
            wish: None,
            request: None,
            sender: None,
            told: Some(false),
        }
    }

    /// Puts a new transfer on the disk, with what `fill` writes, and then in the list.
    fn make(&self, note: Note, from: &str, fill: impl FnOnce(&Transfer) -> std::io::Result<()>) -> Result<(), Why> {
        let (id, request) = (note.id.clone(), note.request.clone());
        let t = Transfer::new(self.dir.join(folder(&id)), self.keys.clone(), note, from.into());
        let made = std::fs::create_dir(&t.dir).and_then(|_| fill(&t)).and_then(|_| t.save(&lock(&t.note)));
        let mut why = made.err().map(failed("a transfer couldn't be started"));
        if why.is_none() {
            let mut all = lock(&self.all);
            // (The request may have been stopped just now: that took the answers with it that were in the list.)
            if request.is_none_or(|r| all.contains_key(&r)) {
                all.insert(id, Arc::new(t));
                return Ok(());
            }
            why = Some(Why::Gone);
        }
        let _ = std::fs::remove_dir_all(self.dir.join(folder(&id)));
        Err(why.unwrap_or(Why::Failed))
    }

    /// An empty transfer. Gives its id and its sender's word.
    pub fn draft(&self, people: &People, owner: &str) -> Result<(String, String), Why> {
        self.start_draft(people, owner, None)
    }

    pub fn start_draft(&self, people: &People, owner: &str, guest: Option<String>) -> Result<(String, String), Why> {
        let turn = self.turn(owner);
        let _turn = lock(&turn);
        let p = people.get(owner).ok_or(Why::Failed)?;
        let token = word(32);
        let note = Note { guest, token: digest(&token), open: true, ..Self::blank(owner, p.key_made, What::Files) };
        let id = note.id.clone();
        self.make(note, "", |_| Ok(()))?;
        Ok((id, token))
    }

    /// An empty answer to a request: its owner's, on the terms of the request as they are now.
    /// `from`: the address of who sends it.
    pub fn answer(&self, people: &People, request: &Note, sender: Option<String>, from: &str) -> Result<(String, String), Why> {
        let turn = self.turn(&request.owner);
        let _turn = lock(&turn);
        let p = people.get(&request.owner).ok_or(Why::Failed)?;
        self.room_for_answer(&request.id)?;
        let token = word(32);
        let note = Note {
            token: digest(&token),
            open: true,
            title: request.title.clone(),
            keep: request.keep,
            limit: request.limit,
            who: Who::Named(Vec::new()),
            request: Some(request.id.clone()),
            sender,
            ..Self::blank(&request.owner, p.key_made, What::Received)
        };
        let id = note.id.clone();
        self.make(note, from, |_| Ok(()))?;
        Ok((id, token))
    }

    /// When as many answers are on their way as there can be, one of whoever has the most goes: first one of which nothing
    /// arrived, then the one that was still for the longest. So nobody closes a request for others.
    fn room_for_answer(&self, request: &str) -> Result<(), Why> {
        let all = self.answers(request);
        if all.len() < MOST_ANSWERS {
            return Ok(());
        }
        let mut each: HashMap<&str, usize> = HashMap::new();
        all.iter().for_each(|t| *each.entry(&t.from).or_default() += 1);
        let most = each.values().max().copied().unwrap_or(0);
        let one = all.iter().filter(|t| each[&*t.from] == most).min_by_key(|t| (t.arrived.load(Ordering::Relaxed) > 0, t.touched.load(Ordering::Relaxed)));
        one.map_or(Ok(()), |t| self.remove(t))
    }

    /// The unfinished answers to a request.
    fn answers(&self, request: &str) -> Vec<Arc<Transfer>> {
        let is = |t: &Arc<Transfer>| Some(lock(&t.note)).is_some_and(|n| !n.finished && n.request.as_deref() == Some(request));
        self.everything().into_iter().filter(is).collect()
    }

    pub fn ask(&self, people: &People, owner: &str, terms: Decided) -> Result<Note, Why> {
        let turn = self.turn(owner);
        let _turn = lock(&turn);
        let mut note = Self::blank(owner, people.get(owner).ok_or(Why::Failed)?.key_made, What::Request);
        note.decide(terms, 0);
        note.finished = true;
        self.text_fits(&note, 0)?;
        self.make(note.clone(), "", |_| Ok(()))?;
        Ok(note)
    }

    /// A text is one file without a name, that goes after one download.
    pub fn text(&self, people: &People, owner: &str, terms: Decided, text: &str) -> Result<Note, Why> {
        let turn = self.turn(owner);
        let _turn = lock(&turn);
        let size = text.len() as u64;
        self.fits(people, owner, size)?;
        let p = people.get(owner).ok_or(Why::Failed)?;
        let sent = self.sent(&p.key, String::new(), size)?;
        let file_key = self.keys.file(&p.key, &sent.lock).map_err(failed("a key couldn't be opened"))?;
        let mut note = Self::blank(owner, p.key_made, What::Text);
        note.decide(terms, 0);
        note.finished = true;
        note.files.push(sent.clone());
        self.make(note.clone(), "", |t| {
            let at = t.path(&sent.key);
            if sealed::append(&at, &file_key, &sent.key, 0, size, size, &mut text.as_bytes())? != size {
                return Err(std::io::ErrorKind::StorageFull.into());
            }
            File::open(at)?.sync_all()
        })?;
        Ok(note)
    }

    fn sent(&self, person: &Locked, name: String, size: u64) -> Result<Sent, Why> {
        let lock = self.keys.new_file(person).map_err(failed("a key couldn't be made"))?;
        Ok(Sent { key: word(16), name, path: String::new(), size, kind: String::new(), comment: String::new(), downloads: 0, last_download: None, lock })
    }

    // ---- Its sender's, by the word alone

    fn senders(&self, id: &str, token: &str) -> Result<Arc<Transfer>, Why> {
        let t = lock(&self.all).get(id).cloned().ok_or(Why::Gone)?;
        if !t.is_senders(token) {
            return Err(Why::Gone);
        }
        // (One that is added to while its time ends is gone like any other.)
        {
            let n = lock(&t.note);
            if n.personal_draft() {
                if n.owner == ANONYMOUS && !self.anonymous_uploads {
                    return Err(Why::SignIn);
                }
                // Checking progress must not keep an abandoned draft alive.
                if t.delete_at() <= now() && lock(&t.held).is_empty() {
                    return Err(Why::Gone);
                }
            } else if n.finished && n.expires <= now() {
                return Err(Why::Gone);
            } else {
                t.touch();
            }
        }
        Ok(t)
    }

    /// Only the page holding this draft's secret can extend it. Persist the timestamp
    /// on the note so a restart restores heartbeats just like file activity.
    pub fn heartbeat(&self, id: &str, token: &str) -> Result<(), Why> {
        let t = self.senders(id, token)?;
        let n = lock(&t.note);
        if n.owner != ANONYMOUS || !n.personal_draft() || t.delete_at() <= now() {
            return Err(Why::Gone);
        }
        File::options().write(true).open(t.path(NOTE))
            .and_then(|f| f.set_modified(std::time::SystemTime::now()))
            .map_err(failed("a draft heartbeat couldn't be saved"))?;
        t.touch();
        Ok(())
    }

    /// The note as its sender may know it.
    pub fn senders_note(&self, id: &str, token: &str) -> Result<Note, Why> {
        self.senders(id, token).map(|t| t.note())
    }

    /// Names files that will come. Gives a key for each.
    pub fn add_files(&self, people: &People, id: &str, token: &str, new: &[NewFile], most: Most) -> Result<Vec<String>, Why> {
        let t = self.senders(id, token)?;
        let owner = lock(&t.note).owner.clone();
        let turn = self.turn(&owner);
        let _turn = lock(&turn);
        let before = t.note();
        if !before.open || new.is_empty() || new.len() + before.files.len() + before.coming.len() > MOST_FILES {
            return Err(Why::Bad);
        }
        let more = new.iter().try_fold(0u64, |n, f| n.checked_add(f.size)).ok_or(Why::Bad)?;
        if most.file.is_some_and(|m| new.iter().any(|f| f.size > m)) {
            return Err(Why::FileTooBig);
        }
        if most.transfer.is_some_and(|m| before.size().saturating_add(more) > m) {
            return Err(Why::TransferTooBig);
        }
        // Check and charge within the same owner turn, even across different drafts.
        // Drafts from before the cap was enabled have no cookie binding.
        let charge = if let (ANONYMOUS, Some(limit)) = (owner.as_str(), most.session) {
            let guest = before.guest.as_ref().ok_or(Why::Gone)?;
            let used = lock(&self.guests).get(guest).filter(|(_, until)| *until > now()).map_or(0, |&(n, _)| n);
            let total = used.checked_add(more).filter(|&n| n <= limit).ok_or(Why::AnonymousSessionTooBig)?;
            Some((guest.clone(), total))
        } else {
            None
        };
        // (What others send counts as it arrives; this only says at once that it will never fit.)
        self.fits(people, &owner, more)?;
        self.text_fits(&before, new.iter().map(|f| (f.name.len() + f.path.len() + f.kind.len() + f.comment.len()) as u64 + 300).sum())?;
        let p = people.get(&owner).ok_or(Why::Failed)?;
        let person = key_of(&p, before.key_made).ok_or(Why::Failed)?;
        let mut sent = Vec::new();
        for f in new {
            let one = self.sent(person, clean_name(&f.name).ok_or(Why::Bad)?, f.size)?;
            let kind = Some(f.kind.clone()).filter(|k| k.len() <= 200 && k.bytes().all(|b| b.is_ascii_graphic() || b == b' ')).unwrap_or_default();
            sent.push(Sent { path: clean_path(&f.path).ok_or(Why::Bad)?, kind, comment: clean_comment(&f.comment), ..one });
        }
        // (An empty file never gets a piece: it is whole from the start.)
        for f in sent.iter().filter(|f| f.size == 0) {
            let file_key = self.keys.file(person, &f.lock).map_err(failed("a key couldn't be opened"))?;
            sealed::append(&t.path(&f.key), &file_key, &f.key, 0, 0, 0, &mut std::io::empty()).map_err(failed("a file couldn't be made"))?;
        }
        let keys = sent.iter().map(|f| f.key.clone()).collect();
        t.change(|n| {
            // (It may have been finished since.)
            if !n.open {
                return Err(Why::Bad);
            }
            n.coming.extend(sent);
            t.touch();
            Ok(())
        })?;
        if let Some((guest, total)) = charge {
            lock(&self.guests).insert(guest, (total, now() + crate::sessions::LONGEST));
        }
        Ok(keys)
    }

    pub fn have(&self, id: &str, token: &str, key: &str) -> Result<u64, Why> {
        let t = self.senders(id, token)?;
        let size = lock(&t.note).coming.iter().find(|f| f.key == key).map(|f| f.size).ok_or(Why::Gone)?;
        Ok(sealed::have(&t.path(key), size))
    }

    /// Adds `len` bytes at `at`. Gives what is there afterwards: when `at` isn't the end of what was there, nothing
    /// is added, and the sender goes on from where it is.
    #[allow(clippy::too_many_arguments)]
    pub fn add(&self, people: &People, id: &str, token: &str, key: &str, at: u64, len: u64, from: &mut dyn Read) -> Result<u64, Why> {
        let t = self.senders(id, token)?;
        let hold = t.hold(key).ok_or(Why::Busy)?;
        // (Looked up while it is held: `remove_file` takes it out first, and then waits for nobody.)
        let size = lock(&t.note).coming.iter().find(|f| f.key == key).map(|f| f.size).ok_or(Why::Gone)?;
        let path = t.path(key);
        let have = sealed::have(&path, size);
        if at != have {
            return Ok(have);
        }
        let end = at.checked_add(len).filter(|end| *end <= size && (len.is_multiple_of(BLOCK) || *end == size)).ok_or(Why::Bad)?;
        if len == 0 {
            return Ok(end);
        }
        let (owner, asked) = Some(lock(&t.note)).map(|n| (n.owner.clone(), n.request.is_some())).unwrap_or_default();
        if asked {
            self.fits(people, &owner, len)?;
        } else if !self.room_for(len) {
            return Err(Why::NoRoom);
        }
        let (_, file_key) = self.file_key(people, &t, key)?;
        let done = sealed::append(&path, &file_key, key, at, len, size, from).map_err(failed("a piece couldn't be written"));
        if let Ok(have) = done {
            if have > at { t.touch(); }
            t.arrived.fetch_add(have.saturating_sub(at), Ordering::Relaxed);
        }
        drop(hold);
        if !lock(&t.note).coming.iter().any(|f| f.key == key) {
            // (Finished meanwhile it can't be, not being whole: it was taken out, by someone who left the bytes to us.)
            if !lock(&t.note).files.iter().any(|f| f.key == key) {
                t.unlink(key);
            }
            t.count();
            return Err(Why::Gone);
        }
        done
    }

    /// Takes a file out again that wasn't finished with the rest yet.
    pub fn remove_file(&self, id: &str, token: &str, key: &str) -> Result<(), Why> {
        let t = self.senders(id, token)?;
        t.change(|n| {
            let i = n.coming.iter().position(|f| f.key == key).ok_or(Why::Gone)?;
            n.coming.remove(i);
            t.touch();
            Ok(())
        })?;
        // (Whoever is adding to it just now removes it when done.)
        if let Some(_hold) = t.hold(key) {
            t.unlink(key);
            t.count();
        }
        Ok(())
    }

    /// Every file is whole: from now on they can be downloaded, on these terms. `None`: as they were, or as the
    /// request has them. (Said twice, it is the same.)
    pub fn finish(&self, id: &str, token: &str, terms: Option<Decided>, comments: &[(String, String)]) -> Result<Finished, Why> {
        let t = self.senders(id, token)?;
        self.complete(&t, terms, comments, None)
    }

    pub fn publish_draft(&self, who: &Person, id: &str, keys: &[String], terms: Decided) -> Result<Finished, Why> {
        let t = lock(&self.all).get(id).cloned().ok_or(Why::Gone)?;
        self.complete(&t, Some(terms), &[], Some((who, keys)))
    }

    fn complete(&self, t: &Transfer, terms: Option<Decided>, comments: &[(String, String)], recovery: Option<(&Person, &[String])>) -> Result<Finished, Why> {
        let before = t.note();
        if let Some((who, keys)) = recovery {
            if !before.personal_draft() || !before.is_owner(Some(who)) || t.delete_at() <= now() {
                return Err(Why::Gone);
            }
            if before.coming.iter().map(|f| &f.key).ne(keys) || !lock(&t.held).is_empty() {
                return Err(Why::Busy);
            }
        }
        if before.open {
            self.text_fits(&before, comments.iter().map(|(_, words)| clean_comment(words).len() as u64).sum())?;
            if before.files.is_empty() && before.coming.is_empty() || !before.finished && terms.is_none() != before.request.is_some() {
                return Err(Why::Bad);
            }
            // (Looked at without holding the note: a large file takes the disk a while.)
            for f in &before.coming {
                if sealed::have(&t.path(&f.key), f.size) != f.size {
                    return Err(Why::Bad);
                }
                File::open(t.path(&f.key)).and_then(|f| f.sync_all()).map_err(failed("a file couldn't be kept"))?;
            }
        }
        let longest = self.limits().longest;
        let (new, over, first) = t.change(|n| {
            if recovery.is_some() && (!n.personal_draft() || t.delete_at() <= now()) {
                return Err(Why::Gone);
            }
            if !n.open {
                return Ok((Vec::new(), Vec::new(), false));
            }
            if n.coming.iter().map(|f| &f.key).ne(before.coming.iter().map(|f| &f.key)) {
                return Err(Why::Busy);
            }
            let over = match terms {
                Some(terms) => n.decide(terms, longest),
                None => {
                    if !n.finished {
                        n.expires = now().saturating_add(n.keep);
                    }
                    Vec::new()
                }
            };
            let first = !n.finished;
            if first {
                n.created = now();
            }
            (n.finished, n.open) = (true, false);
            n.guest = None;
            for (key, words) in comments {
                if let Some(f) = n.coming.iter_mut().chain(n.files.iter_mut()).find(|f| f.key == *key) {
                    f.comment = clean_comment(words);
                }
            }
            let new = std::mem::take(&mut n.coming);
            n.files.extend(new.iter().cloned());
            Ok((new, over, first))
        })?;
        t.count();
        over.iter().for_each(|k| t.unlink(k));
        Ok(Finished { note: t.note(), new, first })
    }

    // ---- Opening and downloading

    /// One that can be opened (by whom, `Note::may_open` says).
    pub fn get(&self, id: &str) -> Option<Arc<Transfer>> {
        let t = lock(&self.all).get(id).cloned()?;
        let there = Some(lock(&t.note)).is_some_and(|n| n.live() && (n.what == What::Request || !n.files.is_empty()));
        there.then_some(t)
    }

    /// Whether all downloads that are left of a file are on their way to others.
    pub fn all_taken(&self, t: &Transfer, f: &Sent, limit: Option<u32>) -> bool {
        none_left(f, limit, lock(&t.taken).get(&f.key).copied().unwrap_or(0))
    }

    /// Sets one download of a file apart. `Busy`: as many as are left are on their way to others.
    pub fn take(&self, t: &Arc<Transfer>, key: &str) -> Result<Taken, Why> {
        let note = lock(&t.note);
        let file = note.files.iter().find(|f| f.key == key).cloned().ok_or(Why::Gone)?;
        let mut taken = lock(&t.taken);
        let n = taken.get(key).copied().unwrap_or(0);
        if none_left(&file, note.limit, n) {
            return Err(Why::Busy);
        }
        taken.insert(key.to_string(), n + 1);
        drop(taken);
        Ok(Taken { of: t.clone(), file })
    }

    /// The bytes of a file, from any place in it.
    pub fn read(&self, people: &People, t: &Transfer, key: &str) -> Result<Reader, Why> {
        let (f, file_key) = self.file_key(people, t, key)?;
        Reader::open(&t.path(key), file_key, key, f.size).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { Why::Gone } else { failed("a file couldn't be opened")(e) })
    }

    fn file_key(&self, people: &People, t: &Transfer, key: &str) -> Result<(Sent, FileKey), Why> {
        // (Its owner's key may be replaced between the one look and the other: then once more.)
        for _ in 0..3 {
            let owner = lock(&t.note).owner.clone();
            let p = people.get(&owner).ok_or(Why::Failed)?;
            let (f, made) = {
                let n = lock(&t.note);
                (n.files.iter().chain(&n.coming).find(|f| f.key == key).cloned().ok_or(Why::Gone)?, n.key_made)
            };
            if let Some(file_key) = key_of(&p, made).and_then(|k| self.keys.file(k, &f.lock).ok()) {
                return Ok((f, file_key));
            }
        }
        error!("the key of a file can't be opened");
        Err(Why::Failed)
    }

    /// It was broken off on the way. A few times that is as if it never was; after that it counts, when something of a
    /// limited file went out.
    pub fn broken_off(&self, taken: Taken) {
        let t = taken.of.clone();
        if lock(&t.note).limit.is_none() {
            return;
        }
        let times = {
            let mut broken = lock(&t.broken);
            let n = broken.entry(taken.file.key.clone()).or_insert(0);
            *n = n.saturating_add(1);
            *n
        };
        if times > BROKEN_OFF {
            self.done(taken);
        }
    }

    /// All of it was sent: counts the download. After its last one the file goes.
    pub fn done(&self, taken: Taken) {
        let t = &taken.of;
        let mut note = lock(&t.note);
        let Some(i) = note.files.iter().position(|f| f.key == taken.file.key) else { return };
        let limit = note.limit;
        let f = &mut note.files[i];
        f.downloads = f.downloads.saturating_add(1);
        f.last_download = Some(now());
        let last = limit.is_some_and(|l| f.downloads >= l);
        if last {
            let f = note.files.remove(i);
            note.gone.push(f);
        }
        if note.what == What::Text {
            note.opened = Some(now());
        }
        // (Counted in memory also when the disk won't have it.)
        if let Err(e) = t.save(&note) {
            error!("a download couldn't be noted: {}", e.kind());
        }
        if last {
            t.unlink(&taken.file.key);
        }
        // `taken` is given back after this, so for a moment it counts twice, never not at all.
    }

    // ---- Its owner's

    /// One of this person's that is finished and still there. Any other is `Gone`, whether it exists or not.
    pub fn owned(&self, id: &str, person: &Person) -> Result<Arc<Transfer>, Why> {
        let t = lock(&self.all).get(id).cloned().ok_or(Why::Gone)?;
        let own = Some(lock(&t.note)).is_some_and(|n| n.live() && n.is_owner(Some(person)));
        if own { Ok(t) } else { Err(Why::Gone) }
    }

    pub fn live_count(&self, who: &Person) -> usize {
        self.everything().iter().filter(|t| {
            let n = lock(&t.note);
            n.live() && n.is_owner(Some(who))
        }).count()
    }

    /// Take one snapshot per transfer, so a concurrent publish cannot show up twice.
    /// Keep the original owner on linked accounts for decryption.
    pub fn mine(&self, who: &Person) -> (Vec<Note>, Vec<Unpublished>) {
        let (mut live, mut drafts) = (Vec::new(), Vec::new());
        let at = now();
        for t in self.everything() {
            let n = lock(&t.note);
            if !n.is_owner(Some(who)) {
                continue;
            }
            if n.live() {
                live.push(n.clone());
            } else if n.personal_draft() && !n.coming.is_empty() {
                let end = t.delete_at();
                if end > at {
                    drafts.push(Unpublished {
                        id: n.id.clone(),
                        files: n.coming.clone(),
                        arrived: t.arrived.load(Ordering::Relaxed),
                        delete_at: end,
                    });
                }
            }
        }
        live.sort_by_key(|n| std::cmp::Reverse(n.created));
        drafts.sort_by_key(|d| std::cmp::Reverse(d.delete_at));
        (live, drafts)
    }

    pub fn discard_draft(&self, who: &Person, id: &str) -> Result<(), Why> {
        let t = lock(&self.all).get(id).cloned().ok_or(Why::Gone)?;
        self.remove_if(&t, |n| {
            if !n.personal_draft() || !n.is_owner(Some(who)) { return Err(Why::Gone) }
            if !lock(&t.held).is_empty() { return Err(Why::Busy) }
            Ok(())
        })
    }

    pub fn change(&self, t: &Transfer, terms: Decided) -> Result<(), Why> {
        let longest = self.limits().longest;
        t.change(|n| Ok(n.decide(terms, longest)))?.iter().for_each(|k| t.unlink(k));
        Ok(())
    }

    /// Lets files be added to a finished one. Gives the new word for that; one given before no longer works.
    pub fn more(&self, t: &Transfer) -> Result<String, Why> {
        let token = word(32);
        let dropped = t.change(|n| {
            if n.what != What::Files {
                return Err(Why::Bad);
            }
            (n.token, n.open) = (digest(&token), true);
            Ok(std::mem::take(&mut n.coming))
        })?;
        t.touch();
        t.drop_coming(&dropped);
        Ok(token)
    }

    pub fn ask_longer(&self, t: &Transfer, keep: Keep, reason: String) -> Result<(), Why> {
        t.change(|n| {
            n.wish = Some(WishNote { keep, reason, state: Wish::Waiting });
            Ok(())
        })
    }

    /// Removes it and, for a request, the answers to it that aren't finished. (Who may is for the caller.)
    pub fn delete(&self, id: &str) -> Result<Note, Why> {
        let t = lock(&self.all).get(id).cloned().ok_or(Why::Gone)?;
        let note = t.note();
        self.remove(&t)?;
        if note.what == What::Request {
            for a in self.answers(id) {
                self.remove(&a)?;
            }
        }
        Ok(note)
    }

    // ---- For admins

    /// Everything there is, unfinished ones too, newest first.
    pub fn list(&self) -> Vec<Note> {
        let mut all: Vec<Note> = self.everything().iter().map(|t| t.note()).collect();
        all.sort_by_key(|n| std::cmp::Reverse(n.created));
        all
    }

    /// The id of the one an admin means.
    pub fn id_of(&self, folder_name: &str) -> Result<String, Why> {
        lock(&self.all).keys().find(|id| folder(id) == folder_name).cloned().ok_or(Why::Gone)
    }

    /// Those whose owner waits to hear whether they may be kept longer, who asked first last.
    pub fn wishes(&self) -> Vec<Note> {
        self.list().into_iter().filter(|n| n.live() && n.wish.as_ref().is_some_and(|w| w.state == Wish::Waiting)).collect()
    }

    /// Allows or refuses a wish that waits. Allowed, the time counts from now, and never becomes less.
    pub fn decide(&self, id: &str, allow: bool) -> Result<Note, Why> {
        let t = lock(&self.all).get(id).cloned().ok_or(Why::Gone)?;
        t.change(|n| {
            if !n.live() {
                return Err(Why::Gone);
            }
            let wish = n.wish.as_mut().filter(|w| w.state == Wish::Waiting).ok_or(Why::Gone)?;
            wish.state = if allow { Wish::Allowed } else { Wish::Refused };
            if allow {
                n.keep = wish.keep;
                n.expires = n.expires.max(now().saturating_add(wish.keep));
            }
            Ok(n.clone())
        })
    }

    // ---- A person's key

    /// Gives someone a new key, and locks the keys of their files with it. The files themselves stay as they are.
    /// Stopped half way, both keys are kept, and `end_new_key` goes on from there.
    pub fn new_key(&self, people: &People, person: &str) -> Result<(), Why> {
        let turn = self.turn(person);
        let _turn = lock(&turn);
        self.relock(people, person)?;
        if self.unread > 0 {
            warning!("nobody gets a new key while there is a transfer whose note can't be read: it may need the old one");
            return Err(Why::Failed);
        }
        let new = self.keys.new_person().map_err(failed("a key couldn't be made"))?;
        let kept = people.change(person, |p| {
            p.old_key = Some(std::mem::replace(&mut p.key, new));
            // (It says which key a note is on, so it is never the same twice.)
            p.key_made = now().max(p.key_made + 1);
        });
        kept.map_err(failed("a profile couldn't be written"))?;
        self.relock(people, person)
    }

    /// Goes on with a new key where a server that stopped left it.
    pub fn end_new_key(&self, people: &People, person: &str) -> Result<(), Why> {
        let turn = self.turn(person);
        let _turn = lock(&turn);
        self.relock(people, person)
    }

    fn relock(&self, people: &People, person: &str) -> Result<(), Why> {
        let p = people.get(person).ok_or(Why::Failed)?;
        let Some(old) = &p.old_key else { return Ok(()) };
        for t in self.everything() {
            if Some(lock(&t.note)).is_some_and(|n| n.owner != person || n.key_made == p.key_made) {
                continue;
            }
            let done = t.change(|n| {
                for f in n.files.iter_mut().chain(n.coming.iter_mut()) {
                    f.lock = self.keys.relock(old, &p.key, &f.lock).map_err(failed("the key of a file can't be locked again"))?;
                }
                n.key_made = p.key_made;
                Ok(())
            });
            // (One that was removed meanwhile needs no key.)
            let id = lock(&t.note).id.clone();
            if done.is_err() && lock(&self.all).contains_key(&id) {
                return done;
            }
        }
        if self.unread > 0 {
            return Err(Why::Failed);
        }
        people.change(person, |p| p.old_key = None).map(|_| ()).map_err(failed("a profile couldn't be written"))
    }

    // ---- Going

    fn remove(&self, t: &Transfer) -> Result<(), Why> {
        self.remove_if(t, |_| Ok(()))
    }

    /// Check and rename under the note lock. A concurrent publish cannot turn a draft
    /// into a live link between the expiry check and the removal.
    fn remove_if(&self, t: &Transfer, check: impl FnOnce(&Note) -> Result<(), Why>) -> Result<(), Why> {
        let away = t.dir.with_extension("gone");
        let id = {
            let n = lock(&t.note);
            check(&n)?;
            match std::fs::rename(&t.dir, &away) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(failed("a transfer couldn't be removed")(e)),
                _ => n.id.clone(),
            }
        };
        lock(&self.all).remove(&id);
        if let Err(e) = std::fs::remove_dir_all(&away) {
            warning!("what is left of a transfer will be removed later: {}", e.kind());
        }
        Ok(())
    }

    /// What a removal left behind.
    fn remove_rest(&self) {
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().strip_suffix(".gone").is_some_and(|n| is_folder(n) || is_word(n)) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    /// Removes what has had its time. Gives how many.
    pub fn sweep(&self, now: u64) -> usize {
        lock(&self.guests).retain(|_, (_, until)| *until > now);
        let mut gone = 0;
        for t in self.everything() {
            if lock(&t.note).personal_draft() {
                if t.delete_at() <= now {
                    let removed = self.remove_if(&t, |n| {
                        if !n.personal_draft() || t.delete_at() > now || !lock(&t.held).is_empty() { return Err(Why::Busy) }
                        Ok(())
                    });
                    gone += usize::from(removed.is_ok());
                }
                continue;
            }
            // (Asking again and again how far it is keeps nothing there that never began.)
            let nothing = Some(lock(&t.note)).is_some_and(|n| !n.finished && n.request.is_some() && n.created + NOTHING <= now) && t.arrived.load(Ordering::Relaxed) == 0;
            let late = nothing || t.touched.load(Ordering::Relaxed) + UNFINISHED <= now;
            let (finished, expires, open) = Some(lock(&t.note)).map(|n| (n.finished, n.expires, n.open)).unwrap_or_default();
            if if finished { expires <= now } else { late } {
                gone += usize::from(self.remove(&t).is_ok());
            } else if finished && open && late {
                // (Added to, and never finished: what was there before stays.)
                let dropped = t.change(|n| {
                    (n.open, n.token) = (false, String::new());
                    Ok(std::mem::take(&mut n.coming))
                });
                t.drop_coming(&dropped.unwrap_or_default());
            }
        }
        if self.limits().remove_old {
            self.remove_old(now);
        }
        self.remove_rest();
        gone
    }

    /// How many transfers of the version before there still are.
    pub fn old(&self) -> usize {
        lock(&self.old).len()
    }

    /// Removes what the version before left and would have removed itself by now: going back to it loses nothing.
    fn remove_old(&self, now: u64) {
        let mut old = lock(&self.old);
        let before = old.len();
        old.retain(|(at, expires)| {
            let over = expires.is_some_and(|e| e <= now);
            // (Under another name first, as in `remove`. What fails is tried again.)
            !(over && std::fs::rename(at, at.with_extension("gone")).is_ok())
        });
        if old.len() < before {
            info!("{} transfer(s) of the version before had their time and are removed; {} left", before - old.len(), old.len());
        }
        if old.is_empty() {
            // (What it signed its cookies with; it makes another when there is none.)
            let _ = std::fs::remove_file(self.dir.with_file_name("secret"));
        }
    }
}

impl Transfer {
    /// Removes files that were on their way, but not one that is being written to: who does that removes it.
    fn drop_coming(&self, files: &[Sent]) {
        for f in files {
            if let Some(_hold) = self.hold(&f.key) {
                self.unlink(&f.key);
            }
        }
    }

    /// Removes files the note doesn't know: of a download counted, or a file taken out, just when the server stopped.
    fn tidy(&self) {
        let note = self.note();
        let known: HashSet<&str> = note.files.iter().chain(&note.coming).map(|f| f.key.as_str()).collect();
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name != NOTE && is_word(&name) && !known.contains(name.as_str()) {
                self.unlink(&name);
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use crate::users::Place;
    use super::*;

    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new() -> Scratch {
            let p = std::env::temp_dir().join(format!("transflop-test-{}", word(12)));
            std::fs::create_dir_all(&p).unwrap();
            Scratch(p)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const WEEK: u64 = 7 * 24 * 3600;

    pub fn person(name: &str) -> Person {
        Person { id: digest(name), name: name.into(), email: format!("{name}@Example.com"), login: name.into(), ..Default::default() }
    }

    /// A server's store, on the same folder each time it is opened.
    struct There {
        store: Store,
        people: People,
    }

    fn there(s: &Scratch, per_person: Option<u64>, min_free: u64) -> There {
        let keys = Arc::new(Keys::open(&s.0, None, None, true).unwrap());
        let people = People::open(&s.0, keys.clone()).unwrap();
        people.came(&person("sam")).unwrap();
        let store = Store::open(&s.0, keys, Limits { longest: WEEK, per_person, warn_at: 80, remove_old: true, double_after: Some(600) }, min_free, false, false).unwrap();
        There { store, people }
    }

    fn terms(keep: Keep, limit: Option<u32>) -> Decided {
        Decided { title: "t".into(), message: String::new(), keep, limit, who: Who::Anyone, password: None }
    }

    fn file(name: &str, size: usize) -> NewFile {
        NewFile { name: name.into(), path: String::new(), size: size as u64, kind: "text/plain".into(), comment: String::new() }
    }

    impl There {
        fn draft(&self) -> (String, String) {
            self.store.draft(&self.people, &person("sam").id).unwrap()
        }
        fn name(&self, d: &(String, String), size: usize) -> Result<String, Why> {
            self.store.add_files(&self.people, &d.0, &d.1, &[file("a.txt", size)], Most::default()).map(|mut k| k.remove(0))
        }
        fn add(&self, d: &(String, String), key: &str, at: usize, bytes: &[u8]) -> Result<u64, Why> {
            self.store.add(&self.people, &d.0, &d.1, key, at as u64, bytes.len() as u64, &mut &bytes[..])
        }
        fn finish(&self, d: &(String, String), t: Option<Decided>) -> Result<Finished, Why> {
            self.store.finish(&d.0, &d.1, t, &[])
        }
        /// A finished transfer with one file. Gives its id and the file's key.
        fn sent(&self, bytes: &[u8], t: Decided) -> (String, String) {
            let d = self.draft();
            let key = self.name(&d, bytes.len()).unwrap();
            assert_eq!(self.add(&d, &key, 0, bytes), Ok(bytes.len() as u64));
            self.finish(&d, Some(t)).unwrap();
            (d.0, key)
        }
        fn read(&self, id: &str, key: &str) -> Vec<u8> {
            let mut all = Vec::new();
            self.store.read(&self.people, &self.store.get(id).unwrap(), key).unwrap().read_to_end(&mut all).unwrap();
            all
        }
        fn folder(&self, id: &str) -> PathBuf {
            self.store.dir.join(folder(id))
        }
    }

    #[test]
    fn goes_on_where_it_stopped_also_after_a_restart() {
        let s = Scratch::new();
        let a = there(&s, None, 0);
        let bytes: Vec<u8> = (0..BLOCK * 3 + 10).map(|n| (n % 251) as u8).collect();
        let d = a.draft();
        let key = a.name(&d, bytes.len()).unwrap();
        // The connection breaks after a block and a half.
        let half = BLOCK as usize * 3 / 2;
        assert_eq!(a.store.add(&a.people, &d.0, &d.1, &key, 0, bytes.len() as u64, &mut &bytes[..half]), Ok(BLOCK), "only whole blocks stay");
        assert_eq!(a.finish(&d, Some(terms(60, None))).err(), Some(Why::Bad), "not whole yet");
        assert!(a.store.get(&d.0).is_none(), "nobody can open it yet");
        drop(a);
        let a = there(&s, None, 0);
        assert_eq!(a.store.have(&d.0, &d.1, &key), Ok(BLOCK));
        let at = BLOCK as usize;
        assert_eq!(a.add(&d, &key, 0, &bytes), Ok(BLOCK), "not at the end: nothing added");
        assert_eq!(a.add(&d, &key, at, &bytes[..bytes.len() - at + 1]), Err(Why::Bad), "more than was said");
        assert_eq!(a.add(&d, &key, at, &bytes[at..at + 100]), Err(Why::Bad), "not whole blocks");
        assert_eq!(a.add(&(d.0.clone(), "another".into()), &key, at, &bytes[at..]), Err(Why::Gone), "not its sender");
        assert_eq!(a.add(&d, &key, at, &bytes[at..]), Ok(bytes.len() as u64));
        assert_eq!(a.finish(&d, None).err(), Some(Why::Bad), "without terms");
        assert!(a.finish(&d, Some(terms(60, None))).unwrap().first);
        let again = a.finish(&d, Some(terms(WEEK, None))).unwrap();
        assert!(!again.first && again.new.is_empty() && again.note.keep == 60, "said twice");
        assert_eq!(a.name(&d, 1).err(), Some(Why::Bad), "it is finished");
        assert_eq!(a.read(&d.0, &key), bytes);
    }

    #[test]
    fn only_a_valid_heartbeat_extends_an_anonymous_draft() {
        let s = Scratch::new();
        let mut a = there(&s, None, 0);
        a.store.anonymous_uploads = true;
        a.people.came(&Person { id: ANONYMOUS.into(), ..Default::default() }).unwrap();
        let (id, token) = a.store.draft(&a.people, ANONYMOUS).unwrap();
        let t = lock(&a.store.all)[&id].clone();
        t.touched.store(now() - 500, Ordering::Relaxed);
        let old = t.delete_at();
        assert_eq!(a.store.heartbeat(&id, "wrong"), Err(Why::Gone));
        assert_eq!(t.delete_at(), old);
        a.store.heartbeat(&id, &token).unwrap();
        assert!(t.delete_at() > old && t.delete_at().abs_diff(now() + 600) < 3);
        assert_eq!(a.store.sweep(old), 0);
        t.touched.store(now() - 600, Ordering::Relaxed);
        assert_eq!(a.store.heartbeat(&id, &token), Err(Why::Gone));
        assert_eq!(a.store.sweep(now()), 1);
        assert!(!a.folder(&id).exists());
    }

    #[test]
    fn only_upload_activity_extends_the_six_hour_deadline() {
        let s = Scratch::new();
        let a = there(&s, None, 0);
        let d = a.draft();
        let key = a.name(&d, 3).unwrap();
        let t = lock(&a.store.all)[&d.0].clone();
        t.touched.store(now() - 3600, Ordering::Relaxed);
        let old = t.delete_at();
        assert_eq!(a.store.have(&d.0, &d.1, &key), Ok(0));
        assert_eq!(a.store.mine(&person("sam")).1[0].delete_at, old);
        assert_eq!(a.add(&d, &key, 0, b"abc"), Ok(3));
        let end = t.delete_at();
        assert!(end > old && end.abs_diff(now() + 6 * 3600) < 3);
        assert_eq!(a.store.sweep(end - 1), 0);
        let hold = t.hold(&key).unwrap();
        assert_eq!(a.store.sweep(end), 0, "a piece is still in flight");
        drop(hold);
        assert_eq!(a.store.sweep(end), 1);
        assert!(!a.folder(&d.0).exists());
        assert_eq!(a.store.used(), 0);
    }

    #[test]
    fn a_restart_does_not_give_an_old_draft_six_more_hours() {
        let s = Scratch::new();
        let a = there(&s, None, 0);
        let d = a.draft();
        let key = a.name(&d, 3).unwrap();
        a.add(&d, &key, 0, b"abc").unwrap();
        let at = now() - DRAFT_LIFETIME - 60;
        let t = lock(&a.store.all)[&d.0].clone();
        t.change(|n| { n.created = at; Ok(()) }).unwrap();
        let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(at);
        for path in [t.path(NOTE), t.path(&key)] {
            File::options().write(true).open(path).unwrap().set_modified(stamp).unwrap();
        }
        let a = there(&s, None, 0);
        assert!(a.store.mine(&person("sam")).1.is_empty());
        assert_eq!(a.finish(&d, Some(terms(WEEK, None))).err(), Some(Why::Gone));
        assert_eq!(a.store.sweep(now()), 1);
        assert!(!a.folder(&d.0).exists());
    }

    #[test]
    fn what_has_had_its_time_goes() {
        let s = Scratch::new();
        let a = there(&s, None, 0);
        let (short, _) = a.sent(b"a", terms(60, None));
        let (long, key) = a.sent(b"b", terms(WEEK, None));
        let never = a.draft();
        // (One that is added to, and never finished: what was there stays.)
        let more = (long.clone(), a.store.more(&a.store.get(&long).unwrap()).unwrap());
        let late = a.name(&more, 5).unwrap();
        a.add(&more, &late, 0, b"12345").unwrap();
        assert_eq!(a.store.sweep(now()), 0);
        assert_eq!(a.store.sweep(now() + 100), 1);
        assert!(a.store.get(&short).is_none() && a.store.get(&long).is_some());
        assert_eq!(a.store.sweep(now() + UNFINISHED + 1), 1, "never finished");
        assert!(!a.folder(&never.0).exists() && !a.folder(&long).join(&late).exists());
        assert_eq!(a.finish(&more, None).err(), Some(Why::Gone), "too late");
        assert_eq!((a.read(&long, &key), a.store.used()), (b"b".to_vec(), 1));
        assert_eq!(a.store.sweep(now() + WEEK + 1), 1);
        assert_eq!(std::fs::read_dir(&a.store.dir).unwrap().count(), 0);
    }

    #[test]
    fn files_are_added_to_a_finished_one() {
        let s = Scratch::new();
        let a = there(&s, None, 0);
        let (id, first) = a.sent(b"one", terms(3600, None));
        let ends = a.store.get(&id).unwrap().note().expires;
        let d = (id.clone(), a.store.more(&a.store.get(&id).unwrap()).unwrap());
        let key = a.name(&d, 3).unwrap();
        a.add(&d, &key, 0, b"two").unwrap();
        let t = a.store.get(&id).unwrap();
        assert_eq!(t.note().files.len(), 1, "what is still coming isn't there yet");
        assert_eq!(a.store.take(&t, &key).err(), Some(Why::Gone));
        assert_eq!(a.read(&id, &first), b"one");
        let done = a.finish(&d, None).unwrap();
        assert!(!done.first && done.new.len() == 1 && done.note.files.len() == 2 && done.note.expires == ends);
        assert_eq!(a.read(&id, &key), b"two");
    }

    #[test]
    fn a_file_taken_out_leaves_nothing() {
        let s = Scratch::new();
        let a = there(&s, None, 0);
        let d = a.draft();
        let (out, stays) = (a.name(&d, 3).unwrap(), a.name(&d, 0).unwrap());
        a.add(&d, &out, 0, b"abc").unwrap();
        a.store.remove_file(&d.0, &d.1, &out).unwrap();
        assert_eq!(a.store.have(&d.0, &d.1, &out), Err(Why::Gone));
        assert!(!a.folder(&d.0).join(&out).exists());
        a.finish(&d, Some(terms(60, None))).unwrap();
        assert_eq!(a.read(&d.0, &stays), b"");
        assert_eq!(a.store.remove_file(&d.0, &d.1, &stays), Err(Why::Gone), "it was sent already");
    }

    #[test]
    fn a_limit_holds_when_many_ask_at_once() {
        let s = Scratch::new();
        let a = there(&s, None, 0);
        let (id, key) = a.sent(b"three times", terms(60, Some(3)));
        let t = a.store.get(&id).unwrap();
        let start = std::sync::Barrier::new(16);
        let got: Vec<Taken> = std::thread::scope(|on| {
            let all: Vec<_> = (0..16).map(|_| on.spawn(|| { start.wait(); a.store.take(&t, &key).ok() })).collect();
            all.into_iter().filter_map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(got.len(), 3);
        // One breaks off: it is as if it never was.
        let mut got = got.into_iter();
        drop(got.next());
        got.for_each(|g| a.store.done(g));
        assert_eq!(t.note().files[0].downloads, 2);
        let last = a.store.take(&t, &key).unwrap();
        assert_eq!(a.store.take(&t, &key).err(), Some(Why::Busy));
        a.store.done(last);
        assert_eq!(a.store.take(&t, &key).err(), Some(Why::Gone));
        assert!(a.store.get(&id).is_none() && !a.folder(&id).join(&key).exists());
        // Its owner still sees that it was fetched, also after a restart.
        drop(a);
        let a = there(&s, None, 0);
        let note = a.store.mine(&person("sam")).0.remove(0);
        assert_eq!((note.gone[0].downloads, note.files.len(), a.store.used()), (3, 0, 0));
    }

    #[test]
    fn storage_per_person_holds_for_two_drafts_at_once() {
        let s = Scratch::new();
        let a = there(&s, Some(100), 0);
        a.people.came(&person("noor")).unwrap();
        let (one, two) = (a.draft(), a.draft());
        let start = std::sync::Barrier::new(2);
        let got: Vec<_> = std::thread::scope(|on| {
            let all: Vec<_> = [&one, &two].map(|d| on.spawn(|| { start.wait(); a.name(d, 60) })).into_iter().collect();
            all.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(got.iter().filter(|g| g.is_ok()).count(), 1);
        assert!(got.contains(&Err(Why::OverQuota)));
        assert_eq!(a.store.text(&a.people, &person("sam").id, terms(60, None), &"x".repeat(41)).err(), Some(Why::OverQuota));
        // Another person has their own.
        a.store.text(&a.people, &person("noor").id, terms(60, None), &"x".repeat(100)).unwrap();
        assert_eq!((a.store.used_by(&person("sam").id), a.store.used()), (60, 160));
    }

    #[test]
    fn a_full_disk_is_said_before_anything_is_sent() {
        let s = Scratch::new();
        let a = there(&s, None, 0);
        assert_eq!(a.name(&a.draft(), 1 << 60).err(), Some(Why::NoRoom));
        let d = a.draft();
        let much = [NewFile { size: u64::MAX, ..file("a", 0) }, file("b", 2)];
        assert_eq!(a.store.add_files(&a.people, &d.0, &d.1, &much, Most::default()).err(), Some(Why::Bad));
        drop(a);
        let a = there(&s, None, 1 << 60);
        assert_eq!(a.name(&a.draft(), 1).err(), Some(Why::NoRoom));
    }

    #[test]
    fn a_new_key_opens_everything_also_when_it_was_broken_off() {
        let s = Scratch::new();
        let a = there(&s, None, 0);
        let sam = person("sam").id;
        let (one, k1) = a.sent(b"one", terms(3600, None));
        let (two, k2) = a.sent(b"two", terms(3600, None));
        // On its way while the key is replaced.
        let d = a.draft();
        let k3 = a.name(&d, BLOCK as usize + 1).unwrap();
        a.add(&d, &k3, 0, &vec![7; BLOCK as usize]).unwrap();
        a.store.new_key(&a.people, &sam).unwrap();
        let p = a.people.get(&sam).unwrap();
        assert!(p.old_key.is_none());
        assert!(a.store.list().iter().all(|n| n.key_made == p.key_made));
        assert_eq!((a.read(&one, &k1), a.read(&two, &k2)), (b"one".to_vec(), b"two".to_vec()));

        // Again, and the server stops when one of them is on the new key.
        let new = a.store.keys.new_person().unwrap();
        let q = a.people.change(&sam, |p| {
            p.old_key = Some(std::mem::replace(&mut p.key, new));
            p.key_made += 1;
        });
        let q = q.unwrap();
        let t = a.store.get(&one).unwrap();
        t.change(|n| {
            n.files[0].lock = a.store.keys.relock(&p.key, &q.key, &n.files[0].lock).unwrap();
            n.key_made = q.key_made;
            Ok(())
        })
        .unwrap();
        drop((t, a));
        let a = there(&s, None, 0);
        assert_eq!((a.read(&one, &k1), a.read(&two, &k2)), (b"one".to_vec(), b"two".to_vec()), "both can be read meanwhile");
        let late = a.name(&d, 1).unwrap();
        a.add(&d, &late, 0, b"x").unwrap();
        a.store.end_new_key(&a.people, &sam).unwrap();
        assert!(a.people.get(&sam).unwrap().old_key.is_none());
        assert!(a.store.list().iter().all(|n| n.key_made == q.key_made));
        assert_eq!((a.read(&one, &k1), a.read(&two, &k2)), (b"one".to_vec(), b"two".to_vec()));
        a.add(&d, &k3, BLOCK as usize, &[8]).unwrap();
        a.finish(&d, Some(terms(60, None))).unwrap();
        assert_eq!((a.read(&d.0, &k3).len(), a.read(&d.0, &late)), (BLOCK as usize + 1, b"x".to_vec()));
    }

    #[test]
    fn the_time_never_grows_by_changing_it() {
        let mut n = Store::blank("x", 0, What::Files);
        let t = now();
        let near = |a: u64, b: u64| a.abs_diff(b) <= 2;
        n.decide(terms(3600, None), WEEK);
        (n.finished, n.created) = (true, t - 3 * 24 * 3600);
        assert!(near(n.expires, t + 3600));
        n.expires = t + 100;
        n.decide(terms(3600, None), WEEK);
        assert_eq!(n.expires, t + 100, "the same time: as it was");
        n.decide(terms(WEEK, None), WEEK);
        assert_eq!(n.expires, n.created + WEEK);
        n.decide(terms(3600, None), WEEK);
        assert!(near(n.expires, t + 3600), "shorter");
    }

    #[test]
    fn a_wish_is_decided_once() {
        let s = Scratch::new();
        let a = there(&s, None, 0);
        let (id, _) = a.sent(b"a", terms(3600, None));
        assert_eq!(a.store.decide(&id, true).err(), Some(Why::Gone), "nobody asked");
        let t = a.store.owned(&id, &person("sam")).unwrap();
        a.store.ask_longer(&t, 4 * WEEK, "january".into()).unwrap();
        assert_eq!(a.store.wishes().len(), 1);
        let n = a.store.decide(&id, true).unwrap();
        assert!(n.expires >= now() + 4 * WEEK - 2 && n.keep == 4 * WEEK);
        assert_eq!(a.store.decide(&id, false).err(), Some(Why::Gone));
        assert!(a.store.wishes().is_empty());
    }

    #[test]
    fn limits_stay_and_what_the_version_before_left_goes_in_its_time() {
        let s = Scratch::new();
        let a = there(&s, None, 0);
        assert_eq!(a.store.set_limits(Limits { longest: 60, per_person: None, warn_at: 101, remove_old: true, double_after: Some(600) }), Err(Why::Bad));
        a.store.set_limits(Limits { longest: 60, per_person: Some(5), warn_at: 70, remove_old: false, double_after: Some(600) }).unwrap();
        let old = a.store.dir.join("abcdefghijkmnpqr");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join(OLD_NOTE), "{}").unwrap();
        std::fs::write(old.join("stuvwxyz"), "bytes").unwrap();
        let noted = |id: &str, what: String| {
            std::fs::create_dir(a.store.dir.join(id)).unwrap();
            std::fs::write(a.store.dir.join(id).join(OLD_NOTE), what).unwrap();
        };
        noted("day", format!(r#"{{"created":{},"retention":86400,"finished":true}}"#, now()));
        noted("week", format!(r#"{{"created":{},"retention":0,"finished":true}}"#, now()));
        // (And what a server that stopped just then left behind.)
        std::fs::create_dir(a.store.dir.join("abc.gone")).unwrap();
        std::fs::create_dir(a.store.dir.join("abc")).unwrap();
        drop(a);
        let a = there(&s, None, 0);
        assert_eq!((a.store.old(), a.store.limits().per_person, a.store.list().len()), (3, Some(5), 0));
        a.store.sweep(now() + 100 * WEEK);
        assert_eq!(a.store.old(), 3, "an admin wants to keep them");
        a.store.set_limits(Limits { remove_old: true, ..a.store.limits() }).unwrap();
        a.store.sweep(now() + 86400 - 60);
        assert_eq!(a.store.old(), 3, "their time isn't over");
        a.store.sweep(now() + 86400 + 60);
        assert!(a.store.old() == 2 && a.store.dir.join("week").exists() && !a.store.dir.join("day").exists());
        a.store.sweep(now() + 100 * WEEK);
        // (Nobody knows when that one is over.)
        assert!(a.store.get("abcdefghijkmnpqr").is_none() && old.join("stuvwxyz").exists());
        assert_eq!(std::fs::read_dir(&a.store.dir).unwrap().count(), 1);
    }

    #[test]
    fn a_note_that_cannot_be_read_keeps_the_old_key() {
        let s = Scratch::new();
        let a = there(&s, None, 0);
        let (id, _) = a.sent(b"inhoud", terms(WEEK, None));
        let at = a.folder(&id).join(NOTE);
        let owner = a.store.get(&id).unwrap().note().owner;
        let whole = std::fs::read(&at).unwrap();
        std::fs::write(&at, b"damaged").unwrap();
        drop(a);
        let a = there(&s, None, 0);
        assert_eq!((a.store.unread, a.store.new_key(&a.people, &owner)), (1, Err(Why::Failed)));
        std::fs::write(&at, whole).unwrap();
        drop(a);
        let a = there(&s, None, 0);
        a.store.new_key(&a.people, &owner).unwrap();
        let key = a.store.get(&id).unwrap().note().files[0].key.clone();
        assert_eq!(a.read(&id, &key), b"inhoud");
    }

    #[test]
    fn who_may_open_it() {
        let mut n = Store::blank(&person("sam").id, 0, What::Files);
        let (sam, noor, mut admin) = (person("sam"), person("noor"), person("kim"));
        admin.admin = true;
        assert_eq!(n.may_open(None, false), Ok(()));
        n.who = Who::SignedIn;
        assert_eq!((n.may_open(None, false), n.may_open(Some(&noor), false)), (Err(Why::SignIn), Ok(())));
        for (named, may) in [("NOOR", true), (" noor@example.COM ", true), ("noo", false), ("", false)] {
            n.who = Who::Named(vec![named.into()]);
            assert_eq!(n.may_open(Some(&noor), false).is_ok(), may, "{named}");
        }
        assert_eq!((n.may_open(None, true), n.may_open(Some(&admin), true), n.may_open(Some(&sam), false)), (Err(Why::SignIn), Err(Why::NotForYou), Ok(())));
        // By their own name, in full; one word is a login name, and an address is only ever the address.
        let called = |name: &str| Person { name: name.into(), ..noor.clone() };
        for (named, name, may) in [("noor  BAKKER", "Noor Bakker", true), ("Noor Bakker", "Noor Bakkers", false), ("sam", "sam", false), ("sam@example.com", "sam@example.com", false), ("Noor", "Noor Bakker", true)] {
            n.who = Who::Named(vec![named.into()]);
            assert_eq!(n.may_open(Some(&called(name)), false).is_ok(), may, "{named} {name}");
        }
        n.who = Who::Named(vec!["Noor Bakker".into()]);
        for place in [Place::Known("a:1".into()), Place::None, Place::Unasked("noor".into())] {
            let signed_in = Person { directory_names: true, place, ..called("Noor Bakker") };
            assert_eq!(n.may_open(Some(&signed_in), false), Err(Why::NotForYou));
        }
        // Chosen from the directory: only the id counts.
        let chosen = |id: &str| Who::Named(vec![Whom::Known(transflop_shared::api::Colleague { id: id.into(), name: "Noor Bakker".into(), mail: noor.email.clone(), ..Default::default() })]);
        for (id, place, may) in [("a:1", Place::Known("a:1".into()), true), ("a:1", Place::Known("a:2".into()), false), ("a:1", Place::None, false), ("a:1", Place::Unasked("a:1".into()), false), ("", Place::Known(String::new()), false)] {
            n.who = chosen(id);
            assert_eq!(n.may_open(Some(&Person { name: "Noor Bakker".into(), place, ..noor.clone() }), false).is_ok(), may, "{id}");
        }
        n.who = Who::Named(vec!["".into()]);
        // (Someone the provider gave no address isn't meant by a name that is empty.)
        assert_eq!(n.may_open(Some(&Person { email: String::new(), ..noor.clone() }), true), Err(Why::NotForYou));
        (n.who, n.password) = (Who::Anyone, Some("hash".into()));
        assert_eq!((n.may_open(None, false), n.may_open(Some(&admin), false), n.may_open(None, true)), (Err(Why::PasswordNeeded), Err(Why::PasswordNeeded), Ok(())));
        assert_eq!(n.may_open(Some(&sam), false), Ok(()));
        n.what = What::Received;
        assert_eq!((n.may_open(Some(&admin), true), n.may_open(None, true), n.may_open(Some(&sam), false)), (Err(Why::Gone), Err(Why::SignIn), Ok(())));
    }

    #[test]
    fn names_cannot_lead_anywhere() {
        assert_eq!(clean_name("../../etc/passwd").as_deref(), Some("passwd"));
        assert_eq!(clean_name("C:\\Users\\a.txt").as_deref(), Some("a.txt"));
        assert_eq!(clean_name("a\r\nSet-Cookie: x").as_deref(), Some("aSet-Cookie: x"));
        for bad in ["", " ", ".", "..", "a/", &"x".repeat(300)] {
            assert_eq!(clean_name(bad), None, "{bad}");
        }
        for (path, clean) in [("Photos/2026", "Photos/2026"), ("/etc", "etc"), ("../../a/./b/", "a/b"), ("C:\\Users\\..\\x", "Users/x"), ("a/ .. /b\n", "a/b"), ("", "")] {
            assert_eq!(clean_path(path).as_deref(), Some(clean), "{path}");
        }
        assert_eq!(clean_path(&"x".repeat(300)), None);
        assert_eq!(clean_path(&"abc/".repeat(300)), None);
    }
}
