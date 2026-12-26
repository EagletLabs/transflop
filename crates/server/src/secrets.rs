//! Passwords of transfers and requests: hashed with argon2, and with an end to guessing. And what a browser gets once it gave a transfer's password, for the downloads after it.

use crate::sealed::Keys;
use crate::store::{digest, lock, now};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use transflop_shared::Why;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

/// Wrong passwords for one thing by one visitor within `WHILE` seconds, and by all together; then no more until that time is
/// over. (Not few for all: or anyone could keep out who has the right one.)
const MOST_WRONG: u32 = 10;
const MOST_WRONG_ALL: u32 = 200;
const WHILE: u64 = 60;

pub struct Secrets {
    /// Of this server alone, kept sealed in its data folder.
    own: String,
    wrong: Mutex<HashMap<String, (u32, u64)>>,
}

/// (One at a time: each takes 19 MB of memory for a moment.)
static ONE: Mutex<()> = Mutex::new(());

pub fn hash(password: &str) -> Result<String, Why> {
    let _one = lock(&ONE);
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|_| Why::Failed)?;
    let salt = SaltString::encode_b64(&salt).map_err(|_| Why::Failed)?;
    Argon2::default().hash_password(password.as_bytes(), &salt).map(|h| h.to_string()).map_err(|_| Why::Failed)
}

fn fits(password: &str, hash: &str) -> bool {
    let _one = lock(&ONE);
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

impl Secrets {
    /// `again`: seal it once more (`Store::open` says why).
    pub fn open(data: &Path, keys: &Keys, again: bool) -> Result<Secrets, String> {
        let path = data.join("passes");
        let (own, new) = match std::fs::read(&path) {
            Ok(b) => (keys.unseal("passes", &b).ok().and_then(|b| String::from_utf8(b).ok()).filter(|s| s.len() >= 32).ok_or_else(|| format!("{} is damaged; remove it to have a new one made", path.display()))?, false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (crate::store::word(52), true),
            Err(e) => return Err(format!("{} can't be read: {e}", path.display())),
        };
        if new || again {
            keys.seal("passes", own.as_bytes()).and_then(|b| crate::store::write_whole(&path, &b)).map_err(|e| format!("{} can't be written: {e}", path.display()))?;
        }
        Ok(Secrets { own, wrong: Default::default() })
    }

    /// Tries a password for `what`.
    fn tried(&self, what: &str, from: &str, password: &str, right: impl FnOnce() -> bool) -> Result<(), Why> {
        if password.is_empty() {
            return Err(Why::PasswordNeeded);
        }
        let t = now();
        {
            let mut wrong = lock(&self.wrong);
            wrong.retain(|_, (_, since)| *since + WHILE > t);
            // (Counted before it is looked at, so that many at once don't get past.)
            let counts = [(what.to_string(), MOST_WRONG_ALL), (format!("{what} {from}"), MOST_WRONG)];
            if counts.iter().any(|(who, most)| wrong.get(who).is_some_and(|(n, _)| n >= most)) {
                return Err(Why::TooManyTries);
            }
            for (who, _) in counts {
                wrong.entry(who).or_insert((0, t)).0 += 1;
            }
        }
        if !right() {
            return Err(Why::WrongPassword);
        }
        let mut wrong = lock(&self.wrong);
        wrong.remove(&format!("{what} {from}"));
        if let Some((n, _)) = wrong.get_mut(what) {
            *n = n.saturating_sub(1);
        }
        Ok(())
    }

    pub fn transfer(&self, id: &str, from: &str, password: &str, hash: &str) -> Result<(), Why> {
        self.tried(id, from, password, || fits(password, hash))
    }

    /// What says that a browser gave this transfer's password.
    pub fn pass(&self, id: &str, hash: &str) -> String {
        digest(&format!("{}|{id}|{hash}", self.own))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guessing_ends() {
        let s = crate::store::tests::Scratch::new();
        let keys = Keys::open(&s.0, None, None, true).unwrap();
        let secrets = Secrets::open(&s.0, &keys, false).unwrap();
        let h = hash("right").unwrap();
        assert!(h.starts_with("$argon2id$") && !h.contains("right"));
        assert_eq!(secrets.transfer("a", "1.2.3.4", "", &h), Err(Why::PasswordNeeded));
        for _ in 0..MOST_WRONG - 1 {
            assert_eq!(secrets.transfer("a", "1.2.3.4", "wrong", &h), Err(Why::WrongPassword));
        }
        assert_eq!(secrets.transfer("a", "1.2.3.4", "right", &h), Ok(()), "the count begins again");
        for _ in 0..MOST_WRONG {
            assert_eq!(secrets.transfer("a", "1.2.3.4", "wrong", &h), Err(Why::WrongPassword));
        }
        assert_eq!(secrets.transfer("a", "1.2.3.4", "right", &h), Err(Why::TooManyTries));
        assert_eq!(secrets.transfer("b", "1.2.3.4", "right", &h), Ok(()), "another transfer");
        assert_eq!(secrets.transfer("a", "5.6.7.8", "right", &h), Ok(()), "another visitor");
        let again = Secrets::open(&s.0, &keys, true).unwrap();
        assert_eq!(again.pass("a", &h), secrets.pass("a", &h), "holds after a restart");
        assert_ne!(again.pass("a", &h), again.pass("b", &h));
    }
}
