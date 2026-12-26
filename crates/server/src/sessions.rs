//! Who is signed in, by the cookie their browser has. Only in memory, and only the cookie's digest: after a restart
//! people come back in through the provider without noticing.

use crate::http::{asked, header};
use crate::store::{digest, lock, now, word};
use crate::users::{Person, Place};
use std::collections::HashMap;
use std::sync::Mutex;
use tiny_http::{Header, Request};

pub fn language(req: &Request) -> transflop_shared::lang::Lang {
    transflop_shared::lang::Lang::of(cookie(req, "lang").unwrap_or_default())
}

/// The longest someone stays signed in.
const LONGEST: u64 = 12 * 3600;
const NAME: &str = "transfer";

#[derive(Default)]
pub struct Sessions {
    /// `TRANSFER_DEV_USER`: who has no session is this person.
    pub dev: Option<Person>,
    /// Sign-ins on their way.
    pub flow: crate::oidc::Flow,
    /// People reach this server over https only (`TRANSFER_PUBLIC_URL`), whatever a proxy says or forgets to say.
    https: bool,
    all: Mutex<HashMap<String, (Person, u64)>>,
}

fn said_https(req: &Request) -> bool {
    asked(req, "X-Forwarded-Proto").is_some_and(|p| p.starts_with("https"))
}

pub fn cookie<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    asked(req, "Cookie")?.split(';').filter_map(|c| c.trim().split_once('=')).find(|(n, _)| *n == name).map(|(_, v)| v)
}

impl Sessions {
    pub fn new(dev: Option<Person>, https: bool) -> Sessions {
        Sessions { dev, https, ..Default::default() }
    }

    pub fn https(&self, req: &Request) -> bool {
        self.https || said_https(req)
    }

    fn name(&self, req: &Request, name: &str) -> String {
        // (`__Host-`: no other site under the same domain can set it. Browsers only take it over https.)
        if self.https(req) { format!("__Host-{name}") } else { name.to_string() }
    }

    /// A cookie of ours, for `seconds`; 0 takes it away.
    pub fn cookie(&self, req: &Request, name: &str, word: &str, seconds: u64) -> Header {
        // (Lax: it has to come along when the provider sends the browser back.)
        header("Set-Cookie", &format!("{}={word}; Path=/; HttpOnly; SameSite=Lax; Max-Age={seconds}{}", self.name(req, name), if self.https(req) { "; Secure" } else { "" }))
    }

    /// What the browser has in it.
    pub fn word<'a>(&self, req: &'a Request, name: &str) -> Option<&'a str> {
        cookie(req, &self.name(req, name))
    }

    /// Signs someone in, until `ends` at most. Gives the word for their cookie.
    pub fn start(&self, who: Person, ends: u64) -> String {
        let (word, t) = (word(52), now());
        let mut all = lock(&self.all);
        all.retain(|_, (_, until)| *until > t);
        all.insert(digest(&word), (who, ends.min(t + LONGEST)));
        word
    }

    pub fn set_cookie(&self, req: &Request, word: &str) -> Header {
        self.cookie(req, NAME, word, LONGEST)
    }

    pub fn clear_cookie(&self, req: &Request) -> Header {
        self.cookie(req, NAME, "", 0)
    }

    pub fn person(&self, req: &Request) -> Option<Person> {
        let found = self.word(req, NAME).and_then(|w| lock(&self.all).get(&digest(w)).filter(|(_, until)| *until > now()).map(|(p, _)| p.clone()));
        found.or_else(|| self.dev.clone())
    }

    /// Who they are in the directory, when that is known only later.
    pub fn placed(&self, req: &Request, place: &Place) {
        let Some(word) = self.word(req, NAME) else { return };
        if let Some((p, _)) = lock(&self.all).get_mut(&digest(word)) {
            p.place = place.clone();
        }
    }

    pub fn end(&self, req: &Request) {
        if let Some(w) = self.word(req, NAME) {
            lock(&self.all).remove(&digest(w));
        }
    }

    /// As if everyone came in this much earlier.
    #[cfg(test)]
    pub fn age(&self, seconds: u64) {
        lock(&self.all).values_mut().for_each(|(_, until)| *until = until.saturating_sub(seconds));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_stays_longer_than_allowed() {
        let s = Sessions::default();
        let who = Person { id: "1".into(), name: "Sam".into(), email: String::new(), login: "sam".into(), ..Default::default() };
        let until = |word: &str| lock(&s.all).get(&digest(word)).map(|(_, until)| *until);
        let t = now();
        let over = s.start(who.clone(), t);
        let long = s.start(who.clone(), t + 100 * LONGEST);
        assert!(until(&long).unwrap() <= now() + LONGEST);
        assert_eq!(until(&over), None, "gone with the next one that comes");
        let short = s.start(who, t + 60);
        assert_eq!(until(&short), Some(t + 60));
        assert!(!lock(&s.all).contains_key(&short), "the word itself isn't kept");
    }
}
