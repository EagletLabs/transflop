//! Photos that say where they were taken: finding that, and taking it out before the bytes leave.
//!
//! A place is written over where it stands, with zeros or spaces, and never cut out. So a photo stays as long as it
//! was, everything else in it is the same byte for byte, and nothing that points to a place in the file (a maker's own
//! notes, the parts of a HEIC) has to be repaired. The picture itself isn't touched.
//!
//! Looked at: JPEG (with the pictures and films some phones put behind it), HEIC and AVIF, PNG, WebP, TIFF and DNG. In
//! those: the GPS part of EXIF, and coordinates and names of places in XMP and IPTC. Of any other photo, and of one
//! that can't be understood, is said that it couldn't be looked at (`Seen::Unknown`).

use crate::net::{self, Picked, Piece};

/// A larger one isn't looked at: all of it has to be read.
const MOST: u64 = 100 << 20;

/// Bytes to write over those at a place in the file.
pub type Edit = (usize, Vec<u8>);

#[derive(Clone, Debug, PartialEq)]
pub enum Seen {
    /// It doesn't say where it was taken.
    Nothing,
    /// It does; without it when these are written over it.
    Place(Vec<Edit>),
    Unknown,
}

/// Photos of which the browser often doesn't say what they are.
const PHOTOS: [&str; 10] = ["jpg", "jpeg", "heic", "heif", "avif", "png", "webp", "tif", "tiff", "dng"];
/// As the camera's sensor had it, in a maker's own way.
const RAW: [&str; 9] = ["nef", "cr2", "cr3", "arw", "orf", "rw2", "raf", "srw", "pef"];

fn ending(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default()
}

/// Whether a file may be a photo, so it waits until it was looked at.
pub fn may_be(name: &str, kind: &str) -> bool {
    let e = ending(name);
    kind.starts_with("image/") || PHOTOS.contains(&e.as_str()) || RAW.contains(&e.as_str())
}

/// Looks at a chosen photo. None: it can't be read any more.
pub async fn look(f: &Picked) -> Option<Seen> {
    if f.size > MOST || RAW.contains(&ending(&f.name).as_str()) {
        return Some(Seen::Unknown);
    }
    net::read(&f.file, 0, f.size).await.map(seen)
}

/// The same photo without its place; of the rest nothing is read or copied.
pub fn without(f: &Picked, edits: &[Edit]) -> net::File {
    let mut pieces = Vec::new();
    let mut at = 0;
    for (from, bytes) in edits {
        pieces.push(Piece::Of(&f.file, at, *from as u64));
        pieces.push(Piece::Bytes(bytes));
        at = (from + bytes.len()) as u64;
    }
    pieces.push(Piece::Of(&f.file, at, f.size));
    net::make_file(&pieces, &f.name, &f.kind)
}

/// What a photo says, from all its bytes.
pub fn seen(bytes: Vec<u8>) -> Seen {
    let mut p = Paper { bytes, changed: Vec::new(), says: false };
    match p.all() {
        None => Seen::Unknown,
        Some(()) if p.says => Seen::Place(p.edits()),
        Some(()) => Seen::Nothing,
    }
}

/// The bytes of a photo while places are written over. Everything that reads gives None at the first thing that isn't
/// as it should be: then the photo counts as one that couldn't be looked at.
struct Paper {
    bytes: Vec<u8>,
    changed: Vec<(usize, usize)>,
    /// A place was found.
    says: bool,
}

/// Which byte of a number comes first.
#[derive(Clone, Copy, PartialEq)]
enum First {
    Small,
    Large,
}

fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |c, b| (0..8).fold(c ^ *b as u32, |c, _| if c & 1 == 1 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 }))
}

fn find(all: &[u8], what: &[u8]) -> Option<usize> {
    all.windows(what.len()).position(|w| w == what)
}

impl Paper {
    fn all(&mut self) -> Option<()> {
        let end = self.bytes.len();
        match &self.bytes[..] {
            [0xff, 0xd8, 0xff, ..] => {
                let after = self.jpeg(0)?;
                self.behind(after);
                Some(())
            }
            [0x89, b'P', b'N', b'G', 13, 10, 26, 10, ..] => self.png(),
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => self.webp(),
            [_, _, _, _, b'f', b't', b'y', b'p', ..] => {
                self.heif()?;
                self.films(0);
                Some(())
            }
            [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => self.tiff(0, end),
            // (Drawings and moving pictures: they are no photos, and have no such thing. An empty file neither.)
            [b'G', b'I', b'F', b'8', ..] | [b'B', b'M', ..] | [0, 0, 1, 0, ..] | [] => Some(()),
            all if find(&all[..end.min(4096)], b"<svg").is_some() => Some(()),
            _ => None,
        }
    }

    /// What was changed, in the order of the file, nothing twice.
    fn edits(&mut self) -> Vec<Edit> {
        self.changed.sort_unstable();
        let mut out: Vec<(usize, usize)> = Vec::new();
        for (from, to) in self.changed.drain(..) {
            match out.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                _ => out.push((from, to)),
            }
        }
        out.into_iter().map(|(from, to)| (from, self.bytes[from..to].to_vec())).collect()
    }

    fn get(&self, at: usize, count: usize) -> Option<&[u8]> {
        self.bytes.get(at..at.checked_add(count)?)
    }

    fn number(&self, at: usize, count: usize, first: First) -> Option<usize> {
        let b = self.get(at, count)?.iter();
        let add = |n: usize, b: &u8| n << 8 | *b as usize;
        Some(if first == First::Large { b.fold(0, add) } else { b.rev().fold(0, add) })
    }

    fn put(&mut self, at: usize, new: &[u8]) -> Option<()> {
        let to = at.checked_add(new.len())?;
        self.bytes.get_mut(at..to)?.copy_from_slice(new);
        self.changed.push((at, to));
        Some(())
    }

    fn blank(&mut self, from: usize, to: usize, with: u8) -> Option<()> {
        self.put(from, &vec![with; to.checked_sub(from)?])
    }

    // ---- The kinds of files

    /// Gives where it ends.
    fn jpeg(&mut self, start: usize) -> Option<usize> {
        use First::Large;
        let mut at = start + 2;
        loop {
            if self.number(at, 1, Large)? != 0xff {
                return None;
            }
            let kind = self.number(at + 1, 1, Large)?;
            match kind {
                0xff => {
                    at += 1;
                    continue;
                }
                0xd9 => return Some(at + 2),
                0x01 | 0xd0..=0xd7 => {
                    at += 2;
                    continue;
                }
                _ => {}
            }
            let (from, to) = (at + 4, at + 2 + self.number(at + 2, 2, Large)?);
            let part = self.bytes.get(from..to)?;
            const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
            const MORE_XMP: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
            match kind {
                0xe1 if part.starts_with(b"Exif\0") => self.tiff(from + 6, to)?,
                0xe1 if part.starts_with(XMP) => self.xmp(from + XMP.len(), to)?,
                0xe1 if part.starts_with(MORE_XMP) => self.xmp(from + MORE_XMP.len() + 40, to)?,
                0xed if part.starts_with(b"Photoshop 3.0\0") => self.photoshop(from + 14, to)?,
                _ => {}
            }
            at = to;
            if kind == 0xda {
                // (The picture itself. In it 0xff is always followed by 0, or by a mark to start again from.)
                let picture = &self.bytes[at..];
                match picture.windows(2).position(|w| w[0] == 0xff && !matches!(w[1], 0 | 0xd0..=0xd7 | 0xff)) {
                    Some(n) => at += n,
                    // (Broken off: there is nothing after it.)
                    None => return Some(self.bytes.len()),
                }
            }
        }
    }

    /// Behind a JPEG some phones put a smaller one, or the film around the photo: those can say it once more. (What can't
    /// be understood there isn't one of those.)
    fn behind(&mut self, mut at: usize) {
        self.films(at);
        while let Some(n) = self.bytes.get(at..).and_then(|rest| find(rest, &[0xff, 0xd8, 0xff])) {
            at += n;
            at = self.jpeg(at).unwrap_or(at + 3);
        }
    }

    /// The place in a film: a box named "©xyz" with "+52.0901+005.1214/" in it, or one named "loci".
    fn films(&mut self, from: usize) {
        for name in [b"\xa9xyz", b"loci"] {
            let mut at = from;
            while let Some(n) = self.bytes.get(at..).and_then(|rest| find(rest, name)) {
                at += n + 4;
                let Some(size) = at.checked_sub(8).and_then(|start| self.number(start, 4, First::Large)).filter(|s| (12..1000).contains(s)) else { continue };
                let Some(inside) = self.get(at, size - 8) else { continue };
                if name == b"loci" || inside.iter().any(|b| matches!(b, b'+' | b'-')) {
                    self.says = true;
                    // (From now on it is a box with nothing in it.)
                    let _ = self.put(at - 4, b"free");
                    let _ = self.blank(at, at + size - 8, 0);
                }
            }
        }
    }

    fn png(&mut self) -> Option<()> {
        let mut at = 8;
        while at < self.bytes.len() {
            let size = self.number(at, 4, First::Large)?;
            let (from, to) = (at + 8, (at + 8).checked_add(size)?);
            let part = self.bytes.get(from..to)?;
            let changed = self.changed.len();
            match self.get(at + 4, 4)? {
                b"IEND" => break,
                b"eXIf" => self.tiff(from, to)?,
                b"iTXt" if part.starts_with(b"XML:com.adobe.xmp\0") => {
                    // (Packed, a mark, and then two words that end with a 0.)
                    if part.get(18) != Some(&0) {
                        return None;
                    }
                    let mut words = part.get(20..)?.iter().enumerate().filter(|(_, b)| **b == 0).map(|(n, _)| n);
                    let text = words.nth(1)? + 21;
                    self.xmp(from + text, to)?;
                }
                // (Written by some programs: packed, in letters.)
                b"zTXt" | b"tEXt" | b"iTXt" if part.starts_with(b"Raw profile type ") => return None,
                _ => {}
            }
            if self.changed.len() > changed {
                let sum = crc(&self.bytes[at + 4..to]);
                self.put(to, &sum.to_be_bytes())?;
            }
            at = to + 4;
        }
        Some(())
    }

    fn webp(&mut self) -> Option<()> {
        let mut at = 12;
        while at + 8 <= self.bytes.len() {
            let size = self.number(at + 4, 4, First::Small)?;
            let (from, to) = (at + 8, (at + 8).checked_add(size)?);
            let part = self.bytes.get(from..to)?;
            match self.get(at, 4)? {
                b"EXIF" => self.tiff(if part.starts_with(b"Exif\0\0") { from + 6 } else { from }, to)?,
                b"XMP " => self.xmp(from, to)?,
                _ => {}
            }
            at = to + size % 2;
        }
        Some(())
    }

    /// The boxes between two places: name, and where what is in it begins and ends.
    fn boxes(&self, mut at: usize, end: usize) -> Option<Vec<([u8; 4], usize, usize)>> {
        let mut out = Vec::new();
        while at < end {
            let name: [u8; 4] = self.get(at + 4, 4)?.try_into().ok()?;
            let (head, size) = match self.number(at, 4, First::Large)? {
                0 => (8, end - at),
                1 => (16, self.number(at + 8, 8, First::Large)?),
                n => (8, n),
            };
            let to = at.checked_add(size).filter(|to| *to <= end && size >= head)?;
            out.push((name, at + head, to));
            at = to;
        }
        Some(out)
    }

    /// HEIC and AVIF: a list of items, of which one can be EXIF and one XMP, and a list of where each is.
    fn heif(&mut self) -> Option<()> {
        use First::Large;
        let part = |all: &[([u8; 4], usize, usize)], name: &[u8; 4]| all.iter().find(|b| b.0 == *name).map(|b| (b.1, b.2));
        let (from, to) = part(&self.boxes(0, self.bytes.len())?, b"meta")?;
        let inside = self.boxes(from + 4, to)?;
        let (from, to) = part(&inside, b"iinf")?;
        let count = if self.number(from, 1, Large)? == 0 { 2 } else { 4 };
        let (mut exif, mut xmp) = (Vec::new(), Vec::new());
        for (_, at, end) in self.boxes(from + 4 + count, to)? {
            let wide = match self.number(at, 1, Large)? {
                2 => 2,
                3 => 4,
                _ => continue,
            };
            let id = self.number(at + 4, wide, Large)?;
            let kind = at + 4 + wide + 2;
            match self.get(kind, 4)? {
                b"Exif" => exif.push(id),
                b"mime" if find(self.bytes.get(kind + 4..end)?, b"rdf+xml").is_some() => xmp.push(id),
                _ => {}
            }
        }
        if exif.is_empty() && xmp.is_empty() {
            return Some(());
        }
        let (from, _) = part(&inside, b"iloc")?;
        let version = self.number(from, 1, Large)?;
        let sizes = self.number(from + 4, 2, Large)?;
        let [offset, length, base, index] = [12, 8, 4, 0].map(|n| sizes >> n & 15);
        let wide = if version < 2 { 2 } else { 4 };
        let items = self.number(from + 6, wide, Large)?;
        let mut at = from + 6 + wide;
        let mut next = |p: &Paper, count: usize| {
            at += count;
            p.number(at - count, count, Large)
        };
        for _ in 0..items {
            let id = next(self, wide)?;
            let how = if version > 0 { next(self, 2)? & 15 } else { 0 };
            let elsewhere = next(self, 2)?;
            let start = next(self, base)?;
            let parts = next(self, 2)?;
            let mut place = None;
            for _ in 0..parts {
                if version > 0 {
                    next(self, index)?;
                }
                place = Some((next(self, offset)?, next(self, length)?));
            }
            let is_exif = exif.contains(&id);
            if !is_exif && !xmp.contains(&id) {
                continue;
            }
            let inside_of = match how {
                0 => 0,
                1 => part(&inside, b"idat")?.0,
                _ => return None,
            };
            // (In pieces, or in another file: nobody does that with these.)
            let (more, size) = place.filter(|(_, size)| parts == 1 && elsewhere == 0 && *size > 4)?;
            let from = inside_of.checked_add(start)?.checked_add(more)?;
            let to = from.checked_add(size)?;
            if is_exif {
                let skip = self.number(from, 4, Large)?;
                self.tiff(from + 4 + skip, to)?;
            } else {
                self.xmp(from, to)?;
            }
        }
        Some(())
    }

    // ---- What says it

    /// EXIF is a small TIFF; `base` is where that begins, and what it points to is counted from there.
    fn tiff(&mut self, base: usize, end: usize) -> Option<()> {
        if end > self.bytes.len() {
            return None;
        }
        let first = match self.get(base, 2)? {
            b"II" => First::Small,
            b"MM" => First::Large,
            _ => return None,
        };
        if self.number(base + 2, 2, first)? != 42 {
            return None;
        }
        let mut next = self.number(base + 4, 4, first)?;
        // (A TIFF can have many pages; more than these can only be a circle.)
        for _ in 0..1000 {
            if next == 0 {
                return Some(());
            }
            let list = base + next;
            let count = self.number(list, 2, first)?;
            let mut n = 0;
            while n < count {
                let entry = list + 2 + 12 * n;
                if entry + 12 > end {
                    return None;
                }
                let (from, size) = self.value(base, entry, first)?;
                match self.number(entry, 2, first)? {
                    0x8825 => {
                        self.gps(base + self.number(entry + 8, 4, first)?, base, end, first)?;
                        return self.strike(list, count, n, first).and_then(|_| self.tiff(base, end));
                    }
                    700 => self.xmp(from, from + size)?,
                    33723 => self.iptc(from, from + size)?,
                    _ => {}
                }
                n += 1;
            }
            next = self.number(list + 2 + 12 * count, 4, first)?;
        }
        None
    }

    /// Where the value of an entry is, and how many bytes it has.
    fn value(&self, base: usize, entry: usize, first: First) -> Option<(usize, usize)> {
        let one = match self.number(entry + 2, 2, first)? {
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 => 8,
            _ => 1,
        };
        let size = self.number(entry + 4, 4, first)?.checked_mul(one)?;
        Some((if size <= 4 { entry + 8 } else { base + self.number(entry + 8, 4, first)? }, size))
    }

    /// Takes one entry out of a list: those after it move up, and so does where the next list is.
    fn strike(&mut self, list: usize, count: usize, n: usize, first: First) -> Option<()> {
        let (at, end) = (list + 2 + 12 * n, list + 2 + 12 * count + 4);
        let mut rest = self.bytes.get(at + 12..end)?.to_vec();
        rest.extend([0; 12]);
        self.put(at, &rest)?;
        let count = (count - 1) as u16;
        self.put(list, &if first == First::Large { count.to_be_bytes() } else { count.to_le_bytes() })
    }

    /// The list with coordinates, and all it points to. (A camera that didn't know where it was has one too, with
    /// only its version in it, or zeros.)
    fn gps(&mut self, list: usize, base: usize, end: usize, first: First) -> Option<()> {
        let count = self.number(list, 2, first)?;
        let last = list + 2 + 12 * count;
        if last > end {
            return None;
        }
        let mut wipe = vec![(list, (last + 4).min(end))];
        for n in 0..count {
            let entry = list + 2 + 12 * n;
            let (from, size) = self.value(base, entry, first)?;
            let value = self.get(from, size).filter(|_| from + size <= end)?;
            // (Latitude and longitude of where it was taken, and of where it was going; the name of the area.)
            if matches!(self.number(entry, 2, first)?, 2 | 4 | 20 | 22) {
                // (Each is three numbers over another: of a zero only what is under it isn't 0.)
                self.says |= value.chunks(8).any(|c| c.iter().take(4).any(|b| *b != 0));
            } else if self.number(entry, 2, first)? == 28 {
                self.says |= value.iter().skip(8).any(|b| b.is_ascii_alphanumeric());
            }
            if size > 4 {
                wipe.push((from, from + size));
            }
        }
        wipe.into_iter().try_for_each(|(from, to)| self.blank(from, to, 0))
    }

    /// XMP: properties as attributes (`exif:GPSLatitude="52,5.4N"`) or as elements. What is about a place becomes spaces.
    fn xmp(&mut self, from: usize, to: usize) -> Option<()> {
        let text = self.bytes.get(from..to)?.to_vec();
        // (In two bytes a letter it isn't read here.)
        if text.iter().take(200).filter(|b| **b == 0).count() > 20 {
            return None;
        }
        let letter = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.');
        let mut at = 0;
        while let Some(n) = text.get(at..).and_then(|t| t.iter().position(|b| *b == b':')) {
            let colon = at + n;
            at = colon + 1;
            let start = colon - text[..colon].iter().rev().take_while(|b| letter(b)).count();
            let end = at + text[at..].iter().take_while(|b| letter(b)).count();
            let Some(before) = start.checked_sub(1).map(|n| text[n]) else { continue };
            let (says, blank) = about_a_place(&text[start..colon], &text[at..end]);
            if !blank {
                continue;
            }
            let (from_here, value, till) = if before == b'<' {
                let open = end + text[end..].iter().position(|b| *b == b'>')?;
                if text[open - 1] == b'/' {
                    (start - 1, end..open, open + 1)
                } else {
                    let close = [b"</", &text[start..end], b">"].concat();
                    let n = open + 1 + find(&text[open + 1..], &close)?;
                    (start - 1, open + 1..n, n + close.len())
                }
            } else if before.is_ascii_whitespace() {
                let gap = |at: usize| at + text[at..].iter().take_while(|b| b.is_ascii_whitespace()).count();
                let is = gap(end);
                if text.get(is) != Some(&b'=') {
                    continue;
                }
                let open = gap(is + 1);
                let mark = *text.get(open).filter(|b| matches!(b, b'"' | b'\''))?;
                let n = open + 1 + text[open + 1..].iter().position(|b| *b == mark)?;
                (start, open + 1..n, n + 1)
            } else {
                continue;
            };
            self.says |= says && said(&text[value]);
            self.blank(from + from_here, from + till, b' ')?;
            at = till;
        }
        Some(())
    }

    /// The parts Photoshop puts in a JPEG; one of them is IPTC.
    fn photoshop(&mut self, mut at: usize, to: usize) -> Option<()> {
        use First::Large;
        while at + 12 <= to && self.get(at, 4)? == b"8BIM" {
            let id = self.number(at + 4, 2, Large)?;
            let name = self.number(at + 6, 1, Large)? + 1;
            let size_at = at + 6 + name + name % 2;
            let size = self.number(size_at, 4, Large)?;
            let end = (size_at + 4).checked_add(size).filter(|end| *end <= to)?;
            if id == 0x0404 {
                self.iptc(size_at + 4, end)?;
            }
            at = end + size % 2;
        }
        Some(())
    }

    fn iptc(&mut self, mut at: usize, to: usize) -> Option<()> {
        while at + 5 <= to && self.get(at, 1)? == [0x1c] {
            let (record, field) = (self.bytes[at + 1], self.bytes[at + 2]);
            let from = at + 5;
            let end = from + self.number(at + 3, 2, First::Large)?;
            let value = self.get(from, end - from).filter(|_| end <= to)?;
            // (Places a photo is about; city, part of it, province, country.)
            if record == 2 && matches!(field, 26 | 27 | 90 | 92 | 95 | 100 | 101) && value.iter().any(|b| !b.is_ascii_whitespace() && *b != 0) {
                self.says = true;
                self.blank(from, end, b' ')?;
            }
            at = end;
        }
        Some(())
    }
}

/// Whether an XMP property says where a photo was taken, and whether it goes with that.
fn about_a_place(space: &[u8], name: &[u8]) -> (bool, bool) {
    let [space, name] = [space, name].map(|b| String::from_utf8_lossy(b).to_lowercase());
    // (A drone's maker once wrote "longtitude", and still does.)
    let coordinates = ["latitude", "longitude", "longtitude"].iter().any(|n| name.contains(n));
    let named = match space.as_str() {
        "photoshop" => ["city", "state", "country"].contains(&name.as_str()),
        "iptc4xmpcore" => ["location", "countrycode"].contains(&name.as_str()),
        "iptc4xmpext" => ["locationcreated", "locationshown"].contains(&name.as_str()),
        _ => false,
    };
    (coordinates || named, coordinates || named || name.starts_with("gps"))
}

/// Whether a value says anything: words between the tags, or a number that isn't 0.
fn said(value: &[u8]) -> bool {
    let mut inside = false;
    value.iter().any(|b| {
        match b {
            b'<' => inside = true,
            b'>' => inside = false,
            _ => {}
        }
        !inside && (b.is_ascii_alphabetic() && !matches!(b, b'N' | b'E' | b'S' | b'W') || matches!(b, b'1'..=b'9') || *b >= 0x80)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made by programs that aren't ours (Pillow and macOS): 52° 5' 24.5" N, 5° 7' 12.25" E.
    macro_rules! photo {
        ($name:literal) => {
            ($name, include_bytes!(concat!("../photos/", $name)).to_vec())
        };
    }

    fn with_a_place() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            photo!("phone.jpg"),
            photo!("other-order.jpg"),
            photo!("words.jpg"),
            photo!("phone.heic"),
            photo!("phone.png"),
            photo!("words.png"),
            photo!("phone.webp"),
            photo!("phone.tif"),
        ]
    }

    fn cleaned(name: &str, bytes: &[u8]) -> Vec<u8> {
        let Seen::Place(edits) = seen(bytes.to_vec()) else { panic!("{name}: no place was found") };
        let mut out = bytes.to_vec();
        let mut before = 0;
        for (at, new) in edits {
            assert!(at >= before, "{name}: in the order of the file, nothing twice");
            before = at + new.len();
            out[at..before].copy_from_slice(&new);
        }
        out
    }

    #[test]
    fn the_place_goes_and_the_rest_stays() {
        for (name, was) in with_a_place() {
            let now = cleaned(name, &was);
            assert_eq!(now.len(), was.len(), "{name}");
            assert_eq!(seen(now.clone()), Seen::Nothing, "{name}: it is gone");
            for gone in [&b"52,5.4"[..], b"5,7.2", b"Utrecht", b"WGS-84"] {
                assert!(find(&now, gone).is_none(), "{name}: {:?} is still there", String::from_utf8_lossy(gone));
            }
            for stays in [&b"Phone 12"[..], b"Phone maker", b"maker's own words"] {
                assert_eq!(find(&was, stays), find(&now, stays), "{name}: {:?}", String::from_utf8_lossy(stays));
            }
            // What is different is only where the place was, never in the picture.
            let other: Vec<usize> = (0..was.len()).filter(|n| was[*n] != now[*n]).collect();
            assert!(other.len() < 420, "{name}: {} bytes are different", other.len());
        }
    }

    #[test]
    fn the_picture_is_the_same_byte_for_byte() {
        for name in ["phone.jpg", "words.jpg"] {
            let was = with_a_place().into_iter().find(|p| p.0 == name).unwrap().1;
            let picture = find(&was, &[0xff, 0xdb]).unwrap();
            assert!(cleaned(name, &was)[picture..] == was[picture..], "{name}");
        }
        let (_, was) = photo!("phone.png");
        let now = cleaned("phone.png", &was);
        let open = |b: &[u8]| image::load_from_memory_with_format(b, image::ImageFormat::Png).expect("still a good PNG").to_rgb8();
        assert_eq!(open(&was), open(&now));
        // (Each part has a sum over it, and those are right again.)
        let mut at = 8;
        while at < now.len() {
            let size = u32::from_be_bytes(now[at..at + 4].try_into().unwrap()) as usize;
            assert_eq!(crc(&now[at + 4..at + 8 + size]).to_be_bytes(), now[at + 8 + size..at + 12 + size]);
            at += size + 12;
        }
    }

    #[test]
    fn without_a_place_nothing_is_said() {
        let (name, bytes) = photo!("no-place.jpg");
        assert_eq!(seen(bytes), Seen::Nothing, "{name} has a GPS part with only its version in it");
        assert_eq!(seen(b"GIF89a...".to_vec()), Seen::Nothing);
        assert_eq!(seen(Vec::new()), Seen::Nothing);
    }

    /// Pictures and films behind the photo say it once more.
    #[test]
    fn what_is_behind_the_photo() {
        let (_, plain) = photo!("no-place.jpg");
        let (_, second) = photo!("phone.jpg");
        let two = [&plain[..], &second].concat();
        let picture = find(&plain, &[0xff, 0xdb]).unwrap();
        assert!(cleaned("two", &two)[picture..plain.len()] == plain[picture..], "the photo in front stays as it was");

        let mut film = b"\0\0\0\x08moov\0\0\0\x1e\xa9xyz\0\x12\x15\xc7+52.0901+005.1214/".to_vec();
        film.extend([0; 40]);
        let motion = [&plain[..], &film].concat();
        let now = cleaned("motion", &motion);
        assert!(find(&now, b"52.09").is_none() && now.len() == motion.len() && find(&now, b"moov").is_some());
    }

    #[test]
    fn iptc_in_a_jpeg() {
        let (_, plain) = photo!("no-place.jpg");
        let iptc = b"\x1c\x02\x5a\0\x07Utrecht\x1c\x02\x78\0\x05Hello";
        let mut part = b"Photoshop 3.0\x008BIM\x04\x04\0\0".to_vec();
        part.extend((iptc.len() as u32).to_be_bytes());
        part.extend(iptc);
        let mut with = vec![0xff, 0xd8, 0xff, 0xed];
        with.extend((part.len() as u16 + 2).to_be_bytes());
        with.extend(part);
        with.extend(&plain[2..]);
        let now = cleaned("iptc", &with);
        assert!(find(&now, b"Utrecht").is_none() && find(&now, b"Hello").is_some());
    }

    /// Broken or strange files are never changed, and never stop the page.
    #[test]
    fn what_cannot_be_understood_is_said_so() {
        assert_eq!(seen(b"8BPS\0\x01 a picture of Photoshop's".to_vec()), Seen::Unknown);
        for (name, whole) in with_a_place() {
            for n in 0..whole.len() {
                let _ = seen(whole[..n].to_vec());
                let mut other = whole.clone();
                other[n] = !other[n];
                let _ = seen(other);
            }
            assert!(!matches!(seen(whole[..whole.len().min(60)].to_vec()), Seen::Place(_)), "{name}");
        }
    }

    #[test]
    fn which_files_are_looked_at() {
        let all = [("a.JPG", ""), ("IMG_1.HEIC", ""), ("x", "image/png"), ("a.nef", ""), ("a.docx", ""), ("jpg", ""), ("film.mov", "video/quicktime")];
        assert_eq!(all.map(|(n, k)| may_be(n, k)), [true, true, true, true, false, false, false]);
    }
}
