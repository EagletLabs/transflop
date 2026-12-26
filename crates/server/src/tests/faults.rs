//! Each of these says what was promised, and fails as long as the fault is there (but for those called `holds_…`).

use super::*;
use crate::store::now;

fn noise(n: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 32) as u8
        })
        .collect()
}

fn big(s: &Running, d: &Draft, name: &str, bytes: &[u8]) {
    let key = s.name(d, &[(name, bytes)]).json::<Vec<String>>().remove(0);
    for (i, p) in bytes.chunks(PIECE as usize).enumerate() {
        assert_eq!(s.piece(d, &key, i * PIECE as usize, p).status, 200);
    }
}

fn admin(s: &Running) -> String {
    s.sign_in(Person { admin: true, ..person("kim") })
}

fn answer(s: &Running, r: &str) -> Said {
    s.post("/api/draft", &NewDraft { request: Some(r.into()), password: String::new() })
}

/// "Once": but who takes the zip and goes away after the first file has that file, and it counted for nothing.
#[test]
fn once_holds_for_a_file_out_of_a_broken_off_zip() {
    let s = serve(&[]);
    let (secret, tail) = (noise(5000), noise(12 * PIECE as usize + 5000).split_off(5000));
    let d = s.draft(&s.sign_in(person("sam")));
    let key = s.fill(&d, &[("geheim.bin", &secret)]).remove(0);
    big(&s, &d, "groot.bin", &tail);
    assert_eq!(s.finish(&d, Some(once())).status, 200);
    let mut had = 0;
    for _ in 0..5 {
        let mut c = std::net::TcpStream::connect(("127.0.0.1", s.port)).unwrap();
        write!(c, "GET /d/{}/all.zip HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n", d.id).unwrap();
        let mut got = Vec::new();
        c.take(20_000).read_to_end(&mut got).unwrap();
        had += usize::from(got.windows(secret.len()).any(|w| w == secret));
        // (Until the server noticed that they went away.)
        for _ in 0..100 {
            if s.app.store.get(&d.id).is_none_or(|t| !matches!(s.app.store.take(&t, &key), Err(Why::Busy))) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    let counted = s.app.store.get(&d.id).map(|t| t.note().files.iter().find(|f| f.key == key).map(|f| f.downloads));
    assert!(had <= 1, "the whole file was had {had} times; counted: {counted:?}");
}

/// "Admins see names, sizes and dates, never contents": but the list gives them the word that is the link.
#[test]
fn an_admin_cannot_open_what_the_list_shows() {
    let s = serve(&[]);
    s.send(&s.sign_in(person("sam")), terms(HOUR), &[("loon.txt", b"heel geheim")]);
    let kim = admin(&s);
    let all: Vec<Held> = s.post_as(&kim, "/api/admin/transfers", &()).json();
    let a = s.open(&kim, &all[0].id, "");
    assert_ne!(a.status, 200, "opened with the id of the list");
}

/// "Whoever gets hold of the data folder without the master key can't read files".
#[test]
fn a_folder_name_of_a_backup_opens_nothing() {
    let s = serve(&[]);
    s.send(&s.sign_in(person("sam")), terms(HOUR), &[("loon.txt", b"heel geheim")]);
    let folder = std::fs::read_dir(s.data.0.join("data/transfers")).unwrap().next().unwrap().unwrap();
    let id = folder.file_name().to_string_lossy().to_string();
    let key = std::fs::read_dir(folder.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).find(|n| n != "note").unwrap();
    let a = s.get(&format!("/d/{id}/{key}"));
    assert_ne!(a.body, b"heel geheim", "fetched from the running server with two names off the disk");
}

/// Someone with only the link of a request names a file and sends nothing of it.
#[test]
fn a_visitor_cannot_use_up_someones_room_with_nothing() {
    let s = serve(&[("PER_PERSON", "1000000")]);
    let sam = s.sign_in(person("sam"));
    let r = s.post_as(&sam, "/api/ask", &terms(HOUR)).json::<Link>().id;
    let d: Draft = answer(&s, &r).json();
    let file = NewFile { name: "a".into(), path: String::new(), size: 1_000_000, kind: String::new(), comment: String::new() };
    assert_eq!(s.draft_post(&d, &format!("/api/files?id={}", d.id), &vec![file]).status, 200);
    let t = s.post_as(&sam, "/api/text", &NewText { terms: terms(HOUR), text: "hallo".into() });
    assert_eq!(t.status, 200, "the owner can't send a word any more: {:?}", t.why());
}

/// The same, with as many answers as that can be on their way.
#[test]
fn a_visitor_cannot_close_a_request_for_others() {
    let s = serve(&[]);
    let r = s.post_as(&s.sign_in(person("sam")), "/api/ask", &terms(HOUR)).json::<Link>().id;
    for _ in 0..20 {
        assert_eq!(answer(&s, &r).status, 200);
    }
    let a = answer(&s, &r);
    assert_eq!(a.status, 200, "nobody else can answer for a day: {:?}", a.why());
}

/// Empty files with long names and notes: they would fill the memory, and count for nothing.
#[test]
fn what_is_typed_has_an_end() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let r = s.post_as(&sam, "/api/ask", &terms(HOUR)).json::<Link>().id;
    let one = NewFile { name: "n".repeat(255), path: vec!["p".repeat(249); 4].join("/"), size: 0, kind: "k".repeat(200), comment: String::new() };
    let send = |d: &Draft, n| s.draft_post(d, &format!("/api/files?id={}", d.id), &vec![one.clone(); n]);
    let d: Draft = answer(&s, &r).json();
    assert_eq!((send(&d, 1000).status, send(&d, 200).status, send(&d, 200).status), (400, 200, 400), "of one");
    // Notes that come at the end.
    let keys: Vec<String> = s.app.store.senders_note(&d.id, &d.token).unwrap().coming.iter().map(|f| f.key.clone()).collect();
    let long = Finish { terms: None, comments: keys.iter().map(|k| (k.clone(), "\u{1F600}".repeat(1000))).collect() };
    assert_eq!(s.draft_post(&d, &format!("/api/finish?id={}", d.id), &long).status, 400);
    let mut whole = 0;
    while whole < 100 {
        let d: Draft = answer(&s, &r).json();
        if send(&d, 280).status != 200 {
            break;
        }
        assert_eq!(s.finish(&d, None).status, 200);
        whole += 1;
    }
    assert!((1..5).contains(&whole), "of all answers together: {whole}");
    // Its owner still can.
    assert_eq!(s.post_as(&sam, "/api/text", &NewText { terms: terms(HOUR), text: "hallo".into() }).status, 200);
}

/// A login name someone chose that is another's address.
#[test]
fn a_login_name_is_no_address() {
    let s = serve(&[]);
    let t = Terms { who: Who::Named(vec!["boss@example.com".into()]), ..terms(HOUR) };
    let (d, _) = s.send(&s.sign_in(person("sam")), t, &[("a.txt", b"voor de baas")]);
    let eve = s.sign_in(Person { login: "boss@example.com".into(), ..person("eve") });
    assert_eq!(s.open(&eve, &d.id, "").status, 403);
}

/// "codexe.pdf" on the screen, a program on the disk.
#[test]
fn a_name_cannot_be_turned_around() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let r = s.post_as(&sam, "/api/ask", &terms(HOUR)).json::<Link>().id;
    let d: Draft = answer(&s, &r).json();
    s.fill(&d, &[("factuur\u{202E}fdp.exe", b"MZ")]);
    assert_eq!(s.finish(&d, None).status, 200);
    let name = s.open(&sam, &d.id, "").json::<Opened>().files[0].name.clone();
    assert!(!name.contains('\u{202E}'), "{name:?}");
}

/// One connection that says there is more to come of its health check.
#[test]
fn a_health_check_does_not_stop_the_server() {
    let s = serve(&[]);
    let mut c = std::net::TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    write!(c, "GET /healthz HTTP/1.1\r\nHost: x\r\nContent-Length: 5000\r\n\r\n").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let a = ureq::get(&format!("{}/api/config", s.at)).timeout(std::time::Duration::from_secs(3)).call();
    assert!(a.is_ok(), "nobody is answered while that connection is open");
}

/// Ten wrong ones a minute by anyone who has the link.
#[test]
fn a_stranger_cannot_shut_out_who_has_the_password() {
    let s = serve(&[("TRUST_PROXY", "true")]);
    let (d, _) = s.send(&s.sign_in(person("sam")), locked("goed"), &[("a.txt", b"x")]);
    let from = |ip: &str, password: &str| {
        let body = serde_json::to_vec(&Open { id: d.id.clone(), password: password.into() }).unwrap();
        s.ask("POST", "/api/open", &[(HEADER, "1"), ("X-Forwarded-For", ip)], &body).status
    };
    for _ in 0..10 {
        assert_eq!(from("192.0.2.1", "fout"), 401);
    }
    assert_eq!((from("192.0.2.1", "goed"), from("192.0.2.2", "goed")), (429, 200));
}

/// More at once than one visitor may have, while others still get an answer. And what doesn't stop the server: a length no
/// computer has the memory for, a head without an end, and a burst of connections that all stay open.
#[test]
fn one_visitor_cannot_stop_the_server() {
    let s = serve(&[("TRUST_PROXY", "true")]);
    let call = |head: &str| {
        let mut c = std::net::TcpStream::connect(("127.0.0.1", s.port)).unwrap();
        c.set_read_timeout(Some(std::time::Duration::from_secs(5))).unwrap();
        write!(c, "{head}\r\nHost: x\r\n").unwrap();
        c
    };
    // (Each says that a body comes, and then says nothing.)
    let slow: Vec<_> = (0..140)
        .map(|_| {
            let mut c = call("POST /api/open HTTP/1.1\r\nX-Forwarded-For: 192.0.2.1\r\nX-Transfer-Request: 1\r\nContent-Length: 5000");
            write!(c, "\r\n").unwrap();
            c
        })
        .collect();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let config = |ip: &str| s.ask("GET", "/api/config", &[("X-Forwarded-For", ip)], b"").status;
    assert_eq!((config("192.0.2.1"), config("192.0.2.2")), (503, 200));
    drop(slow);
    let mut c = call("GET / HTTP/1.1\r\nContent-Length: 1000000000000000");
    write!(c, "\r\n").unwrap();
    let mut c = call("GET / HTTP/1.1");
    let _ = c.write_all(&vec![b'a'; 100_000]);
    drop(c);
    for _ in 0..12 {
        let mut all: Vec<_> = (0..6).map(|_| call("GET /healthz HTTP/1.1")).collect();
        all.iter_mut().for_each(|c| write!(c, "\r\n").unwrap());
        for c in &mut all {
            let mut first = [0u8; 12];
            c.read_exact(&mut first).expect("no answer while other connections are open");
        }
    }
    assert_eq!(config("192.0.2.2"), 200);
}

/// Checked, and right: a change of the master key that stopped with any one thing not moved yet.
#[test]
fn holds_a_master_key_change_broken_off_anywhere() {
    fn files(at: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(at).unwrap().flatten() {
            if e.path().is_dir() { files(&e.path(), out) } else { out.push(e.path()) }
        }
    }
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let (d, keys) = s.send(&sam, terms(HOUR), &[("a.txt", b"inhoud")]);
    s.app.store.set_limits(Limits { warn_at: 70, ..s.app.store.limits() }).unwrap();
    crate::usage::measure_at(&s.app, now());
    let data = s.data.0.join("data");
    let mut all = Vec::new();
    files(&data, &mut all);
    let before: Vec<_> = all.iter().map(|f| (f.clone(), std::fs::read(f).unwrap())).collect();
    let (new, old) = (s.data.0.join("new"), s.data.0.join("master"));
    std::fs::write(&new, base64::engine::general_purpose::STANDARD.encode([9u8; 32])).unwrap();
    let open = |with_old: bool| {
        let keys = Arc::new(crate::sealed::Keys::open(&data, Some(&new), with_old.then_some(&*old), false)?);
        drop(keys);
        let vars = [("DATA", data.clone()), ("WEB", s.data.0.join("web")), ("ENCRYPTION_KEY_FILE", new.clone()), ("ENCRYPTION_OLD_KEY_FILE", old.clone())];
        App::new(crate::config::read(|n| vars.iter().filter(|(k, _)| with_old || *k != "ENCRYPTION_OLD_KEY_FILE").find(|(k, _)| format!("TRANSFER_{k}") == n).map(|(_, v)| v.to_string_lossy().into())).unwrap())
    };
    // The marks as they are in the middle of it: written by the first thing the server does.
    drop(crate::sealed::Keys::open(&data, Some(&new), Some(&old), false).unwrap());
    let middle = std::fs::read(data.join("key-mark.json")).unwrap();
    for (left, was) in &before {
        if left.ends_with("key-mark.json") {
            continue;
        }
        open(true).unwrap();
        std::fs::write(left, was).unwrap();
        std::fs::write(data.join("key-mark.json"), &middle).unwrap();
        assert!(open(false).is_err(), "the old key is still needed");
        let app = open(true).unwrap();
        assert_eq!(app.store.unread, 0, "{}", left.display());
        drop(app);
        let app = open(false).unwrap_or_else(|e| panic!("{}: {e}", left.display()));
        let mut got = Vec::new();
        app.store.read(&app.people, &app.store.get(&d.id).unwrap(), &keys[0]).unwrap().read_to_end(&mut got).unwrap();
        assert_eq!((got.as_slice(), app.store.limits().warn_at), (&b"inhoud"[..], 70));
    }
}
