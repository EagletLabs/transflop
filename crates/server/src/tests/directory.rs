//! Choosing people from a directory, with one made here: a small LDAP server that knows only what is asked of it.

use super::sign_in::{come, provider};
use super::*;
use crate::users::Place;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU32, Ordering};

/// Attributes and their value. "objectGUID" is written in hexadecimal.
type Entry = Vec<(&'static str, &'static str)>;

#[derive(Default)]
struct Inside {
    people: Mutex<Vec<Entry>>,
    /// Sign-ins there, and those that came without TLS.
    binds: AtomicU32,
    bare: AtomicU32,
    searches: AtomicU32,
    // Simulate a directory that times out on unindexed substring scans.
    reject_scans: std::sync::atomic::AtomicBool,
    time_limit: std::sync::atomic::AtomicBool,
    /// It closes every connection at once.
    away: Mutex<bool>,
}

struct Fake {
    port: u16,
    inside: Arc<Inside>,
    /// Of its CA.
    pem: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Tls {
    None,
    Start,
    /// It says no to StartTLS.
    Refuses,
}

const PASSWORD: &str = "lees-geheim";

fn put(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    match body.len() {
        n if n < 128 => out.push(n as u8),
        n => out.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    out.extend(body);
    out
}

fn take(from: &mut impl Read) -> std::io::Result<(u8, Vec<u8>)> {
    let mut two = [0u8; 2];
    from.read_exact(&mut two)?;
    let mut long = two[1] as usize;
    if long >= 128 {
        let mut bytes = vec![0u8; long - 128];
        from.read_exact(&mut bytes)?;
        long = bytes.iter().fold(0, |n, b| n << 8 | *b as usize);
    }
    let mut body = vec![0u8; long];
    from.read_exact(&mut body)?;
    Ok((two[0], body))
}

fn all(mut body: &[u8]) -> Vec<(u8, Vec<u8>)> {
    std::iter::from_fn(|| take(&mut body).ok()).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2).map(|n| u8::from_str_radix(&text[n * 2..n * 2 + 2], 16).unwrap()).collect()
}

fn value(e: &Entry, name: &[u8]) -> Option<Vec<u8>> {
    let (k, v) = e.iter().find(|(k, _)| k.as_bytes().eq_ignore_ascii_case(name))?;
    Some(if *k == "objectGUID" { unhex(v) } else { v.as_bytes().to_vec() })
}

fn scans(tag: u8, body: &[u8]) -> bool {
    match tag {
        0xa0..=0xa2 => all(body).iter().any(|(t, b)| scans(*t, b)),
        0xa4 => {
            let pair = all(body);
            pair[0].1 == b"uid" || all(&pair[1].1)[0].0 != 0x80
        }
        _ => false,
    }
}

fn fits(e: &Entry, tag: u8, body: &[u8]) -> bool {
    let low = |v: &[u8]| String::from_utf8_lossy(v).to_lowercase();
    match tag {
        0xa0 => all(body).iter().all(|(t, b)| fits(e, *t, b)),
        0xa1 => all(body).iter().any(|(t, b)| fits(e, *t, b)),
        0xa2 => all(body).iter().all(|(t, b)| !fits(e, *t, b)),
        0xa3 => {
            let two = all(body);
            value(e, &two[0].1).is_some_and(|v| v == two[1].1 || &two[0].1 != b"objectGUID" && low(&v) == low(&two[1].1))
        }
        0xa4 => {
            let two = all(body);
            let Some(v) = value(e, &two[0].1).map(|v| low(&v)) else { return false };
            all(&two[1].1).iter().all(|(t, part)| if *t == 0x80 { v.starts_with(&low(part)) } else { v.contains(&low(part)) })
        }
        0xa9 => {
            let rule = all(body);
            rule.iter().any(|(t, v)| *t == 0x81 && v == b"1.2.840.113556.1.4.1941")
                && rule.iter().any(|(t, v)| *t == 0x82 && v == b"memberOf")
                && rule.iter().any(|(t, v)| *t == 0x83 && value(e, b"memberOf").as_ref() == Some(v))
        }
        0x87 => value(e, body).is_some(),
        _ => false,
    }
}

/// Answers until it is over; gives the connection back when it is to go on with TLS.
fn talk<S: Read + Write>(mut s: S, of: &Inside, tls: Tls, safe: bool) -> std::io::Result<Option<S>> {
    let mut bound = false;
    loop {
        let (_, message) = take(&mut s)?;
        let parts = all(&message);
        let (number, (tag, body)) = (put(2, &parts[0].1), &parts[1]);
        let mut say = |tag: u8, body: Vec<u8>| s.write_all(&put(0x30, &[number.clone(), put(tag, &body)].concat()));
        let done = |code: u8| [put(0x0a, &[code]), put(4, b""), put(4, b"")].concat();
        match tag {
            0x60 => {
                of.binds.fetch_add(1, Ordering::SeqCst);
                if !safe {
                    of.bare.fetch_add(1, Ordering::SeqCst);
                }
                let who = all(body);
                bound = who[1].1 == b"cn=lezer,dc=x" && who[2].1 == PASSWORD.as_bytes();
                say(0x61, done(if bound { 0 } else { 49 }))?;
            }
            0x77 if tls == Tls::Start && !safe => {
                say(0x78, done(0))?;
                return Ok(Some(s));
            }
            0x77 => say(0x78, done(53))?,
            0x63 => {
                of.searches.fetch_add(1, Ordering::SeqCst);
                let q = all(body);
                let most = q[3].1.iter().fold(0, |n, b| n << 8 | *b as usize);
                if of.reject_scans.load(Ordering::SeqCst) && scans(q[6].0, &q[6].1) {
                    say(0x65, done(3))?;
                    continue;
                }
                // Admin groups of these names are answered badly.
                let has = |w: &[u8]| body.windows(w.len()).any(|x| x == w);
                if has(b"grp-refused") {
                    say(0x65, done(50))?;
                    continue;
                }
                if has(b"grp-silent") {
                    continue;
                }
                if has(b"grp-hangup") {
                    return Ok(None);
                }
                let people = of.people.lock().unwrap().clone();
                let found: Vec<_> = people.iter().filter(|e| bound && fits(e, q[6].0, &q[6].1)).collect();
                for e in found.iter().take(most) {
                    let one = |(k, _): &(&str, &str)| put(0x30, &[put(4, k.as_bytes()), put(0x31, &put(4, &value(e, k.as_bytes()).unwrap()))].concat());
                    let dn = value(e, b"distinguishedName").unwrap_or_else(|| b"cn=x,dc=x".to_vec());
                    say(0x64, [put(4, &dn), put(0x30, &e.iter().map(one).collect::<Vec<_>>().concat())].concat())?;
                }
                say(0x65, done(if !bound { 50 } else if of.time_limit.load(Ordering::SeqCst) { 3 } else if found.len() > most { 4 } else { 0 }))?;
            }
            _ => return Ok(None),
        }
    }
}

fn directory(tls: Tls, name: &str) -> Fake {
    let (config, pem) = crate::oidc::tests::vouched(name);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let f = Fake { port: listener.local_addr().unwrap().port(), inside: Default::default(), pem };
    *f.inside.people.lock().unwrap() = vec![
        vec![("objectClass", "person"), ("objectGUID", "0001fe2a5c28"), ("displayName", "Noor Bakker"), ("mail", "noor@example.com"), ("userPrincipalName", "noor@corp"), ("sAMAccountName", "bakkern"), ("department", "Communicatie")],
        // (An id that happens to be plain letters.)
        vec![("objectClass", "person"), ("objectGUID", "616263646566"), ("displayName", "Noor Bakker"), ("mail", "noor2@example.com"), ("userPrincipalName", "noor2@corp"), ("department", "Inkoop")],
        vec![("objectClass", "person"), ("objectGUID", "ff03"), ("displayName", "De Boer, Sam (*)"), ("userPrincipalName", "sam@corp"), ("sAMAccountName", "boers")],
        vec![("objectClass", "computer"), ("objectGUID", "ff04"), ("displayName", "Noorpool"), ("userPrincipalName", "pool@corp")],
    ];
    let inside = f.inside.clone();
    std::thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            if *inside.away.lock().unwrap() {
                continue;
            }
            let (inside, config) = (inside.clone(), config.clone());
            std::thread::spawn(move || -> std::io::Result<()> {
                if let Some(s) = talk::<TcpStream>(socket, &inside, tls, false)? {
                    talk(rustls::StreamOwned::new(rustls::ServerConnection::new(config).unwrap(), s), &inside, tls, true)?;
                }
                Ok(())
            });
        }
    });
    f
}

impl Fake {
    fn vars(&self) -> Vec<(&'static str, String)> {
        [("ADDRESS", format!("ldap://127.0.0.1:{}", self.port).as_str()), ("STARTTLS", "false"), ("BASE", "dc=x"), ("BIND_DN", "cn=lezer,dc=x"), ("BIND_PASSWORD", PASSWORD), ("ID_ATTRIBUTE", "objectGUID"), ("NAME_ATTRIBUTE", "displayName"), ("JOIN_CLAIM", "name"), ("JOIN_ATTRIBUTE", "userPrincipalName")]
            .map(|(k, v)| (Box::leak(format!("LDAP_{k}").into_boxed_str()) as &str, v.to_string()))
            .to_vec()
    }
    fn away(&self, on: bool) {
        *self.inside.away.lock().unwrap() = on;
    }
}

fn borrowed(all: &[(&'static str, String)]) -> Vec<(&'static str, &'static str)> {
    all.iter().map(|(k, v)| (*k, Box::leak(v.clone().into_boxed_str()) as &str)).collect()
}

fn found(s: &Running, cookie: &str, text: &str) -> Vec<Colleague> {
    s.post_as(cookie, "/api/people", &Search { text: text.into() }).json::<Colleagues>().people
}

fn for_them(all: Vec<Whom>) -> Terms {
    Terms { who: Who::Named(all), ..terms(HOUR) }
}

fn at(id: &str) -> Place {
    Place::Known(format!("objectguid:{id}"))
}

/// Whether this can be sent, and to whom then.
fn sent(s: &Running, cookie: &str, all: Vec<Whom>) -> Result<(String, Vec<Whom>), Why> {
    let d = s.draft(cookie);
    s.fill(&d, &[("a.txt", b"x")]);
    let a = s.finish(&d, Some(for_them(all)));
    if a.status != 200 {
        return Err(a.why());
    }
    let Who::Named(names) = s.app.store.get(&d.id).unwrap().note().who else { panic!() };
    Ok((d.id, names))
}

#[test]
fn someone_is_chosen_and_only_they_can_open_it() {
    let f = directory(Tls::None, "localhost");
    let s = serve(&borrowed(&f.vars()));
    let sam = s.sign_in(person("sam"));
    assert!(s.get_as(&sam, "/api/me").json::<Me>().directory && s.app.directory.as_ref().unwrap().check());
    let nobody = serve(&borrowed(&[f.vars(), vec![("LDAP_FILTER", "(objectClass=printer)".into())]].concat()));
    assert!(!nobody.app.directory.as_ref().unwrap().check());
    assert_eq!(s.post("/api/people", &Search { text: "noor".into() }).why(), Why::SignIn);
    let mails = |text: &str| found(&s, &sam, text).into_iter().map(|c| c.mail).collect::<Vec<_>>();
    for text in ["noor", "bakker noor", "Bakker, N", "noo"] {
        assert_eq!(mails(text), ["noor2@example.com", "noor@example.com"], "{text}");
    }
    assert_eq!((mails("bakkern"), mails("noor2@c")), (vec!["noor@example.com".to_string()], vec!["noor2@example.com".to_string()]));
    // Too short, and what would mean something in a filter.
    let before = f.inside.searches.load(Ordering::SeqCst);
    assert!(mails("no").is_empty() && f.inside.searches.load(Ordering::SeqCst) == before);
    for text in ["***", "noor*bak", "x)(objectClass=*", "\\2a\\2a", ",,,"] {
        assert!(mails(text).is_empty(), "{text}");
    }
    let boer = found(&s, &sam, "sam (*)");
    assert_eq!((boer.len(), boer[0].id.as_str(), boer[0].mail.as_str()), (1, "objectguid:ff03", ""));
    // What is kept is what the directory says, not the page.
    let noor = found(&s, &sam, "noor@")[0].clone();
    assert_eq!((noor.id.as_str(), noor.department.as_str()), ("objectguid:0001fe2a5c28", "Communicatie"));
    let made_up = Colleague { name: "Iemand anders".into(), mail: "x@evil.nl".into(), ..noor.clone() };
    let (id, names) = sent(&s, &sam, vec![Whom::Known(made_up.clone()), Whom::Known(noor.clone())]).unwrap();
    assert_eq!(names, [Whom::Known(noor.clone())]);
    for bad in ["", "objectguid:", "objectguid:00", "objectguid:0001FE2A5C28", "objectguid:*", "objectguid:ff04", "mail:6e6f6f72"] {
        assert_eq!(sent(&s, &sam, vec![Whom::Known(Colleague { id: bad.into(), ..noor.clone() })]).err(), Some(Why::NotKnown), "{bad}");
    }
    // Typed: when there is exactly one.
    assert_eq!(sent(&s, &sam, vec!["NOOR@example.com".into(), "bakkern".into()]).unwrap().1, [Whom::Known(noor.clone())]);
    for text in ["Noor Bakker", "niemand@example.com", "Noorpool", "noor*"] {
        assert_eq!(sent(&s, &sam, vec![text.into()]).err(), Some(Why::NotKnown), "{text}");
    }
    // Only she can: not her namesake, not who has her name, login and address in the provider but isn't her.
    let as_noor = |place| s.sign_in(Person { id: format!("{place:?}"), name: "Noor Bakker".into(), email: "noor@example.com".into(), login: "bakkern".into(), place, ..Default::default() });
    assert_eq!(s.open(&as_noor(at("0001fe2a5c28")), &id, "").status, 200);
    for other in [at("616263646566"), Place::None] {
        assert_eq!(s.open(&as_noor(other), &id, "").why(), Why::NotForYou);
    }
    assert_eq!((s.open("", &id, "").why(), s.open(&sam, &id, "").status), (Why::SignIn, 200));
    // Another name and address later: still her, and no one who gets those.
    f.inside.people.lock().unwrap()[0] = vec![("objectClass", "person"), ("objectGUID", "0001fe2a5c28"), ("displayName", "Noor de Wit"), ("mail", "wit@example.com"), ("userPrincipalName", "wit@corp")];
    assert_eq!(s.app.directory.as_ref().unwrap().place("wit@corp".into()), (at("0001fe2a5c28"), None));
    // More than are shown; and nobody goes on without end.
    let many = |n| vec![("objectClass", "person"), ("objectGUID", Box::leak(format!("{:04x}", n + 256).into_boxed_str()) as &str), ("displayName", "Jan Jansen")];
    f.inside.people.lock().unwrap().extend((0..11).map(many));
    let jan: Colleagues = s.post_as(&sam, "/api/people", &Search { text: "jansen".into() }).json();
    assert_eq!((jan.people.len(), jan.more), (6, true));
    assert_eq!((0..130).map(|_| s.post_as(&sam, "/api/people", &Search { text: "zzz".into() }).status).max(), Some(429));
    assert_eq!(s.post_as(&as_noor(Place::None), "/api/people", &Search { text: "zzz".into() }).status, 200);
}

#[test]
fn what_was_there_before_the_directory_stays() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    assert!(!s.get_as(&sam, "/api/me").json::<Me>().directory);
    assert_eq!(s.post_as(&sam, "/api/people", &Search { text: "noor".into() }).why(), Why::Gone);
    let made_up = Whom::Known(Colleague { id: "objectguid:ff03".into(), ..Default::default() });
    assert_eq!(sent(&s, &sam, vec![made_up]).err(), Some(Why::Bad));
    let (id, _) = sent(&s, &sam, vec!["noor".into()]).unwrap();
    let f = directory(Tls::None, "localhost");
    let s = serve_on(s.data.clone(), &borrowed(&f.vars()));
    let (sam, noor) = (s.sign_in(person("sam")), s.sign_in(person("noor")));
    assert_eq!(s.open(&noor, &id, "").status, 200);
    let change = |all: Vec<Whom>| s.post_as(&sam, "/api/change", &Change { id: id.clone(), terms: Terms { title: "Nieuw".into(), ..for_them(all) } });
    // It can be changed as it is, also while the directory is away; whoever is new has to be in it.
    f.away(true);
    assert_eq!(change(vec!["noor".into()]).status, 200);
    assert_eq!(change(vec!["noor".into(), "boers".into()]).why(), Why::NoDirectory);
    assert_eq!(s.post_as(&sam, "/api/people", &Search { text: "noor".into() }).why(), Why::NoDirectory);
    assert_eq!(s.open(&noor, &id, "").status, 200);
    let s = serve_on(s.data.clone(), &borrowed(&f.vars()));
    f.away(false);
    let sam = s.sign_in(person("sam"));
    let a = s.post_as(&sam, "/api/change", &Change { id: id.clone(), terms: for_them(vec!["noor".into(), "boers".into()]) });
    assert_eq!(a.status, 200);
    let Who::Named(names) = s.mine(&sam)[0].terms.who.clone() else { panic!() };
    assert_eq!((names[0].clone(), names[1].words()), ("noor".into(), "De Boer, Sam (*)"));
    // Without the directory again: who was chosen stays, and can't open it as long as nobody can say who they are.
    let s = serve_on(s.data.clone(), &[]);
    let sam = s.sign_in(person("sam"));
    assert_eq!(s.post_as(&sam, "/api/change", &Change { id, terms: for_them(names) }).status, 200);
}

/// By their address too, but only one the provider checked: else anyone could be anyone in it.
#[test]
fn an_unchecked_address_finds_nobody_in_it() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    let mut vars = f.vars();
    vars.push(("LDAP_USE_DISPLAY_NAME", "true".into()));
    vars.iter_mut().filter(|(name, _)| name.contains("JOIN_CLAIM")).for_each(|(_, v)| *v = "email".into());
    let s = p.server_with(&borrowed(&vars));
    let (id, _) = sent(&s, &s.sign_in(person("sam")), vec!["bakkern".into()]).unwrap();
    for (checked, status) in [(serde_json::json!(true), 200), (serde_json::json!(false), 403), (serde_json::json!(null), 403)] {
        let who = come(&p, &s, serde_json::json!({ "sub": checked.to_string(), "name": "x", "email": "noor@corp", "email_verified": checked }), "");
        assert_eq!(s.open(&who, &id, "").status, status, "{checked}");
        assert_eq!(s.get_as(&who, "/api/me").json::<Me>().name, if status == 200 { "Noor Bakker" } else { "x" });
    }
}

#[test]
fn who_signs_in_is_found_in_it() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    let mut vars = f.vars();
    vars.push(("LDAP_USE_DISPLAY_NAME", "true".into()));
    let s = p.server_with(&borrowed(&vars));
    let sam = s.sign_in(person("sam"));
    let (id, _) = sent(&s, &sam, vec!["bakkern".into()]).unwrap();
    let claims = |sub: &str, name: &str| serde_json::json!({ "sub": sub, "name": name });
    let noor = come(&p, &s, claims("1", "NOOR@corp"), "");
    let name = |cookie: &str| s.get_as(cookie, "/api/me").json::<Me>().name;
    assert_eq!(name(&noor), "Noor Bakker");
    let other = come(&p, &s, claims("2", "noor2@corp"), "");
    assert_eq!(name(&other), "Noor Bakker");
    assert_eq!(name(&come(&p, &s, claims("4", "missing@corp"), "")), "missing@corp");
    let nobody = come(&p, &s, claims("3", "Noor Bakker"), "");
    assert_eq!([&noor, &other, &nobody].map(|c| s.open(c, &id, "").status), [200, 403, 403]);
    // It can't be asked: they come in, and may open it as soon as it can.
    f.away(true);
    let late = come(&p, &s, claims("1", "noor@corp"), "");
    assert_eq!(name(&late), "noor@corp");
    assert_eq!(s.open(&late, &id, "").why(), Why::NoDirectory);
    f.away(false);
    settle(|| s.open(&late, &id, "").status == 200);
    let asked = f.inside.searches.load(Ordering::SeqCst);
    assert_eq!((s.open(&late, &id, "").status, f.inside.searches.load(Ordering::SeqCst)), (200, asked), "once is enough");
    // Two with the same: neither.
    f.inside.people.lock().unwrap()[1][4].1 = "noor@corp";
    let ambiguous = come(&p, &s, claims("1", "noor@corp"), "");
    assert_eq!(name(&ambiguous), "noor@corp");
    assert_eq!(s.open(&ambiguous, &id, "").status, 403);
}

#[test]
fn directory_names_are_opt_in_even_with_a_unique_match() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    for setting in [None, Some("false")] {
        let mut vars = f.vars();
        if let Some(value) = setting {
            vars.push(("LDAP_USE_DISPLAY_NAME", value.into()));
        }
        let s = p.server_with(&borrowed(&vars));
        let (id, _) = sent(&s, &s.sign_in(person("sam")), vec!["bakkern".into()]).unwrap();
        let cookie = come(&p, &s, serde_json::json!({"sub":"1", "name":"noor@corp"}), "");
        assert_eq!(s.get_as(&cookie, "/api/me").json::<Me>().name, "noor@corp");
        assert_eq!(s.open(&cookie, &id, "").status, 200);
    }
}

#[test]
fn the_configured_display_name_is_refreshed_at_sign_in() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    let mut vars = f.vars();
    vars.push(("LDAP_USE_DISPLAY_NAME", "true".into()));
    for (key, value) in &mut vars {
        match *key {
            "LDAP_JOIN_CLAIM" => *value = "email".into(),
            "LDAP_JOIN_ATTRIBUTE" => *value = "mail".into(),
            "LDAP_NAME_ATTRIBUTE" => *value = "customName".into(),
            _ => {}
        }
    }
    let s = p.server_with(&borrowed(&vars));
    let login = || {
        let claims = serde_json::json!({"sub":"1", "name":"noor", "email":"noor@example.com", "email_verified":true});
        let cookie = come(&p, &s, claims, "");
        s.get_as(&cookie, "/api/me").json::<Me>()
    };
    // A missing name must not replace the provider's name with a search-result fallback.
    assert_eq!(login().name, "noor");
    f.inside.people.lock().unwrap()[0].push(("customName", "   "));
    assert_eq!(login().name, "noor");
    let before = f.inside.searches.load(Ordering::SeqCst);
    f.inside.people.lock().unwrap()[0].last_mut().unwrap().1 = "  Noor de Wit  ";
    let me = login();
    assert_eq!(me.name, "Noor de Wit");
    assert_eq!(f.inside.searches.load(Ordering::SeqCst), before + 1);
    let profiles = s.app.people.all();
    assert_eq!(profiles.len(), 1);
    let profile = &profiles[0].1;
    assert_eq!((&*profile.name, &*profile.login, &*profile.email), ("Noor de Wit", "noor", "noor@example.com"));
}

#[test]
fn a_profile_can_supply_a_name_but_never_recipient_access() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    let mut vars = f.vars();
    for (key, value) in &mut vars {
        match *key {
            "LDAP_JOIN_CLAIM" => *value = "email".into(),
            "LDAP_JOIN_ATTRIBUTE" => *value = "mail".into(),
            _ => {}
        }
    }
    vars.push(("LDAP_FILTER", "(&(objectClass=person)(sAMAccountName=*))".into()));
    vars.push(("LDAP_USE_DISPLAY_NAME", "true".into()));
    vars.push(("LDAP_DISPLAY_NAME_LOOKUPS", "email=mail,name=userPrincipalName".into()));
    let s = p.server_with(&borrowed(&vars));
    let sam = s.sign_in(person("sam"));
    let (id, _) = sent(&s, &sam, vec!["bakkern".into()]).unwrap();
    let login = |name: &str, email: &str, checked: bool| {
        let claims = serde_json::json!({"sub":"1", "name":name, "email":email, "email_verified":checked});
        let cookie = come(&p, &s, claims, "");
        let me = s.get_as(&cookie, "/api/me").json::<Me>();
        (me.name, s.open(&cookie, &id, "").status)
    };
    let before = f.inside.searches.load(Ordering::SeqCst);
    assert_eq!(login("noor@corp", "noor@example.com", true), ("Noor Bakker".into(), 200));
    assert_eq!(f.inside.searches.load(Ordering::SeqCst), before + 1);

    // Remove the account from the recipient filter. Only the exact email matches the profile.
    f.inside.people.lock().unwrap()[0].retain(|(k, _)| *k != "sAMAccountName");
    assert!(found(&s, &sam, "noor@example.com").is_empty());
    assert_eq!(login("login@corp", "noor@example.com", true), ("Noor Bakker".into(), 403));
    assert_eq!(login("noor@corp", "alias@example.com", true), ("Noor Bakker".into(), 403));
    assert_eq!(login("noor@corp", "noor@example.com", false), ("noor@corp".into(), 403));
    assert_eq!(login("noor*@corp", "alias@example.com", true), ("noor*@corp".into(), 403));

    // Neither of the exact matches is unique.
    {
        let mut people = f.inside.people.lock().unwrap();
        people[1][3].1 = "noor@example.com";
        people[1][4].1 = "noor@corp";
    }
    assert_eq!(login("noor@corp", "noor@example.com", true), ("noor@corp".into(), 403));
}

#[test]
fn extra_profile_searches_require_both_settings() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    for pair in [("LDAP_USE_DISPLAY_NAME", "true"), ("LDAP_DISPLAY_NAME_LOOKUPS", "name=userPrincipalName")] {
        let mut vars = f.vars();
        vars.push(("LDAP_FILTER", "(sAMAccountName=*)".into()));
        vars.push((pair.0, pair.1.into()));
        let s = p.server_with(&borrowed(&vars));
        let before = f.inside.searches.load(Ordering::SeqCst);
        let cookie = come(&p, &s, serde_json::json!({"sub":"1", "name":"noor2@corp"}), "");
        assert_eq!(s.get_as(&cookie, "/api/me").json::<Me>().name, "noor2@corp");
        assert_eq!(f.inside.searches.load(Ordering::SeqCst), before + 1);
    }
}

#[test]
fn nothing_goes_to_a_directory_that_is_not_trusted() {
    let found = |f: &Fake, more: &[(&'static str, String)]| {
        let mut vars = f.vars();
        vars.retain(|(k, _)| more.iter().all(|(m, _)| m != k));
        vars.extend(more.to_vec());
        let s = serve(&borrowed(&vars));
        s.post_as(&s.sign_in(person("sam")), "/api/people", &Search { text: "noor".into() }).status
    };
    let ca = |f: &Fake| {
        let at = Box::leak(Box::new(Scratch::new())).0.join("ca.pem");
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(&at, &f.pem).unwrap();
        ("LDAP_CA_CERT", at.to_string_lossy().to_string())
    };
    let start = |f: &Fake| [("LDAP_STARTTLS", "true".to_string()), ("LDAP_ADDRESS", format!("ldap://localhost:{}", f.port))];
    let with = |f: &Fake, ca: (&'static str, String)| found(f, &[&start(f)[..], &[ca]].concat());
    let tried = |f: &Fake| (f.inside.binds.load(Ordering::SeqCst), f.inside.bare.load(Ordering::SeqCst));
    let good = directory(Tls::Start, "localhost");
    assert_eq!((with(&good, ca(&good)), tried(&good)), (200, (1, 0)), "TLS first, then the password");
    // Another CA, the public ones, another name, and one that doesn't go on with TLS: the password stays here.
    let other = directory(Tls::Start, "elders");
    assert_eq!((with(&other, ca(&good)), found(&other, &start(&other)), with(&other, ca(&other)), tried(&other)), (500, 500, 500, (0, 0)));
    let refuses = directory(Tls::Refuses, "localhost");
    assert_eq!((with(&refuses, ca(&refuses)), tried(&refuses)), (500, (0, 0)));
    // A wrong password of the account that reads.
    assert_eq!(found(&directory(Tls::None, "x"), &[("LDAP_BIND_PASSWORD", "x".into())]), 500);
}

fn linked_directory(f: &Fake) -> Vec<(&'static str, String)> {
    let mut vars = f.vars();
    for (key, value) in &mut vars {
        match *key {
            "LDAP_JOIN_CLAIM" => *value = "email".into(),
            "LDAP_JOIN_ATTRIBUTE" => *value = "mail".into(),
            _ => {}
        }
    }
    vars.push(("LDAP_JOIN_PROVIDER", "true".into()));
    vars.push(("LDAP_USE_DISPLAY_NAME", "true".into()));
    vars.push(("LDAP_DISPLAY_NAME_LOOKUPS", "email=mail,name=userPrincipalName".into()));
    let mut people = f.inside.people.lock().unwrap();
    people[1][3].1 = "NOOR@example.com";
    people[1].push(("sAMAccountName", "noor2"));
    people.push(vec![("objectClass", "person"), ("objectGUID", "f007"), ("mail", "noor@example.com"),
                     ("displayName", "Noor Bakker"), ("userPrincipalName", "noor3@corp"), ("sAMAccountName", "noor3")]);
    people[3].push(("mail", "noor@example.com")); // outside the recipient filter
    vars
}

#[test]
fn three_logins_share_a_verified_email_and_each_eligible_directory_recipient() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    let vars = linked_directory(&f);
    let s = p.server_with(&borrowed(&vars));
    let login = |sub: &str, email: &str, admin: bool| {
        let groups = if admin { vec!["transfer-admins"] } else { vec![] };
        come(&p, &s, serde_json::json!({"sub":sub,"name":format!("{sub}@corp"),"email":email,"groups":groups}), "")
    };
    let sam = s.sign_in(person("sam"));
    let recipients = found(&s, &sam, "noor@example.com");
    assert_eq!(recipients.len(), 3);
    let (to_mail, resolved) = sent(&s, &sam, vec!["noor@example.com".into()]).unwrap();
    assert_eq!(resolved.len(), 3);
    let ids: Vec<_> = recipients.iter().map(|c| sent(&s, &sam, vec![Whom::Known(c.clone())]).unwrap().0).collect();
    let first = login("noor", "noor@example.com", true);
    let (own, _) = s.send(&first, terms(HOUR), &[("before.txt", b"private")]);
    let owner = s.app.store.get(&own.id).unwrap().note().owner;
    let original = s.app.people.get(&owner).unwrap();
    let second = login("noor2", "NOOR@example.com", false);
    let third = login("noor3", "noor@example.com", false);
    for cookie in [&first, &second, &third] {
        let me = s.get_as(cookie, "/api/me").json::<Me>();
        assert_eq!(me.name, "Noor Bakker");
        assert_eq!(me.admin, cookie == &first);
        assert_eq!(me.transfers, 1);
        assert_eq!(s.mine(cookie)[0].id, own.id);
        assert_eq!(s.open(cookie, &to_mail, "").status, 200);
        for id in &ids {
            assert_eq!(s.open(cookie, id, "").status, 200);
        }
    }
    assert!(s.app.people.get(&owner).unwrap().key == original.key);
    assert_eq!(s.app.people.all().len(), 2); // sender and one linked profile
    assert!(!s.on_the_disk("noor@example.com"));
    let stranger = login("other", "other@example.com", false);
    assert!(s.mine(&stranger).is_empty());
    assert_eq!(s.open(&stranger, &ids[0], "").status, 403);
    let unchecked = come(&p, &s, serde_json::json!({"sub":"stranger", "email":"noor@example.com", "email_verified":false}), "");
    assert!(s.mine(&unchecked).is_empty());
    assert_eq!(s.open(&unchecked, &ids[0], "").status, 403);
    // Filter changes take effect at the next sign-in. Stored ids never grant recipient access.
    let removed = recipients.iter().position(|c| c.id == "objectguid:f007").unwrap();
    f.inside.people.lock().unwrap().pop();
    let again = login("noor2", "noor@example.com", false);
    assert_eq!(s.open(&again, &ids[removed], "").status, 403);
    assert_eq!(s.open(&again, &ids[(removed + 1) % 3], "").status, 200);
}

#[test]
fn usernames_are_short_unique_filtered_and_refreshed() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    let vars = linked_directory(&f);
    let s = p.server_with(&borrowed(&vars));
    {
        let mut entries = f.inside.people.lock().unwrap();
        entries[0][5].1 = r"ORG\alex";
        entries[1].retain(|(k, _)| *k != "sAMAccountName");
        entries[1][4].1 = "second@example.com";
        entries[3].push(("sAMAccountName", "filtered"));
        entries[4][5].1 = "ALEX";
    }
    let admin = s.sign_in(Person { admin: true, ..person("kim") });
    let names = || {
        let cookie = come(&p, &s, serde_json::json!({"sub":"one","email":"noor@example.com"}), "");
        assert_eq!(s.post_as(&cookie, "/api/admin/overview", &()).why(), Why::Gone);
        assert!(s.get_as(&cookie, "/api/me").json::<serde_json::Value>().get("usernames").is_none());
        let rows = s.post_as(&admin, "/api/admin/overview", &()).json::<Overview>().people;
        assert_eq!(rows.len(), 1);
        rows.into_iter().next().unwrap().usernames
    };
    assert_eq!(names(), ["alex", "second"]);
    f.inside.people.lock().unwrap().remove(1);
    assert_eq!(names(), ["alex"]);
}

#[test]
fn old_transfers_keep_their_keys_and_link_only_after_each_login() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    let vars = linked_directory(&f);
    let s = p.server_with(&borrowed(&vars));
    let login = |sub: &str| come(&p, &s, serde_json::json!({"sub":sub,"name":format!("{sub}@corp"),"email":"noor@example.com"}), "");
    // Two profiles that predate linking. Recreate their existing subject ids without trusting a stored email.
    let issuer = &s.app.settings.oidc.as_ref().unwrap().issuer;
    let old = |sub: &str| s.sign_in(Person {
        id: crate::store::digest(&format!("{issuer} {sub}")), email: "noor@example.com".into(), ..person(sub)
    });
    let restricted = || for_them(vec!["boers".into()]);
    let (one, a) = s.send(&old("noor"), restricted(), &[("one.txt", b"one")]);
    let (two, b) = s.send(&old("noor2"), restricted(), &[("two.txt", b"two")]);
    let first = login("noor");
    assert_eq!(s.mine(&first).len(), 1);
    assert_eq!(s.open(&first, &two.id, "").status, 403);
    let second = login("noor2");
    assert_eq!(s.mine(&second).len(), 2);
    let third = login("noor3");
    assert_eq!(s.mine(&third).len(), 2);
    assert_eq!(super::downloads::download(&s, &third, &one.id, &a[0]), b"one");
    assert_eq!(super::downloads::download(&s, &third, &two.id, &b[0]), b"two");
    let admin = s.sign_in(Person { admin: true, ..person("kim") });
    let rows = s.post_as(&admin, "/api/admin/overview", &()).json::<Overview>().people;
    let linked: Vec<_> = rows.iter().filter(|row| row.email == "noor@example.com").collect();
    assert_eq!(linked.len(), 1);
    let row = linked[0];
    assert_eq!(row.name, "Noor Bakker");
    assert_eq!(row.usernames, ["bakkern", "noor2", "noor3"]);
    assert_eq!((row.transfers, row.used, row.legacy_used), (2, 6, 3));
    assert_eq!(row.id, s.app.store.get(&one.id).unwrap().note().owner);
    assert_ne!(row.id, s.app.store.get(&two.id).unwrap().note().owner);
    let held = s.post_as(&admin, "/api/admin/transfers", &()).json::<Vec<Held>>();
    assert_eq!(held.len(), 2);
    assert!(held.iter().all(|t| t.owner == "Noor Bakker"));
    let other_environment = p.server_with(&borrowed(&vars));
    let separate = come(&p, &other_environment, serde_json::json!({"sub":"noor3","email":"noor@example.com"}), "");
    assert!(other_environment.mine(&separate).is_empty());
}

#[test]
fn account_linking_is_opt_in_and_requires_complete_directory_results() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    let mut vars = linked_directory(&f);
    let linked = p.server_with(&borrowed(&vars));
    vars.retain(|(k, _)| *k != "LDAP_JOIN_PROVIDER");
    let s = p.server_with(&borrowed(&vars));
    let first = come(&p, &s, serde_json::json!({"sub":"one","email":"noor@example.com"}), "");
    s.send(&first, terms(HOUR), &[("first.txt", b"x")]);
    let second = come(&p, &s, serde_json::json!({"sub":"two","email":"noor@example.com"}), "");
    assert!(s.mine(&second).is_empty());
    assert_eq!(s.app.people.all().len(), 2);
    let d = linked.app.directory.as_ref().unwrap();
    let admin = s.sign_in(Person { admin: true, ..person("kim") });
    let rows = s.post_as(&admin, "/api/admin/overview", &()).json::<Overview>().people;
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|p| p.usernames.is_empty()));
    let place = d.linked("noor@example.com", &[]).unwrap().place;
    assert!(!place.includes("objectguid:ff04"));
    assert_eq!(d.linked("*@example.com", &[]).unwrap().place, Place::None);
    {
        let mut people = f.inside.people.lock().unwrap();
        let another = people[0].clone();
        people.extend(vec![another; 35]);
    }
    assert!(d.linked("noor@example.com", &[]).is_err());
    f.away(true);
    assert!(d.linked("noor@example.com", &[]).is_err());
}

#[test]
fn linked_admin_needs_a_group_name_not_only_commas() {
    let base = [("OIDC_ISSUER", "https://i.example"), ("OIDC_CLIENT_ID", "t"), ("OIDC_CLIENT_SECRET", "x"), ("PUBLIC_URL", "https://t.example"),
        ("LDAP_ADDRESS", "ldaps://ad.example.com"), ("LDAP_BASE", "dc=x"), ("LDAP_JOIN_PROVIDER", "true"), ("LDAP_JOIN_CLAIM", "email"), ("LDAP_JOIN_ATTRIBUTE", "mail"), ("LDAP_LINK_ADMIN", "true")];
    let of = |groups: Option<&str>| {
        crate::config::read(|n| {
            if n == "TRANSFER_ADMIN_GROUP" {
                return groups.map(String::from);
            }
            base.iter().find(|(k, _)| n == format!("TRANSFER_{k}")).map(|(_, v)| v.to_string())
        })
        .map(|s| s.admin_groups.len())
    };
    for none in [None, Some(""), Some("  "), Some(","), Some(" , ,\t")] {
        let said = of(none).unwrap_err();
        assert!(said.contains("LINK_ADMIN requires"), "{said}");
    }
    assert_eq!((of(Some("a")), of(Some("a, b"))), (Ok(1), Ok(2)));
}

#[test]
fn settings_that_cannot_be() {
    let base = [("LDAP_ADDRESS", "ldaps://ad.example.com"), ("LDAP_BASE", "dc=x")];
    let of = |more: &[(&str, &str)]| {
        let all: Vec<_> = base.iter().filter(|(k, _)| more.iter().all(|(m, _)| m != k)).chain(more).copied().collect();
        let s = crate::config::read(|n| all.iter().find(|(k, _)| n == format!("TRANSFER_{k}")).map(|(_, v)| v.to_string()))?;
        crate::directory::Directory::new(s.ldap.unwrap()).map(|_| ())
    };
    assert_eq!(of(&[]), Ok(()));
    assert_eq!(of(&[("LDAP_FILTER", "(&(objectClass=user)(!(userAccountControl:1.2.840.113556.1.4.803:=2)))"), ("LDAP_ADDRESS", "ldap://ad.example.com:389")]), Ok(()));
    for (k, v) in [
        ("LDAP_ADDRESS", "ad.example.com"),
        ("LDAP_ADDRESS", "ldaps://ad.example.com:x"),
        ("LDAP_ADDRESS", "ldaps://a@b"),
        ("LDAP_BASE", ""),
        ("LDAP_BIND_DN", "cn=x"),
        ("LDAP_FILTER", "objectClass=person"),
        ("LDAP_FILTER", "(a=b"),
        ("LDAP_ID_ATTRIBUTE", "a)(b"),
        ("LDAP_CA_CERT", "/there/is/no/such"),
        ("LDAP_STARTTLS", "maybe"),
        ("LDAP_USE_DISPLAY_NAME", "maybe"),
        ("LDAP_AD_SEARCH", "maybe"),
        ("LDAP_LINK_ADMIN", "true"),
        ("LDAP_JOIN_PROVIDER", "maybe"),
        ("LDAP_JOIN_PROVIDER", "true"),
        ("LDAP_DISPLAY_NAME_LOOKUPS", "email"),
        ("LDAP_DISPLAY_NAME_LOOKUPS", "email=mail)(uid=*"),
        ("LDAP_DISPLAY_NAME_LOOKUPS", "=mail"),
        ("LDAP_DISPLAY_NAME_LOOKUPS", "a=a,b=b,c=c,d=d"),
    ] {
        let said = of(&[(k, v)]).unwrap_err();
        assert!(said.contains("TRANSFER_LDAP"), "{said}");
    }
    let bare = of(&[("LDAP_ADDRESS", "ldap://ad.example.com"), ("LDAP_STARTTLS", "false")]).unwrap_err();
    assert!(bare.contains("STARTTLS"), "{bare}");
}

#[test]
fn linked_display_name_is_independent_of_login_and_admin_role() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    let vars = linked_directory(&f);
    {
        let mut people = f.inside.people.lock().unwrap();
        people[0][2].1 = "noor@corp";
        people[1][2].1 = "Bakker, N";
        people[4][3].1 = "noor3";
    }
    let s = p.server_with(&borrowed(&vars));
    let login = |sub: &str, admin: bool| {
        let groups = if admin { vec!["transfer-admins"] } else { vec![] };
        come(&p, &s, serde_json::json!({"sub":sub,"name":format!("{sub}@corp"),"email":"noor@example.com","groups":groups}), "")
    };
    let first = login("noor", false);
    let me = |cookie: &str| s.get_as(cookie, "/api/me").json::<Me>();
    assert_eq!(me(&first).name, "Bakker, N");
    let admin = login("noor2", true);
    let last = login("noor3", false);
    assert!(me(&admin).admin && !me(&last).admin && !me(&first).admin);
    for cookie in [&admin, &last, &first] {
        assert_eq!(me(cookie).name, "Bakker, N");
    }
    assert_eq!(s.post_as(&admin, "/api/admin/overview", &()).json::<Overview>().people[0].name, "Bakker, N");
    assert_eq!(s.post_as(&last, "/api/admin/overview", &()).why(), Why::Gone);
    // Temporary loss of useful display attributes must not undo the linked label.
    for entry in f.inside.people.lock().unwrap().iter_mut() {
        entry.retain(|(attr, _)| *attr != "displayName");
    }
    assert_eq!(me(&login("noor", false)).name, "Bakker, N");
}

#[test]
fn local_linked_label_needs_a_verified_directory_link_and_display_opt_in() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    let mut vars = linked_directory(&f);
    vars.push(("LDAP_LINKED_NAMES", r#"{"NOOR@example.com":"Bakker, N","other@example.com":"Unmatched"}"#.into()));
    let login = |s: &Running, sub: &str, email: &str, verified: bool| {
        let cookie = come(&p, s, serde_json::json!({"sub":sub,"name":"original","email":email,"email_verified":verified}), "");
        s.get_as(&cookie, "/api/me").json::<Me>()
    };
    let s = p.server_with(&borrowed(&vars));
    assert_eq!(login(&s, "one", "noor@example.com", true).name, "Bakker, N");
    assert_eq!(login(&s, "two", "Noor@example.com", true).name, "Bakker, N");
    assert_eq!(login(&s, "three", "noor@example.com", false).name, "original");
    assert_eq!(login(&s, "four", "other@example.com", true).name, "original");
    vars.retain(|(k, _)| *k != "LDAP_USE_DISPLAY_NAME");
    let other = p.server_with(&borrowed(&vars));
    assert_eq!(login(&other, "one", "noor@example.com", true).name, "original");
}

#[test]
fn admin_membership_is_checked_for_verified_links_at_each_sign_in() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    let mut vars = linked_directory(&f);
    let group = vec![("objectClass", "group"), ("sAMAccountName", "transfer-admins")];
    let member = ("memberOf", "cn=x,dc=x");
    {
        let mut people = f.inside.people.lock().unwrap();
        people.push(group.clone());
        people[0].push(member);
        people[3].push(member); // outside the eligible user filter
    }
    let check = |s: &Running, sub: &str, mail: &str, verified: bool, admin: bool| {
        let cookie = come(&p, s, serde_json::json!({"sub":sub,"email":mail,"email_verified":verified,"groups":[]}), "");
        assert_eq!(s.get_as(&cookie, "/api/me").json::<Me>().admin, admin);
        assert_eq!(s.post_as(&cookie, "/api/admin/overview", &()).status, if admin { 200 } else { 404 });
    };
    let mail = "noor@example.com";
    check(&p.server_with(&borrowed(&vars)), "noor2", mail, true, false);
    vars.push(("LDAP_LINK_ADMIN", "true".into()));
    vars.push(("OIDC_TRUST_EMAIL", "true".into()));
    let s = p.server_with(&borrowed(&vars));
    check(&s, "noor2", mail, true, true);
    check(&s, "noor3", "NOOR@example.com", true, true);
    check(&s, "else", "else@example.com", true, false);
    check(&s, "unverified", mail, false, false);
    f.inside.people.lock().unwrap()[0].pop();
    check(&s, "noor2", mail, true, false);
    f.inside.people.lock().unwrap()[1].push(member);
    check(&s, "noor", mail, true, true);
    f.inside.people.lock().unwrap().push(group);
    check(&s, "noor", mail, true, false);
    let direct = come(&p, &s, serde_json::json!({"sub":"noor","email":mail,"groups":["transfer-admins"]}), "");
    assert_eq!(s.post_as(&direct, "/api/admin/overview", &()).status, 200);
}

#[test]
fn any_of_several_admin_groups_counts_for_verified_links() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    let mut vars = linked_directory(&f);
    vars.push(("LDAP_LINK_ADMIN", "true".into()));
    {
        let mut people = f.inside.people.lock().unwrap();
        // The first name isn't in the directory, the second is there twice, nobody is in the third.
        for (name, dn) in [("twice", "cn=a,dc=x"), ("twice", "cn=b,dc=x"), ("empty", "cn=c,dc=x"), ("transfer-admins", "cn=x,dc=x")] {
            people.push(vec![("objectClass", "group"), ("sAMAccountName", name), ("distinguishedName", dn)]);
        }
        people[0].push(("memberOf", "cn=x,dc=x"));
    }
    let admin = |groups: &str, claimed: &[&str]| {
        let mut vars = vars.clone();
        vars.push(("ADMIN_GROUP", groups.into()));
        let s = p.server_with(&borrowed(&vars));
        let claims = serde_json::json!({"sub":"noor2","email":"noor@example.com","email_verified":true,"groups":claimed});
        let cookie = come(&p, &s, claims, "");
        s.get_as(&cookie, "/api/me").json::<Me>().admin
    };
    assert!(admin("missing,twice, ,empty,Transfer-Admins", &[]));
    assert!(!admin("missing,twice,empty", &[]));
    // By the claim alone, also when the others aren't in the directory.
    assert!(admin("missing,from-the-token", &["from-the-token"]));
}

#[test]
fn ad_suggestions_use_prefixes_and_keep_identity_checks_strict() {
    let f = directory(Tls::None, "localhost");
    f.inside.reject_scans.store(true, Ordering::SeqCst);
    {
        let mut people = f.inside.people.lock().unwrap();
        people[0].extend([("givenName", "Noor"), ("sn", "Bakker")]);
        people[1][2].1 = "Bakker, N";
        people[2].extend([("givenName", "Sam"), ("sn", "De Boer")]);
    }
    let mut vars = f.vars();
    let default = serve(&borrowed(&vars));
    let login = default.sign_in(person("alex"));
    let query = Search { text: "Bakker".into() };
    assert_eq!(default.post_as(&login, "/api/people", &query).why(), Why::NoDirectory);
    vars.push(("LDAP_AD_SEARCH", "true".into()));
    let s = serve(&borrowed(&vars));
    let login = s.sign_in(person("alex"));
    for (text, n) in [("Bakker", 2), ("Bakker, N", 2), ("Noor Bak", 1), ("Bakker Noor", 1), ("noor@exa", 1),
                      ("noor2@cor", 1), ("bakkern", 1), ("de boer sam", 1), ("sam de bo", 1), ("noorpool", 0),
                      ("akk", 0), (",,,", 0), ("***", 0), ("x)(objectClass=*", 0)] {
        assert_eq!(found(&s, &login, text).len(), n, "{text}");
    }
    f.inside.time_limit.store(true, Ordering::SeqCst);
    let partial = s.post_as(&login, "/api/people", &query).json::<Colleagues>();
    assert!(partial.more && partial.people.len() == 2);
    assert_eq!(s.post_as(&login, "/api/people", &Search { text: "nobody".into() }).why(), Why::NoDirectory);
    assert!(s.app.directory.as_ref().unwrap().linked("noor@example.com", &[]).is_err());
    let selected = vec![Whom::Known(partial.people[0].clone())];
    assert_eq!(sent(&s, &login, selected.clone()).err(), Some(Why::NoDirectory));
    f.inside.time_limit.store(false, Ordering::SeqCst);
    assert!(sent(&s, &login, selected).is_ok());
}

#[test]
fn an_admin_group_that_goes_wrong_does_not_stop_the_next() {
    let (p, f) = (provider(), directory(Tls::None, "localhost"));
    let mut vars = linked_directory(&f);
    vars.push(("LDAP_LINK_ADMIN", "true".into()));
    {
        let mut people = f.inside.people.lock().unwrap();
        for (name, dn) in [("good", "cn=good,dc=x"), ("nobody", "cn=nobody,dc=x")] {
            people.push(vec![("objectClass", "group"), ("sAMAccountName", name), ("distinguishedName", dn)]);
        }
        people[0].push(("memberOf", "cn=good,dc=x"));
    }
    for (groups, want) in [
        ("grp-refused,good", true),
        ("grp-silent,good", true),
        ("grp-hangup,good", true),
        ("grp-hangup1,grp-hangup2,good", true),
        // Never anyone by what went wrong.
        ("grp-hangup", false),
        ("nobody,grp-hangup", false),
        ("grp-refused,grp-hangup,nobody", false),
    ] {
        let mut vars = vars.clone();
        vars.push(("ADMIN_GROUP", groups.into()));
        let s = p.server_with(&borrowed(&vars));
        let claims = serde_json::json!({"sub":"noor2","email":"noor@example.com","email_verified":true,"groups":[]});
        let cookie = come(&p, &s, claims, "");
        assert_eq!(s.get_as(&cookie, "/api/me").json::<Me>().admin, want, "{groups}");
    }
}
