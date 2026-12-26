//! Encryption of everything on the disk (the format, and what it is good for: docs/ENCRYPTION.md). Three levels, all
//! AES-256-GCM: the master key locks people's keys and the small things (notes, profiles, lines of the log); a
//! person's key locks the keys of their files; a file's key locks its bytes, in blocks.
//!
//! A nonce is always made by chance, never counted: a block that was cut off is sent again, maybe with other bytes,
//! and a nonce used twice would give both away.
//!
//! Nothing here prints, logs or returns a key, and none has a `Debug`. They are wiped from memory when dropped.

use crate::store::write_whole;
use crate::users::People;
use aes_gcm::{AeadInOut, Aes256Gcm, KeyInit};
use base64::{engine::general_purpose::STANDARD, Engine};
use transflop_shared::api::BLOCK;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

const NONCE: usize = 12;
const TAG: usize = 16;
/// What a block is longer on the disk than what is in it.
const MORE: u64 = (NONCE + TAG) as u64;
/// The first byte of every small sealed thing: another way of sealing would get another number.
const VERSION: u8 = 1;

const MARK: &str = "key-mark.json";
const DEV_KEY: &str = "dev.key";
const KEY_FILE: &str = "TRANSFER_ENCRYPTION_KEY_FILE";
const OLD_KEY_FILE: &str = "TRANSFER_ENCRYPTION_OLD_KEY_FILE";

// What each is bound to, so that one kind is never taken for another.
const PERSONS: &str = "a person's key";
const FILES: &str = "a file's key";
const MARKS: &str = "the master key's mark";

/// The master key, and what is done with it.
pub struct Keys {
    now: Aes256Gcm,
    /// One that came before: it opens, and never seals.
    old: Option<Aes256Gcm>,
    mark: PathBuf,
}

/// A key as it is kept: locked with the one above it. A person's with the master key, a file's with the person's.
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct Locked(pub String);

impl std::fmt::Debug for Locked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Locked(…)")
    }
}

/// The key of one file, ready for use.
pub struct FileKey(Aes256Gcm);

// (Holds only as long as Cargo.toml asks aes-gcm for "zeroize".)
const _: fn() = || {
    fn wiped_when_dropped<T: zeroize::ZeroizeOnDrop>() {}
    wiped_when_dropped::<Aes256Gcm>();
};

/// Which master keys the data folder needs: something each of them sealed, so only that key opens it.
#[derive(Serialize, Deserialize)]
struct Marks {
    key: Locked,
    /// While things are moved to a new master key: the one before.
    earlier: Option<Locked>,
}

/// (The same for every reason: it was changed, it is another's, or another key locked it.)
fn refused() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "it can't be opened: it was changed, or locked with another key")
}

fn chance<const N: usize>() -> io::Result<Zeroizing<[u8; N]>> {
    let mut bytes = Zeroizing::new([0u8; N]);
    getrandom::fill(&mut *bytes).map_err(|_| io::Error::other("the system gives no random numbers"))?;
    Ok(bytes)
}

fn cipher(key: &[u8]) -> io::Result<Aes256Gcm> {
    Aes256Gcm::new_from_slice(key).map_err(|_| refused())
}

/// `room`: a nonce's room, the bytes, a tag's room. Seals the bytes where they are and fills in the other two.
fn seal_in(key: &Aes256Gcm, bound: &[u8], room: &mut [u8]) -> io::Result<()> {
    let nonce = *chance::<NONCE>()?;
    let (first, rest) = room.split_at_mut(NONCE);
    let (bytes, last) = rest.split_at_mut(rest.len() - TAG);
    let tag = key.encrypt_inout_detached(&nonce.into(), bound, bytes.into()).map_err(|_| io::Error::other("it can't be encrypted"))?;
    first.copy_from_slice(&nonce);
    last.copy_from_slice(&tag);
    Ok(())
}

/// The other way round: gives the bytes, opened where they are. (They are checked before any is opened.)
fn open_in<'a>(key: &Aes256Gcm, bound: &[u8], room: &'a mut [u8]) -> io::Result<&'a mut [u8]> {
    if room.len() < NONCE + TAG {
        return Err(refused());
    }
    let (first, rest) = room.split_at_mut(NONCE);
    let (bytes, last) = rest.split_at_mut(rest.len() - TAG);
    let nonce: [u8; NONCE] = (&*first).try_into().map_err(|_| refused())?;
    let tag: [u8; TAG] = (&*last).try_into().map_err(|_| refused())?;
    key.decrypt_inout_detached(&nonce.into(), bound, (&mut *bytes).into(), &tag.into()).map_err(|_| refused())?;
    Ok(bytes)
}

fn seal_small(key: &Aes256Gcm, bound: &str, bytes: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = vec![0u8; 1 + NONCE + bytes.len() + TAG];
    out[0] = VERSION;
    out[1 + NONCE..][..bytes.len()].copy_from_slice(bytes);
    if let Err(e) = seal_in(key, bound.as_bytes(), &mut out[1..]) {
        drop(Zeroizing::new(out));
        return Err(e);
    }
    Ok(out)
}

fn open_small(key: &Aes256Gcm, bound: &str, bytes: &[u8]) -> io::Result<Zeroizing<Vec<u8>>> {
    let Some((&VERSION, sealed)) = bytes.split_first() else { return Err(refused()) };
    let mut room = Zeroizing::new(sealed.to_vec());
    open_in(key, bound.as_bytes(), &mut room).map(|b| Zeroizing::new(b.to_vec()))
}

fn lock_with(key: &Aes256Gcm, bound: &str, bytes: &[u8]) -> io::Result<Locked> {
    seal_small(key, bound, bytes).map(|b| Locked(STANDARD.encode(b)))
}

fn unlock(key: &Aes256Gcm, bound: &str, locked: &Locked) -> io::Result<Zeroizing<Vec<u8>>> {
    open_small(key, bound, &STANDARD.decode(&locked.0).map_err(|_| refused())?)
}

fn thing(what: &str) -> String {
    format!("small: {what}")
}

/// The master key from its file; `name`: the setting that says where that is.
fn read_key(name: &str, file: &Path) -> Result<Aes256Gcm, String> {
    let text = std::fs::read_to_string(file).map(Zeroizing::new).map_err(|e| format!("{name}: {} can't be read: {e}", file.display()))?;
    let bytes = STANDARD.decode(text.trim()).map(Zeroizing::new).ok().filter(|b| b.len() == 32);
    let bytes = bytes.ok_or_else(|| format!("{name}: {} holds no key. A key is 32 random bytes written as base64 (openssl rand -base64 32)", file.display()))?;
    cipher(&bytes).map_err(|e| format!("{name}: {e}"))
}

/// The key for tests and building, in the data folder itself: made the first time.
fn dev_key(data: &Path, in_use: bool) -> Result<Aes256Gcm, String> {
    let file = data.join(DEV_KEY);
    if !file.exists() {
        if in_use {
            return Err(format!("{} is encrypted, and its key isn't there: give it with {KEY_FILE}", data.display()));
        }
        let made = || -> io::Result<()> {
            let text = Zeroizing::new(STANDARD.encode(chance::<32>()?.as_slice()));
            let mut f = File::options().write(true).create_new(true).mode(0o600).open(&file)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()
        };
        made().map_err(|e| format!("{} can't be written: {e}", file.display()))?;
        warning!("a master key was made in {}, beside what it locks: only for tests", file.display());
    }
    read_key(DEV_KEY, &file)
}

/// The people's profiles that are there: a name, and the bytes as they are kept.
fn profiles(data: &Path) -> io::Result<Vec<(String, Vec<u8>)>> {
    let dir = match std::fs::read_dir(data.join("users")) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        dir => dir?,
    };
    let mut all = Vec::new();
    for entry in dir {
        let entry = entry?;
        let id = entry.file_name().to_string_lossy().to_string();
        if !id.contains('.') {
            all.push((id, std::fs::read(entry.path())?));
        }
    }
    Ok(all)
}

impl Keys {
    /// `file`: where the master key is, `old` one that came before; `make`: make one in `data` when there is none.
    /// With another key than the data folder was locked with it fails, before anything there is changed.
    pub fn open(data: &Path, file: Option<&Path>, old: Option<&Path>, make: bool) -> Result<Keys, String> {
        let mark = data.join(MARK);
        let marks: Option<Marks> = match std::fs::read(&mark) {
            Ok(b) => Some(serde_json::from_slice(&b).map_err(|_| format!("{} is damaged: put it back from a backup", mark.display()))?),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(format!("{} can't be read: {e}", mark.display())),
        };
        let now = match file {
            Some(f) => read_key(KEY_FILE, f)?,
            None if make => dev_key(data, marks.is_some())?,
            None => return Err(format!("{KEY_FILE} is needed: a file with 32 random bytes written as base64 (openssl rand -base64 32). Keep a copy of it elsewhere: without it everything is lost")),
        };
        let old = old.map(|f| read_key(OLD_KEY_FILE, f)).transpose()?;
        let keys = Keys { now, old, mark };
        let another = || format!("{} was encrypted with another key than {KEY_FILE} holds. Give that key; or, when the change is meant, give that key as {OLD_KEY_FILE} too. Nothing was changed", data.display());
        match marks {
            Some(m) => {
                let is_now = unlock(&keys.now, MARKS, &m.key).is_ok();
                let known = |l: &Locked| keys.with_either(|k| unlock(k, MARKS, l)).is_ok();
                if !known(&m.key) {
                    return Err(another());
                }
                if m.earlier.as_ref().is_some_and(|l| !known(l)) {
                    return Err(format!("{} was being moved to a new key, and that isn't done: give the key of before as {OLD_KEY_FILE} until it is. Nothing was changed", data.display()));
                }
                // (Written before anything is sealed with the new key. Turned back half way, the two change places.)
                if !is_now {
                    keys.write_marks(true)?;
                }
            }
            None => {
                // No mark, but people: it was lost. One of the keys given has to be theirs.
                let there = profiles(data).map_err(|e| format!("{} can't be read: {e}", data.join("users").display()))?;
                if !there.is_empty() && !there.iter().any(|(id, b)| keys.unseal(&format!("user {id}"), b).is_ok()) {
                    return Err(another());
                }
                keys.write_marks(!there.is_empty())?;
            }
        }
        Ok(keys)
    }

    fn write_marks(&self, with_old: bool) -> Result<(), String> {
        let marked = |k: &Aes256Gcm| lock_with(k, MARKS, b"transfer");
        let write = || -> io::Result<()> {
            let earlier = self.old.as_ref().filter(|_| with_old).map(marked).transpose()?;
            write_whole(&self.mark, &serde_json::to_vec(&Marks { key: marked(&self.now)?, earlier }).map_err(io::Error::other)?)?;
            // (So that it is there before anything the new key seals.)
            File::open(self.mark.parent().unwrap_or(Path::new(".")))?.sync_all()
        };
        write().map_err(|e| format!("{} can't be written: {e}", self.mark.display()))
    }

    /// With the master key, or else with the one before.
    fn with_either<T>(&self, how: impl Fn(&Aes256Gcm) -> io::Result<T>) -> io::Result<T> {
        how(&self.now).or_else(|e| self.old.as_ref().map_or(Err(e), &how))
    }

    /// Something small (a note, a profile, a line of the log). `what` binds it to its place.
    pub fn seal(&self, what: &str, bytes: &[u8]) -> io::Result<Vec<u8>> {
        seal_small(&self.now, &thing(what), bytes)
    }
    /// (What can't be opened gives `InvalidData`, whatever the reason.)
    pub fn unseal(&self, what: &str, bytes: &[u8]) -> io::Result<Vec<u8>> {
        self.with_either(|k| open_small(k, &thing(what), bytes)).map(|mut b| std::mem::take(&mut *b))
    }

    fn person(&self, person: &Locked) -> io::Result<Aes256Gcm> {
        cipher(&self.with_either(|k| unlock(k, PERSONS, person))?)
    }
    pub fn new_person(&self) -> io::Result<Locked> {
        lock_with(&self.now, PERSONS, chance::<32>()?.as_slice())
    }
    pub fn new_file(&self, person: &Locked) -> io::Result<Locked> {
        lock_with(&self.person(person)?, FILES, chance::<32>()?.as_slice())
    }
    pub fn file(&self, person: &Locked, file: &Locked) -> io::Result<FileKey> {
        cipher(&unlock(&self.person(person)?, FILES, file)?).map(FileKey)
    }
    /// A file's key, locked with another person's key (or that person's new one). One that is locked with that
    /// already stays as it is: what was broken off is simply done again.
    pub fn relock(&self, from: &Locked, to: &Locked, file: &Locked) -> io::Result<Locked> {
        let to = self.person(to)?;
        if unlock(&to, FILES, file).is_ok() {
            return Ok(file.clone());
        }
        lock_with(&to, FILES, &unlock(&self.person(from)?, FILES, file)?)
    }

    /// Whether a master key of before was given: then everything is moved to the new one at the start
    /// (`move_people`, `renew` for every other small thing) and `moved` is said.
    pub fn moving(&self) -> bool {
        self.old.is_some()
    }

    /// Something small, sealed with the new master key; None when it is already.
    pub fn renew(&self, what: &str, bytes: &[u8]) -> io::Result<Option<Vec<u8>>> {
        if open_small(&self.now, &thing(what), bytes).is_ok() {
            return Ok(None);
        }
        self.seal(what, &Zeroizing::new(self.unseal(what, bytes)?)).map(Some)
    }

    /// Everyone's key and profile, moved to the new master key. (Their files' keys are locked with theirs, which
    /// stays the same: those needn't move.)
    pub fn move_people(&self, people: &People) -> io::Result<()> {
        let anew = |l: &Locked| lock_with(&self.now, PERSONS, &self.with_either(|k| unlock(k, PERSONS, l))?);
        for (id, p) in people.all() {
            let (key, old_key) = (anew(&p.key)?, p.old_key.as_ref().map(anew).transpose()?);
            // (This seals the profile itself with the new key too.)
            people.change(&id, |p| (p.key, p.old_key) = (key, old_key))?;
        }
        Ok(())
    }

    /// Nothing needs the master key of before any more. Only said when all of it was moved and kept.
    pub fn moved(&self) -> Result<(), String> {
        self.write_marks(false)?;
        info!("everything is moved to the new master key; {OLD_KEY_FILE} can be taken away");
        Ok(())
    }
}

// ───────────────────────── files ─────────────────────────

/// How long a file of `size` bytes is on the disk.
pub fn sealed_len(size: u64) -> u64 {
    size + size.div_ceil(BLOCK) * MORE
}

/// What a block is bound to: its number and its file.
fn place(name: &str, block: u64) -> Vec<u8> {
    [&block.to_be_bytes(), name.as_bytes()].concat()
}

/// How many bytes of a file have arrived in whole blocks (or all `size` of them).
pub fn have(path: &Path, size: u64) -> u64 {
    let there = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if there >= sealed_len(size) { size } else { there / (BLOCK + MORE) * BLOCK }
}

/// Fills `buf` as far as it goes: less when what comes ends or breaks off.
fn fill(from: &mut dyn Read, buf: &mut [u8]) -> usize {
    let mut got = 0;
    while got < buf.len() {
        match from.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    got
}

/// Adds up to `len` bytes at `at` (which is what `have` says) to a file that will be `size` long; `name` is its key,
/// bound to every block. Only whole blocks stay, or the file's last. Gives what `have` says afterwards.
/// (That whoever sends goes away half way is no error; that the disk can't keep it is.)
pub fn append(path: &Path, key: &FileKey, name: &str, at: u64, len: u64, size: u64, from: &mut dyn Read) -> io::Result<u64> {
    if at != have(path, size) || at.checked_add(len).is_none_or(|end| end > size) {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut to = File::options().append(true).create(true).open(path)?;
    // A block that was half written when the server stopped goes.
    to.set_len(sealed_len(at))?;
    let (mut at, mut left) = (at, len);
    let mut room = Zeroizing::new(vec![0u8; (BLOCK.min(len) + MORE) as usize]);
    while left > 0 {
        let whole = BLOCK.min(size - at);
        if left < whole {
            // (Half a block is sent again. It is still taken in, or the connection could not go on.)
            fill(from, &mut room[..left as usize]);
            break;
        }
        let room = &mut room[..(whole + MORE) as usize];
        if (fill(from, &mut room[NONCE..][..whole as usize]) as u64) < whole {
            break;
        }
        seal_in(&key.0, &place(name, at / BLOCK), room)?;
        to.write_all(room)?;
        at += whole;
        left -= whole;
    }
    Ok(at)
}

/// Reads a sealed file, from any place in it. What was changed, moved or cut off gives an error, never other bytes.
pub struct Reader {
    file: File,
    key: FileKey,
    name: String,
    size: u64,
    at: u64,
    /// The block that was opened last, as it was on the disk but with its bytes open; and which that is.
    room: Zeroizing<Vec<u8>>,
    open: Option<u64>,
}

impl Reader {
    pub fn open(path: &Path, key: FileKey, name: &str, size: u64) -> io::Result<Reader> {
        let file = File::open(path)?;
        // (The size comes from the sealed note: this is how a file without its last blocks is seen.)
        if file.metadata()?.len() != sealed_len(size) {
            return Err(refused());
        }
        Ok(Reader { file, key, name: name.to_string(), size, at: 0, room: Zeroizing::new(Vec::new()), open: None })
    }

    fn load(&mut self, block: u64) -> io::Result<()> {
        self.open = None;
        let len = BLOCK.min(self.size - block * BLOCK) + MORE;
        self.room.resize(len as usize, 0);
        self.file.read_exact_at(&mut self.room, block * (BLOCK + MORE))?;
        open_in(&self.key.0, &place(&self.name, block), &mut self.room)?;
        self.open = Some(block);
        Ok(())
    }
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let block = self.at / BLOCK;
        if self.open != Some(block) {
            self.load(block)?;
        }
        let bytes = &self.room[NONCE..self.room.len() - TAG][(self.at % BLOCK) as usize..];
        let n = bytes.len().min(buf.len());
        buf[..n].copy_from_slice(&bytes[..n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.size.checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        };
        self.at = at.ok_or(ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

#[cfg(test)]
#[path = "tests/sealed.rs"]
pub mod tests;
