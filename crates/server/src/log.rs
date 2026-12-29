//! Who did what. A file per month, `<data>/log/2026-12`, with a line per event: its number, a space, and the event
//! itself, sealed and written as base64. The number counts up and is what the line is sealed to, so a line can't be put
//! in another's place. A line that can't be read is passed over: a log with a hole in it is better than none.

use crate::sealed::Keys;
use crate::store::{lock, now, write_whole};
use base64::{engine::general_purpose::STANDARD, Engine};
use transflop_shared::api::{Actions, Activity, Did, Event};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Bytes of a month after which what people do who aren't signed in is no longer noted.
const MOST_ANONYMOUS: u64 = 64 << 20;

pub struct Log {
    pub dir: PathBuf,
    pub keys: Arc<Keys>,
    /// The number of the next event. Held while a file is written.
    next: Mutex<u64>,
    counts: Mutex<Counts>,
}

#[derive(Default)]
struct Counts {
    through: u64,
    hours: BTreeMap<u64, Actions>,
}

/// "2026-12", in UTC: files in the order of their names are in the order of time.
fn month(at: u64) -> String {
    let d = crate::download::zip_date(at);
    format!("{:04}-{:02}", d.year(), d.month())
}

fn is_month(name: &str) -> bool {
    name.len() == 7 && name.bytes().enumerate().all(|(n, b)| if n == 4 { b == b'-' } else { b.is_ascii_digit() })
}

fn number_of(line: &str) -> Option<(u64, &str)> {
    let (number, sealed) = line.split_once(' ')?;
    Some((number.parse().ok()?, sealed))
}

/// (Bytes that are no letters are damage: only their own lines can't be read then.)
fn text_of(file: &Path) -> std::io::Result<String> {
    std::fs::read(file).map(|b| String::from_utf8_lossy(&b).into_owned())
}

fn place(number: u64) -> String {
    format!("log {number}")
}

fn line(number: u64, sealed: &[u8]) -> String {
    format!("{number} {}\n", STANDARD.encode(sealed))
}

/// The first line with a number that begins at `at` or later: that number, and where it begins.
fn numbered(file: &mut BufReader<File>, at: u64) -> std::io::Result<Option<(u64, u64)>> {
    let mut line = Vec::new();
    let mut begins = at.saturating_sub(1);
    file.seek(SeekFrom::Start(begins))?;
    if at > 0 {
        begins += file.read_until(b'\n', &mut line)? as u64;
    }
    loop {
        line.clear();
        let long = file.read_until(b'\n', &mut line)? as u64;
        if long == 0 {
            return Ok(None);
        }
        if let Some((number, _)) = number_of(&String::from_utf8_lossy(&line)) {
            return Ok(Some((number, begins)));
        }
        begins += long;
    }
}

impl Log {
    /// With a new master key every line is sealed again. One that can't be stops the start, or the key of before would
    /// be said to be no longer needed.
    pub fn open(data: &Path, keys: Arc<Keys>) -> Result<Log, String> {
        let dir = data.join("log");
        let failed = |e: std::io::Error| format!("the log in {} can't be opened: {e}", dir.display());
        std::fs::create_dir_all(&dir).map_err(failed)?;
        let log = Log { dir: dir.clone(), keys, next: Mutex::new(1), counts: Mutex::default() };
        let files = log.files().map_err(failed)?;
        // (What the server was writing when it stopped has no end: it goes, or the next line would be stuck to it.)
        if let Some(newest) = files.last() {
            let bytes = std::fs::read(newest).map_err(failed)?;
            let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |n| n + 1);
            if whole < bytes.len() {
                File::options().write(true).open(newest).and_then(|f| f.set_len(whole as u64)).map_err(failed)?;
            }
        }
        if log.keys.moving() {
            for file in &files {
                log.renew(file).map_err(|e| format!("{} can't be moved to the new master key: {e}. Put it back from a backup, or take it away", file.display()))?;
            }
        }
        for file in files.iter().rev() {
            let text = text_of(file).unwrap_or_default();
            if let Some(last) = text.lines().filter_map(number_of).map(|(n, _)| n).max() {
                *lock(&log.next) = last.saturating_add(1);
                break;
            }
        }
        Ok(log)
    }

    /// The months there are, oldest first.
    fn files(&self) -> std::io::Result<Vec<PathBuf>> {
        let mut all = Vec::new();
        for entry in std::fs::read_dir(&self.dir)? {
            let entry = entry?;
            if entry.file_name().to_str().is_some_and(is_month) {
                all.push(entry.path());
            }
        }
        all.sort();
        Ok(all)
    }

    fn renew(&self, file: &Path) -> std::io::Result<()> {
        let damaged = || std::io::Error::new(ErrorKind::InvalidData, "a line in it is damaged");
        let text = text_of(file)?;
        let (mut out, mut changed) = (String::new(), false);
        for l in text.lines() {
            let (number, sealed) = number_of(l).ok_or_else(damaged)?;
            match self.keys.renew(&place(number), &STANDARD.decode(sealed).map_err(|_| damaged())?)? {
                Some(anew) => {
                    out += &line(number, &anew);
                    changed = true;
                }
                None => {
                    out += l;
                    out.push('\n');
                }
            }
        }
        if changed { write_whole(file, out.as_bytes()) } else { Ok(()) }
    }

    fn event(&self, line: &str) -> Option<Event> {
        let (number, sealed) = number_of(line)?;
        let bytes = self.keys.unseal(&place(number), &STANDARD.decode(sealed).ok()?).ok()?;
        serde_json::from_slice::<Event>(&bytes).ok().filter(|e| e.number == number)
    }

    /// `who`: a name, or empty for someone who isn't signed in. `what`: a title, never contents, passwords or links.
    pub fn add(&self, who: &str, did: Did, what: &str) {
        self.add_at(now(), who, did, what);
    }

    pub(crate) fn add_at(&self, at: u64, who: &str, did: Did, what: &str) {
        // (What someone did is done, whether it can be noted or not.)
        if let Err(e) = self.write(at, who, did, what) {
            error!("the log couldn't be written: {}", e.kind());
        }
    }

    fn write(&self, at: u64, who: &str, did: Did, what: &str) -> std::io::Result<()> {
        let mut next = lock(&self.next);
        let event = Event { number: *next, at, who: who.into(), did, what: what.into() };
        let sealed = self.keys.seal(&place(*next), &serde_json::to_vec(&event).map_err(std::io::Error::other)?)?;
        // (After a clock that was set back, still in the newest file: the numbers go up from file to file.)
        let newest = self.files()?.pop().and_then(|f| f.file_name()?.to_str().map(String::from));
        let name = newest.into_iter().chain([month(at)]).max().unwrap_or_default();
        let mut file = File::options().create(true).append(true).open(self.dir.join(name))?;
        let before = file.metadata()?.len();
        // (Whoever has a link can download as often as they like, without a name: that doesn't fill the disk.)
        if who.is_empty() && before > MOST_ANONYMOUS {
            return Ok(());
        }
        // (Not forced to the disk each time: a power cut may cost the last few lines, a busy day shouldn't cost speed.)
        if let Err(e) = file.write_all(line(*next, &sealed).as_bytes()) {
            let _ = file.set_len(before);
            return Err(e);
        }
        *next += 1;
        Ok(())
    }

    /// Newest first, at most so many; `before`: only what came before that event.
    pub fn read(&self, before: Option<u64>, most: u32) -> Vec<Event> {
        let mut out = Vec::new();
        for file in self.files().unwrap_or_default().iter().rev() {
            // (Gone since it was listed: it had its time.)
            let text = text_of(file).unwrap_or_default();
            for l in text.lines().rev() {
                if out.len() >= most as usize {
                    return out;
                }
                if number_of(l).is_some_and(|(n, _)| before.is_none_or(|b| n < b)) {
                    out.extend(self.event(l));
                }
            }
        }
        out
    }

    /// The number of the newest event. 0: there is none.
    pub fn last(&self) -> u64 {
        *lock(&self.next) - 1
    }

    /// Oldest first, at most so many of what came after that event; and the number of the last that was looked at, also
    /// when it can't be read. (Found by halving, not by reading all that came before: it is asked every second.)
    pub fn after(&self, after: u64, most: usize) -> std::io::Result<(Vec<Event>, u64)> {
        if most == 0 { return Ok((Vec::new(), after)) }
        let mut out = Vec::new();
        let last = self.visit(after, "", |event| {
            out.push(event);
            out.len() < most
        })?;
        Ok((out, last))
    }

    /// Stream complete lines, skipping old months and already counted events. Stop when take returns false.
    fn visit(&self, after: u64, since: &str, mut take: impl FnMut(Event) -> bool) -> std::io::Result<u64> {
        let mut last = after;
        for file in self.files()? {
            if file.file_name().and_then(|n| n.to_str()).is_some_and(|n| n < since) {
                continue;
            }
            let mut file = match File::open(file) {
                Ok(f) => BufReader::new(f),
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let (mut low, mut high) = (0, file.get_ref().metadata()?.len());
            while low < high {
                let middle = low + (high - low) / 2;
                match numbered(&mut file, middle)? {
                    Some((number, begins)) if number <= after => low = begins + 1,
                    _ => high = middle,
                }
            }
            let Some((_, begins)) = numbered(&mut file, low)? else { continue };
            file.seek(SeekFrom::Start(begins))?;
            let mut line = Vec::new();
            loop {
                line.clear();
                file.read_until(b'\n', &mut line)?;
                // (Without an end it is still being written.)
                if line.pop() != Some(b'\n') {
                    break;
                }
                let line = String::from_utf8_lossy(&line);
                if let Some((number, _)) = number_of(&line) {
                    last = last.max(number);
                    if self.event(&line).is_some_and(|e| !take(e)) {
                        return Ok(last);
                    }
                }
            }
        }
        Ok(last)
    }

    /// Build the window once, then only read new lines. Never hold the writer lock during a scan.
    pub fn activity(&self, at: u64, retention: u64) -> std::io::Result<Activity> {
        const HOUR: u64 = 3600;
        let days = retention.min(30);
        let start = (at / HOUR + 1).saturating_sub(days * 24) * HOUR;
        let mut counts = lock(&self.counts);
        counts.hours.retain(|hour, _| *hour >= start);
        let latest = self.last();
        if counts.through < latest {
            // Commit the counts and cursor together so a failed scan can be retried.
            let mut hours = counts.hours.clone();
            let through = self.visit(counts.through, &month(start), |e| {
                if e.at >= start {
                    let hour = e.at / HOUR * HOUR;
                    match e.did {
                        Did::SignedIn => hours.entry(hour).or_default().sign_ins += 1,
                        Did::Sent | Did::Asked | Did::Received => hours.entry(hour).or_default().shares += 1,
                        Did::Downloaded | Did::ReadText => hours.entry(hour).or_default().reads += 1,
                        _ => {}
                    }
                }
                e.number < latest
            })?;
            *counts = Counts { through, hours };
        }
        let hours = counts.hours.range(..=at).map(|(&at, &actions)| (at, actions)).collect();
        Ok(Activity { at, days, hours })
    }

    /// Removes what happened before this moment.
    pub fn forget(&self, before: u64) -> std::io::Result<()> {
        let _next = lock(&self.next);
        for file in self.files()? {
            let text = text_of(&file)?;
            // (They are in the order of time. One that can't be read goes with those around it.)
            let old = |l: &&str| self.event(l).is_none_or(|e| e.at < before);
            let past = text.lines().take_while(old).map(|l| l.len() + 1).sum::<usize>().min(text.len());
            if past == text.len() {
                // (One of which nothing can be read stays until its month is over that time.)
                if file.file_name().and_then(|n| n.to_str()).is_some_and(|n| n > month(before).as_str()) {
                    break;
                }
                std::fs::remove_file(&file)?;
                continue;
            }
            if past > 0 {
                write_whole(&file, &text.as_bytes()[past..])?;
            }
            break;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::Scratch;

    const DAY: u64 = 24 * 3600;
    /// 1 December 2026.
    const DECEMBER: u64 = 1_796_083_200;

    fn open(s: &Scratch) -> Log {
        Log::open(&s.0, Arc::new(Keys::open(&s.0, None, None, true).unwrap())).unwrap()
    }

    fn whats(all: &[Event]) -> Vec<&str> {
        all.iter().map(|e| e.what.as_str()).collect()
    }

    #[test]
    fn a_file_per_month_read_backwards() {
        let s = Scratch::new();
        let log = open(&s);
        assert!(log.read(None, 10).is_empty());
        for (at, what) in [(DECEMBER - DAY, "a"), (DECEMBER - 1, "b"), (DECEMBER, "c"), (DECEMBER + DAY, "d")] {
            log.add_at(at, "Sam", Did::Sent, what);
        }
        let names: Vec<_> = log.files().unwrap().iter().map(|f| f.file_name().unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(names, ["2026-11", "2026-12"]);
        // Goes on after a restart, page by page, over the edge of a month.
        let log = open(&s);
        log.add_at(DECEMBER - 5 * DAY, "", Did::Downloaded, "e");
        let first = log.read(None, 2);
        assert_eq!((whats(&first), first[0].number, first[0].who.as_str()), (vec!["e", "d"], 5, ""));
        let rest = log.read(Some(first[1].number), 10);
        assert_eq!(whats(&rest), ["c", "b", "a"]);
        assert!(rest[0].did == Did::Sent && rest[0].at == DECEMBER && rest[0].who == "Sam");
        // And forwards, from any place in it.
        for after in 0..=5 {
            for most in 1..=6 {
                let (some, last) = log.after(after, most).unwrap();
                let numbers: Vec<u64> = (after + 1..=5).take(most).collect();
                assert_eq!((some.iter().map(|e| e.number).collect::<Vec<_>>(), last), (numbers.clone(), numbers.last().copied().unwrap_or(after)));
            }
        }
        assert!(log.last() == 5 && log.read(Some(1), 10).is_empty() && log.read(None, 0).is_empty());
        // Nothing of it can be read on the disk.
        assert!(!std::fs::read_to_string(log.dir.join("2026-12")).unwrap().contains("Sam"));
    }

    #[test]
    fn activity_follows_the_log_across_months_and_refreshes() {
        let s = Scratch::new();
        let log = open(&s);
        log.add_at(DECEMBER - 31 * DAY, "Sam", Did::SignedIn, "");
        log.add_at(DECEMBER - DAY, "Sam", Did::SignedIn, "");
        for did in [Did::Sent, Did::Received, Did::Asked, Did::Changed, Did::Mailed] {
            log.add_at(DECEMBER, "Sam", did, "private");
        }
        let first = log.activity(DECEMBER, 184).unwrap();
        assert_eq!(first.days, 30);
        assert_eq!(first.hours.len(), 2);
        assert_eq!(first.hours[0].1.sign_ins, 1);
        assert_eq!(first.hours[1].1, Actions { shares: 3, ..Default::default() });
        log.add_at(DECEMBER + 1, "", Did::Downloaded, "private");
        log.add_at(DECEMBER + 2, "Sam", Did::ReadText, "private");
        for _ in 0..2 {
            let again = log.activity(DECEMBER + 10, 30).unwrap();
            assert_eq!(again.hours[1].1, Actions { shares: 3, reads: 2, sign_ins: 0 });
            assert_eq!(again.hours, open(&s).activity(DECEMBER + 10, 30).unwrap().hours);
            assert!(!serde_json::to_string(&again).unwrap().contains("private"));
        }
        assert_eq!(log.activity(DECEMBER + 29 * DAY, 30).unwrap().hours.len(), 1);
        assert!(log.activity(DECEMBER + 30 * DAY, 30).unwrap().hours.is_empty());
    }

    #[test]
    fn what_is_too_old_goes() {
        let s = Scratch::new();
        let log = open(&s);
        for n in 0..40 {
            log.add_at(DECEMBER - 35 * DAY + n * DAY, "Sam", Did::Sent, &n.to_string());
        }
        assert_eq!(log.files().unwrap().len(), 3);
        log.forget(DECEMBER - 10 * DAY).unwrap();
        assert_eq!(log.files().unwrap().len(), 2, "October is gone, November got shorter");
        let left = log.read(None, 100);
        assert_eq!((left.len(), left.last().unwrap().what.as_str()), (15, "25"));
        log.forget(DECEMBER + 100 * DAY).unwrap();
        assert!(log.read(None, 100).is_empty() && log.files().unwrap().is_empty());
        log.add_at(DECEMBER, "Sam", Did::Sent, "nieuw");
        assert_eq!(log.read(None, 1)[0].number, 41, "a number is never given twice while the server runs");
    }

    #[test]
    fn a_line_that_is_not_right_is_passed_over() {
        let s = Scratch::new();
        let log = open(&s);
        for what in ["a", "b", "c"] {
            log.add_at(DECEMBER, "Sam", Did::Sent, what);
        }
        let file = log.dir.join("2026-12");
        let text = std::fs::read_to_string(&file).unwrap();
        // The second in the first's place; and a last line that was only half written when the server stopped.
        let lines: Vec<&str> = text.lines().collect();
        let moved = format!("1 {}\n{}\n{}\n4 AAAA", lines[1].split_once(' ').unwrap().1, lines[1], lines[2]);
        std::fs::write(&file, moved).unwrap();
        let log = open(&s);
        log.add_at(DECEMBER, "Sam", Did::Sent, "d");
        assert_eq!(whats(&log.read(None, 10)), ["d", "c", "b"]);
        let (all, last) = log.after(0, 10).unwrap();
        assert_eq!((whats(&all), last), (vec!["b", "c", "d"], 4));
        // The last can't be read: it is passed, or it would be asked for again and again.
        std::fs::write(&file, "1 AAAA\nxx\n\n2 AAAA\n3 AA").unwrap();
        assert_eq!(log.after(0, 10).map(|(all, last)| (all.len(), last)).unwrap(), (0, 2));
    }
}
