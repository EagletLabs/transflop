//! Signing in (plan 01), asked over the network, with a provider made here.

use super::{serve, Running, Said};
use crate::store::now;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use transflop_shared::HEADER;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// (The provider sends the browser there; the tests go to the server's real address themselves.)
const PUBLIC: &str = "http://localhost:1";

#[derive(Default)]
struct Inside {
    dex: Option<String>,
    /// Claims put in the place of the usual ones.
    claims: Value,
    /// Fields put in the place of the usual ones in the description.
    about: Value,
    /// The code it gave, with the nonce and the challenge that came with it.
    codes: HashMap<String, (String, String)>,
    /// How often the server came with a code.
    exchanges: u32,
    /// How often it came where it was only redirected to.
    elsewhere: u32,
    /// The answer to a code, whatever it is: a status, a body and where to.
    instead: Option<(u16, String, String)>,
}

pub struct Provider {
    at: String,
    inside: Arc<Mutex<Inside>>,
}

fn pairs(query: &str) -> HashMap<String, String> {
    let plain = |t: &str| {
        let t = t.replace('+', " ");
        let mut parts = t.split('%');
        let mut out = parts.next().unwrap().as_bytes().to_vec();
        for p in parts {
            out.push(u8::from_str_radix(&p[..2], 16).unwrap());
            out.extend(&p.as_bytes()[2..]);
        }
        String::from_utf8(out).unwrap()
    };
    query.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), plain(v))).collect()
}

fn put(into: &mut Value, others: &Value) {
    for (k, v) in others.as_object().into_iter().flatten() {
        into[k] = v.clone();
    }
}

pub fn provider() -> Provider {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let at = format!("http://{}", server.server_addr().to_ip().unwrap());
    let inside: Arc<Mutex<Inside>> = Default::default();
    let (is, me) = (inside.clone(), at.clone());
    std::thread::spawn(move || {
        while let Ok(mut r) = server.recv() {
            let mut i = is.lock().unwrap();
            let (status, body, to) = if r.url() == "/.well-known/openid-configuration" {
                let mut about = json!({ "issuer": me, "authorization_endpoint": format!("{me}/auth?a=1"), "token_endpoint": format!("{me}/token") });
                put(&mut about, &i.about);
                (200, about.to_string(), String::new())
            } else if i.dex.is_some() && r.url().starts_with("/auth?") {
                assert!(r.url().contains("prompt=none"));
                i.dex = Some(format!("{me}{}", r.url()));
                (302, "redirect".into(), "/auth/saml?example=1".into())
            } else if r.url() == "/auth/saml?example=1" {
                let xml = format!(r#"<AuthnRequest xmlns="urn:oasis:names:tc:SAML:2.0:protocol" ID="abc" Destination="https://login.example/adfs/ls" AssertionConsumerServiceURL="{me}/callback"></AuthnRequest>"#);
                let request = base64::engine::general_purpose::STANDARD.encode(xml);
                let form = format!(r#"<form method="post" action="https://login.example/adfs/ls"><input name="SAMLRequest" value="{request}"><input name="RelayState" value="abc"></form>"#);
                (200, form, String::new())
            } else if r.url() == "/token" {
                i.exchanges += 1;
                let mut form = String::new();
                r.as_reader().read_to_string(&mut form).unwrap();
                i.instead.clone().unwrap_or_else(|| (200, i.token(&me, &pairs(&form)), String::new()))
            } else {
                i.elsewhere += 1;
                (200, "{}".into(), String::new())
            };
            let status = if body.is_empty() { 400 } else { status };
            let mut a = tiny_http::Response::from_string(body).with_status_code(status);
            if !to.is_empty() {
                a = a.with_header(crate::http::header("Location", &to));
            }
            let _ = r.respond(a);
        }
    });
    Provider { at, inside }
}

impl Inside {
    /// As a real one: only for a code it gave, once, to who has the secret and what the challenge was made of.
    fn token(&mut self, me: &str, form: &HashMap<String, String>) -> String {
        let is = |name: &str, v: &str| form.get(name).map(String::as_str) == Some(v);
        let Some((nonce, challenge)) = form.get("code").and_then(|c| self.codes.remove(c)) else { return String::new() };
        let proof = URL_SAFE_NO_PAD.encode(Sha256::digest(form["code_verifier"].as_bytes()));
        if proof != challenge || !is("client_id", "transfer") || !is("client_secret", "ge&heim") || !is("grant_type", "authorization_code") || !is("redirect_uri", &format!("{PUBLIC}/oidc-callback")) {
            return String::new();
        }
        let mut claims = json!({ "iss": me, "aud": "transfer", "exp": now() + 3600, "nonce": nonce, "sub": "sub-1", "name": "sam.deboer@example.com",
                                 "email": "sam@example.com", "email_verified": true, "groups": ["users"] });
        put(&mut claims, &self.claims);
        json!({ "access_token": "x", "token_type": "bearer", "id_token": format!("e30.{}.x", URL_SAFE_NO_PAD.encode(claims.to_string())) }).to_string()
    }
}

impl Provider {
    fn server(&self) -> Running {
        self.server_with(&[])
    }

    pub fn server_with(&self, more: &[(&str, &str)]) -> Running {
        let mut all = vec![("OIDC_ISSUER", self.at.as_str()), ("OIDC_CLIENT_ID", "transfer"), ("OIDC_CLIENT_SECRET", "ge&heim"), ("PUBLIC_URL", PUBLIC), ("OIDC_LOGIN_CLAIM", "name"), ("ADMIN_GROUP", "transfer-admins")];
        all.retain(|(k, _)| !more.iter().any(|(other, _)| other == k));
        all.extend(more);
        serve(&all)
    }

    /// The person signs in there: gives the path they come back with, and their state.
    fn visit(&self, location: &str) -> (String, String) {
        let q = pairs(location.split_once('?').unwrap().1);
        assert!(location.starts_with(&format!("{}/auth?a=1&", self.at)), "{location}");
        assert_eq!((q["response_type"].as_str(), q["client_id"].as_str(), q["code_challenge_method"].as_str()), ("code", "transfer", "S256"));
        assert_eq!((q["scope"].as_str(), q["redirect_uri"].as_str()), ("openid profile email groups", format!("{PUBLIC}/oidc-callback").as_str()));
        let code = format!("code+{}/=", crate::store::word(8));
        self.inside.lock().unwrap().codes.insert(code.clone(), (q["nonce"].clone(), q["code_challenge"].clone()));
        (format!("/oidc-callback?code={}&state={}", code.replace('+', "%2B").replace('/', "%2F").replace('=', "%3D"), q["state"]), q["state"].clone())
    }

    fn exchanges(&self) -> u32 {
        self.inside.lock().unwrap().exchanges
    }
}

/// "name=word" of the cookies that were set, without those taken away.
fn cookies(a: &Said) -> String {
    a.header("Set-Cookie").iter().filter(|c| !c.contains("Max-Age=0")).map(|c| c.split(';').next().unwrap()).collect::<Vec<_>>().join("; ")
}

fn get(s: &Running, path: &str, cookie: &str) -> Said {
    s.ask("GET", path, &[("Cookie", cookie)], b"")
}

/// Begins, and goes past the provider: the path back, and the cookie of the browser.
fn begin(p: &Provider, s: &Running, to: &str) -> (String, String) {
    let a = s.get(&format!("/sign-in?to={to}"));
    assert_eq!(a.status, 303);
    (p.visit(a.header("Location")[0]).0, cookies(&a))
}

/// Whether this browser is signed in: then `/sign-in` leads straight on.
fn signed_in(s: &Running, cookie: &str) -> bool {
    get(s, "/sign-in?to=/here", cookie).header("Location") == ["/here"]
}

fn refused(a: &Said) {
    assert!(a.status >= 400, "{}", a.status);
    assert!(a.header("Location").is_empty() && cookies(a).is_empty());
}

#[test]
fn someone_comes_in_and_goes_out() {
    let p = provider();
    let s = p.server();
    let a = s.get("/sign-in?to=%2Fask%2Fk3v9%3Fx%3D1");
    let set = a.header("Set-Cookie")[0];
    assert!(set.contains("HttpOnly") && set.contains("SameSite=Lax") && set.contains("Max-Age=600") && !set.contains("Secure"), "{set}");
    assert_eq!(a.header("Cache-Control"), ["no-store"]);
    let browser = cookies(&a);
    let (path, state) = p.visit(a.header("Location")[0]);
    assert!(!browser.contains(&state), "the cookie is another word than the state");
    let a = get(&s, &path, &browser);
    assert_eq!((a.status, a.header("Location")), (303, vec!["/ask/k3v9?x=1"]));
    let set = a.header("Set-Cookie");
    assert!(set[0].starts_with("transfer=") && set[0].contains("HttpOnly") && set[0].contains("SameSite=Lax"));
    assert!(set[1].contains("transfer-in-") && set[1].contains("Max-Age=0"), "the one of the way there is taken away");
    let session = cookies(&a);
    assert!(signed_in(&s, &session) && !signed_in(&s, "transfer=x") && !signed_in(&s, ""));
    // Who they are, and that it is kept.
    let all = s.app.people.all();
    assert_eq!(all.len(), 1);
    assert_eq!((all[0].1.name.as_str(), all[0].1.email.as_str(), all[0].1.login.as_str()), ("sam.deboer@example.com", "sam@example.com", "sam.deboer@example.com"));
    let noted: Vec<_> = s.app.log.read(None, 10).into_iter().map(|e| (e.did, e.who, e.what)).collect();
    assert_eq!(noted, [(transflop_shared::api::Did::SignedIn, "sam.deboer@example.com".into(), String::new())]);
    // Out: from another site it does nothing, from the page it ends the session itself.
    assert_eq!(s.ask("POST", "/api/sign-out", &[("Cookie", &session)], b"null").status, 400);
    assert!(signed_in(&s, &session));
    let a = s.ask("POST", "/api/sign-out", &[(HEADER, "1"), ("Cookie", &session)], b"null");
    assert!(a.json::<bool>() && a.header("Set-Cookie")[0].contains("Max-Age=0"));
    assert!(!signed_in(&s, &session));
}

#[test]
fn a_state_works_once_and_for_who_began() {
    let p = provider();
    let s = p.server();
    let (path, browser) = begin(&p, &s, "/");
    let first = get(&s, &path, &browser);
    assert_eq!(first.status, 303);
    refused(&get(&s, &path, &browser));
    // Someone else's link back signs nobody in: not a browser that began nothing, nor one that began another.
    for theirs in [String::new(), begin(&p, &s, "/").1] {
        let (path, _) = begin(&p, &s, "/");
        refused(&get(&s, &path, &theirs));
    }
    // One nobody gave, and none.
    let (path, browser) = begin(&p, &s, "/");
    let code = path.split('&').next().unwrap();
    refused(&get(&s, &format!("{code}&state=x"), &browser));
    refused(&get(&s, code, &browser));
    assert_eq!(p.exchanges(), 1, "the provider isn't even asked");
    // Used up by an attempt that failed.
    let state = path.split_once("state=").unwrap().1;
    refused(&get(&s, &format!("/oidc-callback?error=access_denied&state={state}"), &browser));
    refused(&get(&s, &path, &browser));
    // Ten minutes.
    let (path, browser) = begin(&p, &s, "/");
    s.app.sessions.flow.age(601);
    refused(&get(&s, &path, &browser));
    assert_eq!(p.exchanges(), 1);
}

#[test]
fn several_tabs_come_back_at_once() {
    let p = provider();
    let s = p.server();
    let ((one, a), (two, b)) = (begin(&p, &s, "/one"), begin(&p, &s, "/two"));
    let both = format!("{a}; {b}");
    assert_eq!(get(&s, &one, &both).header("Location"), ["/one"]);
    assert_eq!(get(&s, &two, &both).header("Location"), ["/two"]);
}

#[test]
fn a_token_that_is_not_right_signs_nobody_in() {
    let p = provider();
    let s = p.server();
    for wrong in [
        json!({ "nonce": "another" }),
        json!({ "aud": "search" }),
        json!({ "azp": "search" }),
        json!({ "iss": "https://idp.example.com" }),
        json!({ "exp": now() - 1 }),
        json!({ "sub": "" }),
    ] {
        p.inside.lock().unwrap().claims = wrong.clone();
        let (path, browser) = begin(&p, &s, "/k3v9");
        let a = get(&s, &path, &browser);
        refused(&a);
        // It says so without what came, and leads back to where they were going.
        let text = String::from_utf8(a.body.clone()).unwrap();
        assert!(text.contains("/sign-in?to=%2Fk3v9") && !text.contains("example.com"), "{wrong}: {text}");
    }
    assert!(s.app.people.all().is_empty());
}

#[test]
fn the_providers_refusals() {
    let p = provider();
    let s = p.server();
    let (path, browser) = begin(&p, &s, "/");
    let state = path.split_once("state=").unwrap().1;
    let a = get(&s, &format!("/oidc-callback?error=access_denied&error_description=%3Cscript%3E&state={state}"), &browser);
    refused(&a);
    assert!(!String::from_utf8_lossy(&a.body).contains("script"));
    // Another provider's answer.
    let (path, browser) = begin(&p, &s, "/");
    refused(&get(&s, &format!("{path}&iss=https%3A%2F%2Fevil.example.com"), &browser));
    assert_eq!(p.exchanges(), 0);
    let (path, browser) = begin(&p, &s, "/");
    assert_eq!(get(&s, &format!("{path}&iss={}", p.at.replace(':', "%3A").replace('/', "%2F")), &browser).status, 303);
    // Nor does the server go elsewhere with a code.
    for (status, to) in [(302, format!("{}/elsewhere", p.at)), (400, String::new())] {
        p.inside.lock().unwrap().instead = Some((status, "{\"error\":\"invalid_client\"}".into(), to));
        let (path, browser) = begin(&p, &s, "/");
        refused(&get(&s, &path, &browser));
    }
    assert_eq!(p.inside.lock().unwrap().elsewhere, 0);
}

#[test]
fn a_provider_that_is_not_the_one_that_was_set() {
    for about in [
        json!({ "issuer": "https://idp.example.com" }),
        json!({ "token_endpoint": "http://idp.example.com/token" }),
        json!({ "authorization_endpoint": "javascript:alert(1)" }),
    ] {
        let p = provider();
        p.inside.lock().unwrap().about = about.clone();
        refused(&p.server().get("/sign-in"));
    }
    // One that says it always names itself, but didn't.
    let p = provider();
    p.inside.lock().unwrap().about = json!({ "authorization_response_iss_parameter_supported": true });
    let s = p.server();
    let (path, browser) = begin(&p, &s, "/");
    refused(&get(&s, &path, &browser));
}

#[test]
fn pinned_language_overrides_the_cookie_on_sign_in_errors() {
    let p = provider();
    let s = p.server_with(&[("PINNED_LANGUAGE", "FR")]);
    let response = s.ask("GET", "/oidc-callback?state=x&code=y", &[("Cookie", "lang=en")], b"");
    assert!(String::from_utf8(response.body).unwrap().contains("Réessayer"));
}

#[test]
fn the_servers_own_page_is_dutch_until_switched() {
    let p = provider();
    let s = p.server();
    let said = |headers: &[(&str, &str)]| String::from_utf8(s.ask("GET", "/oidc-callback?state=x&code=y", headers, b"").body).unwrap();
    assert!(said(&[("Accept-Language", "en")]).contains("Het inloggen is niet gelukt."));
    assert!(said(&[("Cookie", "lang=en")]).contains("Signing in didn't work."));
    for (lang, message) in [("de", "Erneut versuchen"), ("fr", "Réessayer"), ("es", "Volver a intentarlo")] {
        assert!(said(&[("Cookie", &format!("lang={lang}"))]).contains(message));
    }
    assert!(said(&[("Cookie", "lang=nl")]).contains("<html lang=\"nl\">"));
}

#[test]
fn only_to_a_place_on_this_site() {
    let p = provider();
    let s = p.server();
    for to in ["//evil.example.com", "%2F%2Fevil.example.com", "/%5Cevil.example.com", "https://evil.example.com", "/%09/evil.example.com", "/%0d%0aX-Evil:1", "/sign-in"] {
        let (path, browser) = begin(&p, &s, to);
        let a = get(&s, &path, &browser);
        assert_eq!(a.header("Location"), ["/"], "{to}");
        // The same for who is signed in already.
        assert_eq!(get(&s, &format!("/sign-in?to={to}"), &cookies(&a)).header("Location"), ["/"], "{to}");
    }
}

/// Signs in with these claims; `with`: what the browser had already.
pub fn come(p: &Provider, s: &Running, claims: Value, with: &str) -> String {
    p.inside.lock().unwrap().claims = claims;
    let (path, browser) = begin(p, s, "/");
    let a = get(s, &path, &format!("{browser}; {with}"));
    assert_eq!(a.status, 303);
    cookies(&a)
}

/// Asks as this browser who it is, the way the other routes do.
fn who(s: &Running, cookie: &str) -> Option<crate::users::Person> {
    let around = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let at = format!("http://{}", around.server_addr().to_ip().unwrap());
    let cookie = cookie.to_string();
    let asks = std::thread::spawn(move || ureq::get(&at).set("Cookie", &cookie).call().is_ok());
    let req = around.recv().unwrap();
    let who = s.app.sessions.person(&req);
    req.respond(tiny_http::Response::empty(200)).unwrap();
    assert!(asks.join().unwrap());
    who
}

#[test]
fn an_admin_is_a_member_of_the_group() {
    let p = provider();
    let s = p.server();
    let sam = come(&p, &s, json!({}), "");
    let kim = come(&p, &s, json!({ "sub": "sub-2", "name": "kim", "groups": ["users", "transfer-admins"] }), "");
    let (sam, kim) = (who(&s, &sam).unwrap(), who(&s, &kim).unwrap());
    assert!(!sam.admin && kim.admin && sam.id != kim.id);
    // Not a member any more: from the next sign-in on.
    let kim = come(&p, &s, json!({ "sub": "sub-2", "name": "kim", "groups": null }), "");
    assert!(!who(&s, &kim).unwrap().admin);
    assert_eq!(s.app.people.all().len(), 2);
}

#[test]
fn a_new_sign_in_is_a_new_session() {
    let p = provider();
    let s = p.server();
    // A word someone else put there never becomes a session.
    let first = come(&p, &s, json!({}), "transfer=planted");
    assert!(first != "transfer=planted" && who(&s, "transfer=planted").is_none());
    // (A browser that begins while signed in goes straight on, so this one began before.)
    let (path, browser) = begin(&p, &s, "/");
    let second = cookies(&get(&s, &path, &format!("{browser}; {first}")));
    assert!(who(&s, &first).is_none() && who(&s, &second).is_some());
}

#[test]
fn a_session_ends_when_the_provider_says() {
    let p = provider();
    let s = p.server();
    let c = come(&p, &s, json!({ "exp": now() + 600 }), "");
    assert!(who(&s, &c).is_some());
    s.app.sessions.age(601);
    assert!(who(&s, &c).is_none());
}

#[test]
fn over_https_only_a_cookie_no_other_site_can_set() {
    let p = provider();
    // (Also when the proxy in front doesn't say that it was https.)
    let s = serve(&[("OIDC_ISSUER", &p.at), ("OIDC_CLIENT_ID", "transfer"), ("OIDC_CLIENT_SECRET", "x"), ("PUBLIC_URL", "https://t.example.com")]);
    let a = s.get("/sign-in");
    let set = a.header("Set-Cookie")[0];
    assert!(set.starts_with("__Host-transfer-in-") && set.contains("; Secure") && set.contains("Path=/;"), "{set}");
    let word = s.app.sessions.start(crate::users::Person { id: "1".into(), name: "Sam".into(), email: String::new(), login: "sam".into(), ..Default::default() }, u64::MAX);
    assert!(who(&s, &format!("__Host-transfer={word}")).is_some());
    assert!(who(&s, &format!("transfer={word}")).is_none());
}

#[test]
fn asking_only_the_head_uses_nothing_up() {
    let p = provider();
    let s = p.server();
    assert_eq!(s.ask("HEAD", "/sign-in", &[], b"").status, 405);
    let (path, browser) = begin(&p, &s, "/");
    assert_eq!(s.ask("HEAD", &path, &[("Cookie", &browser)], b"").status, 405);
    assert_eq!(get(&s, &path, &browser).status, 303);
}

#[test]
fn without_a_provider() {
    let s = serve(&[]);
    assert_eq!((s.get("/sign-in").status, s.get("/oidc-callback?code=x&state=y").status), (404, 404));
    // The person of TRANSFER_DEV_USER is in already, and gets a profile on the way.
    let s = serve(&[("DEV_USER", "sam:admin")]);
    assert_eq!(s.get("/sign-in?to=/admin").header("Location"), ["/admin"]);
    let sam = who(&s, "").unwrap();
    assert!(sam.admin && s.app.people.get(&sam.id).is_some());
}

/// (See `faults.rs`.) An address the provider says nobody checked is left out as an address, but not as a login name.
#[test]
fn an_unchecked_address_opens_nothing_as_a_login_name_either() {
    let (p, sam) = (provider(), crate::store::tests::person("sam"));
    let s = p.server();
    let t = super::Terms { who: super::Who::Named(vec!["boss@example.com".into()]), ..super::terms(super::HOUR) };
    let (d, _) = s.send(&s.sign_in(sam), t, &[("a.txt", b"voor de baas")]);
    // (This test's provider has the login name in "name", as others have it in "preferred_username".)
    let eve = come(&p, &s, json!({ "sub": "eve", "email": "boss@example.com", "email_verified": false, "name": "boss@example.com" }), "");
    assert_eq!(s.open(&eve, &d.id, "").status, 403);
}

/// Nor does one the provider says nothing about, unless the server is told that addresses there can be trusted.
#[test]
fn an_address_counts_only_when_the_provider_checked_it() {
    let (p, sam) = (provider(), crate::store::tests::person("sam"));
    for (trust, checked, status) in [("false", json!(null), 403), ("false", json!(true), 200), ("true", json!(null), 200), ("true", json!(false), 403)] {
        let s = p.server_with(&[("OIDC_TRUST_EMAIL", trust)]);
        let t = super::Terms { who: super::Who::Named(vec!["boss@example.com".into()]), ..super::terms(super::HOUR) };
        let (d, _) = s.send(&s.sign_in(sam.clone()), t, &[("a.txt", b"voor de baas")]);
        let boss = come(&p, &s, json!({ "sub": "boss", "email": "boss@example.com", "email_verified": checked, "name": "baas" }), "");
        assert_eq!(s.open(&boss, &d.id, "").status, status, "{trust} {checked}");
    }
}

#[test]
fn early_browser_login_can_run_without_a_shared_cookie() {
    let p = provider();
    let s = p.server_with(&[("OIDC_EARLY_LOGIN", "true")]);
    let navigate = |path: &str, cookie: &str| s.ask("GET", path, &[("Accept", "text/html"), ("Cookie", cookie)], b"");
    let start = navigate("/mine", "");
    assert_eq!(start.header("Location"), ["/sign-in?to=%2Fmine"]);
    let auth = s.get(start.header("Location")[0]);
    let (callback, _) = p.visit(auth.header("Location")[0]);
    let signed = get(&s, &callback, &cookies(&auth));
    assert_eq!(signed.header("Location"), ["/mine"]);
    assert_eq!(navigate("/mine", &cookies(&signed)).status, 200);
    assert_eq!(navigate("/ask/abc", "").status, 200);
    assert_eq!(navigate("/abc", "").status, 200);
    assert_eq!(p.exchanges(), 1);
}

#[test]
fn automatic_sign_in_uses_the_same_session_and_respects_sign_out() {
    let p = provider();
    p.inside.lock().unwrap().claims = json!({"groups":["transfer-admins"]});
    let s = p.server_with(&[("ANONYMOUS_UPLOADS", "true")]);
    let post = |state: Option<&str>, cookie: &str| s.ask("POST", "/api/automatic-sign-in", &[(HEADER, "1"), ("Cookie", cookie)], &serde_json::to_vec(&state).unwrap());
    assert_eq!(s.ask("POST", "/api/automatic-sign-in", &[], b"null").status, 400);
    let start = post(None, "");
    let (at, state) = start.json::<(String, String)>();
    assert_eq!(pairs(at.split_once('?').unwrap().1)["prompt"], "none");
    let (callback, expected) = p.visit(&at);
    assert_eq!(state, expected);
    // A cross-site redirect need not carry the browser's SameSite=Lax cookie.
    let reply = s.get(&callback);
    assert!(reply.header("Location").is_empty() && cookies(&reply).is_empty());
    assert_eq!(p.exchanges(), 0);
    let session = cookies(&post(Some(&state), &cookies(&start)));
    assert!(who(&s, &session).unwrap().admin);
    assert!(!post(Some(&state), &cookies(&start)).json::<bool>());
    assert!(!post(None, &session).json::<bool>());
    let out = cookies(&s.ask("POST", "/api/sign-out", &[(HEADER, "1"), ("Cookie", &session)], b"null"));
    assert!(!post(None, &out).json::<bool>());
    let manual = get(&s, "/sign-in", &out);
    assert!(!manual.header("Location")[0].contains("prompt="));
    let back = get(&s, &p.visit(manual.header("Location")[0]).0, &format!("{out}; {}", cookies(&manual)));
    assert!(signed_in(&s, &cookies(&back)));
    assert!(back.header("Set-Cookie").iter().any(|c| c.contains("transfer-signed-out=") && c.contains("Max-Age=0")));
}

#[test]
fn automatic_sign_in_fails_closed_without_a_matching_browser_and_code() {
    let p = provider();
    let disabled = p.server();
    assert_ne!(disabled.ask("POST", "/api/automatic-sign-in", &[(HEADER, "1")], b"null").status, 200);
    let s = p.server_with(&[("ANONYMOUS_UPLOADS", "true")]);
    for outcome in ["login_required", "access_denied", "no_callback", "wrong_browser"] {
        let start = s.ask("POST", "/api/automatic-sign-in", &[(HEADER, "1")], b"null");
        let (at, state) = start.json::<(String, String)>();
        let mut cookie = cookies(&start);
        match outcome {
            "no_callback" => {}
            "wrong_browser" => { s.get(&p.visit(&at).0); cookie.clear(); }
            error => { s.get(&format!("/oidc-callback?state={state}&error={error}")); }
        }
        let done = s.ask("POST", "/api/automatic-sign-in", &[(HEADER, "1"), ("Cookie", &cookie)], &serde_json::to_vec(&state).unwrap());
        assert!(!done.json::<bool>() && cookies(&done).is_empty() && done.header("Location").is_empty());
    }
    assert_eq!(p.exchanges(), 0);
}

#[test]
fn dex_passive_sign_in_waits_for_the_callback_and_the_originating_browser() {
    let p = provider();
    p.inside.lock().unwrap().dex = Some(String::new());
    let endpoint = "https://login.example/adfs/ls";
    let s = p.server_with(&[("ANONYMOUS_UPLOADS", "true"), ("OIDC_PASSIVE_ADFS_URL", endpoint)]);
    let api = "/api/automatic-sign-in";
    let start = s.post_as("", api, &());
    let (url, state, kind) = start.json::<(String, String, String)>();
    assert_eq!(kind, "passive");
    assert!(url.starts_with(&format!("{endpoint}?SAMLRequest=")));
    let browser = cookies(&start);
    assert_eq!(s.post_as(&browser, api, &state).json::<String>(), "pending");
    let at = p.inside.lock().unwrap().dex.clone().unwrap();
    let (callback, expected) = p.visit(&at);
    assert_eq!(state, expected);
    assert!(cookies(&s.get(&callback)).is_empty());
    assert!(!s.post_as("", api, &state).json::<bool>());
    assert_eq!(p.exchanges(), 0);
    let done = s.post_as(&browser, api, &state);
    assert!(signed_in(&s, &cookies(&done)));
    assert!(!s.post_as(&browser, api, &state).json::<bool>());
    assert_eq!(p.exchanges(), 1);
    let policy = |path| s.get(path).header("Content-Security-Policy")[0].to_owned();
    assert!(policy("/").contains("https://login.example"));
    assert!(!policy("/ask/example").contains("frame-src"));
    assert!(!policy("/example").contains("frame-src"));
    assert!(!s.get("/sign-in").header("Location")[0].contains("prompt=none"));
}

#[test]
fn sign_in_test_is_gated_localized_and_never_uses_the_normal_session() {
    let p = provider();
    let api = "/api/sign-in-test";
    let pin = ("OIDC_PASSIVE_ADFS_URL", "https://login.example/adfs/ls");
    let anon = ("ANONYMOUS_UPLOADS", "true");
    for settings in [vec![], vec![pin], vec![anon]] {
        let s = p.server_with(&settings);
        assert_ne!(s.post_as("", api, &()).status, 200);
        let page = s.get("/sign-in-test");
        assert!(!String::from_utf8_lossy(&page.body).contains("sign-in-test.js"));
        if settings == [anon] {
            assert_eq!(page.status, 404);
            assert!(String::from_utf8_lossy(&page.body).contains("TRANSFER_OIDC_PASSIVE_ADFS_URL"));
        }
    }
    // Several admin groups, and theirs isn't the first.
    let s = p.server_with(&[anon, pin, ("ADMIN_GROUP", "other,transfer-admins")]);
    for lang in transflop_shared::lang::Lang::ALL {
        let cookie = format!("lang={}", lang.code());
        let page = s.get_as(&cookie, "/sign-in-test");
        assert_eq!(page.header("Cache-Control"), ["no-store"]);
        let html = String::from_utf8(page.body).unwrap();
        assert!(html.contains(&format!("lang=\"{}\"", lang.code())));
        assert!(html.contains("sign-in-test.js") && !html.contains("{title}"));
        let js = s.get_as(&cookie, "/sign-in-test.js");
        assert_eq!(js.status, 200);
        assert_eq!(js.header("Cache-Control"), ["no-store"]);
    }
    let session = come(&p, &s, json!({"sub":"existing", "name":"Original"}), "");
    p.inside.lock().unwrap().dex = Some(String::new());
    p.inside.lock().unwrap().claims = json!({"sub":"test", "name":"Other", "groups":["transfer-admins"]});
    assert_eq!(s.ask("POST", api, &[], b"null").status, 400);
    for current in [&session[..], "transfer-signed-out=1", ""] {
        let start = s.post_as(current, api, &());
        let (_, state, kind) = start.json::<(String, String, String)>();
        assert_eq!(kind, "passive");
        let cookie = format!("{}; {current}", cookies(&start));
        let at = p.inside.lock().unwrap().dex.clone().unwrap();
        let callback = p.visit(&at).0;
        assert_eq!(s.post_as("", api, &state).json::<String>(), "cookie");
        assert_eq!(s.post_as(&cookie, api, &state).json::<String>(), "pending");
        assert!(s.get(&callback).header("Set-Cookie").is_empty());
        assert!(!s.post_as(&cookie, "/api/automatic-sign-in", &state).json::<bool>());
        let done = s.post_as(&cookie, api, &state);
        assert_eq!(done.json::<Value>(), json!({"name":"Other","email":"sam@example.com","admin":true}));
        assert_eq!(done.header("Cache-Control"), ["no-store"]);
        assert!(done.header("Set-Cookie").iter().all(|c| c.starts_with("transfer-in-") && c.contains("Max-Age=0")));
        assert_eq!(s.post_as(&cookie, api, &state).json::<String>(), "expired");
        assert_eq!(s.app.people.all().len(), 1);
        assert_eq!(who(&s, &session).unwrap().name, "Original");
    }
    let start = s.post_as("", api, &());
    let (_, state, _) = start.json::<(String, String, String)>();
    s.get(&format!("/oidc-callback?state={state}&error=access_denied&error_description=private"));
    assert_eq!(s.post_as(&cookies(&start), api, &state).json::<String>(), "refused");
}
