//! The whole server, asked over the network as the page asks it.

mod admin;
mod branding;
mod directory;
mod downloads;
mod faults;
mod mail;
mod otel;
mod sign_in;

use crate::http::{take, App};
use crate::store::tests::{person, Scratch};
use crate::users::Person;
use base64::Engine;
use transflop_shared::api::*;
use transflop_shared::{Have, Keep, NewFile, Open, Problem, Why, HEADER, TOKEN_HEADER};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

const HOUR: Keep = 3600;
const DAY: Keep = 24 * HOUR;

pub struct Running {
    pub at: String,
    pub port: u16,
    pub app: Arc<App>,
    data: Arc<Scratch>,
}

/// A server with these settings (`TRANSFER_…`) and nobody signed in.
pub fn serve(vars: &[(&str, &str)]) -> Running {
    let data = Arc::new(Scratch::new());
    std::fs::create_dir_all(data.0.join("web")).unwrap();
    std::fs::write(data.0.join("web/index.html"), "<title>{brand}</title>?v=page").unwrap();
    std::fs::write(data.0.join("master"), base64::engine::general_purpose::STANDARD.encode([7u8; 32])).unwrap();
    serve_on(data, vars)
}

fn serve_on(data: Arc<Scratch>, vars: &[(&str, &str)]) -> Running {
    let mut all: Vec<(String, String)> = vars.iter().map(|(k, v)| (if k.starts_with("OTEL_") { k.to_string() } else { format!("TRANSFER_{k}") }, v.to_string())).collect();
    for (k, v) in [("DATA", "data"), ("WEB", "web"), ("ENCRYPTION_KEY_FILE", "master")] {
        all.push((format!("TRANSFER_{k}"), data.0.join(v).to_string_lossy().into()));
    }
    all.push(("TRANSFER_MIN_FREE".into(), "0".into()));
    let settings = crate::config::read(|n| all.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone())).unwrap();
    let app = Arc::new(App::new(settings).unwrap());
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let for_it = app.clone();
    std::thread::spawn(move || take(&server, &for_it));
    Running { at: format!("http://127.0.0.1:{port}"), port, app, data }
}

pub struct Said {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Said {
    pub fn header(&self, name: &str) -> Vec<&str> {
        self.headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str()).collect()
    }
    pub fn why(&self) -> Why {
        serde_json::from_slice::<Problem>(&self.body).unwrap().why
    }
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> T {
        assert_eq!(self.status, 200, "{}", String::from_utf8_lossy(&self.body));
        serde_json::from_slice(&self.body).unwrap()
    }
}

impl Running {
    pub fn ask(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Said {
        let agent = ureq::AgentBuilder::new().redirects(0).build();
        let mut r = agent.request(method, &format!("{}{path}", self.at));
        for (k, v) in headers {
            r = r.set(k, v);
        }
        let a = match if body.is_empty() && method != "POST" { r.call() } else { r.send_bytes(body) } {
            Ok(a) | Err(ureq::Error::Status(_, a)) => a,
            Err(e) => panic!("{e}"),
        };
        let status = a.status();
        // (A header that is there twice is named twice.)
        let names: std::collections::BTreeSet<String> = a.headers_names().into_iter().collect();
        let headers = names.iter().flat_map(|n| a.all(n).into_iter().map(|v| (n.clone(), v.to_string())).collect::<Vec<_>>()).collect();
        let mut body = Vec::new();
        a.into_reader().read_to_end(&mut body).unwrap();
        Said { status, headers, body }
    }

    /// Asks as someone (the cookie `sign_in` gave), or as nobody ("").
    pub fn post_as<T: serde::Serialize>(&self, cookie: &str, path: &str, what: &T) -> Said {
        self.ask("POST", path, &[(HEADER, "1"), ("Cookie", cookie)], &serde_json::to_vec(what).unwrap())
    }

    pub fn post<T: serde::Serialize>(&self, path: &str, what: &T) -> Said {
        self.post_as("", path, what)
    }

    pub fn get(&self, path: &str) -> Said {
        self.get_as("", path)
    }

    pub fn get_as(&self, cookie: &str, path: &str) -> Said {
        self.ask("GET", path, &[("Cookie", cookie)], b"")
    }

    /// Signs someone in. Gives their cookie.
    pub fn sign_in(&self, who: Person) -> String {
        format!("transfer={}", self.app.sessions.start(who, u64::MAX))
    }

    /// With a draft's word, as nobody.
    pub fn draft_post<T: serde::Serialize>(&self, d: &Draft, path: &str, what: &T) -> Said {
        self.ask("POST", path, &[(HEADER, "1"), (TOKEN_HEADER, &d.token)], &serde_json::to_vec(what).unwrap())
    }

    pub fn name(&self, d: &Draft, files: &[(&str, &[u8])]) -> Said {
        self.draft_post(d, &format!("/api/files?id={}", d.id), &new(files))
    }

    pub fn piece(&self, d: &Draft, key: &str, at: usize, bytes: &[u8]) -> Said {
        self.ask("POST", &format!("/api/piece?id={}&key={key}&at={at}", d.id), &[(HEADER, "1"), (TOKEN_HEADER, &d.token)], bytes)
    }

    /// Names files and sends them. Gives their keys.
    pub fn fill(&self, d: &Draft, files: &[(&str, &[u8])]) -> Vec<String> {
        let keys: Vec<String> = self.name(d, files).json();
        for ((_, bytes), key) in files.iter().zip(&keys) {
            assert_eq!(self.piece(d, key, 0, bytes).json::<Have>().have, bytes.len() as u64);
        }
        keys
    }

    pub fn finish(&self, d: &Draft, terms: Option<Terms>) -> Said {
        self.draft_post(d, &format!("/api/finish?id={}", d.id), &Finish { terms, comments: vec![] })
    }

    pub fn draft(&self, cookie: &str) -> Draft {
        self.post_as(cookie, "/api/draft", &NewDraft::default()).json()
    }

    /// Sends files as someone. Gives the transfer and the keys of its files.
    pub fn send(&self, cookie: &str, terms: Terms, files: &[(&str, &[u8])]) -> (Draft, Vec<String>) {
        let d = self.draft(cookie);
        let keys = self.fill(&d, files);
        assert_eq!(self.finish(&d, Some(terms)).json::<Link>().id, d.id);
        (d, keys)
    }

    pub fn open(&self, cookie: &str, id: &str, password: &str) -> Said {
        self.post_as(cookie, "/api/open", &Open { id: id.into(), password: password.into() })
    }

    pub fn mine(&self, cookie: &str) -> Vec<MyTransfer> {
        self.post_as(cookie, "/api/mine", &()).json::<Mine>().transfers
    }

    fn on_the_disk(&self, word: &str) -> bool {
        fn look(at: &std::path::Path, word: &[u8]) -> std::io::Result<bool> {
            for e in std::fs::read_dir(at)? {
                let at = e?.path();
                if if at.is_dir() { look(&at, word)? } else { std::fs::read(&at)?.windows(word.len()).any(|w| w == word) } {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        // (The server goes on meanwhile: when a file was just replaced by its next version, all is looked at again.)
        for _ in 0..100 {
            match look(&self.data.0.join("data"), word.as_bytes()) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::thread::sleep(std::time::Duration::from_millis(10)),
                found => return found.unwrap(),
            }
        }
        panic!("the files on the disk never stand still");
    }
}

pub fn new(files: &[(&str, &[u8])]) -> Vec<NewFile> {
    let of = |n: &str| n.rsplit_once('/').map(|(p, n)| (p.to_string(), n.to_string())).unwrap_or((String::new(), n.to_string()));
    files.iter().map(|(n, b)| NewFile { name: of(n).1, path: of(n).0, size: b.len() as u64, kind: "text/plain".into(), comment: "hoi".into() }).collect()
}

pub fn terms(keep: Keep) -> Terms {
    Terms { title: "Open dag".into(), message: "Van zaterdag.\nEen concept.".into(), keep, limit: None, who: Who::Anyone, password: Some(String::new()) }
}

fn once() -> Terms {
    Terms { limit: Some(1), ..terms(HOUR) }
}

fn locked(password: &str) -> Terms {
    Terms { password: Some(password.into()), ..terms(HOUR) }
}

fn id(id: &str) -> Id {
    Id { id: id.into() }
}

#[test]
fn recover_an_upload_from_my_transfers_without_its_token() {
    let s = serve(&[]);
    let owner = person("sam");
    let sam = s.sign_in(owner.clone());
    let d = s.draft(&sam);
    let keys = s.fill(&d, &[("folder/report.txt", b"report contents"), ("empty", b"")]);
    let at = format!("/d/{}/{}", d.id, keys[0]);
    assert_eq!(s.get(&at).status, 303);
    assert_eq!(s.open("", &d.id, "").why(), Why::Gone);
    let s = serve_on(s.data.clone(), &[]);
    let sam = s.sign_in(Person { other_owners: vec![owner.id], ..person("linked") });
    let admin = s.sign_in(Person { admin: true, ..person("other") });
    let get = |cookie| s.post_as(cookie, "/api/mine", &());
    let response = get(&sam);
    assert!(!String::from_utf8_lossy(&response.body).contains(&d.token));
    let mine = response.json::<Mine>();
    assert!(mine.transfers.is_empty() && mine.drafts.len() == 1);
    let draft = &mine.drafts[0];
    assert_eq!(draft.arrived, 15);
    assert_eq!(draft.files[0].path, "folder");
    assert_eq!(draft.files.len(), 2);
    assert!(draft.delete_at.abs_diff(crate::store::now() + 6 * HOUR) < 10);
    assert!(get(&admin).json::<Mine>().drafts.is_empty());
    let publish = PublishDraft { id: draft.id.clone(), keys, terms: once() };
    for (cookie, why) in [("", Why::SignIn), (admin.as_str(), Why::Gone)] {
        assert_eq!(s.post_as(cookie, "/api/publish-draft", &publish).why(), why);
        assert_eq!(s.post_as(cookie, "/api/discard-draft", &id(&d.id)).why(), why);
    }
    let link = s.post_as(&sam, "/api/publish-draft", &publish).json::<Link>();
    assert_eq!(link.id, d.id);
    assert!(link.expires.abs_diff(crate::store::now() + HOUR) < 5);
    assert!(get(&sam).json::<Mine>().drafts.is_empty());
    assert_eq!(s.mine(&sam)[0].terms.limit, Some(1));
    assert_eq!(s.post_as(&sam, "/api/publish-draft", &publish).why(), Why::Gone);
    assert_eq!(s.post_as(&sam, "/api/discard-draft", &id(&d.id)).why(), Why::Gone);
    assert_eq!(s.app.log.read(None, 100).iter().filter(|e| e.did == Did::Sent).count(), 1);
    assert_eq!(s.get(&at).body, b"report contents");
}

#[test]
fn recovered_links_obey_normal_sharing_settings_and_validate_terms() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let d = s.draft(&sam);
    let keys = s.fill(&d, &[("report.txt", b"private")]);
    let at = format!("/d/{}/{}", d.id, keys[0]);
    let mut publish = PublishDraft { id: d.id.clone(), keys, terms: terms(0) };
    assert_eq!(s.post_as(&sam, "/api/publish-draft", &publish).why(), Why::Bad);
    publish.terms = locked("geheim");
    assert_eq!(s.post_as(&sam, "/api/publish-draft", &publish).status, 200);
    assert_eq!(s.open("", &d.id, "").why(), Why::PasswordNeeded);
    assert_eq!(s.get(&at).status, 303);
    let opened = s.open("", &d.id, "geheim");
    let cookie = opened.header("Set-Cookie")[0].split(';').next().unwrap();
    assert_eq!(s.get_as(cookie, &at).body, b"private");
}

#[test]
fn partial_or_changed_uploads_cannot_be_published_and_can_be_discarded() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let d = s.draft(&sam);
    let keys: Vec<String> = s.name(&d, &[("incomplete", b"123")]).json();
    let publish = PublishDraft { id: d.id.clone(), keys: keys.clone(), terms: terms(HOUR) };
    assert_eq!(s.post_as(&sam, "/api/publish-draft", &publish).why(), Why::Bad);
    assert_eq!(s.piece(&d, &keys[0], 0, b"123").status, 200);
    s.fill(&d, &[("new", b"new file")]);
    assert_eq!(s.post_as(&sam, "/api/publish-draft", &publish).why(), Why::Busy);
    assert_eq!(s.open(&sam, &d.id, "").why(), Why::Gone);
    assert_eq!(s.app.store.used(), 11);
    assert_eq!(s.post_as(&sam, "/api/discard-draft", &id(&d.id)).status, 200);
    assert_eq!(s.app.store.used(), 0);
    assert_eq!(s.finish(&d, Some(terms(HOUR))).why(), Why::Gone);
}

#[test]
fn a_reply_to_a_file_request_is_never_an_outgoing_draft() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let request = s.post_as(&sam, "/api/ask", &terms(DAY)).json::<Link>();
    let d = s.post("/api/draft", &NewDraft { request: Some(request.id), password: String::new() }).json::<Draft>();
    let keys = s.fill(&d, &[("reply", b"hello")]);
    assert!(s.post_as(&sam, "/api/mine", &()).json::<Mine>().drafts.is_empty());
    let publish = PublishDraft { id: d.id.clone(), keys, terms: terms(HOUR) };
    assert_eq!(s.post_as(&sam, "/api/publish-draft", &publish).why(), Why::Gone);
    assert_eq!(s.post_as(&sam, "/api/discard-draft", &id(&d.id)).why(), Why::Gone);
    assert_eq!(s.app.store.sweep(crate::store::now() + 7 * HOUR), 0);
    assert_eq!(s.finish(&d, None).status, 200);
}

#[test]
fn a_file_is_removed_while_it_is_on_its_way() {
    let s = serve(&[]);
    let d = s.draft(&s.sign_in(person("sam")));
    let bytes = vec![7u8; 2 * BLOCK as usize];
    let keys: Vec<String> = s.name(&d, &[("weg.bin", &bytes), ("blijft.txt", b"hallo")]).json();
    let mut c = std::net::TcpStream::connect(("127.0.0.1", s.port)).unwrap();
    write!(c, "POST /api/piece?id={}&key={}&at=0 HTTP/1.1\r\nHost: x\r\n{HEADER}: 1\r\n{TOKEN_HEADER}: {}\r\nContent-Length: {}\r\n\r\n", d.id, keys[0], d.token, bytes.len()).unwrap();
    c.write_all(&bytes[..BLOCK as usize]).unwrap();
    // (Once the server has it in hands, another piece of it is refused.)
    let busy = || {
        let r = s.piece(&d, &keys[0], 0, b"");
        r.status != 200 && r.why() == Why::Busy
    };
    settle(busy);
    assert!(busy(), "being refused doesn't let go of it for the one that sends");
    assert_eq!(s.draft_post(&d, &format!("/api/remove-file?id={}&key={}", d.id, keys[0]), &()).status, 200);
    assert_eq!(s.piece(&d, &keys[1], 0, b"hallo").json::<Have>().have, 5);
    s.finish(&d, Some(terms(HOUR))).json::<Link>();
    assert_eq!(s.open("", &d.id, "").json::<Opened>().files.len(), 1);
}

#[test]
fn a_file_goes_up_and_comes_down() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let d = s.draft(&sam);
    let keys = s.fill(&d, &[("../Foto's//2026/verslag é.txt", b"hallo wereld"), ("leeg.txt", b""), ("weg.txt", b"x")]);
    assert_eq!(s.draft_post(&d, &format!("/api/remove-file?id={}&key={}", d.id, keys[2]), &()).status, 200);
    assert_eq!(s.open(&sam, &d.id, "").why(), Why::Gone, "a draft can't be opened, not by its owner either");
    let f = Finish { terms: Some(terms(HOUR)), comments: vec![(keys[1].clone(), "niets in".into())] };
    let link: Link = s.draft_post(&d, &format!("/api/finish?id={}", d.id), &f).json();
    assert!(link.expires.abs_diff(crate::store::now() + HOUR) <= 5);
    let o: Opened = s.open("", &d.id, "").json();
    let got: Vec<_> = o.files.iter().map(|f| (f.path.as_str(), f.name.as_str(), f.size, f.comment.as_str())).collect();
    assert_eq!(got, [("Foto's/2026", "verslag é.txt", 12, "hoi"), ("", "leeg.txt", 0, "niets in")]);
    assert_eq!((o.what, o.title.as_str(), o.from.as_str(), o.mine), (What::Files, "Open dag", "sam", false));
    assert!(o.message.contains('\n') && s.open(&sam, &d.id, "").json::<Opened>().mine);
    let at = format!("/d/{}/{}", d.id, keys[0]);
    let got = s.get(&at);
    assert_eq!((got.status, got.body.as_slice()), (200, &b"hallo wereld"[..]));
    assert!(got.header("Content-Disposition")[0].contains("verslag%20%C3%A9.txt"));
    // On from where it was.
    let got = s.ask("GET", &at, &[("Range", "bytes=6-")], b"");
    assert_eq!((got.status, got.body.as_slice(), got.header("Content-Range")), (206, &b"wereld"[..], vec!["bytes 6-11/12"]));
    assert_eq!(s.get(&format!("/d/{}/{}", d.id, keys[1])).body, b"");
    // Its owner sees what was fetched.
    settle(|| s.mine(&sam)[0].files[0].downloads == 2);
    assert!(s.mine(&sam)[0].opened.is_some());
    // Every address of a transfer or a request is the page, with this version's mark in it.
    for path in [format!("/{}", d.id), format!("/ask/{}", d.id)] {
        let p = s.get(&path);
        assert!(p.status == 200 && !String::from_utf8_lossy(&p.body).contains("v=page"));
    }
}

#[test]
fn everything_at_once() {
    let s = serve(&[]);
    let big = vec![b'x'; 300_000];
    let (sent, _) = s.send(&s.sign_in(person("sam")), terms(HOUR), &[("a.txt", b"een"), ("a.txt", b"twee"), ("b.txt", &big)]);
    let z = s.get(&format!("/d/{}/all.zip", sent.id));
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(z.body)).unwrap();
    let mut read = |n: &str| {
        let mut v = Vec::new();
        zip.by_name(n).unwrap().read_to_end(&mut v).unwrap();
        v
    };
    assert_eq!((read("a.txt"), read("a (2).txt"), read("b.txt")), (b"een".to_vec(), b"twee".to_vec(), big.clone()));
    let t = s.get(&format!("/d/{}/all.tar.gz", sent.id));
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(&t.body[..]));
    let got: Vec<(String, u64)> = tar.entries().unwrap().map(|e| e.unwrap()).map(|e| (e.path().unwrap().to_string_lossy().to_string(), e.size())).collect();
    assert_eq!(got, [("a.txt".into(), 3), ("a (2).txt".into(), 4), ("b.txt".into(), 300_000)]);
}

#[test]
fn an_archive_is_dated_and_never_much_larger() {
    let s = serve(&[]);
    // (Bytes that look like chance.)
    let mut n = 0x9e37_79b9_7f4a_7c15u64;
    let noise: Vec<u8> = (0..2_000_000).map(|_| { n ^= n << 13; n ^= n >> 7; n ^= n << 17; (n >> 32) as u8 }).collect();
    let (sent, _) = s.send(&s.sign_in(person("sam")), terms(HOUR), &[("noise.bin", &noise)]);
    for what in ["zip", "tar.gz"] {
        let got = s.get(&format!("/d/{}/all.{what}", sent.id)).body;
        assert!(got.len() < 2_020_000, "{what}: {}", got.len());
        if what == "zip" {
            let mut zip = zip::ZipArchive::new(std::io::Cursor::new(got)).unwrap();
            assert!(zip.by_index(0).unwrap().last_modified().unwrap().year() >= 2026);
        }
    }
    let of = |t| { let d = crate::download::zip_date(t); (d.year(), d.month(), d.day(), d.hour(), d.minute()) };
    assert_eq!(of(1_798_070_700), (2026, 12, 24, 0, 5));
    assert_eq!(of(1_709_164_800), (2024, 2, 29, 0, 0));
    assert_eq!(of(1_735_689_599), (2024, 12, 31, 23, 59));
}

#[test]
fn a_password_guards_every_download() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let (sent, keys) = s.send(&sam, locked("geheim"), &[("a.txt", b"inhoud")]);
    assert_eq!(s.open("", &sent.id, "").why(), Why::PasswordNeeded);
    assert_eq!(s.open("", &sent.id, "fout").why(), Why::WrongPassword);
    // The file's own address, and everything at once, lead to the page that asks for it.
    let at = format!("/d/{}/{}", sent.id, keys[0]);
    for path in [at.clone(), format!("/d/{}/all.zip", sent.id), format!("/d/{}/all.tar.gz", sent.id)] {
        let d = s.get(&path);
        assert_eq!((d.status, d.header("Location")), (303, vec![format!("/{}", sent.id).as_str()]), "{path}");
        assert!(d.body.is_empty());
    }
    assert_eq!(s.get(&format!("{at}?preview=1")).status, 404);
    let o = s.open("", &sent.id, "geheim");
    assert_eq!(o.status, 200);
    let cookies = o.header("Set-Cookie");
    assert!(cookies.len() == 2 && cookies.iter().all(|c| c.contains("HttpOnly") && c.contains("SameSite=Strict")));
    let cookie = cookies[0].split(';').next().unwrap();
    assert_eq!(s.get_as(cookie, &at).body, b"inhoud");
    assert_eq!(s.get_as(cookie, &format!("{at}?preview=1")).body, b"inhoud");
    assert_eq!(s.open(cookie, &sent.id, "").status, 200);
    // It opens nothing else.
    let (other, others) = s.send(&sam, locked("anders"), &[("b.txt", b"x")]);
    assert_eq!(s.get_as(cookie, &format!("/d/{}/{}", other.id, others[0])).status, 303);
    // Its owner needs none, and sees that there is one, not which.
    assert_eq!(s.get_as(&sam, &at).body, b"inhoud");
    let m = s.mine(&sam).into_iter().find(|m| m.id == sent.id).unwrap();
    assert!(m.has_password && m.terms.password.is_none());
    // Another password: whoever gave the one before has to give the new one.
    let c = |password: Option<String>| Change { id: sent.id.clone(), terms: Terms { password, ..terms(HOUR) } };
    assert_eq!(s.post_as(&sam, "/api/change", &c(None)).status, 200);
    assert_eq!(s.open(cookie, &sent.id, "").status, 200, "as it was");
    assert_eq!(s.post_as(&sam, "/api/change", &c(Some("nieuw".into()))).status, 200);
    assert_eq!(s.open(cookie, &sent.id, "").why(), Why::PasswordNeeded);
    assert_eq!(s.post_as(&sam, "/api/change", &c(Some(String::new()))).status, 200);
    assert_eq!(s.open("", &sent.id, "").status, 200);
    // The password itself is nowhere on the disk, and the sender's word neither.
    assert!(!s.on_the_disk("geheim") && !s.on_the_disk(&other.token));
}

#[test]
fn once_is_once() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let (sent, keys) = s.send(&sam, once(), &[("a.txt", b"een"), ("b.txt", b"twee")]);
    let at = |i: usize| format!("/d/{}/{}", sent.id, keys[i]);
    // Asking what it is, or for a look, uses nothing up.
    assert_eq!(s.ask("HEAD", &at(0), &[], b"").status, 200);
    assert_eq!(s.get(&format!("{}?preview=1", at(0))).status, 404);
    assert_eq!(s.get(&at(0)).body, b"een");
    settle(|| s.get(&at(0)).status == 303);
    assert_eq!(s.open("", &sent.id, "").json::<Opened>().files.len(), 1);
    assert_eq!(s.get(&format!("/d/{}/all.zip", sent.id)).status, 200);
    settle(|| s.open("", &sent.id, "").status == 404);
    assert_eq!(s.app.store.used(), 0);
    // Its owner still sees that all was fetched, until it is stopped.
    assert!(s.mine(&sam)[0].files.iter().all(|f| f.downloads == 1 && f.last_download.is_some()));
    assert_eq!(s.post_as(&sam, "/api/stop", &id(&sent.id)).status, 200);
    assert!(s.app.store.list().is_empty());
}

/// (What follows a download happens just after its last byte.)
fn settle(done: impl Fn() -> bool) {
    for _ in 0..250 {
        if done() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("it didn't happen");
}

#[test]
fn a_broken_off_download_does_not_use_it_up() {
    let s = serve(&[]);
    let big = vec![7u8; 20_000_000];
    let d = s.draft(&s.sign_in(person("sam")));
    let key = s.name(&d, &[("groot.bin", &big)]).json::<Vec<String>>().remove(0);
    for (i, p) in big.chunks(PIECE as usize).enumerate() {
        assert_eq!(s.piece(&d, &key, i * PIECE as usize, p).status, 200);
    }
    assert_eq!(s.finish(&d, Some(once())).status, 200);
    let path = format!("/d/{}/{key}", d.id);
    {
        let mut c = std::net::TcpStream::connect(("127.0.0.1", s.port)).unwrap();
        write!(c, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        c.read_exact(&mut [0u8; 1000]).unwrap();
        // While it is on its way to one, another can't have it.
        assert_eq!(s.get(&path).status, 409);
    }
    settle(|| s.get(&path).body.len() == big.len());
    settle(|| s.open("", &d.id, "").status == 404);
}

#[test]
fn two_last_downloads_at_once_are_one() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let big = vec![7u8; 3_000_000];
    for _ in 0..5 {
        let (sent, keys) = s.send(&sam, Terms { limit: Some(2), ..terms(HOUR) }, &[("a.bin", &big)]);
        let at = format!("/d/{}/{}", sent.id, keys[0]);
        let start = std::sync::Barrier::new(8);
        let whole = std::thread::scope(|on| {
            let all: Vec<_> = (0..8).map(|_| on.spawn(|| { start.wait(); s.get(&at).body.len() == big.len() })).collect();
            all.into_iter().map(|h| h.join().unwrap()).filter(|w| *w).count()
        });
        assert!(whole <= 2, "{whole}");
        settle(|| s.app.store.get(&sent.id).is_none() || s.get(&at).status == 200);
    }
}

#[test]
fn what_is_refused() {
    let s = serve(&[("MAX_FILE_SIZE", "10"), ("MAX_TRANSFER_SIZE", "15"), ("REQUIRE_PASSWORD", "true")]);
    let sam = s.sign_in(person("sam"));
    let d = s.draft(&sam);
    assert_eq!(s.finish(&d, Some(locked("p"))).why(), Why::Bad, "nothing in it");
    assert_eq!(s.name(&d, &[("a", b"12345678901")]).why(), Why::FileTooBig);
    assert_eq!(s.name(&d, &[("a", b"123456789"), ("b", b"123456789")]).why(), Why::TransferTooBig);
    let first = s.fill(&d, &[("a", b"123456789")]);
    assert_eq!(s.name(&d, &[("b", b"123456789")]).why(), Why::TransferTooBig, "together with what was there");
    assert_eq!(s.name(&d, &[]).why(), Why::Bad);
    assert_eq!(s.name(&d, &[("..", b"x")]).why(), Why::Bad);
    assert_eq!(s.finish(&d, Some(terms(HOUR))).why(), Why::PasswordNeeded);
    let long = |n: usize| "x".repeat(n);
    for bad in [
        Terms { keep: 0, ..locked("p") },
        Terms { keep: 1234, ..locked("p") },
        Terms { keep: 61 * DAY, ..locked("p") },
        Terms { limit: Some(0), ..locked("p") },
        Terms { who: Who::SignedIn, ..locked("p") },
        Terms { title: long(MOST_TITLE + 1), ..locked("p") },
        Terms { message: long(MOST_MESSAGE + 1), ..locked("p") },
        Terms { who: Who::Named(vec![" ".into()]), ..locked("p") },
        Terms { who: Who::Named(vec!["x".into(); MOST_NAMED + 1]), ..locked("p") },
        locked(&long(1001)),
    ] {
        assert_eq!(s.finish(&d, Some(bad.clone())).why(), Why::Bad, "{bad:?}");
    }
    assert_eq!(s.finish(&d, None).why(), Why::Bad);
    let text = |text: String| s.post_as(&sam, "/api/text", &NewText { terms: locked("p"), text }).why();
    assert_eq!((text(" ".into()), text(long(MOST_TEXT + 1))), (Why::Bad, Why::Bad));
    assert_eq!(s.finish(&d, Some(locked("p"))).status, 200);
    let more: Draft = s.post_as(&sam, &format!("/api/more?id={}", d.id), &()).json();
    assert_eq!(s.draft_post(&more, &format!("/api/remove-file?id={}&key={}", d.id, first[0]), &()).why(), Why::Gone, "what was sent stays");
    // From another site: without the header nothing is done.
    assert_eq!(s.ask("POST", "/api/draft", &[("Cookie", &sam)], &serde_json::to_vec(&NewDraft::default()).unwrap()).status, 400);
    assert_eq!(s.ask("DELETE", "/", &[], b"").status, 405);
    for path in ["/../Cargo.toml", "/d/../../x", "/.br", "/d/a", "/a/b"] {
        let mut c = std::net::TcpStream::connect(("127.0.0.1", s.port)).unwrap();
        write!(c, "GET {path} HTTP/1.0\r\n\r\n").unwrap();
        let mut a = String::new();
        c.read_to_string(&mut a).unwrap();
        assert!(a.contains(" 404 "), "{path}: {a}");
    }
}

/// Every route that needs someone, as someone it isn't for: another person, an admin, and nobody.
#[test]
fn only_its_owner_does_anything_with_it() {
    let s = serve(&[]);
    let (sam, noor) = (s.sign_in(person("sam")), s.sign_in(person("noor")));
    let admin = s.sign_in(Person { admin: true, ..person("kim") });
    let (sent, keys) = s.send(&sam, Terms { who: Who::Named(vec!["SAM".into()]), ..terms(HOUR) }, &[("a.txt", b"inhoud")]);
    let request = s.post_as(&sam, "/api/ask", &terms(HOUR)).json::<Link>().id;
    let at = |id: &str| {
        let i = Id { id: id.into() };
        [
            ("/api/change".to_string(), serde_json::to_value(Change { id: id.into(), terms: terms(HOUR) }).unwrap()),
            (format!("/api/more?id={id}"), serde_json::Value::Null),
            ("/api/longer".into(), serde_json::to_value(Longer { id: id.into(), keep: 61 * DAY, reason: "r".into() }).unwrap()),
            ("/api/stop".into(), serde_json::to_value(i).unwrap()),
        ]
    };
    for (path, body) in at(&sent.id).into_iter().chain(at(&request)) {
        for other in [&noor, &admin] {
            assert_eq!(s.post_as(other, &path, &body).why(), Why::Gone, "{path}");
        }
        assert_eq!(s.post(&path, &body).why(), Why::SignIn, "{path}");
    }
    // One that doesn't exist is answered the same.
    for (path, body) in at("abcdefgh") {
        assert_eq!(s.post_as(&sam, &path, &body).why(), Why::Gone, "{path}");
    }
    for (path, body) in [
        ("/api/draft", serde_json::to_value(NewDraft::default()).unwrap()),
        ("/api/text", serde_json::to_value(NewText { terms: terms(HOUR), text: "t".into() }).unwrap()),
        ("/api/ask", serde_json::to_value(terms(HOUR)).unwrap()),
        ("/api/settings", serde_json::to_value(MySettings::default()).unwrap()),
        ("/api/mine", serde_json::Value::Null),
        ("/api/new-key", serde_json::Value::Null),
        ("/api/more-room", serde_json::to_value(MoreRoom { times: 2, most: None, reason: String::new() }).unwrap()),
    ] {
        assert_eq!(s.post(path, &body).why(), Why::SignIn, "{path}");
    }
    assert_eq!(s.get("/api/me").why(), Why::SignIn);
    // Opening and downloading: who isn't named gets nothing, an admin neither.
    let file = format!("/d/{}/{}", sent.id, keys[0]);
    for (who, why) in [(noor.as_str(), Why::NotForYou), (&admin, Why::NotForYou), ("", Why::SignIn)] {
        assert_eq!(s.open(who, &sent.id, "").why(), why);
        for path in [file.clone(), format!("/d/{}/all.zip", sent.id), format!("/d/{}/all.tar.gz", sent.id)] {
            assert_eq!(s.get_as(who, &path).status, 303, "{path}");
        }
        assert_eq!(s.get_as(who, &format!("{file}?preview=1")).status, 404);
    }
    assert!(s.mine(&noor).is_empty() && s.mine(&admin).is_empty() && s.mine(&sam).len() == 2);
    // A draft goes by its word alone: another's doesn't open it, and being signed in isn't enough.
    let (one, two) = (s.draft(&sam), s.draft(&noor));
    let wrong = Draft { id: one.id.clone(), token: two.token.clone() };
    assert_eq!(s.name(&wrong, &[("a", b"x")]).why(), Why::Gone);
    let key = s.fill(&one, &[("a", b"x")]).remove(0);
    for path in ["have", "remove-file"] {
        assert_eq!(s.draft_post(&wrong, &format!("/api/{path}?id={}&key={key}", one.id), &()).why(), Why::Gone);
        assert_eq!(s.post_as(&sam, &format!("/api/{path}?id={}&key={key}", one.id), &()).why(), Why::Gone);
    }
    assert_eq!(s.piece(&wrong, &key, 0, b"x").why(), Why::Gone);
    assert_eq!(s.finish(&wrong, Some(terms(HOUR))).why(), Why::Gone);
    // Its owner may do it all.
    assert_eq!(s.get_as(&sam, &file).body, b"inhoud");
    for (path, body) in at(&sent.id) {
        assert_eq!(s.post_as(&sam, &path, &body).status, 200, "{path}");
    }
    assert_eq!(s.open(&sam, &sent.id, "").why(), Why::Gone, "stopped");
    assert_eq!(s.get_as(&sam, &file).status, 303);
}

#[test]
fn a_text_is_read_once() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let make = || s.post_as(&sam, "/api/text", &NewText { terms: Terms { limit: Some(9), ..locked("p") }, text: "wachtwoord: é\n".into() }).json::<Link>().id;
    let t = make();
    let read = |t: &str, password: &str| s.post("/api/read-text", &Open { id: t.into(), password: password.into() });
    // Opening it shows only that there is one: a mail program that looks at links uses nothing up.
    let o: Opened = s.open("", &t, "p").json();
    assert!(o.what == What::Text && o.files.is_empty());
    assert!(s.mine(&sam)[0].opened.is_none(), "not read yet");
    let key = s.app.store.get(&t).unwrap().note().files[0].key.clone();
    let given = s.open("", &t, "p").header("Set-Cookie")[0].split(';').next().unwrap().to_string();
    for path in [format!("/d/{t}/all.zip"), format!("/d/{t}/{key}")] {
        assert_eq!(s.get_as(&given, &path).status, 303, "no other way to it");
    }
    assert_eq!(read(&t, "").why(), Why::PasswordNeeded);
    assert_eq!(read(&t, "p").json::<String>(), "wachtwoord: é\n");
    assert_eq!(read(&t, "p").why(), Why::Gone);
    assert_eq!(s.open("", &t, "p").why(), Why::Gone);
    let m = s.mine(&sam).remove(0);
    assert!(m.what == What::Text && m.opened.is_some() && m.files.is_empty());
    assert_eq!(s.app.store.used(), 0);
    // Many at once: one gets it.
    let t = make();
    let start = std::sync::Barrier::new(6);
    let got = std::thread::scope(|on| {
        let all: Vec<_> = (0..6).map(|_| on.spawn(|| { start.wait(); read(&t, "p").status == 200 })).collect();
        all.into_iter().map(|h| h.join().unwrap()).filter(|g| *g).count()
    });
    assert_eq!(got, 1);
}

#[test]
fn others_send_to_who_asked() {
    let s = serve(&[]);
    let (sam, noor) = (s.sign_in(person("sam")), s.sign_in(person("noor")));
    let r = s.post_as(&sam, "/api/ask", &locked("vraag")).json::<Link>().id;
    let asked = |password: &str| s.post("/api/asked", &Open { id: r.clone(), password: password.into() });
    assert_eq!(asked("").why(), Why::PasswordNeeded);
    assert_eq!(s.open("", &r, "vraag").why(), Why::Gone, "a request is no transfer");
    let a: Asked = asked("vraag").json();
    assert_eq!((a.title.as_str(), a.from.as_str()), ("Open dag", "sam"));
    let answer = |cookie: &str, password: &str| s.post_as(cookie, "/api/draft", &NewDraft { request: Some(r.clone()), password: password.into() });
    assert_eq!(answer("", "fout").why(), Why::WrongPassword);
    // Without signing in, and as someone.
    let (one, two): (Draft, Draft) = (answer("", "vraag").json(), answer(&noor, "vraag").json());
    let key = s.fill(&one, &[("formulier.txt", b"ja")]).remove(0);
    s.fill(&two, &[("b.txt", b"nee")]);
    assert_eq!(s.finish(&one, Some(terms(HOUR))).why(), Why::Bad, "its terms are who asked's");
    assert_eq!((s.finish(&one, None).status, s.finish(&two, None).status), (200, 200));
    let got: Vec<MyTransfer> = s.mine(&sam).into_iter().filter(|m| m.what == What::Received).collect();
    assert!(got.len() == 2 && got.iter().all(|m| m.request.as_deref() == Some(&r)));
    let from = |id: &str| got.iter().find(|m| m.id == id).unwrap().sender.clone();
    assert_eq!((from(&one.id), from(&two.id)), (None, Some("noor".into())));
    // Nobody else opens it: not who sent it either.
    assert!(s.mine(&noor).is_empty());
    assert_eq!((s.open("", &one.id, "vraag").why(), s.open(&noor, &two.id, "vraag").why()), (Why::SignIn, Why::Gone));
    let at = format!("/d/{}/{key}", one.id);
    assert_eq!((s.get(&at).status, s.get_as(&noor, &at).status, s.get_as(&sam, &at).body), (303, 303, b"ja".to_vec()));
    assert_eq!(s.draft_post(&one, &format!("/api/remove-file?id={}&key={key}", one.id), &()).why(), Why::Gone);
    // One that was stopped takes nothing any more, not from who was busy with it either. What came in stays.
    let late: Draft = answer("", "vraag").json();
    s.fill(&late, &[("c.txt", b"te laat")]);
    assert_eq!(s.post_as(&sam, "/api/stop", &id(&r)).status, 200);
    assert_eq!((asked("vraag").why(), answer("", "vraag").why(), s.finish(&late, None).why()), (Why::Gone, Why::Gone, Why::Gone));
    assert_eq!(s.mine(&sam).len(), 2);
}

#[test]
fn a_request_whose_time_is_over() {
    let s = serve(&[("RETENTIONS", "1,3600")]);
    let sam = s.sign_in(person("sam"));
    let r = s.post_as(&sam, "/api/ask", &terms(HOUR)).json::<Link>().id;
    let answer = || s.post("/api/draft", &NewDraft { request: Some(r.clone()), password: String::new() });
    let busy: Draft = answer().json();
    s.fill(&busy, &[("a", b"x")]);
    // (Only now short: on a busy computer what is above can take longer than a second.)
    assert_eq!(s.post_as(&sam, "/api/change", &Change { id: r.clone(), terms: terms(1) }).status, 200);
    std::thread::sleep(std::time::Duration::from_millis(2100));
    assert_eq!(answer().why(), Why::Gone);
    assert_eq!(s.app.store.sweep(crate::store::now()), 1);
    // Who had begun in time may end it.
    assert_eq!(s.finish(&busy, None).status, 200);
}

#[test]
fn a_restart_in_the_middle() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let bytes: Vec<u8> = (0..BLOCK * 2 + 5).map(|n| (n % 253) as u8).collect();
    let (sent, keys) = s.send(&sam, locked("p"), &[("a.txt", b"inhoud")]);
    let given = s.open("", &sent.id, "p").header("Set-Cookie")[0].split(';').next().unwrap().to_string();
    let d = s.draft(&sam);
    let key = s.name(&d, &[("b.bin", &bytes)]).json::<Vec<String>>().remove(0);
    assert_eq!(s.piece(&d, &key, 0, &bytes[..BLOCK as usize]).json::<Have>().have, BLOCK);
    let s = serve_on(s.data.clone(), &[]);
    // Nobody is signed in any more, and still the upload goes on.
    assert_eq!(s.get_as(&sam, "/api/me").why(), Why::SignIn);
    assert_eq!(s.draft_post(&d, &format!("/api/have?id={}&key={key}", d.id), &()).json::<Have>().have, BLOCK);
    assert_eq!(s.piece(&d, &key, BLOCK as usize, &bytes[BLOCK as usize..]).status, 200);
    assert_eq!(s.finish(&d, Some(terms(HOUR))).status, 200);
    assert_eq!(s.get(&format!("/d/{}/{key}", d.id)).body, bytes);
    assert_eq!(s.get_as(&given, &format!("/d/{}/{}", sent.id, keys[0])).body, b"inhoud", "the password was given before");
    assert_eq!(s.mine(&s.sign_in(person("sam"))).len(), 2);
}

#[test]
fn longer_settings_and_what_is_used() {
    let s = serve(&[("PER_PERSON", "100")]);
    let sam = s.sign_in(person("sam"));
    let admin = s.sign_in(Person { admin: true, ..person("kim") });
    let (sent, _) = s.send(&sam, terms(HOUR), &[("a.txt", b"0123456789")]);
    s.name(&s.draft(&sam), &[("b", &[0; 50])]);
    let me: Me = s.get_as(&sam, "/api/me").json();
    assert_eq!((me.transfers, me.used, me.most, me.admin, me.waiting), (1, 60, Some(100), false, 0));
    assert_eq!(s.name(&s.draft(&sam), &[("c", &[0; 41])]).why(), Why::OverQuota);
    // Longer, as an admin decides.
    let longer = |keep| s.post_as(&sam, "/api/longer", &Longer { id: sent.id.clone(), keep, reason: "In januari".into() });
    assert_eq!(longer(3 * DAY).why(), Why::Bad, "that can be chosen");
    assert_eq!(longer(91 * DAY).status, 200);
    assert_eq!(s.mine(&sam)[0].wish, Some((91 * DAY, Wish::Waiting)));
    assert_eq!((s.get_as(&admin, "/api/me").json::<Me>().waiting, s.get_as(&sam, "/api/me").json::<Me>().waiting), (1, 0));
    s.app.store.decide(&sent.id, false).unwrap();
    assert_eq!(s.mine(&sam)[0].wish, Some((91 * DAY, Wish::Refused)));
    longer(91 * DAY);
    s.app.store.decide(&sent.id, true).unwrap();
    let m = s.mine(&sam).remove(0);
    assert!(m.wish == Some((91 * DAY, Wish::Allowed)) && m.terms.keep == 91 * DAY && m.expires > crate::store::now() + 90 * DAY);
    // What was allowed stays when something else is changed.
    let c = Change { id: sent.id.clone(), terms: Terms { title: "Nieuw".into(), password: None, ..m.terms } };
    assert_eq!(s.post_as(&sam, "/api/change", &c).status, 200);
    assert_eq!((s.mine(&sam)[0].expires, s.mine(&sam)[0].terms.title.as_str()), (m.expires, "Nieuw"));
    // An admin's limits are what the page is told, and what holds.
    s.app.store.set_limits(Limits { longest: DAY, per_person: None, warn_at: 80, remove_old: true, double_after: Some(600) }).unwrap();
    let page: Config = s.get("/api/config").json();
    assert_eq!((page.keeps, page.usual_keep, page.longer[0]), (vec![HOUR, DAY], DAY, 3 * DAY));
    let set = |keep| s.post_as(&sam, "/api/settings", &MySettings { keep, lock: LockDownloads::Zips, mail: None });
    assert_eq!((set(Some(3 * DAY)).why(), set(Some(HOUR)).status), (Why::Bad, 200));
    let me: Me = s.get_as(&sam, "/api/me").json();
    assert_eq!((me.settings, me.most), (MySettings { keep: Some(HOUR), lock: LockDownloads::Zips, mail: None }, None));
}

#[test]
fn a_new_key_changes_nothing_for_anyone() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let (sent, keys) = s.send(&sam, terms(HOUR), &[("a.txt", b"inhoud")]);
    let before = s.get_as(&sam, "/api/me").json::<Me>().key_made;
    assert_eq!(s.post_as(&sam, "/api/new-key", &()).status, 200);
    assert!(s.get_as(&sam, "/api/me").json::<Me>().key_made > before);
    // (By its owner: that someone else had it is noted a second time, after it was counted.)
    assert_eq!(s.get_as(&sam, &format!("/d/{}/{}", sent.id, keys[0])).body, b"inhoud");
    assert!(!s.on_the_disk("inhoud") && !s.on_the_disk("a.txt") && !s.on_the_disk("Open dag"));
    // (This server goes on beside the next one: it has to be done counting, or both write the same note.)
    settle(|| s.mine(&sam)[0].files[0].downloads == 1);
    // Whose server stopped half way: the next start ends it.
    let sam = person("sam").id;
    let new = s.app.keys.new_person().unwrap();
    s.app.people.change(&sam, |p| {
        p.old_key = Some(std::mem::replace(&mut p.key, new));
        p.key_made += 1;
    })
    .unwrap();
    let s = serve_on(s.data.clone(), &[]);
    assert!(s.app.people.get(&sam).unwrap().old_key.is_none());
    assert_eq!(s.get(&format!("/d/{}/{}", sent.id, keys[0])).body, b"inhoud");
}

#[test]
fn webhooks_say_what_happened_and_no_password() {
    let hook = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let to = format!("http://{}/hook", hook.server_addr().to_ip().unwrap());
    let heard: Arc<Mutex<Vec<serde_json::Value>>> = Default::default();
    let hears = heard.clone();
    std::thread::spawn(move || {
        while let Ok(mut r) = hook.recv() {
            hears.lock().unwrap().push(serde_json::from_reader(r.as_reader()).unwrap());
            let _ = r.respond(tiny_http::Response::empty(200));
        }
    });
    let s = serve(&[("UPLOADED_WEBHOOK", &to), ("DOWNLOADED_WEBHOOK", &to)]);
    let (sent, keys) = s.send(&s.sign_in(person("sam")), locked("geheim"), &[("a.txt", b"x")]);
    settle(|| heard.lock().unwrap().len() == 1);
    let given = s.open("", &sent.id, "geheim").header("Set-Cookie")[0].split(';').next().unwrap().to_string();
    s.get_as(&given, &format!("/d/{}/{}", sent.id, keys[0]));
    settle(|| heard.lock().unwrap().len() == 2);
    let h = heard.lock().unwrap();
    assert_eq!((&h[0]["metadata"]["name"], &h[0]["metadata"]["sid"]), (&"a.txt".into(), &sent.id.as_str().into()));
    assert!(h[0]["metadata"].get("password").is_none());
    assert_eq!((&h[1]["fid"], &h[1]["file"]), (&sent.id.as_str().into(), &"a.txt".into()));
}

#[test]
fn another_master_key() {
    let s = serve(&[]);
    let (sent, keys) = s.send(&s.sign_in(person("sam")), terms(HOUR), &[("a.txt", b"inhoud")]);
    let (data, old) = (s.data.clone(), s.data.0.join("old"));
    std::fs::rename(data.0.join("master"), &old).unwrap();
    std::fs::write(data.0.join("master"), crate::sealed::tests::new_key()).unwrap();
    let at = format!("/d/{}/{}", sent.id, keys[0]);
    let given = [("ENCRYPTION_OLD_KEY_FILE", old.to_str().unwrap())];
    // A note that can't be read just then: the old key stays needed.
    let away = data.0.join("data/transfers").join(crate::store::folder(&sent.id)).join("note");
    let whole = std::fs::read(&away).unwrap();
    std::fs::write(&away, b"damaged").unwrap();
    serve_on(data.clone(), &given);
    let without = |d: &Scratch| crate::sealed::Keys::open(&d.0.join("data"), Some(&d.0.join("master")), None, false).is_ok();
    assert!(!without(&data));
    std::fs::write(&away, whole).unwrap();
    assert_eq!(serve_on(data.clone(), &given).get(&at).body, b"inhoud");
    assert!(without(&data));
    assert_eq!(serve_on(data.clone(), &[]).get(&at).body, b"inhoud");
}

#[test]
fn anonymous_uploads_are_opt_in_and_only_open_the_landing_page() {
    let provider = sign_in::provider();
    for enabled in [false, true] {
        let mut settings = vec![("OIDC_EARLY_LOGIN", "true")];
        if enabled {
            settings.push(("ANONYMOUS_UPLOADS", "true"));
        }
        let s = provider.server_with(&settings);
        let page = |path| s.ask("GET", path, &[("Accept", "text/html")], b"");
        assert_eq!(s.get("/api/config").json::<Config>().anonymous_uploads, enabled);
        if enabled {
            assert_eq!(page("/").status, 200);
        } else {
            assert_eq!(page("/").header("Location"), ["/sign-in?to=%2F"]);
            assert_eq!(s.post("/api/draft", &NewDraft::default()).why(), Why::SignIn);
        }
        assert_eq!(page("/mine").header("Location"), ["/sign-in?to=%2Fmine"]);
        assert_eq!(page("/ask/abc").status, 200);
        assert_eq!(page("/abc").status, 200);
        assert_eq!(s.post("/api/draft?personal=1", &NewDraft::default()).why(), Why::SignIn);
        assert_eq!(s.post("/api/mine", &()).why(), Why::SignIn);
        assert_eq!(s.post("/api/ask", &terms(HOUR)).why(), Why::SignIn);
    }
}

#[test]
fn anonymous_tokens_are_isolated_and_cannot_name_recipients() {
    let s = serve(&[("ANONYMOUS_UPLOADS", "true"), ("PER_PERSON", "1"), ("MAX_FILE_SIZE", "6")]);
    let first = s.draft("");
    let other = s.draft("");
    assert_eq!(s.name(&first, &[("large", b"1234567")]).why(), Why::FileTooBig);
    let keys = s.fill(&first, &[("small", b"secret")]);
    let wrong = Draft { id: first.id.clone(), token: other.token.clone() };
    assert_eq!(s.finish(&wrong, Some(terms(HOUR))).why(), Why::Gone);
    assert_eq!(s.name(&wrong, &[("extra", b"a")]).why(), Why::Gone);
    assert_eq!(s.draft_post(&wrong, &format!("/api/heartbeat?id={}", first.id), &()).why(), Why::Gone);
    assert_eq!(s.open("", &first.id, "").why(), Why::Gone);
    let admin = s.sign_in(Person { admin: true, ..person("sam") });
    assert!(s.post_as(&admin, "/api/mine", &()).json::<Mine>().drafts.is_empty());
    let publish = PublishDraft { id: first.id.clone(), keys: keys.clone(), terms: terms(HOUR) };
    assert_eq!(s.post_as(&admin, "/api/publish-draft", &publish).why(), Why::Gone);
    assert_eq!(s.post("/api/publish-draft", &publish).why(), Why::SignIn);
    let named = Terms { who: Who::Named(vec!["sam".into()]), ..terms(HOUR) };
    assert_eq!(s.finish(&first, Some(named)).why(), Why::SignIn);
    assert_eq!(s.finish(&first, Some(terms(HOUR))).json::<Link>().id, first.id);
    let rows = s.post_as(&admin, "/api/admin/transfers", &()).json::<Vec<Held>>();
    assert_eq!(rows.iter().filter(|h| h.anonymous && h.finished).count(), 1);
    assert!(s.app.log.read(None, 20).iter().any(|e| e.did == Did::Sent && e.who.is_empty()));
    let off = serve_on(s.data.clone(), &[]);
    assert_eq!(off.name(&other, &[("extra", b"a")]).why(), Why::SignIn);
    assert_eq!(off.get(&format!("/d/{}/{}", first.id, keys[0])).body, b"secret");
}

#[test]
fn only_anonymous_drafts_expire_after_ten_minutes_without_contact() {
    let settings = [("ANONYMOUS_UPLOADS", "true")];
    let s = serve(&settings);
    let guest = s.draft("");
    s.fill(&guest, &[("draft", b"draft")]);
    let sam = s.sign_in(person("sam"));
    let personal = s.draft(&sam);
    s.fill(&personal, &[("personal", b"keep")]);
    let beat = |d: &Draft| s.draft_post(d, &format!("/api/heartbeat?id={}", d.id), &());
    assert_eq!(beat(&personal).why(), Why::Gone);
    let before = crate::store::now();
    assert!(beat(&guest).json::<bool>());
    let after = crate::store::now();
    let s = serve_on(s.data.clone(), &settings);
    assert_eq!(s.app.store.sweep(before + 599), 0);
    assert_eq!(s.app.store.sweep(after + 600), 1);
    assert_eq!(s.finish(&guest, Some(terms(HOUR))).why(), Why::Gone);
    assert_eq!(s.app.store.mine(&person("sam")).1.len(), 1);
    assert_eq!(s.app.store.sweep(after + 6 * HOUR), 1);
}

#[test]
fn anonymous_session_limits_are_optional() {
    let off = serve(&[("MAX_ANONYMOUS_SESSION_SIZE", "invalid")]);
    assert_eq!(off.get("/api/config").json::<Config>().max_anonymous_session, None);
    let default = serve(&[("ANONYMOUS_UPLOADS", "true")]);
    assert_eq!(default.get("/api/config").json::<Config>().max_anonymous_session, Some(10 << 30));
    let unlimited = serve(&[("ANONYMOUS_UPLOADS", "true"), ("MAX_ANONYMOUS_SESSION_SIZE", "0")]);
    assert_eq!(unlimited.get("/api/config").json::<Config>().max_anonymous_session, None);
    let response = unlimited.post("/api/draft", &NewDraft::default());
    assert!(response.header("Set-Cookie").is_empty());
    assert_eq!(unlimited.name(&response.json(), &[("file", b"test")]).status, 200);
}

#[test]
fn anonymous_session_counts_across_transfers_before_bytes_arrive() {
    let s = serve(&[("ANONYMOUS_UPLOADS", "true"), ("MAX_ANONYMOUS_SESSION_SIZE", "6"), ("MAX_TRANSFER_SIZE", "5")]);
    let response = s.post("/api/draft", &NewDraft::default());
    let cookie = response.header("Set-Cookie")[0].split(';').next().unwrap();
    let first = response.json();
    assert_eq!(s.name(&first, &[("large", b"123456")]).why(), Why::TransferTooBig);
    s.fill(&first, &[("one", b"1234")]);
    assert_eq!(s.finish(&first, Some(terms(HOUR))).status, 200);
    let second = s.draft(cookie);
    assert_eq!(s.name(&second, &[("two", b"12"), ("three", b"3")]).why(), Why::AnonymousSessionTooBig);
    assert_eq!(s.name(&second, &[("two", b"12")]).status, 200);
    let denied = s.name(&s.draft(cookie), &[("three", b"3")]);
    assert_eq!(denied.status, 413);
    assert_eq!(denied.why(), Why::AnonymousSessionTooBig);
    assert_eq!(s.name(&s.draft(""), &[("other", b"12345")]).status, 200);
    let signed = format!("{cookie}; {}", s.sign_in(person("sam")));
    assert_eq!(s.name(&s.draft(&signed), &[("personal", b"12345")]).status, 200);
    s.app.store.sweep(crate::store::now() + crate::sessions::LONGEST + 1);
    assert_eq!(s.name(&s.draft(cookie), &[("later", b"1")]).status, 200);
}

#[test]
fn concurrent_drafts_share_one_anonymous_allowance() {
    let s = serve(&[("ANONYMOUS_UPLOADS", "true"), ("MAX_ANONYMOUS_SESSION_SIZE", "5")]);
    let response = s.post("/api/draft", &NewDraft::default());
    let a = response.json();
    let b = s.draft(response.header("Set-Cookie")[0].split(';').next().unwrap());
    std::thread::scope(|scope| {
        let first = scope.spawn(|| s.name(&a, &[("one", b"123")]).status);
        let second = s.name(&b, &[("two", b"123")]).status;
        let mut statuses = [first.join().unwrap(), second];
        statuses.sort();
        assert_eq!(statuses, [200, 413]);
    });
}
