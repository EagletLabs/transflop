//! Downloads and locked zips (plan 04), asked over the network.

use super::*;
use std::cell::RefCell;

/// A browser: keeps the cookies it gets, and sends each only where its path says.
struct Browser<'a> {
    s: &'a Running,
    /// Name, value, path.
    has: RefCell<Vec<[String; 3]>>,
}

impl<'a> Browser<'a> {
    fn new(s: &'a Running, cookie: &str) -> Browser<'a> {
        let has = cookie.split_once('=').map(|(n, v)| [n.to_string(), v.to_string(), "/".into()]);
        Browser { s, has: RefCell::new(has.into_iter().collect()) }
    }

    fn cookies(&self, to: &str) -> String {
        self.has.borrow().iter().filter(|c| to.starts_with(&c[2])).map(|c| format!("{}={}", c[0], c[1])).collect::<Vec<_>>().join("; ")
    }

    fn ask(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Said {
        let cookies = self.cookies(path);
        let a = self.s.ask(method, path, &[&[("Cookie", cookies.as_str())], headers].concat(), body);
        for c in a.header("Set-Cookie") {
            let (name, value) = c.split(';').next().unwrap().split_once('=').unwrap();
            let path = c.split(';').find_map(|p| p.trim().strip_prefix("Path=")).unwrap();
            let mut has = self.has.borrow_mut();
            has.retain(|h| h[0] != name || h[2] != path);
            has.push([name.into(), value.into(), path.into()]);
        }
        a
    }

    fn post<T: serde::Serialize>(&self, path: &str, what: &T) -> Said {
        self.ask("POST", path, &[(HEADER, "1")], &serde_json::to_vec(what).unwrap())
    }

    fn get(&self, path: &str) -> Said {
        self.ask("GET", path, &[], b"")
    }

    fn asks(&self, id: &str, keys: Option<&[String]>, how: How) -> Said {
        self.post("/api/ticket", &Ask { id: id.into(), keys: keys.map(<[_]>::to_vec), how })
    }

    /// Asks for a ticket and uses it.
    fn gets(&self, id: &str, keys: Option<&[String]>, how: How) -> (Ticket, Said) {
        let t: Ticket = self.asks(id, keys, how).json();
        let got = self.get(&format!("/t/{}", t.ticket));
        assert_eq!(got.status, 200);
        (t, got)
    }
}

pub(super) fn download(s: &Running, cookie: &str, id: &str, key: &str) -> Vec<u8> {
    Browser::new(s, cookie).gets(id, Some(&[key.to_owned()]), How::Plain).1.body
}

fn typed(p: &str) -> How {
    How::Locked(ZipPassword::Typed(p.into()))
}

/// Every file of a zip, by name; None: the password isn't right.
fn unzip(bytes: &[u8], password: &str) -> Option<Vec<(String, Vec<u8>)>> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    (0..zip.len())
        .map(|i| {
            assert!(zip.by_index_raw(i).unwrap().encrypted(), "every file is locked");
            let mut f = zip.by_index_decrypt(i, password.as_bytes()).ok()?;
            let mut v = Vec::new();
            f.read_to_end(&mut v).ok()?;
            Some((f.name().unwrap().to_string(), v))
        })
        .collect()
}

/// Bytes that look like chance: they can't be made smaller.
fn noise(n: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 32) as u8
    };
    (0..n).map(|_| next()).collect()
}

#[test]
fn a_locked_zip_opens_with_its_password_alone() {
    let s = serve(&[]);
    let big = noise(200_000);
    let files: [(&str, &[u8]); 4] = [("Foto's/2026/één.txt", b"hallo hallo hallo hallo"), ("Foto's/b.bin", &big), ("b.bin", b"klein"), ("leeg", b"")];
    let (sent, _) = s.send(&s.sign_in(person("sam")), Terms { title: "Open dag: foto's/verslag".into(), ..terms(HOUR) }, &files);
    let b = Browser::new(&s, "");
    let (t, got) = b.gets(&sent.id, None, typed("appel taart 9"));
    assert_eq!((t.name.as_str(), t.password), ("Open dag foto's verslag.zip", None));
    assert!(got.header("Content-Disposition")[0].contains("Open%20dag%20foto%27s%20verslag.zip"));
    let wanted: Vec<_> = files.iter().map(|(n, b)| (n.to_string(), b.to_vec())).collect();
    assert_eq!(unzip(&got.body, "appel taart 9").unwrap(), wanted);
    assert!(unzip(&got.body, "appel taart 8").is_none());
    assert!(!got.body.windows(5).any(|w| w == b"klein"));
    // As another program sees it, where there is one.
    let at = s.data.0.join("locked.zip");
    std::fs::write(&at, &got.body).unwrap();
    let seven = |args: &[&str]| std::process::Command::new("7zz").args(args).arg(&at).stdin(std::process::Stdio::null()).output();
    match seven(&["t", "-pappel taart 9"]) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => eprintln!("no 7zz here: not tried"),
        right => {
            assert!(right.unwrap().status.success());
            assert!(!seven(&["t", "-pappel taart 8"]).unwrap().status.success());
            let list = String::from_utf8(seven(&["l", "-slt", "-p"]).unwrap().stdout).unwrap();
            assert_eq!(list.matches("Method = AES-256").count(), 4, "{list}");
            assert!(list.contains("Path = Foto's/2026/één.txt"));
        }
    }
}

#[test]
fn which_password_a_zip_gets() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let (sent, keys) = s.send(&sam, terms(HOUR), &[("a.txt", b"een"), ("b.txt", b"twee")]);
    let (b, nobody) = (Browser::new(&s, &sam), Browser::new(&s, ""));
    let mine = || How::Locked(ZipPassword::Mine);
    // One the server makes: said once, another each time.
    let (t, got) = nobody.gets(&sent.id, Some(&keys[1..]), How::Locked(ZipPassword::Make));
    let made = t.password.unwrap();
    assert!(made.len() == 24 && t.name == "b.txt.zip");
    assert_eq!(unzip(&got.body, &made).unwrap(), [("b.txt".to_string(), b"twee".to_vec())]);
    assert_ne!(nobody.gets(&sent.id, None, How::Locked(ZipPassword::Make)).0.password, Some(made));
    // Their own: only for who is signed in and has one.
    assert_eq!((nobody.asks(&sent.id, None, mine()).why(), b.asks(&sent.id, None, mine()).why()), (Why::SignIn, Why::Bad));
    let set = |b: &Browser, p: Option<&str>| b.post("/api/zip-password", &p);
    assert_eq!(set(&nobody, Some("vastwoord1")).why(), Why::SignIn);
    let (long, too_long) = ("é".repeat(ZIP_PASSWORD_MOST), "x".repeat(ZIP_PASSWORD_MOST + 1));
    for (p, fit) in [("", false), ("zeven77", false), ("regel\neinde", false), (too_long.as_str(), false), ("acht8888", true), (&long, true)] {
        assert_eq!(set(&b, Some(p)).status, if fit { 200 } else { 400 });
        assert_eq!(nobody.asks(&sent.id, None, typed(p)).status, if fit { 200 } else { 400 });
    }
    assert_eq!(set(&b, Some("vastwoord1")).status, 200);
    let me = b.get("/api/me");
    assert!(me.json::<Me>().zip_password_set && !String::from_utf8_lossy(&me.body).contains("vastwoord1"));
    assert!(!s.on_the_disk("vastwoord1"));
    let (t, got) = b.gets(&sent.id, None, mine());
    assert!(t.password.is_none(), "it isn't sent back");
    assert_eq!(unzip(&got.body, "vastwoord1").unwrap().len(), 2);
    // What is asked for one download wins from the usual way.
    assert_eq!(b.post("/api/settings", &MySettings { lock: LockDownloads::Always, ..Default::default() }).status, 200);
    assert_eq!(b.gets(&sent.id, Some(&keys[..1]), How::Plain).1.body, b"een");
    assert_eq!(set(&b, None).status, 200);
    assert_eq!((b.get("/api/me").json::<Me>().zip_password_set, b.asks(&sent.id, None, mine()).why()), (false, Why::Bad));
}

#[test]
fn what_is_asked_is_what_comes() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let (sent, keys) = s.send(&sam, terms(HOUR), &[("map/a.txt", b"een"), ("map/A.txt", b"twee"), ("map", b"drie"), ("c.txt", b"vier")]);
    let b = Browser::new(&s, "");
    let tar = |bytes: &[u8]| tar::Archive::new(flate2::read::GzDecoder::new(bytes)).entries().unwrap().map(|e| e.unwrap().path().unwrap().to_string_lossy().to_string()).collect::<Vec<_>>();
    let all = ["map/a.txt", "map/A (2).txt", "map (2)", "c.txt"];
    let zip = |bytes: Vec<u8>| zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap().file_names().map(|n| n.unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(zip(b.gets(&sent.id, None, How::Plain).1.body), all);
    assert_eq!(zip(b.get(&format!("/d/{}/all.zip", sent.id)).body), all);
    let (t, got) = b.gets(&sent.id, None, How::TarGz);
    assert_eq!((t.name.as_str(), tar(&got.body)), ("Open dag.tar.gz", all.map(String::from).to_vec()));
    assert_eq!(tar(&b.get(&format!("/d/{}/all.tar.gz", sent.id)).body), all);
    // One as it is, two of them, one named twice.
    let (t, got) = b.gets(&sent.id, Some(&keys[3..]), How::Plain);
    assert_eq!((t.name.as_str(), got.body.as_slice()), ("c.txt", &b"vier"[..]));
    assert_eq!(zip(b.gets(&sent.id, Some(&[keys[3].clone(), keys[0].clone()]), How::Plain).1.body), ["map/a.txt", "c.txt"]);
    assert_eq!(b.gets(&sent.id, Some(&[keys[3].clone(), keys[3].clone()]), How::Plain).1.body, b"vier");
    // What isn't there: nothing, a file of another transfer, one still on its way up, a text.
    let (_, others) = s.send(&sam, terms(HOUR), &[("x", b"x")]);
    let more: Draft = s.post_as(&sam, &format!("/api/more?id={}", sent.id), &()).json();
    let coming = s.fill(&more, &[("nog niet", b"x")]);
    let text = s.post_as(&sam, "/api/text", &NewText { terms: terms(HOUR), text: "geheim".into() }).json::<Link>().id;
    assert_eq!(b.asks(&sent.id, Some(&[]), How::Plain).why(), Why::Bad);
    for keys in [&others, &coming, &vec![keys[0].clone(), "../note".into()]] {
        assert_eq!(b.asks(&sent.id, Some(keys), How::Plain).why(), Why::Gone);
    }
    assert_eq!((b.asks(&text, None, How::Plain).why(), b.asks("abcdefgh", None, How::Plain).why()), (Why::Gone, Why::Gone));
}

#[test]
fn a_ticket_is_for_once_soon_and_the_same_browser() {
    let s = serve(&[]);
    let (sam, noor) = (s.sign_in(person("sam")), s.sign_in(person("noor")));
    let (sent, _) = s.send(&sam, terms(HOUR), &[("a.txt", b"inhoud")]);
    let b = Browser::new(&s, "");
    let ticket = |b: &Browser| format!("/t/{}", b.asks(&sent.id, None, How::Plain).json::<Ticket>().ticket);
    let (first, second) = (ticket(&b), ticket(&b));
    // Another browser gets nothing, with a ticket of its own neither, and uses nothing up. Asking what it is neither.
    let other = Browser::new(&s, "");
    ticket(&other);
    let no = other.get(&first);
    assert_eq!((no.status, s.get(&first).status), (404, 404));
    assert!(String::from_utf8_lossy(&no.body).starts_with("Deze download"));
    let english = other.ask("GET", &first, &[("Cookie", "lang=en")], b"");
    assert!(english.status == 404 && String::from_utf8_lossy(&english.body).starts_with("This download"));
    assert_eq!(b.ask("HEAD", &first, &[], b"").status, 200);
    assert_eq!((b.get(&first).body, b.get(&second).body), (b"inhoud".to_vec(), b"inhoud".to_vec()), "two at once");
    assert_eq!((b.get(&first).status, b.get("/t/").status, b.get("/t/abc").status), (404, 404, 404), "used, or never there");
    // Over https with a cookie no other site can set.
    let (safe, https) = (Browser::new(&s, ""), [(HEADER, "1"), ("X-Forwarded-Proto", "https")]);
    let ask = Ask { id: sent.id.clone(), keys: None, how: How::Plain };
    let t = safe.ask("POST", "/api/ticket", &https, &serde_json::to_vec(&ask).unwrap());
    assert!(t.header("Set-Cookie")[0].starts_with("__Host-ticket=") && t.header("Set-Cookie")[0].contains("; Secure"));
    assert_eq!(safe.ask("GET", &format!("/t/{}", t.json::<Ticket>().ticket), &https, b"").body, b"inhoud");
    let late = ticket(&b);
    crate::tickets::too_late(&late[3..]);
    assert_eq!(b.get(&late).status, 404);
    // Someone else in the same browser.
    let as_sam = Browser::new(&s, &sam);
    let theirs = ticket(&as_sam);
    as_sam.has.borrow_mut()[0][1] = noor.split_once('=').unwrap().1.into();
    assert_eq!(as_sam.get(&theirs).status, 404);
    // Many at once with one ticket: one gets it.
    let one = ticket(&b);
    let cookies = b.cookies(&one);
    let start = std::sync::Barrier::new(6);
    let got = std::thread::scope(|on| {
        let all: Vec<_> = (0..6).map(|_| on.spawn(|| { start.wait(); s.get_as(&cookies, &one).status == 200 })).collect();
        all.into_iter().map(|h| h.join().unwrap()).filter(|g| *g).count()
    });
    assert_eq!(got, 1);
    // Whoever has the link can't let them pile up, and others aren't stopped by it.
    let (many, _) = s.send(&sam, terms(HOUR), &[("a.txt", b"x")]);
    let asked: Vec<_> = (0..101).map(|_| b.asks(&many.id, None, How::Plain).status).collect();
    assert!(asked[..100].iter().all(|a| *a == 200) && asked[100] == 409);
    assert_eq!(b.asks(&sent.id, None, How::Plain).status, 200);
}

#[test]
fn a_ticket_is_only_for_who_may_open_it() {
    let s = serve(&[]);
    let (sam, noor) = (s.sign_in(person("sam")), s.sign_in(person("noor")));
    let admin = s.sign_in(Person { admin: true, ..person("kim") });
    let (named, _) = s.send(&sam, Terms { who: Who::Named(vec!["noor".into()]), ..terms(HOUR) }, &[("a.txt", b"inhoud")]);
    let b = |c: &str| Browser::new(&s, c);
    let ask = |b: &Browser, id: &str| b.asks(id, None, How::Plain);
    assert_eq!((ask(&b(""), &named.id).why(), ask(&b(&admin), &named.id).why()), (Why::SignIn, Why::NotForYou));
    let hers = b(&noor);
    assert_eq!(hers.gets(&named.id, None, How::Plain).1.body, b"inhoud");
    // Taken off the list, or signed out, between asking and fetching.
    let t: Ticket = ask(&hers, &named.id).json();
    let change = |id: &str, terms| assert_eq!(s.post_as(&sam, "/api/change", &Change { id: id.into(), terms }).status, 200);
    change(&named.id, Terms { who: Who::Named(vec!["kim".into()]), ..terms(HOUR) });
    assert_eq!(hers.get(&format!("/t/{}", t.ticket)).status, 404);
    // With a password: the browser that gave it (its cookie doesn't come along to /t/), until there is another.
    let (sent, _) = s.send(&sam, locked("geheim"), &[("a.txt", b"inhoud")]);
    let anyone = b("");
    assert_eq!(ask(&anyone, &sent.id).why(), Why::PasswordNeeded);
    assert_eq!(anyone.post("/api/open", &Open { id: sent.id.clone(), password: "geheim".into() }).status, 200);
    assert_eq!(anyone.gets(&sent.id, None, How::Plain).1.body, b"inhoud");
    let t: Ticket = ask(&anyone, &sent.id).json();
    change(&sent.id, locked("anders"));
    assert_eq!(anyone.get(&format!("/t/{}", t.ticket)).status, 404);
    // Stopped in between.
    let own = b(&sam);
    let t: Ticket = ask(&own, &sent.id).json();
    assert_eq!(own.post("/api/stop", &id(&sent.id)).status, 200);
    assert_eq!(own.get(&format!("/t/{}", t.ticket)).status, 404);
}

#[test]
fn a_limit_holds_for_tickets_and_parts() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let big = noise(1_000_000);
    let (sent, keys) = s.send(&sam, Terms { limit: Some(2), ..terms(HOUR) }, &[("a.bin", &big), ("b.txt", b"b")]);
    let downloads = |i: usize| s.mine(&sam)[0].files.iter().find(|f| f.key == keys[i]).unwrap().downloads;
    // A part of a limited file is all of it, and counts as one: the rest without the end can't be had for nothing.
    let at = format!("/d/{}/{}", sent.id, keys[1]);
    let got = s.ask("GET", &at, &[("Range", "bytes=0-0")], b"");
    assert_eq!((got.status, got.header("Accept-Ranges")), (200, vec!["none"]));
    settle(|| downloads(1) == 1);
    // Tickets take nothing until they are used; then many at once never get more than the limit.
    let all: Vec<_> = (0..8).map(|i| {
        let b = Browser::new(&s, "");
        let t: Ticket = b.asks(&sent.id, Some(&keys[..1]), if i % 2 == 0 { How::Plain } else { typed("acht8888") }).json();
        let at = format!("/t/{}", t.ticket);
        (b.cookies(&at), at)
    }).collect();
    let start = std::sync::Barrier::new(all.len());
    let whole = std::thread::scope(|on| {
        let all: Vec<_> = all.iter().map(|(c, at)| on.spawn(|| { start.wait(); s.get_as(c, at).status })).collect();
        all.into_iter().map(|h| h.join().unwrap()).filter(|a| *a == 200).count()
    });
    assert!((1..=2).contains(&whole), "{whole}");
    settle(|| downloads(0) == whole as u32);
}

/// What came of a request, as it went over the line. (`until`: goes away after so many bytes.)
fn raw(s: &Running, asked: &str, until: usize) -> Vec<u8> {
    let mut c = std::net::TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    write!(c, "{asked}\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
    let mut got = Vec::new();
    c.take(until as u64).read_to_end(&mut got).unwrap();
    got
}

/// The last block on the disk is damaged: whoever made the whole zip first would send nothing of it.
#[test]
fn a_zip_goes_out_while_it_is_made_and_half_of_one_is_no_zip() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let big = noise(PIECE as usize);
    let (sent, keys) = s.send(&sam, once(), &[("a.bin", &big)]);
    let at = s.data.0.join("data/transfers").join(crate::store::folder(&sent.id)).join(&keys[0]);
    let mut there = std::fs::read(&at).unwrap();
    *there.last_mut().unwrap() ^= 1;
    std::fs::write(&at, there).unwrap();
    let b = Browser::new(&s, "");
    for (how, http) in [(typed("acht8888"), "1.1"), (typed("acht8888"), "1.0"), (How::TarGz, "1.1"), (How::TarGz, "1.0")] {
        let t: Ticket = b.asks(&sent.id, None, how).json();
        let path = format!("/t/{}", t.ticket);
        let got = raw(&s, &format!("GET {path} HTTP/{http}\r\nCookie: {}", b.cookies(&path)), usize::MAX);
        assert!(got.starts_with(b"HTTP/1.1 200") && got.len() > big.len() - 3 * BLOCK as usize, "{}", got.len());
        if http == "1.1" {
            assert!(got.ends_with(b"\r\nstop\r\n"));
        }
        // (The end of a zip starts with "PK", 5, 6.)
        assert!(!got.windows(4).any(|w| w == b"PK\x05\x06"));
    }
    // None of that was a download.
    assert_eq!(s.mine(&sam)[0].files[0].downloads, 0);
}

#[test]
fn a_zip_nobody_waited_for_does_not_count() {
    let s = serve(&[]);
    let big = noise(3 * PIECE as usize);
    let d = s.draft(&s.sign_in(person("sam")));
    let key = s.name(&d, &[("groot.bin", &big)]).json::<Vec<String>>().remove(0);
    for (i, p) in big.chunks(PIECE as usize).enumerate() {
        assert_eq!(s.piece(&d, &key, i * PIECE as usize, p).status, 200);
    }
    assert_eq!(s.finish(&d, Some(once())).status, 200);
    let b = Browser::new(&s, "");
    let t: Ticket = b.asks(&d.id, None, typed("acht8888")).json();
    let path = format!("/t/{}", t.ticket);
    assert_eq!(raw(&s, &format!("GET {path} HTTP/1.1\r\nCookie: {}", b.cookies(&path)), 1000).len(), 1000);
    // It is given back, and the next one gets all of it.
    settle(|| s.app.store.get(&d.id).is_some_and(|t| s.app.store.take(&t, &key).is_ok()));
    assert_eq!(unzip(&b.gets(&d.id, None, typed("acht8888")).1.body, "acht8888").unwrap()[0].1.len(), big.len());
    settle(|| s.open("", &d.id, "").status == 404);
}

#[test]
fn says_what_a_zip_leaves_out() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let (sent, keys) = s.send(&sam, once(), &[("a.txt", b"een"), ("b.txt", b"twee")]);
    let b = Browser::new(&s, "");
    let t = s.app.store.get(&sent.id).unwrap();
    // Its last download is on its way to someone else.
    let other = s.app.store.take(&t, &keys[0]).map_err(|_| "taken").unwrap();
    assert_eq!(b.asks(&sent.id, Some(&keys[..1]), How::Plain).why(), Why::Busy);
    let (told, got) = b.gets(&sent.id, None, typed("appel taart 9"));
    assert_eq!(told.left_out, 1);
    assert_eq!(unzip(&got.body, "appel taart 9").unwrap(), [("b.txt".to_string(), b"twee".to_vec())]);
    // Broken off there: it can be had after all.
    drop(other);
    assert_eq!(b.gets(&sent.id, None, typed("appel taart 9")).0.left_out, 0);
}
