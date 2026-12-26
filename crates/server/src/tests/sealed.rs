//! Encryption: what goes in comes out, and nothing that was changed does.

use super::*;
use crate::store::tests::Scratch;
use crate::users::Person;
use std::sync::Arc;

const B: usize = BLOCK as usize;
const ON_DISK: usize = B + MORE as usize;

/// A master key as its file holds it.
pub fn new_key() -> String {
    STANDARD.encode(chance::<32>().unwrap().as_slice())
}

fn key_file(s: &Scratch, name: &str) -> PathBuf {
    let file = s.0.join(name);
    std::fs::write(&file, new_key()).unwrap();
    file
}

/// Bytes that differ from block to block.
fn some(size: usize) -> Vec<u8> {
    (0..size).map(|i| (i / 7 + i / B * 31) as u8).collect()
}

struct One {
    s: Scratch,
    keys: Keys,
    person: Locked,
    file: Locked,
    path: PathBuf,
}

impl One {
    fn new() -> One {
        let s = Scratch::new();
        let keys = Keys::open(&s.0, Some(&key_file(&s, "master")), None, false).unwrap();
        let person = keys.new_person().unwrap();
        let file = keys.new_file(&person).unwrap();
        One { path: s.0.join("file"), s, keys, person, file }
    }
    fn key(&self) -> FileKey {
        self.keys.file(&self.person, &self.file).unwrap()
    }
    fn add(&self, at: usize, len: usize, size: usize, from: &[u8]) -> io::Result<u64> {
        append(&self.path, &self.key(), "file", at as u64, len as u64, size as u64, &mut &from[..])
    }
    fn put(&self, bytes: &[u8]) {
        let _ = std::fs::remove_file(&self.path);
        assert_eq!(self.add(0, bytes.len(), bytes.len(), bytes).unwrap(), bytes.len() as u64);
    }
    fn reader(&self, size: usize) -> io::Result<Reader> {
        Reader::open(&self.path, self.key(), "file", size as u64)
    }
    fn get(&self, size: usize) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        self.reader(size)?.read_to_end(&mut out).map(|_| out)
    }
}

#[test]
fn every_size_around_a_blocks_edge() {
    let o = One::new();
    for size in [0, 1, 15, B - 1, B, B + 1, 2 * B - 1, 2 * B, 2 * B + 1, 5 * B + 77] {
        let bytes = some(size);
        o.put(&bytes);
        assert_eq!(std::fs::metadata(&o.path).unwrap().len(), sealed_len(size as u64), "{size}");
        assert_eq!(have(&o.path, size as u64), size as u64);
        assert!(o.get(size).unwrap() == bytes, "{size}");
    }
    assert_eq!((sealed_len(0), sealed_len(1), sealed_len(BLOCK), sealed_len(BLOCK + 1)), (0, 29, BLOCK + 28, BLOCK + 57));
}

#[test]
fn from_any_place_without_what_is_before_it() {
    let o = One::new();
    let bytes = some(3 * B + 100);
    o.put(&bytes);
    // The first block is damaged: whoever starts after it doesn't notice.
    let mut disk = std::fs::read(&o.path).unwrap();
    disk[50] ^= 1;
    std::fs::write(&o.path, &disk).unwrap();
    let mut r = o.reader(bytes.len()).unwrap();
    for (at, len) in [(B, 10), (2 * B - 5, 10), (3 * B, 100), (3 * B + 99, 1), (B + 1, 2 * B), (bytes.len(), 0)] {
        assert_eq!(r.seek(SeekFrom::Start(at as u64)).unwrap(), at as u64);
        let mut got = vec![0; len];
        r.read_exact(&mut got).unwrap();
        assert!(got == bytes[at..at + len], "{at}");
    }
    assert_eq!(r.seek(SeekFrom::End(-3)).unwrap(), bytes.len() as u64 - 3);
    assert_eq!(r.seek(SeekFrom::Current(-1)).unwrap(), bytes.len() as u64 - 4);
    let mut end = Vec::new();
    r.read_to_end(&mut end).unwrap();
    assert_eq!(end, bytes[bytes.len() - 4..]);
    assert!(r.seek(SeekFrom::Current(-(bytes.len() as i64) - 1)).is_err());
    r.seek(SeekFrom::Start(u64::MAX)).unwrap();
    assert_eq!(r.read(&mut [0; 9]).unwrap(), 0);
    // A block that failed is not given after all when it is asked again, nor the one before it.
    r.seek(SeekFrom::Start(0)).unwrap();
    assert!(r.read(&mut [0; 9]).is_err() && r.read(&mut [0; 9]).is_err());
}

#[test]
fn whatever_is_changed_is_refused() {
    let o = One::new();
    let size = 3 * B + 100;
    o.put(&some(size));
    let good = std::fs::read(&o.path).unwrap();
    let try_with = |what: &str, disk: Vec<u8>| {
        std::fs::write(&o.path, disk).unwrap();
        assert!(o.get(size).is_err(), "{what}");
    };
    // A bit in the nonce, the bytes, the tag, and in the last block.
    for at in [0, 11, 12, 5000, ON_DISK - 16, ON_DISK - 1, ON_DISK, good.len() - 1] {
        let mut d = good.clone();
        d[at] ^= 0x80;
        try_with("changed", d);
    }
    let block = |n: usize| &good[n * ON_DISK..((n + 1) * ON_DISK).min(good.len())];
    try_with("swapped", [block(1), block(0), block(2), block(3)].concat());
    try_with("twice the same", [block(0), block(0), block(2), block(3)].concat());
    try_with("one left out", [block(0), block(2), block(3)].concat());
    try_with("the last left out", [block(0), block(1), block(2)].concat());
    try_with("one more", [block(0), block(1), block(2), block(3), block(3)].concat());
    try_with("cut", good[..good.len() - 1].to_vec());
    try_with("longer", [&good[..], b"x"].concat());
    try_with("empty", Vec::new());
    std::fs::write(&o.path, &good).unwrap();
    assert!(o.get(size).is_ok());
    // Another size, name, or key.
    assert!(o.reader(size - 1).is_err() && o.reader(3 * B).is_err());
    let read = |key: FileKey, name: &str| Reader::open(&o.path, key, name, size as u64).unwrap().read(&mut [0; 10]);
    assert!(read(o.key(), "other").is_err() && read(o.key(), "file").is_ok());
    let other = o.keys.new_file(&o.person).unwrap();
    assert!(read(o.keys.file(&o.person, &other).unwrap(), "file").is_err());
}

#[test]
fn a_file_cut_short_under_a_reader_is_an_error() {
    let o = One::new();
    let size = 2 * B;
    o.put(&some(size));
    let mut r = o.reader(size).unwrap();
    File::options().write(true).open(&o.path).unwrap().set_len(ON_DISK as u64).unwrap();
    let mut got = Vec::new();
    assert!(r.read_to_end(&mut got).is_err());
    assert_eq!(got.len(), B);
}

#[test]
fn goes_on_after_a_cut_at_every_kind_of_place() {
    let o = One::new();
    let size = 3 * B + 100;
    let bytes = some(size);
    o.put(&bytes);
    let good = std::fs::read(&o.path).unwrap();
    for (cut, left) in [
        (0, 0),
        (1, 0),
        (12, 0),
        (13, 0),
        (B, 0),
        (ON_DISK - 16, 0),
        (ON_DISK - 1, 0),
        (ON_DISK, B),
        (ON_DISK + 1, B),
        (2 * ON_DISK - 1, B),
        (3 * ON_DISK, 3 * B),
        (3 * ON_DISK + 5, 3 * B),
        (good.len() - 1, 3 * B),
        (good.len(), size),
    ] {
        std::fs::write(&o.path, &good[..cut]).unwrap();
        assert_eq!(have(&o.path, size as u64), left as u64, "{cut}");
        assert_eq!(o.add(left, size - left, size, &bytes[left..]).unwrap(), size as u64);
        assert!(o.get(size).unwrap() == bytes, "{cut}");
    }
}

/// Gives what it has and then breaks off, a few bytes at a time.
struct Breaks<'a>(&'a [u8]);
impl Read for Breaks<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.0.is_empty() {
            return Err(ErrorKind::ConnectionReset.into());
        }
        let n = buf.len().min(1000);
        self.0.read(&mut buf[..n])
    }
}

#[test]
fn only_whole_blocks_stay_of_a_piece() {
    let o = One::new();
    let size = 3 * B + 100;
    let bytes = some(size);
    let mut at = 0;
    for (came, stays) in [(10, 0), (B + 10, B), (B - 1, B), (B, 2 * B), (B + 99, 3 * B), (99, 3 * B), (100, size)] {
        let got = append(&o.path, &o.key(), "file", at as u64, (size - at) as u64, size as u64, &mut Breaks(&bytes[at..at + came])).unwrap();
        assert_eq!((got, have(&o.path, size as u64)), (stays as u64, stays as u64), "{came}");
        at = stays;
    }
    assert!(o.get(size).unwrap() == bytes);
    // A piece that isn't whole blocks: the rest of it is taken in and dropped.
    std::fs::remove_file(&o.path).unwrap();
    let mut from = &bytes[..B + 50];
    assert_eq!(append(&o.path, &o.key(), "file", 0, (B + 50) as u64, size as u64, &mut from).unwrap(), B as u64);
    assert!(from.is_empty());
    // Not where it ended, or more than there would be: refused, and nothing is lost.
    for (at, len) in [(0, B), (2 * B, B), (B + 1, 10), (B, 2 * B + 101), (B, usize::MAX)] {
        assert!(o.add(at, len, size, &bytes).is_err(), "{at} {len}");
    }
    assert_eq!(o.add(B, 2 * B + 100, size, &bytes[B..]).unwrap(), size as u64);
    assert!(o.get(size).unwrap() == bytes);
    // Sending the same again gives other bytes on the disk: no nonce is used twice.
    let before = std::fs::read(&o.path).unwrap();
    o.put(&bytes);
    assert_ne!(before[..12], std::fs::read(&o.path).unwrap()[..12]);
}

#[test]
fn a_disk_that_cannot_keep_it_is_an_error() {
    let o = One::new();
    let r = append(&o.s.0.join("no such folder/file"), &o.key(), "file", 0, 5, 5, &mut &b"hallo"[..]);
    assert!(r.is_err());
}

#[test]
fn small_things_stay_in_their_place() {
    let o = One::new();
    for bytes in [&b""[..], b"x", &some(100_000)] {
        let sealed = o.keys.seal("note a", bytes).unwrap();
        assert_eq!(o.keys.unseal("note a", &sealed).unwrap(), bytes);
        assert_eq!(o.keys.unseal("note b", &sealed).unwrap_err().kind(), ErrorKind::InvalidData);
        for at in [0, 1, 13, sealed.len() - 1] {
            let mut d = sealed.clone();
            d[at] ^= 1;
            assert!(o.keys.unseal("note a", &d).is_err(), "{at}");
        }
        for n in [0, 1, 20, sealed.len() - 1] {
            assert!(o.keys.unseal("note a", &sealed[..n]).is_err(), "{n}");
        }
    }
    assert!(o.keys.unseal("note a", b"{\"plain\":true}").is_err());
    // A key isn't taken for a key of another kind, nor another person's for theirs.
    let other = o.keys.new_person().unwrap();
    assert!(o.keys.file(&other, &o.file).is_err() && o.keys.file(&o.file, &o.file).is_err() && o.keys.file(&o.person, &o.person).is_err());
    assert!(o.keys.file(&o.person, &Locked("not base64!".into())).is_err() && o.keys.file(&o.person, &Locked(String::new())).is_err());
    assert_eq!(format!("{other:?}"), "Locked(…)");
}

/// Everything in a folder, with its name.
fn everything(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        if e.path().is_dir() {
            all.extend(everything(&e.path()));
        } else {
            all.push((e.path(), std::fs::read(e.path()).unwrap()));
        }
    }
    all.sort();
    all
}

#[test]
fn it_starts_only_with_the_right_key() {
    let s = Scratch::new();
    let keys = Scratch::new();
    let (one, two, three) = (key_file(&keys, "1"), key_file(&keys, "2"), key_file(&keys, "3"));
    let open = |now: &PathBuf, old: Option<&PathBuf>| Keys::open(&s.0, Some(now), old.map(|p| p.as_path()), false);
    assert!(Keys::open(&s.0, None, None, false).err().unwrap().contains(KEY_FILE));
    for bad in ["", "a sentence", "c2hvcnQ=", &STANDARD.encode([1; 33])] {
        std::fs::write(keys.0.join("bad"), bad).unwrap();
        let said = open(&keys.0.join("bad"), None).err().unwrap();
        assert!(bad.is_empty() || !said.contains(bad), "a key is never said");
    }
    assert!(open(&keys.0.join("none"), None).is_err());
    assert!(everything(&s.0).is_empty(), "nothing was touched");

    let sealed = open(&one, None).unwrap().seal("x", b"hallo").unwrap();
    assert_eq!(open(&one, None).unwrap().unseal("x", &sealed).unwrap(), b"hallo");
    let before = everything(&s.0);
    assert!(open(&two, None).err().unwrap().contains(OLD_KEY_FILE));
    assert!(open(&two, Some(&three)).is_err());
    assert!(Keys::open(&s.0, None, None, true).is_err(), "none is made beside things another one locked");
    assert_eq!(before, everything(&s.0), "nothing was touched");

    // The change: from here on the old key is needed, until it is said that everything was moved.
    let k = open(&two, Some(&one)).unwrap();
    assert!(k.moving());
    assert_eq!(k.unseal("x", &sealed).unwrap(), b"hallo");
    assert!(open(&two, None).err().unwrap().contains(OLD_KEY_FILE));
    assert!(open(&one, None).is_err() && open(&three, Some(&two)).is_err());
    // Turned back half way, and forth again.
    let back = open(&one, Some(&two)).unwrap();
    assert_eq!(back.unseal("x", &k.seal("x", b"new").unwrap()).unwrap(), b"new");
    let k = open(&two, Some(&one)).unwrap();
    let new = k.renew("x", &sealed).unwrap().unwrap();
    assert!(k.renew("x", &new).unwrap().is_none(), "once is enough");
    assert!(k.renew("y", &sealed).is_err());
    k.moved().unwrap();
    let k = open(&two, None).unwrap();
    assert!(!k.moving() && k.unseal("x", &new).unwrap() == b"hallo" && k.unseal("x", &sealed).is_err());
    std::fs::write(s.0.join(MARK), "{").unwrap();
    assert!(open(&two, None).err().unwrap().contains("damaged"));
}

#[test]
fn for_tests_it_makes_a_key() {
    use std::os::unix::fs::PermissionsExt;
    let s = Scratch::new();
    let sealed = Keys::open(&s.0, None, None, true).unwrap().seal("x", b"hallo").unwrap();
    assert_eq!(std::fs::metadata(s.0.join(DEV_KEY)).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(Keys::open(&s.0, None, None, true).unwrap().unseal("x", &sealed).unwrap(), b"hallo");
}

fn person(id: &str) -> Person {
    Person { id: id.into(), name: "Jansen, Kim".into(), email: "kim@example.com".into(), login: "kim".into(), ..Default::default() }
}

#[test]
fn a_lost_mark_doesnt_let_another_key_in() {
    let s = Scratch::new();
    let keys = Scratch::new();
    let (one, two) = (key_file(&keys, "1"), key_file(&keys, "2"));
    let k = Arc::new(Keys::open(&s.0, Some(&one), None, false).unwrap());
    People::open(&s.0, k).unwrap().came(&person("a")).unwrap();
    std::fs::remove_file(s.0.join(MARK)).unwrap();
    assert!(Keys::open(&s.0, Some(&two), None, false).is_err());
    assert!(!s.0.join(MARK).exists());
    // With both, the old one stays needed.
    assert!(Keys::open(&s.0, Some(&two), Some(&one), false).is_ok());
    assert!(Keys::open(&s.0, Some(&two), None, false).is_err());
    assert!(Keys::open(&s.0, Some(&one), Some(&two), false).is_ok());
}

#[test]
fn a_file_goes_to_another_key_and_a_second_time_changes_nothing() {
    let o = One::new();
    o.put(b"hallo");
    let new = o.keys.new_person().unwrap();
    let moved = o.keys.relock(&o.person, &new, &o.file).unwrap();
    // The bytes stay as they were, and only the new key opens them.
    let mut got = String::new();
    Reader::open(&o.path, o.keys.file(&new, &moved).unwrap(), "file", 5).unwrap().read_to_string(&mut got).unwrap();
    assert_eq!(got, "hallo");
    assert!(o.keys.file(&o.person, &moved).is_err());
    // Broken off and done again: what was moved already stays.
    assert_eq!(o.keys.relock(&o.person, &new, &moved).unwrap(), moved);
    // One that neither of the two opens is an error, not a loss that nobody sees.
    let (third, fourth) = (o.keys.new_person().unwrap(), o.keys.new_person().unwrap());
    assert!(o.keys.relock(&third, &fourth, &moved).is_err());
}

#[test]
fn everyone_moves_to_a_new_master_key() {
    let s = Scratch::new();
    let (one, two) = (key_file(&s, "1"), key_file(&s, "2"));
    let keys = Arc::new(Keys::open(&s.0, Some(&one), None, false).unwrap());
    let people = People::open(&s.0, keys.clone()).unwrap();
    // Two of them, one whose own key is half replaced.
    let a = people.came(&person("a")).unwrap();
    let b = people.came(&person("b")).unwrap();
    let new = keys.new_person().unwrap();
    let b_new = people.change("b", |p| p.old_key = Some(std::mem::replace(&mut p.key, new))).unwrap();
    let files = [keys.new_file(&a.key).unwrap(), keys.new_file(&b.key).unwrap(), keys.new_file(&b_new.key).unwrap()];
    let all_open = |keys: &Keys, people: &People| {
        let (a, b) = (people.get("a").unwrap(), people.get("b").unwrap());
        assert!(keys.file(&a.key, &files[0]).is_ok() && keys.file(&b.old_key.unwrap(), &files[1]).is_ok() && keys.file(&b.key, &files[2]).is_ok());
        assert_eq!(b.key_made, b_new.key_made, "which key a note is on stays true");
    };
    let keys = Arc::new(Keys::open(&s.0, Some(&two), Some(&one), false).unwrap());
    let people = People::open(&s.0, keys.clone()).unwrap();
    all_open(&keys, &people);
    keys.move_people(&people).unwrap();
    // (Broken off and done again.)
    keys.move_people(&people).unwrap();
    keys.moved().unwrap();
    let keys = Arc::new(Keys::open(&s.0, Some(&two), None, false).unwrap());
    all_open(&keys, &People::open(&s.0, keys.clone()).unwrap());
}

#[test]
fn nothing_readable_is_on_the_disk() {
    let o = One::new();
    let words = ["Zeer Geheim Verslag", "Jansen, Kim", "kim@example.com"];
    let text = words[0].repeat(10_000);
    o.put(text.as_bytes());
    let master = std::fs::read(o.s.0.join("master")).unwrap();
    std::fs::remove_file(o.s.0.join("master")).unwrap();
    let raw = STANDARD.decode(&master).unwrap();
    std::fs::write(o.s.0.join("note"), o.keys.seal("note", text.as_bytes()).unwrap()).unwrap();
    let person = unlock(&o.keys.now, PERSONS, &o.person).unwrap().to_vec();
    let file = unlock(&cipher(&person).unwrap(), FILES, &o.file).unwrap().to_vec();
    std::fs::write(o.s.0.join("locked"), format!("{}\n{}", o.person.0, o.file.0)).unwrap();
    let data = o.s.0.clone();
    People::open(&data, Arc::new(o.keys)).unwrap().came(&super::tests::person("a")).unwrap();
    let all = everything(&data);
    assert!(all.len() >= 5);
    let mut hidden: Vec<Vec<u8>> = words.iter().map(|w| w.as_bytes().to_vec()).collect();
    for key in [&raw, &person, &file] {
        hidden.extend([key.clone(), STANDARD.encode(key).into_bytes()]);
    }
    for (path, bytes) in all {
        for h in &hidden {
            assert!(!bytes.windows(h.len()).any(|w| w == &h[..]), "{}", path.display());
        }
    }
}

/// `cargo test --release -p transflop-server how_fast -- --ignored --nocapture`
#[test]
#[ignore = "measures, checks nothing"]
fn how_fast() {
    let o = One::new();
    let bytes = some(512 << 20);
    let piece = transflop_shared::api::PIECE as usize;
    let mbs = |t: std::time::Instant| bytes.len() as f64 / 1e6 / t.elapsed().as_secs_f64();
    let mut plain = vec![0; 256 * 1024];
    for _ in 0..3 {
        let _ = std::fs::remove_file(&o.path);
        let t = std::time::Instant::now();
        for (n, p) in bytes.chunks(piece).enumerate() {
            o.add(n * piece, p.len(), bytes.len(), p).unwrap();
        }
        let up = mbs(t);
        let t = std::time::Instant::now();
        File::open(&o.path).unwrap().sync_all().unwrap();
        let synced = t.elapsed();
        let t = std::time::Instant::now();
        let mut r = o.reader(bytes.len()).unwrap();
        while r.read(&mut plain).unwrap() > 0 {}
        println!("append {up:.0} MB/s (and {synced:?} to have it on the disk), Reader {:.0} MB/s", mbs(t));
    }
}
