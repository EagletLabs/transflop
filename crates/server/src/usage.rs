//! How much is used, day by day: measured each hour, the most of each day kept for a year. One sealed file,
//! `<data>/usage`.

use crate::http::App;
use crate::sealed::Keys;
use crate::store::{lock, now, write_whole};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;
/// Today, and a year before it.
const DAYS: usize = 366;
/// What the file is sealed to.
const PLACE: &str = "usage";

pub struct Usage {
    at: PathBuf,
    keys: Arc<Keys>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The start of a day (in UTC), and the most that was used on it.
    days: BTreeMap<u64, u64>,
    measured: u64,
}

impl Usage {
    /// With a new master key it is sealed again; when that can't be done the server doesn't start, or the key of before
    /// would be said to be no longer needed.
    pub fn open(data: &Path, keys: Arc<Keys>) -> Result<Usage, String> {
        let at = data.join("usage");
        let days = match std::fs::read(&at) {
            Err(e) if e.kind() == ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(format!("{} can't be read: {e}", at.display())),
            Ok(bytes) => {
                if keys.moving() {
                    let moved = keys.renew(PLACE, &bytes).and_then(|anew| anew.map_or(Ok(()), |b| write_whole(&at, &b)));
                    moved.map_err(|e| format!("{} can't be moved to the new master key: {e}. Put it back from a backup, or take it away", at.display()))?;
                }
                // (Only figures: no reason not to start.)
                let read = keys.unseal(PLACE, &bytes).ok().and_then(|b| serde_json::from_slice::<Vec<(u64, u64)>>(&b).ok());
                if read.is_none() {
                    warning!("{} can't be read: how much was used is kept from today on", at.display());
                }
                read.unwrap_or_default().into_iter().collect()
            }
        };
        Ok(Usage { at, keys, state: Mutex::new(State { days, measured: 0 }) })
    }

    /// Whether an hour went by, or a new day began.
    fn due(&self, now: u64) -> bool {
        let last = lock(&self.state).measured;
        now.abs_diff(last) >= HOUR || now / DAY != last / DAY
    }

    pub(crate) fn note(&self, used: u64, now: u64) -> std::io::Result<()> {
        let mut s = lock(&self.state);
        s.measured = now;
        let most = s.days.entry(now / DAY * DAY).or_insert(0);
        *most = used.max(*most);
        while s.days.len() > DAYS {
            s.days.pop_first();
        }
        let all: Vec<_> = s.days.iter().collect();
        write_whole(&self.at, &self.keys.seal(PLACE, &serde_json::to_vec(&all).map_err(std::io::Error::other)?)?)
    }

    /// The days of the last year that were measured, oldest first; today with what is used now.
    pub fn days(&self, used: u64, now: u64) -> Vec<(u64, u64)> {
        let today = now / DAY * DAY;
        let mut days = lock(&self.state).days.clone();
        let most = days.entry(today).or_insert(0);
        *most = used.max(*most);
        // (None of a clock that was wrong for a while either.)
        days.range(today.saturating_sub((DAYS as u64 - 1) * DAY)..=today).map(|(day, used)| (*day, *used)).collect()
    }
}

/// Called each minute, after what had its time is removed. Does something once an hour.
pub fn measure(app: &App) {
    measure_at(app, now());
}

pub(crate) fn measure_at(app: &App, now: u64) {
    if !app.usage.due(now) {
        return;
    }
    if let Err(e) = app.usage.note(app.store.used(), now) {
        error!("how much is used couldn't be noted: {}", e.kind());
    }
    if let Err(e) = app.log.forget(now.saturating_sub(app.settings.log_days.saturating_mul(DAY))) {
        warning!("what is too old couldn't be taken from the log: {}", e.kind());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::Scratch;

    #[test]
    fn a_year_of_days() {
        let s = Scratch::new();
        let open = || Usage::open(&s.0, Arc::new(Keys::open(&s.0, None, None, true).unwrap())).unwrap();
        let u = open();
        let first = 20_000 * DAY;
        assert_eq!(u.days(7, first + 5), [(first, 7)], "today is there before anything was measured");
        // (Not each of them by `note`: that waits for the disk every time.)
        lock(&u.state).days = (0..399).map(|day| (first + day * DAY, day)).collect();
        // The most of a day stays, also over a restart.
        let last = first + 399 * DAY;
        u.note(1000, last + 2 * HOUR).unwrap();
        u.note(5, last + 3 * HOUR).unwrap();
        let days = open().days(6, last + 4 * HOUR);
        assert_eq!((days.len(), days[0], days[365]), (366, (first + 34 * DAY, 34), (last, 1000)));
        assert!(days.windows(2).all(|d| d[0].0 + DAY == d[1].0));
        // Half a year without the server: what is older than a year isn't given any more.
        let days = open().days(6, last + 180 * DAY);
        assert_eq!((days.len(), days.last()), (187, Some(&(last + 180 * DAY, 6))));
        // Damaged, it begins again.
        std::fs::write(&u.at, "x").unwrap();
        assert_eq!(open().days(1, last), [(last, 1)]);
    }

    #[test]
    fn once_an_hour_and_on_each_new_day() {
        let s = Scratch::new();
        let u = Usage::open(&s.0, Arc::new(Keys::open(&s.0, None, None, true).unwrap())).unwrap();
        let noon = 20_000 * DAY + 12 * HOUR;
        assert!(u.due(noon));
        u.note(1, noon).unwrap();
        assert!(!u.due(noon + 60) && !u.due(noon + HOUR - 1) && u.due(noon + HOUR));
        u.note(1, noon + 12 * HOUR - 60).unwrap();
        assert!(u.due(noon + 12 * HOUR));
    }
}
