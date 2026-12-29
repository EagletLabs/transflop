//! Who is signed in, by the cookie their browser has. Only in memory, and only the cookie's digest: after a restart
//! people come back in through the provider without noticing.

use crate::http::{asked, header};
use crate::store::{digest, lock, now, word};
use crate::users::{Person, Place};
use std::collections::HashMap;
use std::sync::Mutex;
use tiny_http::{Header, Request};

pub fn language(req: &Request, app: &crate::http::App) -> transflop_shared::lang::Lang {
    app.settings.pinned_language.unwrap_or_else(|| transflop_shared::lang::Lang::of(cookie(req, "lang").unwrap_or_default()))
}

/// The longest someone stays signed in.
pub(crate) const LONGEST: u64 = 12 * 3600;
const NAME: &str = "transfer";

#[derive(Clone)]
struct Session {
    who: Person,
    until: u64,
    shared: Option<crate::oidc::shared::Binding>,
}

#[derive(Default)]
pub struct Sessions {
    /// `TRANSFER_DEV_USER`: who has no session is this person.
    pub dev: Option<Person>,
    /// Sign-ins on their way.
    pub flow: crate::oidc::Flow,
    /// People reach this server over https only (`TRANSFER_PUBLIC_URL`), whatever a proxy says or forgets to say.
    https: bool,
    all: Mutex<HashMap<String, Session>>,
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
    #[cfg(test)]
    pub fn start(&self, who: Person, ends: u64) -> String {
        self.start_bound(who, ends, None)
    }

    pub fn start_bound(&self, who: Person, ends: u64, shared: Option<crate::oidc::shared::Binding>) -> String {
        let (word, t) = (word(52), now());
        let mut all = lock(&self.all);
        all.retain(|_, s| s.until > t);
        all.insert(digest(&word), Session { who, until: ends.min(t + LONGEST), shared });
        word
    }

    pub fn set_cookie(&self, req: &Request, word: &str) -> Header {
        self.cookie(req, NAME, word, LONGEST)
    }

    pub fn clear_cookie(&self, req: &Request) -> Header {
        self.cookie(req, NAME, "", 0)
    }

    pub fn person(&self, req: &Request) -> Option<Person> {
        let found = self.word(req, NAME).and_then(|word| {
            let session = lock(&self.all).get(&digest(word)).cloned()?;
            (session.until > now() && session.shared.as_ref().is_none_or(|b| b.matches(req)))
                .then_some(session.who)
        });
        found.or_else(|| self.dev.clone())
    }

    /// Multiple tabs and devices can belong to the same person.
    pub fn signed_in(&self, at: u64, primary: &HashMap<&str, &str>) -> usize {
        let all = lock(&self.all);
        all.values().filter(|s| s.until > at)
            .map(|s| primary.get(s.who.id.as_str()).copied().unwrap_or(&s.who.id))
            .collect::<std::collections::HashSet<_>>().len()
    }

    /// Who they are in the directory, when that is known only later.
    pub fn placed(&self, req: &Request, place: &Place) {
        let Some(word) = self.word(req, NAME) else { return };
        if let Some(session) = lock(&self.all).get_mut(&digest(word)) {
            session.who.place = place.clone();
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
        lock(&self.all).values_mut().for_each(|s| s.until = s.until.saturating_sub(seconds));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_counts_ignore_duplicates_and_expired_logins() {
        let s = Sessions::default();
        let at = now();
        for id in ["one", "one", "linked", "other"] {
            s.start(Person { id: id.into(), name: "Sam".into(), ..Default::default() }, at + 60);
        }
        assert_eq!(s.signed_in(at, &HashMap::new()), 3);
        assert_eq!(s.signed_in(at, &HashMap::from([("linked", "one")])), 2);
        assert_eq!(s.signed_in(at + 60, &HashMap::new()), 0);
    }

    #[test]
    fn nobody_stays_longer_than_allowed() {
        let s = Sessions::default();
        let who = Person { id: "1".into(), name: "Sam".into(), email: String::new(), login: "sam".into(), ..Default::default() };
        let until = |word: &str| lock(&s.all).get(&digest(word)).map(|s| s.until);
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
