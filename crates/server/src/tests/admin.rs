//! The admin's routes, asked over the network.

use super::*;
use crate::store::{folder, now};

const ROUTES: [&str; 11] = ["maintenance", "overview", "unread", "transfers", "decide", "decide-room", "room", "delete", "limits", "mail", "log"];

fn admin(s: &Running) -> String {
    s.sign_in(Person { admin: true, ..person("kim") })
}

fn overview(s: &Running, cookie: &str) -> Overview {
    s.post_as(cookie, "/api/admin/overview", &()).json()
}

fn held(s: &Running, cookie: &str) -> Vec<Held> {
    s.post_as(cookie, "/api/admin/transfers", &()).json()
}

fn log(s: &Running, cookie: &str, before: Option<u64>, most: u32) -> Vec<Event> {
    s.post_as(cookie, "/api/admin/log", &LogAsk { before, most }).json()
}

fn ask_longer(s: &Running, cookie: &str, id: &str, keep: Keep) {
    let l = Longer { id: id.into(), keep, reason: "Pas in januari terug".into() };
    assert_eq!(s.post_as(cookie, "/api/longer", &l).status, 200);
}

#[test]
fn only_for_admins() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let (sent, _) = s.send(&sam, terms(HOUR), &[("a.txt", b"inhoud")]);
    ask_longer(&s, &sam, &sent.id, 91 * DAY);
    let limits = s.app.store.limits();
    let changed = Limits { longest: DAY, ..limits.clone() };
    let bodies = |route: &str| match route {
        "decide" => serde_json::to_vec(&Decide { id: folder(&sent.id), allow: true }),
        "delete" => serde_json::to_vec(&id(&sent.id)),
        "limits" => serde_json::to_vec(&changed),
        "log" => serde_json::to_vec(&LogAsk { before: None, most: 10 }),
        _ => serde_json::to_vec(&()),
    }
    .unwrap();
    for (cookie, no) in [("", (401, Why::SignIn)), (sam.as_str(), (404, Why::Gone))] {
        // (One that doesn't exist says the same as one that does.)
        for route in ROUTES.into_iter().chain(["nothing", ""]) {
            let a = s.ask("POST", &format!("/api/admin/{route}"), &[(HEADER, "1"), ("Cookie", cookie)], &bodies(route));
            assert_eq!((a.status, a.why()), no, "{route}");
        }
    }
    // And nothing was done.
    assert!(s.app.store.limits() == limits && s.app.store.wishes().len() == 1 && s.app.store.list().len() == 1);
    let kim = admin(&s);
    for route in ROUTES {
        let path = format!("/api/admin/{route}");
        assert_eq!(s.ask("GET", &path, &[("Cookie", &kim)], b"").status, 405, "{route}");
        assert_eq!(s.ask("POST", &path, &[("Cookie", &kim)], &bodies(route)).status, 400, "{route}: from another site");
    }
    assert_eq!(s.post_as(&kim, "/api/admin/nothing", &()).why(), Why::Gone);
}

#[test]
fn what_an_admin_sees() {
    let s = serve(&[]);
    let (sam, noor, kim) = (s.sign_in(person("sam")), s.sign_in(person("noor")), admin(&s));
    let o = overview(&s, &kim);
    assert!((o.used, o.transfers, o.going) == (0, 0, 0) && o.wishes.is_empty() && o.people.is_empty());
    assert!(o.disk >= o.free && o.disk > 0);
    assert_eq!(o.days, [(now() / DAY * DAY, 0)]);
    let (soon, _) = s.send(&sam, terms(HOUR), &[("map/geheim plan.txt", b"0123456789"), ("b.txt", b"12345")]);
    let (late, _) = s.send(&noor, Terms { title: String::new(), ..terms(3 * DAY) }, &[("rapport.docx", &[7; 40])]);
    let text = s.post_as(&noor, "/api/text", &NewText { terms: Terms { message: "Het bericht".into(), ..terms(3 * DAY) }, text: "De tekst zelf".into() }).json::<Link>().id;
    let draft = s.draft(&sam);
    s.name(&draft, &[("c.txt", &[0; 100])]);
    ask_longer(&s, &sam, &soon.id, 91 * DAY);
    let o = overview(&s, &kim);
    assert_eq!((o.used, o.transfers, o.going), (15 + 40 + 13 + 100, 3, 15));
    assert_eq!(o.days.last().unwrap().1, o.used);
    let people: Vec<_> = o.people.iter().map(|p| (p.name.as_str(), p.transfers, p.used)).collect();
    assert_eq!(people, [("sam", 1, 115), ("noor", 2, 53)]);
    let w = &o.wishes[0];
    assert_eq!((w.id.as_str(), w.title.as_str(), w.owner.as_str(), w.size, w.keep, w.reason.as_str()), (folder(&soon.id).as_str(), "Open dag", "sam", 15, 91 * DAY, "Pas in januari terug"));
    let all = held(&s, &kim);
    let of = |id: &str| all.iter().find(|h| h.id == folder(id)).unwrap();
    assert_eq!(all.len(), 4);
    assert_eq!((of(&soon.id).title.as_str(), of(&soon.id).owner.as_str(), of(&soon.id).files, of(&soon.id).size, of(&soon.id).finished), ("Open dag", "sam", 2, 15, true));
    assert_eq!(of(&late.id).title, "rapport.docx", "without a title its first file");
    assert!(of(&text).what == What::Text && !of(&draft.id).finished);
    // An admin is a person like any other when it comes to opening: no route gives what is in it, nor the message.
    for route in ROUTES {
        let body = match route {
            "log" => serde_json::to_vec(&LogAsk { before: None, most: 100 }).unwrap(),
            _ => serde_json::to_vec(&id(&late.id)).unwrap(),
        };
        let got = s.ask("POST", &format!("/api/admin/{route}"), &[(HEADER, "1"), ("Cookie", &kim)], &body);
        let got = String::from_utf8_lossy(&got.body).to_string();
        for never in ["0123456789", "De tekst zelf", "Het bericht", "Van zaterdag", &draft.token] {
            assert!(!got.contains(never), "{route}: {never}");
        }
    }
    let (private, keys) = s.send(&sam, locked("wachtwoord"), &[("a.txt", b"inhoud")]);
    assert_eq!(s.open(&kim, &private.id, "").why(), Why::PasswordNeeded);
    assert_eq!(s.get_as(&kim, &format!("/d/{}/{}", private.id, keys[0])).status, 303);
}

#[test]
fn an_admin_decides_and_deletes() {
    let s = serve(&[]);
    let (sam, kim) = (s.sign_in(person("sam")), admin(&s));
    let (one, _) = s.send(&sam, terms(HOUR), &[("a.txt", b"een")]);
    let (two, _) = s.send(&sam, terms(HOUR), &[("b.txt", b"twee")]);
    let decide = |id: &str, allow| s.post_as(&kim, "/api/admin/decide", &Decide { id: folder(id), allow });
    assert_eq!(decide(&one.id, true).why(), Why::Gone, "nobody asked");
    ask_longer(&s, &sam, &one.id, 91 * DAY);
    ask_longer(&s, &sam, &two.id, 61 * DAY);
    assert_eq!((decide(&one.id, true).status, decide(&two.id, false).status), (200, 200));
    assert_eq!(decide(&one.id, false).why(), Why::Gone, "decided is decided");
    assert!(overview(&s, &kim).wishes.is_empty());
    let mine = s.mine(&sam);
    let of = |id: &str| mine.iter().find(|m| m.id == id).unwrap();
    assert!(of(&one.id).wish == Some((91 * DAY, Wish::Allowed)) && of(&one.id).expires > now() + 90 * DAY);
    assert!(of(&two.id).wish == Some((61 * DAY, Wish::Refused)) && of(&two.id).expires <= now() + HOUR);
    let delete = |what: &str| s.post_as(&kim, "/api/admin/delete", &id(&folder(what)));
    assert_eq!((delete(&one.id).status, delete(&one.id).why(), delete("nietdaar").why()), (200, Why::Gone, Why::Gone));
    assert_eq!(s.open("", &one.id, "").why(), Why::Gone);
    // What isn't finished can go too.
    let draft = s.draft(&sam);
    assert_eq!(delete(&draft.id).status, 200);
    assert_eq!(held(&s, &kim).iter().map(|h| h.id.as_str()).collect::<Vec<_>>(), [folder(&two.id)]);
}

#[test]
fn an_admin_changes_the_limits() {
    let s = serve(&[]);
    let (sam, kim) = (s.sign_in(person("sam")), admin(&s));
    let set = |longest, per_person, warn_at| s.post_as(&kim, "/api/admin/limits", &Limits { longest, per_person, warn_at, remove_old: true, double_after: Some(600) });
    for (longest, per_person, warn_at) in [(2 * DAY, None, 80), (0, None, 80), (DAY, Some(0), 80), (DAY, None, 0), (DAY, None, 101)] {
        assert_eq!(set(longest, per_person, warn_at).why(), Why::Bad, "{longest} {per_person:?} {warn_at}");
    }
    assert!(log(&s, &kim, None, 10).is_empty());
    assert_eq!(set(91 * DAY, Some(10), 80).status, 200);
    let l = overview(&s, &kim).limits;
    assert_eq!((l.longest, l.per_person, l.warn_at), (91 * DAY, Some(10), 80));
    assert!(s.get("/api/config").json::<Config>().keeps.contains(&(91 * DAY)));
    assert_eq!(s.name(&s.draft(&sam), &[("a", &[0; 11])]).why(), Why::OverQuota);
    // The same once more is no change; and only what changed is in the log.
    assert_eq!((set(91 * DAY, Some(10), 80).status, set(91 * DAY, None, 90).status), (200, 200));
    let said: Vec<String> = log(&s, &kim, None, 10).into_iter().map(|e| e.what).collect();
    assert_eq!(said, ["per_person=none warn_at=90", "longest=7862400 per_person=10"]);
    let s = serve_on(s.data.clone(), &[]);
    assert_eq!(s.app.store.limits().warn_at, 90);
}

#[test]
fn everything_that_happens_is_in_the_log() {
    let s = serve(&[]);
    let (sam, noor, kim) = (s.sign_in(person("sam")), s.sign_in(person("noor")), admin(&s));
    let last = |did: Did, who: &str, what: &str| {
        // (A download is noted just after its last byte.)
        settle(|| s.app.log.read(None, 1).first().is_some_and(|e| e.did == did));
        let e = log(&s, &kim, None, 1).remove(0);
        assert_eq!((e.did, e.who.as_str(), e.what.as_str()), (did, who, what));
        assert!(e.at.abs_diff(now()) <= 5);
    };
    let titled = |t: Terms, title: &str| Terms { title: title.into(), ..t };
    let (sent, keys) = s.send(&sam, titled(locked("geheim-1"), "Foto's"), &[("prive.txt", b"inhoud")]);
    last(Did::Sent, "sam", "Foto's");
    let given = s.open(&noor, &sent.id, "geheim-1").header("Set-Cookie")[0].split(';').next().unwrap().to_string();
    let at = format!("/d/{}/{}", sent.id, keys[0]);
    assert_eq!(s.get_as(&format!("{noor}; {given}"), &at).status, 200);
    last(Did::Downloaded, "noor", "Foto's");
    let c = Change { id: sent.id.clone(), terms: Terms { password: None, ..titled(terms(DAY), "Foto's 2") } };
    assert_eq!(s.post_as(&sam, "/api/change", &c).status, 200);
    last(Did::Changed, "sam", "Foto's 2");
    assert_eq!(s.get_as(&given, &format!("/d/{}/all.zip", sent.id)).status, 200);
    last(Did::Downloaded, "", "Foto's 2");
    ask_longer(&s, &sam, &sent.id, 91 * DAY);
    last(Did::AskedLonger, "sam", "Foto's 2");
    s.post_as(&kim, "/api/admin/decide", &Decide { id: folder(&sent.id), allow: false });
    last(Did::Refused, "kim", "Foto's 2");
    ask_longer(&s, &sam, &sent.id, 91 * DAY);
    s.post_as(&kim, "/api/admin/decide", &Decide { id: folder(&sent.id), allow: true });
    last(Did::Allowed, "kim", "Foto's 2");
    let text = s.post_as(&sam, "/api/text", &NewText { terms: titled(terms(HOUR), "Code"), text: "8461".into() }).json::<Link>().id;
    last(Did::Sent, "sam", "Code");
    assert_eq!(s.post_as(&noor, "/api/read-text", &Open { id: text, password: String::new() }).status, 200);
    last(Did::ReadText, "noor", "Code");
    let request = s.post_as(&sam, "/api/ask", &titled(terms(HOUR), "Formulieren")).json::<Link>().id;
    last(Did::Asked, "sam", "Formulieren");
    let answer: Draft = s.post_as(&noor, "/api/draft", &NewDraft { request: Some(request.clone()), password: String::new() }).json();
    s.fill(&answer, &[("f.txt", b"ja")]);
    assert_eq!(s.finish(&answer, None).status, 200);
    last(Did::Received, "noor", "Formulieren");
    s.post_as(&sam, "/api/stop", &id(&request));
    last(Did::Stopped, "sam", "Formulieren");
    s.post_as(&kim, "/api/admin/delete", &id(&folder(&sent.id)));
    last(Did::Deleted, "kim", "Foto's 2");
    s.post_as(&kim, "/api/admin/limits", &Limits { longest: DAY, per_person: None, warn_at: 80, remove_old: false, double_after: Some(600) });
    last(Did::Limits, "kim", "longest=86400 remove_old=false");
    // Page by page, each once, newest first.
    let mut all: Vec<Event> = Vec::new();
    loop {
        let some = log(&s, &kim, all.last().map(|e| e.number), 4);
        if some.is_empty() {
            break;
        }
        all.extend(some);
    }
    assert_eq!(all.iter().map(|e| e.number).collect::<Vec<_>>(), (1..=15).rev().collect::<Vec<_>>());
    // No password, no link, nothing of what is inside; and on the disk nothing at all.
    let said = serde_json::to_string(&all).unwrap();
    for never in ["geheim-1", "inhoud", "prive.txt", "8461", &sent.id, &sent.token, &keys[0], &request] {
        assert!(!said.contains(never), "{never}");
    }
    assert!(!s.on_the_disk("Formulieren") && !s.on_the_disk("noor"));
}

#[test]
fn the_log_and_the_days_have_their_time() {
    let s = serve(&[("LOG_DAYS", "30")]);
    let (sam, kim, t) = (s.sign_in(person("sam")), admin(&s), now());
    s.app.log.add_at(t - 31 * DAY, "sam", Did::Sent, "oud");
    s.app.log.add_at(t - 29 * DAY, "sam", Did::Sent, "nieuwer");
    s.send(&sam, terms(HOUR), &[("a.txt", &[1; 500])]);
    crate::usage::measure_at(&s.app, t - 2 * DAY);
    crate::usage::measure_at(&s.app, t);
    let said: Vec<String> = log(&s, &kim, None, 10).into_iter().map(|e| e.what).collect();
    assert_eq!(said, ["Open dag", "nieuwer"]);
    // It stays over a restart, and with something taken away the day keeps its most.
    let s = serve_on(s.data.clone(), &[]);
    let kim = admin(&s);
    s.app.store.list().iter().for_each(|n| drop(s.app.store.delete(&n.id)));
    let o = overview(&s, &kim);
    assert_eq!((o.used, o.days.iter().map(|d| d.1).collect::<Vec<_>>()), (0, vec![500, 500]));
}

#[test]
fn a_new_master_key_takes_the_log_and_the_days_along() {
    let s = serve(&[]);
    s.app.log.add_at(now() - 40 * DAY, "sam", Did::Sent, "eerder");
    s.send(&s.sign_in(person("sam")), terms(HOUR), &[("a.txt", b"inhoud")]);
    crate::usage::measure_at(&s.app, now() - DAY);
    let (data, old) = (s.data.clone(), s.data.0.join("old"));
    std::fs::rename(data.0.join("master"), &old).unwrap();
    std::fs::write(data.0.join("master"), crate::sealed::tests::new_key()).unwrap();
    let vars = |data: &Scratch, old: bool| {
        let at = |name: &str| data.0.join(name).to_string_lossy().to_string();
        let mut all = vec![("TRANSFER_DATA", at("data")), ("TRANSFER_WEB", at("web")), ("TRANSFER_ENCRYPTION_KEY_FILE", at("master"))];
        all.extend(old.then(|| ("TRANSFER_ENCRYPTION_OLD_KEY_FILE", at("old"))));
        crate::config::read(|n| all.iter().find(|(k, _)| *k == n).map(|(_, v)| v.clone())).unwrap()
    };
    // One of them can't be opened: the server doesn't start, and the old key stays needed.
    let months: Vec<_> = std::fs::read_dir(data.0.join("data/log")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(months.len(), 2);
    for file in months.iter().chain([&data.0.join("data/usage")]) {
        let whole = std::fs::read(file).unwrap();
        std::fs::write(file, "1 AAAA\n").unwrap();
        let why = App::new(vars(&data, true)).err().unwrap();
        assert!(why.contains("can't be moved to the new master key"), "{why}");
        assert!(App::new(vars(&data, false)).is_err());
        std::fs::write(file, whole).unwrap();
    }
    drop(App::new(vars(&data, true)).map_err(|e| panic!("{e}")));
    // The old key is no longer needed for anything.
    std::fs::remove_file(old).unwrap();
    let app = App::new(vars(&data, false)).unwrap();
    let said: Vec<_> = app.log.read(None, 10).into_iter().map(|e| (e.number, e.what)).collect();
    assert_eq!(said, [(2, "Open dag".to_string()), (1, "eerder".to_string())]);
    assert_eq!(app.usage.days(0, now()).iter().map(|d| d.1).collect::<Vec<_>>(), [6, 0]);
}

#[test]
fn what_could_not_be_read_is_said() {
    let s = serve(&[]);
    let sam = s.sign_in(person("sam"));
    let (one, _) = s.send(&sam, terms(HOUR), &[("a.txt", b"een")]);
    let unread = |s: &Running| s.post_as(&admin(s), "/api/admin/unread", &()).json::<Unread>();
    assert_eq!(unread(&s), Unread::default());
    let all = s.data.0.join("data/transfers");
    std::fs::write(all.join(folder(&one.id)).join("note"), "damaged").unwrap();
    std::fs::create_dir(all.join("eerder")).unwrap();
    std::fs::write(all.join("eerder/transfer.json"), "{}").unwrap();
    assert_eq!(unread(&serve_on(s.data.clone(), &[])), Unread { damaged: 1, old: 1 });
}

#[test]
fn more_room_for_one_person() {
    const LOG: u32 = 20;
    let s = serve(&[("PER_PERSON", "100")]);
    let (sam, noor, kim) = (s.sign_in(person("sam")), s.sign_in(person("noor")), admin(&s));
    let me = |who: &str| s.get_as(who, "/api/me").json::<Me>();
    let ask = |who: &str, times| s.post_as(who, "/api/more-room", &MoreRoom { times, most: None, reason: "Filmpjes".into() });
    let own = |who: &str, most| s.post_as(who, "/api/more-room", &MoreRoom { times: 0, most: Some(most), reason: String::new() });
    let decide = |who: &Person, allow| s.post_as(&kim, "/api/admin/decide-room", &Decide { id: who.id.clone(), allow });
    let set = |who: &Person, most| s.post_as(&kim, "/api/admin/room", &SetRoom { id: who.id.clone(), most });
    let later = |minutes: u64| crate::room::settle(&s.app, now() + minutes * 60);

    assert_eq!(ask("", 2).why(), Why::SignIn);
    let offers = |who: &str| me(who).room.offers.iter().map(|o| (o.times, o.most, o.after)).collect::<Vec<_>>();
    assert_eq!(offers(&sam), [(2, 200, Some(600)), (4, 400, None)]);
    me(&noor);
    assert_eq!((ask(&sam, 3).why(), ask(&sam, 0).why()), (Why::Bad, Why::Bad));

    // Twice: by itself after ten minutes, not sooner; and then it can be used.
    assert_eq!(ask(&sam, 2).status, 200);
    assert_eq!((me(&sam).most, me(&kim).waiting), (Some(100), 1));
    let w = overview(&s, &kim).rooms.remove(0);
    assert_eq!((w.name.as_str(), w.wants, w.most, w.reason.as_str()), ("sam", 200, Some(100), "Filmpjes"));
    assert!(w.by_itself.is_some_and(|at| at > now() + 590 && at <= now() + 600));
    later(9);
    assert_eq!(me(&sam).most, Some(100));
    assert_eq!(s.name(&s.draft(&sam), &[("a", &[0; 150])]).why(), Why::OverQuota);
    later(11);
    assert_eq!((me(&sam).most, me(&sam).room.asked.unwrap().state, me(&kim).waiting), (Some(200), Wish::Allowed, 0));
    assert_eq!(s.name(&s.draft(&sam), &[("a", &[0; 150])]).status, 200);
    let e = log(&s, &kim, None, LOG).remove(0);
    assert_eq!((e.who.as_str(), e.did, e.what.as_str()), ("", Did::RoomAllowed, "most=200 who=sam"));
    assert_eq!(ask(&sam, 2).why(), Why::Bad, "that is there already, and never becomes twice as much again");

    // Four times: only an admin, however long it takes.
    assert_eq!(ask(&sam, 4).status, 200);
    later(60 * 24 * 365);
    assert_eq!(me(&sam).most, Some(200));
    assert_eq!((decide(&person("sam"), true).status, me(&sam).most, me(&sam).room.offers.len()), (200, Some(400), 0));
    assert_eq!(decide(&person("sam"), false).why(), Why::Gone, "nothing waits any more");
    assert_eq!(decide(&person("nobody"), true).why(), Why::Gone);

    // An amount of their own: more than they have, also when that is four times already, and only by an admin.
    assert_eq!((own(&sam, 400).why(), own(&sam, MOST_ROOM + 1).why()), (Why::Bad, Why::Bad));
    assert_eq!(own(&sam, 450).status, 200);
    later(60 * 24 * 365);
    assert_eq!((me(&sam).most, me(&sam).room.asked.unwrap().by_itself), (Some(400), None));
    assert_eq!((decide(&person("sam"), true).status, me(&sam).most, me(&sam).room.own), (200, Some(450), true));

    // After a no, asking again waits for an admin too.
    ask(&noor, 2);
    assert_eq!(decide(&person("noor"), false).status, 200);
    later(11);
    assert_eq!((me(&noor).most, me(&noor).room.asked.unwrap().state), (Some(100), Wish::Refused));
    assert_eq!(ask(&noor, 2).status, 200);
    later(11);
    assert_eq!((me(&noor).most, me(&noor).room.offers[0].after), (Some(100), None));

    // What an admin fills in is what it is, also less than others get; and it answers what was asked.
    assert_eq!(set(&person("noor"), Some(0)).why(), Why::Bad);
    assert_eq!(set(&person("nobody"), Some(5)).why(), Why::Gone);
    assert_eq!(set(&person("noor"), Some(3000)).status, 200);
    assert_eq!((me(&noor).most, me(&noor).room), (Some(3000), Room { own: true, ..Room::default() }));
    set(&person("noor"), Some(50));
    assert_eq!(s.name(&s.draft(&noor), &[("a", &[0; 60])]).why(), Why::OverQuota);
    let people = overview(&s, &kim).people;
    let p = people.iter().find(|p| p.name == "noor").unwrap();
    assert!(p.most == Some(50) && p.own && p.used == 0, "also who has nothing there is in the list");
    assert!(!people.iter().find(|p| p.name == "kim").unwrap().own);
    set(&person("noor"), None);
    assert_eq!(me(&noor).most, Some(100));

    // Everyone gets more: who was allowed more never has less than that. And it is all there after a restart.
    s.app.store.set_limits(Limits { per_person: Some(1000), double_after: None, ..s.app.store.limits() }).unwrap();
    assert_eq!((me(&sam).most, me(&sam).room.offers[0].after), (Some(1000), None));
    s.app.store.set_limits(Limits { per_person: Some(100), ..s.app.store.limits() }).unwrap();
    let again = serve_on(s.data.clone(), &[]);
    assert_eq!(crate::room::most(&again.app.store.limits(), again.app.people.get(&person("sam").id).as_ref()), Some(450));
}

/// What the version before wrote has none of what came with this one.
#[test]
fn what_was_written_before_is_still_read() {
    let l: Limits = serde_json::from_str(r#"{"longest":604800,"per_person":10,"warn_at":80,"remove_old":true}"#).unwrap();
    assert_eq!(l.double_after, Some(600));
    let s = serve(&[]);
    let p = s.app.people.came(&person("sam")).unwrap();
    let mut old = serde_json::to_value(&p).unwrap();
    for new in ["room", "room_asked", "room_refused"] {
        old.as_object_mut().unwrap().remove(new).unwrap();
    }
    let p: crate::users::Profile = serde_json::from_value(old).unwrap();
    assert!(p.room.is_none() && p.room_asked.is_none() && !p.room_refused);
}

#[test]
fn maintenance_is_private_until_it_starts_and_survives_restarts() {
    use serde_json::{json, Value};
    let route = "/api/admin/maintenance";
    let s = serve(&[]);
    let kim = admin(&s);
    let t = now();
    let schedule = |message: &str, start, end| json!({"action":"set", "message":message, "start":start, "end":end});
    for bad in [schedule(" ", t, t + DAY), schedule("bad", t, t), schedule("late", t-60, t-1), schedule("bad", t+90, t+60), schedule(&"x".repeat(501), t, t+60)] {
        assert_eq!(s.post_as(&kim, route, &bad).why(), Why::Bad);
    }
    let future = schedule("Planned", t+600, t+DAY);
    assert_eq!(s.post_as(&kim, route, &future).status, 200);
    assert!(s.get("/api/maintenance").json::<Value>()["notice"].is_null());
    s.app.store.set_limits(Limits { warn_at: 69, ..s.app.store.limits() }).unwrap();
    let s = serve_on(s.data.clone(), &[]);
    let kim = admin(&s);
    assert_eq!(s.post_as(&kim, route, &json!({"action":"get"})).json::<Value>()["notice"]["message"], "Planned");
    assert_eq!(s.post_as(&kim, route, &schedule("  Hello  ", t, t+DAY)).status, 200);
    assert_eq!(s.get("/api/maintenance").json::<Value>()["notice"]["message"], "Hello");
    assert_eq!(s.post_as(&kim, route, &json!({"action":"clear"})).status, 200);
    assert!(s.get("/api/maintenance").json::<Value>()["notice"].is_null());
    assert_eq!(s.app.store.limits().warn_at, 69);
}
