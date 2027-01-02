//! The directory (LDAP: Active Directory, OpenLDAP) of the people something can be sent to by name. A sender chooses
//! someone in it, and what is kept is the directory's own id of them: that stays the same when they get another name or
//! address, and nobody else ever has it. Recipient identity is determined by one claim of the sign-in provider.
//! Nobody's password goes there: it is asked as an account that may read.
//!
//! What went wrong is logged in fixed words: never what was searched for, nor the directory's own words.

use crate::config::Ldap;
use crate::store::{lock, now, seen};
use crate::users::Place;
use transflop_shared::api::{Colleague, Colleagues, Whom, LEAST_SEARCHED};
use transflop_shared::Why;
use ldap3::{LdapConn, LdapConnSettings, LdapError, Scope, SearchEntry, SearchOptions};
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Each step: connecting (with TLS), signing in, searching.
const PATIENCE: Duration = Duration::from_secs(5);
/// Nobody asks it again for so long after it couldn't be reached.
const REST: u64 = if cfg!(test) { 1 } else { 10 };
/// People shown at once.
const MOST_SHOWN: usize = 6;
const MOST_SEARCHED: usize = 100;
/// Searches of one person in a minute, and of everyone at the same moment.
const MOST_A_MINUTE: u32 = 120;
const MOST_AT_ONCE: usize = 16;
/// Letters of a name, address or department.
const MOST_SHOWN_WORDS: usize = 200;
const MAIL: &str = "mail";
/// Refuse incomplete results instead of linking a partial set of people.
const MOST_LINKED: usize = 32;
const DEPARTMENT: &str = "department";
/// Where login names are, besides the attribute that signing in goes by. (One a directory doesn't have finds nobody.)
const LOGINS: [&str; 2] = ["uid", "sAMAccountName"];

pub struct Directory {
    to: Ldap,
    tls: Arc<rustls::ClientConfig>,
    /// Not asked before this moment, because it couldn't be reached.
    rests: Mutex<u64>,
    /// By person: the minute, and how many searches were in it.
    asked: Mutex<HashMap<String, (u64, u32)>>,
    busy: AtomicUsize,
}

/// For in a filter: every letter that means something there as `\2a` (RFC 4515).
fn escaped(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '*' | '(' | ')' | '\\' | '\0' => out += &format!("\\{:02x}", c as u32),
            c => out.push(c),
        }
    }
    out
}

/// Active Directory can use prefixes instead of scanning for arbitrary substrings.
/// Keep this separate from exact lookups used for identity or authorization.
fn ad_suggestions(attribute: &str, text: &str) -> Option<String> {
    let words: Vec<_> = text.split([' ', ',']).filter(|s| !s.is_empty()).map(escaped).collect();
    let first = words.first()?;
    if text.contains('@') {
        let address = escaped(text);
        return Some(format!("(|(mail={address}*)(userPrincipalName={address}*))"));
    }
    let name = words.join(" ");
    let mut fields = format!("({attribute}={name}*)(sn={name}*)(givenName={name}*)");
    if words.len() == 1 {
        fields += &format!("(sAMAccountName={name}*)(mail={name}*)(userPrincipalName={name}*)");
    } else {
        // Match both name orders, including display names formatted as "Surname, Initials".
        let rest = words[1..].join(" ");
        let last = words.last()?;
        let preceding = words[..words.len() - 1].join(" ");
        fields += &format!("({attribute}={rest}, {first}*)({attribute}={preceding}, {last}*)");
        fields += &format!("(&(givenName={first}*)(sn={rest}*))(&(sn={preceding}*)(givenName={last}*))");
    }
    Some(format!("(|{fields})"))
}

fn is_attribute(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn is_this_computer(host: &str) -> bool {
    host == "localhost" || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// The host of "ldaps://host:636", and whether it is TLS from the first byte.
fn parts(address: &str) -> Option<(bool, &str)> {
    let (tls, rest) = match (address.strip_prefix("ldaps://"), address.strip_prefix("ldap://")) {
        (Some(rest), _) => (true, rest),
        (_, Some(rest)) => (false, rest),
        _ => return None,
    };
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (host, port) = match rest.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => (host, Some(port)),
        _ => (rest, None),
    };
    let right = port.is_none_or(|p| p.parse::<u16>().is_ok_and(|p| p > 0)) && !host.is_empty() && !host.contains(['/', '?', '#', '@', ' ']);
    right.then_some((tls, host))
}

/// An admin label only. It never participates in matching or authorizing a recipient.
pub fn short_username(value: &str) -> Option<String> {
    let local = value.rsplit('\\').next()?.split('@').next()?.trim();
    (!local.is_empty() && local.chars().all(|c| seen(c) && !c.is_whitespace()) && local.chars().count() <= MOST_SHOWN_WORDS)
        .then(|| local.to_owned())
}

fn shown(text: &str) -> String {
    text.trim().chars().filter(|c| seen(*c)).take(MOST_SHOWN_WORDS).collect()
}

/// What `connect` can say of it without the library's own words.
fn failure(e: &LdapError) -> &'static str {
    let mut next: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(e) = next {
        let inner = e.downcast_ref::<std::io::Error>().and_then(|io| io.get_ref()).and_then(|i| i.downcast_ref::<rustls::Error>());
        if let Some(rustls::Error::InvalidCertificate(_)) = inner.or_else(|| e.downcast_ref::<rustls::Error>()) {
            return "its certificate isn't trusted, has expired or is for another name (TRANSFER_LDAP_CA_CERT)";
        }
        next = e.source();
    }
    match e {
        LdapError::Timeout { .. } => "it doesn't answer in time",
        LdapError::LdapResult { .. } => "it doesn't go on with TLS (TRANSFER_LDAP_STARTTLS)",
        _ => "it can't be reached, or not with TLS",
    }
}

/// Signed in at the directory, for a few questions.
struct Asking<'a> {
    of: &'a Directory,
    conn: LdapConn,
}

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        let _ = self.conn.with_timeout(PATIENCE).unbind();
    }
}

/// Search results can show a fallback address or login. Only an actual name overrides the provider's.
struct Entry {
    colleague: Colleague,
    has_name: bool,
    username: Option<String>,
}

pub struct Linked {
    pub place: Place,
    pub name: Option<String>,
    pub usernames: Vec<String>,
    pub admin: bool,
}

enum Lookup {
    Standard,
    Linked,
    AdSuggestions,
}

impl Asking<'_> {
    /// Resolve exactly one AD group, then check direct and nested membership on the
    /// same filtered set of directory identities used for this verified sign-in.
    fn admin_member(&mut self, group: &str, email: &str, linked: &[Entry]) -> Result<bool, &'static str> {
        let filter = format!("(&(objectClass=group)(sAMAccountName={}))", escaped(group));
        let options = SearchOptions::new().sizelimit(2).timelimit(PATIENCE.as_secs() as i32);
        let found = self.conn.with_search_options(options).with_timeout(PATIENCE)
            .search(&self.of.to.base, Scope::Subtree, &filter, vec!["sAMAccountName"]);
        let ldap3::SearchResult(mut entries, result) = found.map_err(|e| failure(&e))?;
        if result.rc != 0 || entries.len() != 1 {
            return Err("expected one directory group matching TRANSFER_ADMIN_GROUP");
        }
        let entry = catch_unwind(AssertUnwindSafe(|| SearchEntry::construct(entries.remove(0)))).map_err(|_| "invalid group entry")?;
        if entry.dn.is_empty() || !entry.attrs.iter().any(|(k, v)| k.eq_ignore_ascii_case("sAMAccountName") && v.len() == 1 && v[0].eq_ignore_ascii_case(group)) {
            return Err("could not confirm the directory group");
        }
        let filter = format!("(&({MAIL}={})(memberOf:1.2.840.113556.1.4.1941:={}))", escaped(email), escaped(&entry.dn));
        let (members, more) = self.find(&filter, MOST_LINKED)?;
        if more || members.iter().any(|m| !m.colleague.mail.eq_ignore_ascii_case(email) || !linked.iter().any(|e| e.colleague.id == m.colleague.id)) {
            return Err("incomplete or inconsistent directory membership");
        }
        Ok(!members.is_empty())
    }

    /// Any one of them. One that can't be checked grants nothing and doesn't stop the others.
    fn any_admin_member(&mut self, groups: &[String], email: &str, linked: &[Entry]) -> bool {
        for (n, group) in groups.iter().enumerate() {
            match self.admin_member(group, email, linked) {
                Ok(true) => return true,
                Ok(false) => {}
                Err(why) => {
                    let which = if groups.len() > 1 { format!(" (admin group {} of {})", n + 1, groups.len()) } else { String::new() };
                    warning!("linked admin access could not be verified{which}: {why}");
                    // A connection that was lost would fail the other names too: connect again for them.
                    if n + 1 < groups.len() && self.conn.is_closed() {
                        match self.of.connect() {
                            Ok(again) => *self = again,
                            Err(why) => {
                                warning!("linked admin access could not be verified for the other admin groups: {why}");
                                return false;
                            }
                        }
                    }
                }
            }
        }
        false
    }

    /// Those this finds among who can be chosen, `most` at most; and whether there are more.
    fn find(&mut self, filter: &str, most: usize) -> Result<(Vec<Entry>, bool), &'static str> {
        self.lookup(filter, most, Lookup::Standard)
    }

    fn lookup(&mut self, filter: &str, most: usize, kind: Lookup) -> Result<(Vec<Entry>, bool), &'static str> {
        let to = &self.of.to;
        let filter = format!("(&{}{filter})", to.filter);
        // Give the server time to return a time-limit result before the client gives up.
        let suggestions = matches!(kind, Lookup::AdSuggestions);
        let (limit, timeout) = if suggestions { (10, Duration::from_secs(12)) } else { (PATIENCE.as_secs() as i32, PATIENCE) };
        let options = SearchOptions::new().sizelimit(most as i32 + 1).timelimit(limit);
        let mut attributes = vec![to.id_attribute.as_str(), &to.name_attribute, &to.join_attribute, MAIL, DEPARTMENT];
        if matches!(kind, Lookup::Linked) {
            attributes.extend(["sAMAccountName", "userPrincipalName", "uid"]);
        }
        let found = self.conn.with_search_options(options).with_timeout(timeout).search(&to.base, Scope::Subtree, &filter, attributes);
        let ldap3::SearchResult(entries, result) = found.map_err(|e| failure(&e))?;
        // (4: there are more than were asked for. 3: it took too long; what came may not be all.)
        match result.rc {
            0 | 4 => {}
            // Only suggestions may show partial results. A selection is rechecked by ID.
            3 if suggestions && !entries.is_empty() => {}
            3 => return Err("a search takes too long"),
            32 => return Err("TRANSFER_LDAP_BASE isn't in it"),
            _ => return Err("it refuses to search"),
        }
        let more = result.rc != 0 || entries.len() > most;
        // (The library panics on an answer that is no answer.)
        let count = entries.len();
        let mut people: Vec<Entry> = entries.into_iter().filter_map(|raw| catch_unwind(AssertUnwindSafe(|| SearchEntry::construct(raw))).ok()).filter_map(|e| self.of.colleague(&e)).collect();
        // An unreadable record also makes the result incomplete.
        let more = more || people.len() != count;
        people.truncate(most);
        Ok((people, more))
    }

    fn by_mail(&mut self, email: &str) -> Result<Vec<Entry>, &'static str> {
        let filter = format!("({MAIL}={})", escaped(email));
        let (mut entries, more) = self.lookup(&filter, MOST_LINKED, Lookup::Linked)?;
        if more || entries.iter().any(|e| !e.colleague.mail.eq_ignore_ascii_case(email)) {
            return Err("incomplete or inconsistent directory results for email linking");
        }
        entries.sort_by(|a, b| a.colleague.id.cmp(&b.colleague.id));
        entries.dedup_by(|a, b| a.colleague.id == b.colleague.id);
        Ok(entries)
    }

    /// A profile lookup requests only a display name. It cannot return a recipient id.
    fn profile_name(&mut self, attribute: &str, value: &str) -> Result<Option<String>, &'static str> {
        let to = &self.of.to;
        let filter = format!("({attribute}={})", escaped(value));
        let options = SearchOptions::new().sizelimit(2).timelimit(PATIENCE.as_secs() as i32);
        let found = self.conn.with_search_options(options).with_timeout(PATIENCE)
            .search(&to.base, Scope::Subtree, &filter, vec![to.name_attribute.as_str()]);
        let ldap3::SearchResult(mut entries, result) = found.map_err(|e| failure(&e))?;
        if result.rc == 4 || entries.len() > 1 {
            info!("display name lookup matched multiple entries or exceeded the directory limit");
            return Ok(None);
        }
        if result.rc != 0 {
            return Err("display name lookup failed");
        }
        let Some(raw) = entries.pop() else {
            info!("display name lookup found no match");
            return Ok(None);
        };
        let entry = catch_unwind(AssertUnwindSafe(|| SearchEntry::construct(raw))).map_err(|_| "invalid profile entry")?;
        let name = entry.attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(&to.name_attribute))
            .and_then(|(_, values)| values.first()).map(|value| shown(value)).filter(|name| !name.is_empty());
        if name.is_none() {
            info!("matched profile has no readable display name");
        }
        Ok(name)
    }

    /// The only one with this value in one of these attributes.
    fn only(&mut self, attributes: &[&str], value: &str) -> Result<Option<Entry>, &'static str> {
        let value = escaped(value);
        let any: String = attributes.iter().map(|a| format!("({a}={value})")).collect();
        self.one(&format!("(|{any})"))
    }

    fn one(&mut self, filter: &str) -> Result<Option<Entry>, &'static str> {
        let (mut people, more) = self.find(filter, 1)?;
        Ok(people.pop().filter(|_| !more))
    }

    fn by_id(&mut self, id: &str) -> Result<Option<Colleague>, &'static str> {
        let attribute = &self.of.to.id_attribute;
        let Some(hex) = id.strip_prefix(&format!("{}:", attribute.to_lowercase())) else { return Ok(None) };
        if hex.is_empty() || hex.len() > 512 || hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let bytes: String = hex.as_bytes().chunks(2).map(|two| format!("\\{}{}", two[0] as char, two[1] as char)).collect();
        // (It has to come back as the same id: an attribute that ignores capitals would find another.)
        Ok(self.one(&format!("({attribute}={bytes})"))?.map(|e| e.colleague).filter(|c| c.id == id))
    }
}

impl Directory {
    pub fn new(to: Ldap) -> Result<Directory, String> {
        let (tls, host) = parts(&to.address).ok_or("TRANSFER_LDAP_ADDRESS must be like ldaps://directory.example.com or ldap://directory.example.com:389")?;
        if !tls && !to.starttls && !is_this_computer(host) {
            return Err("TRANSFER_LDAP_STARTTLS can only be false for a directory on this computer: a password goes there".into());
        }
        if !to.filter.starts_with('(') || ldap3::parse_filter(&to.filter).is_err() {
            return Err("TRANSFER_LDAP_FILTER must be a filter, like (objectClass=person)".into());
        }
        for (name, a) in [("ID", &to.id_attribute), ("NAME", &to.name_attribute), ("JOIN", &to.join_attribute)] {
            if !is_attribute(a) {
                return Err(format!("TRANSFER_LDAP_{name}_ATTRIBUTE must be the name of an attribute"));
            }
        }
        if to.join_provider && (to.join_claim != "email" || !to.join_attribute.eq_ignore_ascii_case(MAIL)) {
            return Err("TRANSFER_LDAP_JOIN_PROVIDER requires TRANSFER_LDAP_JOIN_CLAIM=email and TRANSFER_LDAP_JOIN_ATTRIBUTE=mail".into());
        }
        if to.display_name_lookups.len() > 3 || to.display_name_lookups.iter().any(|(claim, attr)| claim.is_empty() || !is_attribute(attr)) {
            return Err("TRANSFER_LDAP_DISPLAY_NAME_LOOKUPS expects up to three claim=attribute pairs".into());
        }
        let tls = match &to.ca_file {
            Some(file) => {
                let bad = |e: String| format!("TRANSFER_LDAP_CA_CERT: {} can't be used: {e}", file.display());
                crate::oidc::trusting(&std::fs::read(file).map_err(|e| bad(e.to_string()))?).map_err(bad)?
            }
            None => crate::oidc::public()?,
        };
        Ok(Directory { to, tls, rests: Mutex::new(0), asked: Default::default(), busy: AtomicUsize::new(0) })
    }

    /// The claim of the provider that says who someone is in here.
    pub fn claim(&self) -> &str {
        &self.to.join_claim
    }

    pub fn use_display_name(&self) -> bool {
        self.to.use_display_name
    }

    fn colleague(&self, e: &SearchEntry) -> Option<Entry> {
        let of = |a: &str| e.attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(a)).map(|(_, v)| v.as_slice()).unwrap_or_default();
        let bytes = e.bin_attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(&self.to.id_attribute)).map(|(_, v)| v.as_slice()).unwrap_or_default();
        // (Whether the library takes an id for text depends on the bytes that happen to be in it: always written alike.)
        let ids: Vec<&[u8]> = of(&self.to.id_attribute).iter().map(|v| v.as_bytes()).chain(bytes.iter().map(|v| v.as_slice())).collect();
        let [id] = ids[..] else { return None };
        if id.is_empty() {
            return None;
        }
        let text = |a: &str| of(a).first().map(|v| shown(v)).unwrap_or_default();
        let mail = text(MAIL);
        let display = text(&self.to.name_attribute);
        let has_name = !display.is_empty();
        let name = [display, mail.clone(), text(&self.to.join_attribute)].into_iter().find(|n| !n.is_empty())?;
        let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let colleague = Colleague { id: format!("{}:{hex}", self.to.id_attribute.to_lowercase()), name, mail, department: text(DEPARTMENT) };
        let username = ["sAMAccountName", "userPrincipalName", "uid"].into_iter()
            .find_map(|attr| of(attr).first().and_then(|value| short_username(value)));
        Some(Entry { colleague, has_name, username })
    }

    fn connect(&self) -> Result<Asking<'_>, &'static str> {
        let tls = self.to.address.starts_with("ldaps://");
        let settings = LdapConnSettings::new().set_conn_timeout(PATIENCE).set_starttls(!tls && self.to.starttls).set_config(self.tls.clone());
        let conn = LdapConn::with_settings(settings, &self.to.address).map_err(|e| failure(&e))?;
        let mut asking = Asking { of: self, conn };
        if let Some((dn, password)) = &self.to.bind {
            match asking.conn.with_timeout(PATIENCE).simple_bind(dn, password).map_err(|e| failure(&e))?.rc {
                0 => {}
                _ => return Err("it refuses TRANSFER_LDAP_BIND_DN or its password"),
            }
        }
        Ok(asking)
    }

    /// Asks it something. When it can't be reached that is said once, and for a while nobody waits for it again.
    fn ask<T>(&self, what: impl FnOnce(&mut Asking) -> Result<T, &'static str>) -> Result<T, Why> {
        let was = *lock(&self.rests);
        if was > now() {
            return Err(Why::NoDirectory);
        }
        struct Place<'a>(&'a AtomicUsize);
        impl Drop for Place<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let place = Place(&self.busy);
        if self.busy.fetch_add(1, Ordering::SeqCst) >= MOST_AT_ONCE {
            return Err(Why::NoDirectory);
        }
        match self.connect() {
            Ok(mut asking) => {
                if std::mem::take(&mut *lock(&self.rests)) > 0 {
                    info!("the directory can be used again");
                }
                // (One search that goes wrong or takes too long is nobody else's trouble.)
                let done = what(&mut asking);
                drop(asking);
                drop(place);
                done.map_err(|why| {
                    warning!("the directory didn't answer a question: {why}");
                    Why::NoDirectory
                })
            }
            Err(why) => {
                drop(place);
                if std::mem::replace(&mut *lock(&self.rests), now() + REST) == 0 {
                    warning!("the directory can't be used: {why}");
                }
                Err(Why::NoDirectory)
            }
        }
    }

    /// Whether it works, for the log of a server that just started: someone is found, and found again by their id.
    pub fn check(&self) -> bool {
        let found = self.ask(|a| {
            let some = a.find(&format!("({}=*)", self.to.name_attribute), 1)?.0.pop();
            Ok(match some {
                Some(e) => Some(a.by_id(&e.colleague.id)?.is_some()),
                None => None,
            })
        });
        match found {
            Ok(Some(true)) => info!("the directory works: people in it can be chosen"),
            Ok(Some(false)) => warning!("the directory answers, but doesn't find someone by TRANSFER_LDAP_ID_ATTRIBUTE: nobody can be chosen"),
            Ok(None) => warning!("the directory answers, but nobody is in it: look at TRANSFER_LDAP_BASE, _FILTER, _NAME_ATTRIBUTE and _ID_ATTRIBUTE"),
            // (Said already.)
            Err(_) => {}
        }
        matches!(found, Ok(Some(true)))
    }

    /// Who in it is called something like this, for this person.
    pub fn search(&self, who: &str, text: &str) -> Result<Colleagues, Why> {
        if text.chars().count() < LEAST_SEARCHED || text.chars().count() > MOST_SEARCHED {
            return Ok(Colleagues::default());
        }
        {
            let (mut asked, minute) = (lock(&self.asked), now() / 60);
            asked.retain(|_, (at, _)| *at == minute);
            let (_, n) = asked.entry(who.into()).or_insert((minute, 0));
            *n += 1;
            if *n > MOST_A_MINUTE {
                return Err(Why::TooManyTries);
            }
        }
        let (filter, kind) = if self.to.ad_search {
            let Some(filter) = ad_suggestions(&self.to.name_attribute, text) else { return Ok(Colleagues::default()) };
            (filter, Lookup::AdSuggestions)
        } else {
            // (Every word of a name, in any order: "bakker noor" is there as "Noor Bakker" or "Bakker, Noor".)
            let name: String = text.split([' ', ',']).filter(|w| !w.is_empty()).map(|w| format!("({}=*{}*)", self.to.name_attribute, escaped(w))).collect();
            let whole = escaped(text);
            let others: String = [MAIL, &self.to.join_attribute].iter().chain(&LOGINS).map(|a| format!("({a}={whole}*)")).collect();
            let name = if name.is_empty() { name } else { format!("(&{name})") };
            (format!("(|{name}{others})"), Lookup::Standard)
        };
        let (entries, more) = self.ask(|a| a.lookup(&filter, MOST_SHOWN, kind))?;
        let mut people: Vec<_> = entries.into_iter().map(|e| e.colleague).collect();
        people.sort_by_cached_key(|c| (c.name.to_lowercase(), c.mail.to_lowercase()));
        Ok(Colleagues { people, more })
    }

    /// Profile searches deliberately omit the recipient filter. Keep these out of access checks.
    pub fn fallback_name(&self, claim: impl Fn(&str) -> Option<String>) -> Option<String> {
        if !self.use_display_name() || self.to.display_name_lookups.is_empty() {
            return None;
        }
        self.ask(|a| {
            for (index, (key, attr)) in self.to.display_name_lookups.iter().enumerate() {
                let Some(value) = claim(key) else { continue };
                if let Some(name) = a.profile_name(attr, &value)? {
                    info!("display name found by profile lookup {}", index + 1);
                    return Ok(Some(name));
                }
            }
            Ok(None)
        }).ok().flatten()
    }

    pub fn join_provider(&self) -> bool {
        self.to.join_provider
    }

    /// The caller has verified the OIDC email. Only filtered, complete, exact mail matches
    /// can grant recipient rights. Display-only searches never contribute an identifier.
    pub fn linked(&self, email: &str, groups: &[String]) -> Result<Linked, Why> {
        let (entries, admin) = self.ask(|a| {
            let entries = a.by_mail(email)?;
            let admin = entries.len() > 1 && a.any_admin_member(groups, email, &entries);
            Ok((entries, admin))
        })?;
        if entries.is_empty() {
            return Ok(Linked { place: Place::None, name: None, usernames: Vec::new(), admin: false });
        }
        // by_mail sorted by stable directory id. Prefer a readable name over a UPN
        // or a short login. Ties are independent of sign-in order and LDAP result order.
        let name = if self.use_display_name() {
            self.to.linked_names.get(&email.to_ascii_lowercase()).cloned().or_else(|| {
                entries.iter().filter(|e| e.has_name).map(|e| &e.colleague.name)
                    .filter(|name| !name.contains('@') && !name.contains('\\'))
                    .min_by_key(|name| !name.contains([',', ' '])).cloned()
            })
        } else {
            None
        };
        let mut usernames: Vec<_> = entries.iter().filter_map(|e| e.username.clone()).collect();
        usernames.sort_by_key(|s| s.to_ascii_lowercase());
        usernames.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let ids = entries.into_iter().map(|e| e.colleague.id).collect();
        Ok(Linked { place: Place::Linked(ids), name, usernames, admin })
    }

    /// The stable directory identity and optional display name from the same lookup.
    pub fn place(&self, value: String) -> (Place, Option<String>) {
        match self.ask(|a| a.only(&[&self.to.join_attribute], &value)) {
            Ok(Some(e)) => (Place::Known(e.colleague.id), (self.use_display_name() && e.has_name).then_some(e.colleague.name)),
            Ok(None) => {
                info!("no unique usable recipient identity at sign-in");
                (Place::None, None)
            }
            Err(_) => (Place::Unasked(value), None),
        }
    }
}

/// Looks over who something is for. Everyone new is looked up again: the page can say anything. `before`: who it was
/// for; they stay as they are.
pub fn settled(directory: Option<&Directory>, names: Vec<Whom>, before: &[Whom]) -> Result<Vec<Whom>, Why> {
    let mut out: Vec<Whom> = Vec::new();
    let mut add = |w: Whom| {
        if !out.iter().any(|o| o.same(&w)) {
            out.push(w);
        }
    };
    let had = |w: &Whom| before.iter().find(|b| b.same(w)).cloned();
    let Some(d) = directory else {
        for w in names {
            // (Without a directory nobody can be chosen from it.)
            let w = had(&w).or(Some(w).filter(|w| matches!(w, Whom::Typed(_)))).ok_or(Why::Bad)?;
            add(w);
        }
        return Ok(out);
    };
    if names.iter().all(|w| had(w).is_some()) {
        names.iter().filter_map(had).for_each(add);
        return Ok(out);
    }
    d.ask(|a| {
        for w in names {
            let item = match (had(&w), w) {
                (Some(w), _) => Some(w),
                (None, Whom::Known(c)) => a.by_id(&c.id)?.map(Whom::Known),
                (None, Whom::Typed(t)) if d.join_provider() && crate::mail::address(&t).is_some() => {
                    let entries = a.by_mail(&t)?;
                    if entries.is_empty() {
                        return Ok(Err(Why::NotKnown));
                    }
                    for entry in entries {
                        add(Whom::Known(entry.colleague));
                    }
                    continue;
                }
                (None, Whom::Typed(t)) => a.only(&[&d.to.name_attribute, MAIL, &d.to.join_attribute, LOGINS[0], LOGINS[1]], &t)?.map(|e| Whom::Known(e.colleague)),
            };
            let Some(item) = item else { return Ok(Err(Why::NotKnown)) };
            add(item);
        }
        Ok(Ok(()))
    })??;
    if out.len() > transflop_shared::api::MOST_NAMED {
        return Err(Why::Bad);
    }
    Ok(out)
}
