//! E-mail, with a small mail server that keeps what it gets.

use super::*;
use std::io::{BufRead, BufReader};

/// One that takes everything but what is for `full@…`. Gives its port, and each mail: who it is for, and its text.
type Got = Arc<Mutex<Vec<(String, String)>>>;
fn post_office() -> (String, Got) {
    let (port, got, _) = counting_post_office();
    (port, got)
}

/// And how often it was called.
fn counting_post_office() -> (String, Got, Arc<std::sync::atomic::AtomicUsize>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port().to_string();
    let got = Got::default();
    let (all, calls) = (got.clone(), Arc::new(std::sync::atomic::AtomicUsize::new(0)));
    let called = calls.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let (mut out, all) = (s.unwrap(), all.clone());
            called.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            std::thread::spawn(move || -> std::io::Result<()> {
                let mut lines = BufReader::new(out.try_clone()?).lines();
                let mut to = String::new();
                out.write_all(b"220 test\r\n")?;
                while let Some(Ok(line)) = lines.next() {
                    let say = match line.get(..4).unwrap_or("") {
                        "EHLO" => "250 test",
                        "RCPT" if line.contains("full@") => "550 5.2.2 full@example.com is full",
                        "RCPT" => {
                            to = line.split(['<', '>']).nth(1).unwrap().into();
                            "250 ok"
                        }
                        "DATA" => {
                            out.write_all(b"354 go\r\n")?;
                            let text: Vec<String> = lines.by_ref().map_while(Result::ok).take_while(|l| l != ".").collect();
                            all.lock().unwrap().push((to.clone(), text.join("\n")));
                            "250 ok"
                        }
                        "QUIT" => "221 bye",
                        _ => "250 ok",
                    };
                    out.write_all(format!("{say}\r\n").as_bytes())?;
                }
                Ok(())
            });
        }
    });
    (port, got, calls)
}

/// A mail server can take ten seconds before its first word: that is waited for once, not for each address.
#[test]
fn several_mails_go_over_one_connection() {
    let (port, got, calls) = counting_post_office();
    let s = with_mail(&port, &[]);
    let sam = s.sign_in(person("sam"));
    let (d, _) = s.send(&sam, terms(HOUR), &[("a.txt", b"x")]);
    let said = hows(mail(&s, &sam, &d.id, &["a@example.com", "b@example.com", "c@example.com", "full@example.com"]));
    // (Only one that is refused ends the connection.)
    assert_eq!(said, [Mailing::Sent, Mailing::Sent, Mailing::Sent, Mailing::Failed]);
    assert_eq!((count(&got), calls.load(std::sync::atomic::Ordering::SeqCst)), (3, 1));
}

fn with_mail(port: &str, more: &[(&str, &str)]) -> Running {
    let mut all = vec![("SMTP_HOST", "127.0.0.1"), ("SMTP_PORT", port), ("SMTP_TLS", "none"), ("MAIL_FROM", "Transflop <t@example.com>"), ("PUBLIC_URL", "https://t.example.com")];
    all.extend(more);
    serve(&all)
}

fn mail(s: &Running, cookie: &str, id: &str, to: &[&str]) -> Said {
    s.post_as(cookie, "/api/mail", &SendLink { id: id.into(), to: to.iter().map(|t| t.to_string()).collect() })
}

fn hows(a: Said) -> Vec<Mailing> {
    a.json::<Vec<Mailed>>().into_iter().map(|m| m.how).collect()
}

fn admin(s: &Running) -> String {
    s.sign_in(Person { admin: true, ..person("kim") })
}

fn count(got: &Got) -> usize {
    got.lock().unwrap().len()
}

/// The text of a mail as it is read: without the ends of lines that were put in for the way.
fn read(mail: &str) -> String {
    mail.replace("=\n", "").replace("=3D", "=")
}

#[test]
fn a_link_goes_to_who_may_get_it() {
    let (port, got) = post_office();
    let s = with_mail(&port, &[("MAIL_DOMAINS", "example.com")]);
    let (sam, noor) = (s.sign_in(person("sam")), s.sign_in(person("noor")));
    let me: Me = s.get_as(&sam, "/api/me").json();
    assert_eq!(me.mail, Some(vec!["example.com".to_string()]));
    let (d, _) = s.send(&sam, terms(HOUR), &[("a.txt", b"x")]);
    let how = hows(mail(&s, &sam, &d.id, &["Robin@Example.com", "robin@example.com", "x@evil-example.com", "x@sub.example.com", "robin", "full@example.com", "kim@example.com"]));
    assert_eq!(how, [Mailing::Sent, Mailing::NotAllowed, Mailing::NotAllowed, Mailing::NoAddress, Mailing::Failed, Mailing::Sent]);
    {
        let got = got.lock().unwrap();
        assert_eq!(got.iter().map(|g| g.0.to_lowercase()).collect::<Vec<_>>(), ["robin@example.com", "kim@example.com"]);
        let text = read(&got[0].1);
        assert!(text.contains(&format!("https://t.example.com/{}", d.id)) && text.contains("Open dag") && text.contains("Reply-To:") && text.contains("stuurt u bestanden"), "{text}");
        assert!(!text.contains("kim@"), "nobody sees who else got it");
    }
    // Only one's own, and nothing that isn't there.
    assert_eq!((mail(&s, &noor, &d.id, &["a@example.com"]).why(), mail(&s, "", &d.id, &["a@example.com"]).why()), (Why::Gone, Why::SignIn));
    assert_eq!((mail(&s, &sam, &d.id, &[]).why(), mail(&s, &sam, &d.id, &["a@example.com"; 21]).why()), (Why::Bad, Why::Bad));
    // What is behind a password isn't in the mail, and neither is the password.
    let (locked, _) = s.send(&sam, locked("geheim"), &[("a.txt", b"x")]);
    assert_eq!(hows(mail(&s, &sam, &locked.id, &["a@example.com"])), [Mailing::Sent]);
    let text = read(&got.lock().unwrap()[2].1);
    assert!(!text.contains("geheim") && !text.contains("Open dag") && !text.contains("concept") && text.contains("wachtwoord"), "{text}");
    assert_eq!(count(&got), 3);
}

#[test]
fn an_hour_has_an_end() {
    let (port, got) = post_office();
    let s = with_mail(&port, &[]);
    let sam = s.sign_in(person("sam"));
    let (d, _) = s.send(&sam, terms(HOUR), &[("a.txt", b"x")]);
    let all: Vec<String> = (0..20).map(|n| format!("a{n}@example.com")).collect();
    let all: Vec<&str> = all.iter().map(|a| a.as_str()).collect();
    for _ in 0..5 {
        assert!(hows(mail(&s, &sam, &d.id, &all)).iter().all(|h| *h == Mailing::Sent));
    }
    assert_eq!(mail(&s, &sam, &d.id, &["b@example.com"]).why(), Why::TooManyTries);
    assert_eq!(count(&got), 100);
}

#[test]
fn an_admin_says_where_mail_may_go() {
    let (port, got) = post_office();
    let s = with_mail(&port, &[("MAIL_DOMAINS", "example.com")]);
    let (sam, kim) = (s.sign_in(person("sam")), admin(&s));
    let (d, _) = s.send(&sam, terms(HOUR), &[("a.txt", b"x")]);
    let set = |cookie: &str, on, all: &[&str]| s.post_as(cookie, "/api/admin/mail", &MailRules { on, domains: all.iter().map(|d| d.to_string()).collect() });
    assert_eq!((set(&sam, true, &[]).why(), set(&kim, true, &["*.nl"]).why()), (Why::Gone, Why::Bad));
    // An older page that saves the limits doesn't know about e-mail: that leaves it as it was.
    let o: Overview = s.post_as(&kim, "/api/admin/overview", &()).json();
    assert_eq!(s.post_as(&kim, "/api/admin/limits", &Limits { warn_at: 70, ..o.limits }).status, 200);
    assert_eq!(s.app.mail.rules().unwrap().domains, ["example.com"]);
    assert_eq!(set(&kim, true, &["Example.nl"]).status, 200);
    assert_eq!(hows(mail(&s, &sam, &d.id, &["a@example.com", "a@example.nl"])), [Mailing::NotAllowed, Mailing::Sent]);
    // It is kept, and goes before the settings.
    let again = serve_on(s.data.clone(), &[("SMTP_HOST", "127.0.0.1"), ("SMTP_TLS", "none"), ("MAIL_FROM", "t@example.com"), ("PUBLIC_URL", "https://t.example.com")]);
    assert_eq!(again.app.mail.rules().unwrap(), MailRules { on: true, domains: vec!["example.nl".into()] });
    assert_eq!(set(&kim, false, &["example.nl"]).status, 200);
    assert_eq!(mail(&s, &sam, &d.id, &["a@example.nl"]).why(), Why::Gone);
    assert!(s.get_as(&sam, "/api/me").json::<Me>().mail.is_none());
    assert_eq!(count(&got), 1);
    // What can't be read doesn't let everything through: then it doesn't start.
    std::fs::write(s.data.0.join("data/mail"), "x").unwrap();
    let keys = Arc::new(crate::sealed::Keys::open(&s.data.0.join("data"), Some(&s.data.0.join("master")), None, false).unwrap());
    assert!(crate::mail::Mail::open(&s.data.0.join("data"), keys, None, false).is_err());
}

#[test]
fn an_owner_hears_what_happens() {
    let (port, got) = post_office();
    let s = with_mail(&port, &[("MAIL_ADMINS", "beheer@example.com"), ("PER_PERSON", "1000000")]);
    let (sam, kim) = (s.sign_in(person("sam")), admin(&s));
    let heard = |n: usize, word: &str| {
        settle(|| count(&got) >= n);
        let got = got.lock().unwrap();
        assert_eq!(got.len(), n);
        let (to, text) = (got[n - 1].0.to_lowercase(), read(&got[n - 1].1));
        assert!(text.contains(word) && text.contains("Auto-Submitted: auto-generated"), "{word}: {text}");
        to
    };
    // The first download by someone else, and no later one; not one's own.
    let (d, keys) = s.send(&sam, terms(HOUR), &[("a.txt", b"x")]);
    let at = format!("/d/{}/{}", d.id, keys[0]);
    s.get_as(&sam, &at);
    std::thread::scope(|all| {
        for _ in 0..4 {
            all.spawn(|| s.get(&at));
        }
    });
    assert_eq!(heard(1, "voor het eerst gedownload"), "sam@example.com");
    s.get(&at);
    s.app.mail.settle(crate::store::now() + 601);
    // What came in: at once, and what follows soon after it later and together.
    let r = s.post_as(&sam, "/api/ask", &terms(HOUR)).json::<Link>().id;
    for _ in 0..3 {
        let one: Draft = s.post("/api/draft", &NewDraft { request: Some(r.clone()), password: String::new() }).json();
        s.fill(&one, &[("b.txt", b"ja")]);
        assert_eq!(s.finish(&one, None).status, 200);
    }
    heard(2, "Er is 1 bestand binnengekomen");
    s.app.mail.settle(crate::store::now());
    s.app.mail.settle(crate::store::now() + 601);
    heard(3, "nog meer bestanden");
    // Asking an admin, and the answer.
    let l = Longer { id: d.id.clone(), keep: 61 * DAY, reason: "Lang project".into() };
    assert_eq!(s.post_as(&sam, "/api/longer", &l).status, 200);
    assert_eq!(heard(4, "langere bewaartijd"), "beheer@example.com");
    let all: Overview = s.post_as(&kim, "/api/admin/overview", &()).json();
    assert_eq!(s.post_as(&kim, "/api/admin/decide", &Decide { id: all.wishes[0].id.clone(), allow: true }).status, 200);
    assert_eq!(heard(5, "is goedgekeurd"), "sam@example.com");
    // Twice the storage goes by itself: the admins needn't know. Four times doesn't.
    let more = |times| assert_eq!(s.post_as(&sam, "/api/more-room", &MoreRoom { times, most: None, reason: "x".into() }).status, 200);
    more(2);
    more(4);
    // (About the same person within ten minutes: together with the next.)
    s.app.mail.settle(crate::store::now() + 1300);
    assert_eq!(heard(6, "meer opslagruimte"), "beheer@example.com");
    // Whoever doesn't want to hear it doesn't; a page that doesn't know the choice leaves it.
    assert_eq!(s.post_as(&sam, "/api/settings", &MySettings { mail: Some(false), ..Default::default() }).status, 200);
    assert_eq!(s.ask("POST", "/api/settings", &[(HEADER, "1"), ("Cookie", &sam)], br#"{"keep":null,"lock":"never"}"#).status, 200);
    let (d, keys) = s.send(&sam, terms(HOUR), &[("a.txt", b"x")]);
    s.get(&format!("/d/{}/{}", d.id, keys[0]));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(count(&got), 6);
}

#[test]
fn a_notice_stays_within_the_domains_and_speaks_the_language() {
    let (port, got) = post_office();
    let s = with_mail(&port, &[]);
    let (sam, noor) = (s.sign_in(person("sam")), s.sign_in(Person { email: "noor@elders.nl".into(), ..person("noor") }));
    s.get_as(&format!("{sam}; lang=en"), "/api/me");
    let fetch = |cookie: &str| {
        let (d, keys) = s.send(cookie, terms(HOUR), &[("a.txt", b"x")]);
        s.get(&format!("/d/{}/{}", d.id, keys[0]));
    };
    assert_eq!(s.post_as(&admin(&s), "/api/admin/mail", &MailRules { on: true, domains: vec!["example.com".into()] }).status, 200);
    fetch(&noor);
    fetch(&sam);
    settle(|| count(&got) == 1);
    let got = got.lock().unwrap();
    assert!(got[0].0.eq_ignore_ascii_case("sam@example.com") && read(&got[0].1).contains("downloaded for the first time"), "{}", got[0].1);
}

#[test]
fn without_a_mail_server() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let (d, _) = s.send(&sam, terms(HOUR), &[("a.txt", b"x")]);
    assert_eq!(mail(&s, &sam, &d.id, &["a@example.com"]).why(), Why::Gone);
    assert!(s.get_as(&sam, "/api/me").json::<Me>().mail.is_none());
    // One that is set but away: it is said, and nothing else suffers.
    let s = with_mail("9", &[]);
    let sam = s.sign_in(person("sam"));
    let (d, _) = s.send(&sam, terms(HOUR), &[("a.txt", b"x")]);
    assert_eq!(hows(mail(&s, &sam, &d.id, &["a@example.com", "b@example.com"])), [Mailing::Failed, Mailing::Failed]);
}

#[test]
fn custom_name_in_invitations_and_untitled_archives() {
    let dir = Scratch::new();
    std::fs::write(dir.0.join("branding.json"), r#"{"name":"Cloudpost"}"#).unwrap();
    let (port, got) = post_office();
    let s = with_mail(&port, &[("BRANDING_DIR", dir.0.to_str().unwrap())]);
    let sam = s.sign_in(person("sam"));
    let (d, _) = s.send(&sam, Terms { title: String::new(), ..terms(HOUR) }, &[("a.txt", b"x")]);
    assert_eq!(hows(mail(&s, &sam, &d.id, &["a@example.com"])), [Mailing::Sent]);
    let body = read(&got.lock().unwrap()[0].1);
    assert!(body.contains("Verstuurd met Cloudpost."), "{body}");
    for ext in ["zip", "tar.gz"] {
        let archive = s.get(&format!("/d/{}/all.{ext}", d.id));
        assert!(archive.header("Content-Disposition")[0].contains(&format!("Cloudpost.{ext}")));
    }
}
