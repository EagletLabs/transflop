//! Signing in through the provider: the authorization code flow of OpenID Connect with PKCE, done by the server.
//! `/sign-in` sends the browser there; it comes back to `/oidc-callback` with a code, for which the provider gives
//! the server an ID token.
//!
//! Only the ID token from that exchange is trusted directly. Its signature is NOT looked at: it comes straight from the provider over TLS, and OpenID Connect Core
//! 3.1.3.7 lets that stand in for it. That is why http is only taken on this computer itself, and why a redirect from
//! the provider to the server is never followed.
//!
//! What went wrong is logged in fixed words only: never what the provider or the browser sent.

mod passive;
pub(crate) mod shared;

use crate::config::{Oidc, Settings};
use crate::http::{header, plain, respond, Answer, App};
use crate::store::{digest, lock, now, word};
use crate::users::{Person, Place};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use transflop_shared::{api::Did, Why};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tiny_http::{Method, Request, Response};

/// How long someone may take at the provider.
const TAKES: u64 = 600;
/// Sign-ins on their way at once: anyone can begin one, so there has to be an end to it. The oldest goes first.
const MOST_WAITING: usize = 10_000;
/// From one address; there may be a whole office behind it.
const MOST_WAITING_EACH: usize = 500;
/// How long the provider's addresses are remembered, and that it couldn't be reached.
const KNOWN: u64 = 600;
const UNREACHED: u64 = 5;
/// The most that is read of an answer of the provider.
const MOST_ANSWER: u64 = 1 << 20;
const PATIENCE: Duration = Duration::from_secs(10);
/// Letters in a path to go back to, and in a name or address the provider gives, at most.
const MOST_PATH: usize = 500;
const MOST_CLAIM: usize = 200;

/// A sign-in on its way.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode { Manual, Automatic, Test }

struct Waiting {
    // A worker or sandboxed passive frame follows redirects. The cross-site callback may
    // have no Lax cookie, so only save its answer until the originating page proves ownership.
    mode: Mode,
    passive: bool,
    reply: Option<Vec<(String, String)>>,
    /// The digest of the word in the cookie of the browser that began.
    browser: String,
    nonce: String,
    verifier: String,
    to: String,
    began: u64,
    /// The visitor's address.
    from: String,
}

#[derive(Clone)]
struct Provider {
    agent: ureq::Agent,
    sign_in: String,
    token: String,
    keys: shared::Keys,
    /// It says it names itself when the browser comes back (RFC 9207).
    names_itself: bool,
}

/// What the server remembers for signing in (in memory; part of `Sessions`).
#[derive(Default)]
pub struct Flow {
    /// By the digest of their state.
    waiting: Mutex<HashMap<String, Waiting>>,
    provider: Mutex<Option<(u64, Result<Provider, &'static str>)>>,
    /// The claims that came were logged.
    told: AtomicBool,
}

pub(crate) fn test_enabled(app: &App) -> bool {
    app.settings.page.anonymous_uploads && app.settings.oidc.as_ref().is_some_and(|o| o.passive_adfs.is_some())
}

/// Answers its own routes under `/api/`; None: not one of them. (`api.rs` asked for a `POST` with `HEADER` already.)
pub fn answer(req: &mut Request, app: &App, path: &str) -> Option<Result<Answer, Why>> {
    if path == "/api/sign-in-test" && test_enabled(app) {
        return Some(automatic(req, app, app.settings.oidc.as_ref()?, Mode::Test));
    }
    if path == "/api/automatic-sign-in" && app.settings.page.anonymous_uploads {
        let oidc = app.settings.oidc.as_ref()?;
        return Some(automatic(req, app, oidc, Mode::Automatic));
    }
    if path != "/api/sign-out" {
        return None;
    }
    // (Also fine for who isn't signed in any more: they are out, which is what was asked.)
    app.sessions.end(req);
    let mut response = crate::api::json(200, &true).with_header(app.sessions.clear_cookie(req));
    if remembers_logout(app) {
        // A direct visit must respect local sign-out even if the parent site is still signed in.
        response = response.with_header(app.sessions.cookie(req, SIGNED_OUT, "1", crate::sessions::LONGEST));
    }
    Some(Ok(response))
}

fn remembers_logout(app: &App) -> bool {
    app.settings.oidc.as_ref().is_some_and(|o| o.early_login || app.settings.page.anonymous_uploads)
}

const SIGNED_OUT: &str = "transfer-signed-out";

/// Start authentication before loading the canvas. Never intercept public links, API or asset requests.
pub fn before_page(req: &Request, app: &App, path: &str) -> Option<Answer> {
    if !app.settings.oidc.as_ref()?.early_login
        || (app.settings.page.anonymous_uploads && path.trim_end_matches('/').is_empty())
        || *req.method() != Method::Get
        || !matches!(path.trim_end_matches('/'), "" | "/admin" | "/ask" | "/mine" | "/settings" | "/text")
        || !crate::http::asked(req, "Accept").is_some_and(|v| v.contains("text/html"))
        || app.sessions.person(req).is_some()
    {
        return None;
    }
    if app.sessions.word(req, SIGNED_OUT).is_some() {
        return Some(go("/signed-out"));
    }
    Some(go(&format!("/sign-in?to={}", encode(own_path(req.url())))))
}

/// `/sign-in` and `/oidc-callback`. Gives the request back when it is neither, or when there is no provider.
pub fn page(req: Request, app: &App, path: &str) -> Option<Request> {
    if !matches!(path, "/sign-in" | "/oidc-callback") {
        return Some(req);
    }
    // (A HEAD would use up a state without anyone coming in.)
    if *req.method() != Method::Get {
        respond(req, plain(405, "not allowed"));
        return None;
    }
    let asked = pairs(req.url().split_once('?').map_or("", |(_, q)| q));
    if path == "/sign-in" { begin(req, app, &asked) } else { back(req, app, &asked) }
}

fn begin(req: Request, app: &App, asked: &[(String, String)]) -> Option<Request> {
    let to = own_path(value(asked, "to").unwrap_or("/"));
    if let Some(who) = app.sessions.person(&req) {
        // (The person of `TRANSFER_DEV_USER` never comes in by the provider, but needs a profile too.)
        if app.sessions.dev.as_ref() == Some(&who) && app.people.came(&who).is_err() {
            sorry(req, app, 500, "a profile can't be kept", to, None);
            return None;
        }
        respond(req, go(to));
        return None;
    }
    let Some(oidc) = &app.settings.oidc else { return Some(req) };
    match authorize(&req, app, oidc, to, Mode::Manual) {
        Ok(response) => { respond(req, response); }
        Err((status, why)) => sorry(req, app, status, why, to, None),
    }
    None
}

fn automatic(req: &mut Request, app: &App, oidc: &Oidc, mode: Mode) -> Result<Answer, Why> {
    let state: Option<String> = crate::api::read(req)?;
    let test = mode == Mode::Test;
    let failed = |reason: &'static str| {
        if test {
            info!("passive sign-in test: {reason}");
            crate::api::json(200, &reason)
        } else {
            crate::api::json(200, &false)
        }
    };
    if !test && (app.sessions.word(req, SIGNED_OUT).is_some() || app.sessions.person(req).is_some()) {
        return Ok(failed("skip"));
    }
    let Some(state) = state else {
        return Ok(authorize(req, app, oidc, "/", mode).unwrap_or_else(|_| failed("provider")));
    };
    let key = digest(&state);
    let begun = {
        let mut waiting = lock(&app.sessions.flow.waiting);
        let Some(w) = waiting.get(&key).filter(|w| w.mode == mode) else { return Ok(failed("expired")) };
        if check_browser(req, app, &state, w).is_err() { return Ok(failed("cookie")) }
        if w.passive && w.reply.is_none() {
            return Ok(crate::api::json(200, &"pending"));
        }
        waiting.remove(&key).unwrap()
    };
    let clear = app.sessions.cookie(req, &cookie_of(&state), "", 0);
    let response = match begun.reply.as_deref() {
        Some(reply) if test && value(reply, "error").is_some() => failed("refused"),
        Some(reply) => match exchange_claims(app, oidc, reply, &begun) {
            Ok((who, _)) if test => {
                info!("passive sign-in test: verified");
                crate::api::json(200, &serde_json::json!({
                    "name": who.name, "email": who.email, "admin": who.admin
                }))
            }
            Ok((who, ends)) => signed_in(req, app, who, ends, None, None),
            Err(_) => failed("identity"),
        },
        None => failed("timeout"),
    };
    Ok(response.with_header(clear))
}

fn authorize(req: &Request, app: &App, oidc: &Oidc, to: &str, mode: Mode) -> Result<Answer, (u16, &'static str)> {
    let automatic = mode != Mode::Manual;
    let flow = &app.sessions.flow;
    let provider = flow.provider(oidc).map_err(|why| (502, why))?;
    if let Some(shared) = oidc.shared.as_ref().filter(|_| mode != Mode::Test) {
        if let Some((claims, binding)) = shared.authenticate(req, oidc, &provider)
            .filter(|(claims, _)| shared_claims_sufficient(app, oidc, claims))
        {
            let (who, ends) = identify(app, oidc, claims, true)?;
            return Ok(signed_in(req, app, who, ends, (!automatic).then_some(to), Some(binding)));
        }
    }
    let (state, nonce, verifier, browser) = (word(52), word(52), word(52), word(52));
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut at = provider.sign_in;
    for (name, value) in [
        ("response_type", "code"),
        ("client_id", &oidc.client_id),
        ("redirect_uri", &back_at(oidc)),
        ("scope", "openid profile email groups"),
        ("state", &state),
        ("nonce", &nonce),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ] {
        at.push(if at.contains('?') { '&' } else { '?' });
        at.push_str(&format!("{name}={}", encode(value)));
    }
    let passive = if automatic {
        at.push_str("&prompt=none");
        passive::attempt(&provider.agent, oidc, &at)
    } else {
        None
    };
    if mode == Mode::Test && passive.is_none() {
        info!("passive sign-in test: no compatible handoff");
        return Ok(crate::api::json(200, &"handoff"));
    }
    if mode == Mode::Test { info!("passive sign-in test: request prepared"); }
    flow.wait(&state, Waiting { mode, passive: passive.is_some(), reply: None, browser: digest(&browser), nonce, verifier, to: to.to_string(), began: now(), from: app.from(req) });
    let cookie = app.sessions.cookie(req, &cookie_of(&state), &browser, if automatic { 30 } else { TAKES });
    let response = if let Some(url) = passive {
        crate::api::json(200, &(url, state, "passive"))
    } else if automatic {
        crate::api::json(200, &(at, state))
    } else {
        go(&at)
    };
    Ok(response.with_header(cookie))
}

/// A parent may only request "openid profile". Ask for our own scopes before
/// creating a profile if the token cannot answer our group or directory checks.
fn shared_claims_sufficient(app: &App, oidc: &Oidc, claims: &Value) -> bool {
    if !app.settings.admin_groups.is_empty()
        && !claims["groups"].as_array().is_some_and(|groups| groups.iter().all(Value::is_string))
    {
        return false;
    }
    let Some(d) = &app.directory else { return true };
    if d.join_provider() {
        return verified_mail(claims);
    }
    directory_claim(claims, oidc, d.claim()).is_some()
}

fn back(req: Request, app: &App, asked: &[(String, String)]) -> Option<Request> {
    let Some(oidc) = &app.settings.oidc else { return Some(req) };
    let state = value(asked, "state").unwrap_or("");
    let mut waiting = lock(&app.sessions.flow.waiting);
    let key = digest(state);
    if let Some(w) = waiting.get_mut(&key).filter(|w| w.mode != Mode::Manual) {
        // Never set a session on this cross-site request or follow it to the app.
        if w.reply.is_none() && req.url().len() <= 8192 {
            w.reply = Some(asked.to_vec());
        }
        drop(waiting);
        respond(req, crate::api::json(200, &false));
        return None;
    }
    let begun = waiting.remove(&key);
    drop(waiting);
    let mut to = "/";
    let done = begun.as_ref().ok_or((400, "its state isn't known, any more or at all")).and_then(|w| {
        check_browser(&req, app, state, w)?;
        to = &w.to;
        exchange_claims(app, oidc, asked, w)
    });
    let clear = app.sessions.cookie(&req, &cookie_of(state), "", 0);
    match done {
        Ok((who, ends)) => {
            let response = signed_in(&req, app, who, ends, Some(to), None);
            respond(req, response.with_header(clear));
        }
        Err((status, what)) => sorry(req, app, status, what, to, Some(clear)),
    }
    None
}

fn signed_in(req: &Request, app: &App, who: Person, ends: u64, to: Option<&str>, binding: Option<shared::Binding>) -> Answer {
    app.sessions.end(req);
    let name = who.name.clone();
    let word = app.sessions.start_bound(who, ends, binding);
    app.log.add(&name, Did::SignedIn, "");
    let mut response = to.map_or_else(|| crate::api::json(200, &true), go).with_header(app.sessions.set_cookie(req, &word));
    if remembers_logout(app) && app.sessions.word(req, SIGNED_OUT).is_some() {
        response = response.with_header(app.sessions.cookie(req, SIGNED_OUT, "", 0));
    }
    response
}

/// Who came back, and until when the provider vouches for them.
fn check_browser(req: &Request, app: &App, state: &str, begun: &Waiting) -> Result<(), (u16, &'static str)> {
    if begun.began + (if begun.mode != Mode::Manual { 30 } else { TAKES }) <= now() {
        return Err((400, "its state isn't known, any more or at all"));
    }
    if app.sessions.word(req, &cookie_of(state)).map(digest).as_ref() != Some(&begun.browser) {
        return Err((400, "another browser began it"));
    }
    Ok(())
}

fn exchange_claims(app: &App, oidc: &Oidc, asked: &[(String, String)], begun: &Waiting) -> Result<(Person, u64), (u16, &'static str)> {
    let provider = app.sessions.flow.provider(oidc).map_err(|e| (502, e))?;
    match value(asked, "iss") {
        Some(iss) if bare(iss) != bare(&oidc.issuer) => return Err((400, "another provider answered")),
        None if provider.names_itself => return Err((400, "the provider didn't say who it is")),
        _ => {}
    }
    if let Some(error) = value(asked, "error") {
        return Err((403, refusal(error)));
    }
    let code = value(asked, "code").filter(|c| !c.is_empty()).ok_or((400, "no code came with it"))?;
    let token = exchange(&provider, oidc, code, &begun.verifier).map_err(|e| (502, e))?;
    let claims = read_token(&token, oidc, &begun.nonce, now()).map_err(|e| (502, e))?;
    identify(app, oidc, claims, begun.mode != Mode::Test)
}

fn identify(app: &App, oidc: &Oidc, claims: Value, persist: bool) -> Result<(Person, u64), (u16, &'static str)> {
    if persist && !app.sessions.flow.told.swap(true, Ordering::Relaxed) {
        info!("the provider's claims are: {}", claim_names(&claims));
        if said(&claims, &oidc.login_claim).is_none() {
            warning!("the claim of TRANSFER_OIDC_LOGIN_CLAIM isn't one of them (or has no name in it): the e-mail address is used instead");
        }
        if claims.get("email").is_some() && !vouched(&claims, oidc) {
            warning!("the provider doesn't say it checked the e-mail address (email_verified), so it isn't used; TRANSFER_OIDC_TRUST_EMAIL is for a provider where people can't choose it themselves");
        }
    }
    let ends = claims["exp"].as_f64().unwrap_or(0.0) as u64;
    let mut who = person(&claims, oidc, &app.settings.admin_groups).ok_or((502, "the token doesn't say who it is about"))?;
    // (Whoever isn't in it, or when it can't be asked, comes in as well: only what is for people chosen in it stays shut.)
    if let Some(d) = &app.directory {
        who.directory_names = d.use_display_name();
        let claim = |key: &str| directory_claim(&claims, oidc, key);
        if d.join_provider() {
            let mut usernames = Vec::new();
            if verified_mail(&claims) {
                let groups: &[String] = if app.settings.link_admin && !who.admin { &app.settings.admin_groups } else { &[] };
                let linked = d.linked(&who.email, groups).map_err(|_| (503, "directory linking is unavailable"))?;
                usernames = linked.usernames;
                who.place = linked.place;
                who.admin |= linked.admin;
                if let Some(name) = linked.name.or_else(|| d.fallback_name(claim)) {
                    who.name = name;
                }
            }
            if !persist { return Ok((who, ends)) }
            app.people.join(&mut who, bare(&oidc.issuer), usernames).map_err(|e| match e.kind() {
                std::io::ErrorKind::PermissionDenied => (403, "the linked account could not be verified"),
                _ => (500, "a profile can't be kept"),
            })?;
            return Ok((who, ends));
        }
        if let Some(value) = claim(d.claim()) {
            let (place, mut display) = d.place(value);
            if matches!(place, Place::None) {
                display = d.fallback_name(claim);
            }
            who.place = place;
            if let Some(name) = display {
                who.name = name;
            }
        }
    }
    if persist {
        app.people.came(&who).map_err(|_| (500, "a profile can't be kept"))?;
    }
    Ok((who, ends))
}

impl Flow {
    pub(crate) fn authorization_origin(&self) -> Option<String> {
        let known = lock(&self.provider);
        let at = &known.as_ref()?.1.as_ref().ok()?.sign_in;
        Some(url::Url::parse(at).ok()?.origin().ascii_serialization())
    }

    fn wait(&self, state: &str, one: Waiting) {
        let mut all = lock(&self.waiting);
        all.retain(|_, w| w.began + TAKES > one.began);
        // (Who begins far too many only pushes out their own, not those of others.)
        let theirs = all.values().filter(|w| w.from == one.from).count() >= MOST_WAITING_EACH;
        if theirs || all.len() >= MOST_WAITING {
            if let Some(oldest) = all.iter().filter(|(_, w)| !theirs || w.from == one.from).min_by_key(|(_, w)| w.began).map(|(k, _)| k.clone()) {
                all.remove(&oldest);
            }
        }
        all.insert(digest(state), one);
    }

    /// The provider's addresses, asked at most once at a time: who comes meanwhile waits for the same answer.
    fn provider(&self, oidc: &Oidc) -> Result<Provider, &'static str> {
        let mut known = lock(&self.provider);
        if let Some((_, p)) = known.as_ref().filter(|(until, _)| *until > now()) {
            return p.clone();
        }
        let found = discover(oidc);
        *known = Some((now() + if found.is_ok() { KNOWN } else { UNREACHED }, found.clone()));
        found
    }

    /// As if every sign-in on its way began this much earlier.
    #[cfg(test)]
    pub fn age(&self, seconds: u64) {
        lock(&self.waiting).values_mut().for_each(|w| w.began -= seconds);
    }
}

// ----- the provider -----

pub fn agent(ca_file: Option<&Path>) -> Result<ureq::Agent, String> {
    let agent = ureq::AgentBuilder::new().timeout_connect(PATIENCE).timeout(PATIENCE).redirects(0);
    Ok(match ca_file {
        Some(file) => agent.tls_config(trusting(&std::fs::read(file).map_err(|e| format!("{} can't be read: {e}", file.display()))?).map_err(|e| format!("{}: {e}", file.display()))?),
        None => agent,
    }
    .build())
}

/// TLS that trusts the CAs in this PEM text and no others.
pub fn trusting(pem: &[u8]) -> Result<Arc<rustls::ClientConfig>, String> {
    use rustls::pki_types::{pem::PemObject, CertificateDer};
    let mut roots = rustls::RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(pem) {
        roots.add(cert.map_err(|_| "it isn't a PEM certificate")?).map_err(|_| "a certificate in it can't be used")?;
    }
    if roots.is_empty() {
        return Err("it holds no certificate".into());
    }
    client(roots)
}

/// TLS that trusts the public CAs.
pub fn public() -> Result<Arc<rustls::ClientConfig>, String> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    client(roots)
}

fn client(roots: rustls::RootCertStore) -> Result<Arc<rustls::ClientConfig>, String> {
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(ring())).with_safe_default_protocol_versions().map_err(|_| "TLS can't be set up")?;
    Ok(Arc::new(config.with_root_certificates(roots).with_no_client_auth()))
}

/// The crypto of TLS, the one ureq uses too. (rustls calls it old; its other one needs a C build.)
#[allow(deprecated)]
fn ring() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

fn read_json(r: ureq::Response) -> Option<Value> {
    serde_json::from_reader(r.into_reader().take(MOST_ANSWER)).ok().filter(Value::is_object)
}

fn discover(oidc: &Oidc) -> Result<Provider, &'static str> {
    let agent = agent(oidc.ca_file.as_deref()).map_err(|_| "TRANSFER_OIDC_CA_FILE can't be used any more")?;
    let r = match agent.get(&format!("{}/.well-known/openid-configuration", bare(&oidc.issuer))).call() {
        Ok(r) if r.status() == 200 => r,
        Ok(_) | Err(ureq::Error::Status(..)) => return Err("there is no provider at TRANSFER_OIDC_ISSUER"),
        Err(_) => return Err("the provider can't be reached, or its certificate isn't trusted"),
    };
    let about = read_json(r).ok_or("the provider's description can't be read")?;
    let text = |name: &str| about[name].as_str().unwrap_or("").to_string();
    if bare(&text("issuer")) != bare(&oidc.issuer) {
        return Err("the provider calls itself something else than TRANSFER_OIDC_ISSUER");
    }
    let (sign_in, token) = (text("authorization_endpoint"), text("token_endpoint"));
    if !safe(&sign_in) || !safe(&token) {
        return Err("the provider has an address that isn't https");
    }
    let keys = shared::Keys::new(text("jwks_uri"));
    Ok(Provider { agent, sign_in, token, keys, names_itself: about["authorization_response_iss_parameter_supported"] == true })
}

fn exchange(provider: &Provider, oidc: &Oidc, code: &str, verifier: &str) -> Result<String, &'static str> {
    let r = provider.agent.post(&provider.token).set("Accept", "application/json").send_form(&[
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", &back_at(oidc)),
        ("client_id", &oidc.client_id),
        ("client_secret", &oidc.client_secret),
        ("code_verifier", verifier),
    ]);
    match r {
        Ok(r) if r.status() == 200 => {
            let said = read_json(r).ok_or("the provider's answer to the code can't be read")?;
            said["id_token"].as_str().map(str::to_string).ok_or("the provider gave no ID token")
        }
        Ok(_) => Err("the provider sent the server elsewhere with the code"),
        Err(ureq::Error::Status(_, r)) => Err(refusal(read_json(r).as_ref().and_then(|a| a["error"].as_str()).unwrap_or(""))),
        Err(_) => Err("the provider can't be reached with the code"),
    }
}

/// An error of the provider, in words of our own: only the ones the standards have.
fn refusal(error: &str) -> &'static str {
    match error {
        "access_denied" => "the provider refused: access_denied",
        "invalid_client" => "the provider refused: invalid_client (TRANSFER_OIDC_CLIENT_ID or its secret)",
        "invalid_grant" => "the provider refused: invalid_grant",
        "invalid_request" => "the provider refused: invalid_request",
        "invalid_scope" => "the provider refused: invalid_scope (openid profile email groups)",
        "server_error" => "the provider refused: server_error",
        "temporarily_unavailable" => "the provider refused: temporarily_unavailable",
        "unauthorized_client" => "the provider refused: unauthorized_client",
        _ => "the provider refused",
    }
}

// ----- the token -----

/// What an ID token says, once it is certain that this provider made it, for us, for this sign-in, and it still holds.
fn read_token(token: &str, oidc: &Oidc, nonce: &str, now: u64) -> Result<Value, &'static str> {
    let parts: Vec<&str> = token.split('.').collect();
    let [_, payload, _] = parts[..] else { return Err("the token can't be read") };
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).map_err(|_| "the token can't be read")?;
    let claims: Value = serde_json::from_slice(&bytes).ok().filter(Value::is_object).ok_or("the token can't be read")?;
    if claims["iss"].as_str().map(bare) != Some(bare(&oidc.issuer)) {
        return Err("the token is another provider's");
    }
    let us = |v: &Value| v.as_str() == Some(&oidc.client_id);
    let (for_us, several) = match &claims["aud"] {
        Value::Array(all) => (all.iter().any(us), all.len() > 1),
        one => (us(one), false),
    };
    // (`azp`: whom it was made for, when others may read it too.)
    let made_for_us = match claims.get("azp") {
        Some(azp) => us(azp),
        None => !several,
    };
    if !for_us || !made_for_us {
        return Err("the token is for another app");
    }
    // (Nothing is added for clocks that differ: a session that begins at its end sends people round and round.)
    if !claims["exp"].as_f64().is_some_and(|e| e > now as f64) {
        return Err("the token's time is over (or this server's clock is wrong)");
    }
    if nonce.is_empty() || claims["nonce"].as_str().map(digest) != Some(digest(nonce)) {
        return Err("the token is of another sign-in");
    }
    Ok(claims)
}

/// The text of a claim. One that is empty, endless or has line ends and such in it is none: never cut off, because
/// what is left could be someone else's name.
fn said(claims: &Value, name: &str) -> Option<String> {
    let text = claims.get(name)?.as_str()?.trim();
    (!text.is_empty() && text.chars().count() <= MOST_CLAIM && !text.chars().any(char::is_control)).then(|| text.to_string())
}

/// Whether the e-mail address in it is theirs. One the provider didn't check is nobody's: anyone can have typed it, and
/// transfers are for an address. What says no is a no, whatever the setting is.
fn vouched(claims: &Value, oidc: &Oidc) -> bool {
    email_verified(claims) || (claims["email_verified"].is_null() && oidc.trust_email)
}

fn email_verified(claims: &Value) -> bool {
    match &claims["email_verified"] {
        Value::Bool(yes) => *yes,
        // (Some providers send it as text.)
        Value::String(yes) => yes.eq_ignore_ascii_case("true"),
        _ => false,
    }
}

fn directory_claim(claims: &Value, oidc: &Oidc, key: &str) -> Option<String> {
    said(claims, key).filter(|_| key != "email" || vouched(claims, oidc))
}

/// A trust override for legacy email delivery must never link accounts.
fn verified_mail(claims: &Value) -> bool {
    email_verified(claims) && said(claims, "email").is_some_and(|mail| crate::mail::address(&mail).is_some())
}

fn person(claims: &Value, oidc: &Oidc, admin_groups: &[String]) -> Option<Person> {
    let subject = claims["sub"].as_str().filter(|s| !s.is_empty())?;
    let vouched = vouched(claims, oidc);
    let email = said(claims, "email").filter(|_| vouched).unwrap_or_default();
    let login = said(claims, &oidc.login_claim).filter(|_| vouched || oidc.login_claim != "email");
    let login = login.or_else(|| Some(email.clone()).filter(|e| !e.is_empty())).unwrap_or_else(|| subject.to_string());
    let admin = claims["groups"].as_array().is_some_and(|all| all.iter().filter_map(Value::as_str).any(|one| admin_groups.iter().any(|g| g == one)));
    Some(Person {
        // (No issuer has a space in it: no two pairs give the same.)
        id: digest(&format!("{} {subject}", bare(&oidc.issuer))),
        other_owners: Vec::new(),
        name: said(claims, "name").unwrap_or_else(|| login.clone()),
        email,
        login,
        admin,
        directory_names: false,
        place: Place::None,
    })
}

/// Only what they are called, never what is in them.
fn claim_names(claims: &Value) -> String {
    let plain = |n: &&String| n.len() <= 60 && n.chars().all(|c| c.is_ascii_alphanumeric() || "_-:/.".contains(c));
    claims.as_object().map(|all| all.keys().filter(plain).take(50).cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default()
}

// ----- addresses -----

fn bare(address: &str) -> &str {
    address.strip_suffix('/').unwrap_or(address)
}

fn back_at(oidc: &Oidc) -> String {
    format!("{}/oidc-callback", oidc.public_url)
}

/// Each sign-in has a cookie of its own, so that several tabs can come back at once.
fn cookie_of(state: &str) -> String {
    format!("transfer-in-{}", &digest(state)[..12])
}

/// https, or http on this computer itself. Stricter than a browser, so that the computer judged here is certainly the
/// one that is asked.
pub(crate) fn safe(address: &str) -> bool {
    if !address.bytes().all(|b| b.is_ascii_graphic() && !matches!(b, b'\\' | b'#' | b'@')) {
        return false;
    }
    let (https, rest) = match (address.strip_prefix("https://"), address.strip_prefix("http://")) {
        (Some(rest), _) => (true, rest),
        (_, Some(rest)) => (false, rest),
        _ => return false,
    };
    let host = rest.split(['/', '?']).next().unwrap_or("");
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) if !port.ends_with(']') => (name, Some(port)),
        _ => (host, None),
    };
    if port.is_some_and(|p| !p.bytes().all(|b| b.is_ascii_digit()) || p.parse::<u16>().is_err()) {
        return false;
    }
    let six = name.strip_prefix('[').and_then(|n| n.strip_suffix(']')).is_some_and(|n| n.parse::<std::net::Ipv6Addr>().is_ok());
    let named = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'));
    if https { six || named } else { matches!(name, "localhost" | "127.0.0.1" | "[::1]") }
}

/// The path to go to after signing in: one on this site, or else the front page.
fn own_path(to: &str) -> &str {
    // (A browser reads "\" as "/", leaves out tabs and line ends, and takes "//name" for another site.)
    let ours = to.starts_with('/') && !to.contains("//") && !to.contains('\\') && to.bytes().all(|b| b.is_ascii_graphic()) && to.len() <= MOST_PATH;
    let path = to.split(['?', '#']).next().unwrap_or("");
    // (Coming back to signing in would go round for ever.)
    if ours && !matches!(path, "/sign-in" | "/oidc-callback") { to } else { "/" }
}

fn encode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn decode(text: &str) -> String {
    let b = text.as_bytes();
    let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 2;
            }
            (b'+', ..) => out.push(b' '),
            (c, ..) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn pairs(query: &str) -> Vec<(String, String)> {
    query.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (decode(k), decode(v))).collect()
}

fn value<'a>(pairs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    pairs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

// ----- answers -----

fn go(to: &str) -> Answer {
    Response::from_data(Vec::new()).with_status_code(303).with_header(header("Location", to)).with_header(header("Cache-Control", "no-store"))
}

/// A small page of its own: the browser is here by itself, without the app around it. It never tries again by itself.
fn sorry(req: Request, app: &App, status: u16, what: &str, to: &str, cookie: Option<tiny_http::Header>) {
    warning!("a sign-in failed: {what}");
    let language = crate::sessions::language(&req, app);
    let lang = language.code();
    let (words, again) = language.pick([
        ("Het inloggen is niet gelukt.", "Probeer het opnieuw"),
        ("Signing in didn't work.", "Try again"),
        ("Die Anmeldung ist fehlgeschlagen.", "Erneut versuchen"),
        ("La connexion a échoué.", "Réessayer"),
        ("No se ha podido iniciar sesión.", "Volver a intentarlo"),
    ]);
    let html = format!("<!doctype html><html lang=\"{lang}\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width\"><title>{}</title><p>{words}</p><p><a href=\"/sign-in?to={}\">{again}</a></p></html>", app.branding().html_name(), encode(to));
    let mut r = Response::from_data(html.into_bytes())
        .with_status_code(status)
        .with_header(header("Content-Type", "text/html; charset=utf-8"))
        .with_header(header("Content-Security-Policy", "default-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'"))
        .with_header(header("Cache-Control", "no-store"));
    if let Some(c) = cookie {
        r = r.with_header(c);
    }
    respond(req, r);
}

/// Whether the server may start with these settings (asked by `http::serve`, not by the tests). Doesn't ask the
/// provider anything: that may be away for a moment.
pub fn check(settings: &Settings) -> Result<(), String> {
    let Some(oidc) = &settings.oidc else {
        let Some((_, admin)) = &settings.dev_user else {
            return Err("nobody can sign in: set TRANSFER_OIDC_ISSUER (docs/CONFIGURATION.md)".into());
        };
        warning!("TRANSFER_DEV_USER is set: EVERYONE who can reach this server is signed in{}. Only for tests.", if *admin { ", AS AN ADMIN" } else { "" });
        return Ok(());
    };
    if settings.dev_user.is_some() {
        return Err("TRANSFER_DEV_USER is only for tests: it can't be there together with TRANSFER_OIDC_ISSUER".into());
    }
    if !safe(&oidc.issuer) || oidc.issuer.contains('?') {
        return Err("TRANSFER_OIDC_ISSUER must be an https:// address (http:// only for this computer itself)".into());
    }
    if !safe(&oidc.public_url) || oidc.public_url.split_once("://").is_none_or(|(_, rest)| rest.contains(['/', '?'])) {
        return Err("TRANSFER_PUBLIC_URL must be like https://transfer.example.com, without a path (http:// only for this computer itself)".into());
    }
    if let Some(endpoint) = oidc.passive_adfs.as_ref().filter(|_| settings.page.anonymous_uploads) {
        if !safe(endpoint) || endpoint.contains('?') || !endpoint.ends_with("/adfs/ls")
            || url::Url::parse(endpoint).is_err() || url::Url::parse(&oidc.issuer).is_err()
        {
            return Err("TRANSFER_OIDC_PASSIVE_ADFS_URL must be an ADFS endpoint ending in /adfs/ls".into());
        }
    }
    agent(oidc.ca_file.as_deref()).map_err(|e| format!("TRANSFER_OIDC_CA_FILE: {e}"))?;
    match settings.admin_groups.len() {
        0 => warning!("TRANSFER_ADMIN_GROUP isn't set: nobody is an admin"),
        n => info!("admin groups in TRANSFER_ADMIN_GROUP: {n}"),
    }
    Ok(())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    fn oidc() -> Oidc {
        Oidc { issuer: "https://idp.example.com".into(), client_id: "transfer".into(), client_secret: "s".into(), public_url: "https://t.example.com".into(), ca_file: None, login_claim: "preferred_username".into(), trust_email: false, shared: None, early_login: false, passive_adfs: None }
    }

    fn token(claims: &Value) -> String {
        format!("e30.{}.x", URL_SAFE_NO_PAD.encode(claims.to_string()))
    }

    #[test]
    fn only_a_path_on_this_site() {
        for good in ["/", "/k3v9", "/ask/k3v9?x=1#y", "/admin"] {
            assert_eq!(own_path(good), good);
        }
        let long = format!("/{}", "a".repeat(MOST_PATH));
        for bad in ["", "k3v9", "//evil.com", "/\\evil.com", "\\\\evil.com", "/a//evil.com", "https://evil.com", "javascript:alert(1)", "/\t/evil.com", "/a\r\nSet-Cookie: x=1", " /", "/é", "/sign-in?to=/", "/oidc-callback", &long] {
            assert_eq!(own_path(bad), "/", "{bad:?}");
        }
        assert_eq!(own_path(&decode("%2F%2Fevil.com")), "/");
        assert_eq!(decode("%2Fa%20b+c%zz%"), "/a b c%zz%");
        assert_eq!(decode(&encode("/é&=+ %")), "/é&=+ %");
    }

    #[test]
    fn only_https_or_this_computer() {
        for good in ["https://idp.example.com", "https://idp.example.com:8443/dex?x=1", "https://[2001:db8::1]:443/", "http://127.0.0.1:5556/dex", "http://localhost", "http://[::1]:1"] {
            assert!(safe(good), "{good}");
        }
        for bad in ["", "idp.example.com", "ftp://x", "https://", "https://:443", "http://idp.example.com", "http://localhost.evil.com", "http://127.0.0.1@evil.com", "http://localhost\\@evil.com", "http://localhost#x", "http://127.0.0.1:x", "http://127.0.0.1:99999", "https://a b", "https://a\n"] {
            assert!(!safe(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_token_must_be_ours_and_of_now() {
        let good = json!({ "iss": "https://idp.example.com", "aud": "transfer", "exp": 1000, "nonce": "n", "sub": "1" });
        let with = |name: &str, v: Value| {
            let mut c = good.clone();
            c[name] = v;
            read_token(&token(&c), &oidc(), "n", 999).is_ok()
        };
        assert!(with("iss", json!("https://idp.example.com/")) && with("aud", json!(["transfer"])) && with("azp", json!("transfer")));
        for (name, v) in [
            ("iss", json!("https://evil.example.com")),
            ("iss", Value::Null),
            ("aud", json!("other")),
            ("aud", json!([])),
            ("aud", json!(["other", "transfer"])),
            ("azp", json!("other")),
            ("exp", json!(999)),
            ("exp", json!("1000")),
            ("exp", Value::Null),
            ("nonce", json!("m")),
            ("nonce", Value::Null),
        ] {
            assert!(!with(name, v.clone()), "{name}={v}");
        }
        let mut both = good.clone();
        (both["aud"], both["azp"]) = (json!(["other", "transfer"]), json!("transfer"));
        assert!(read_token(&token(&both), &oidc(), "n", 999).is_ok());
        for bad in ["", "a.b", "a.b.c.d", "a.!.c", "e30.W10.x"] {
            assert!(read_token(bad, &oidc(), "n", 999).is_err(), "{bad}");
        }
    }

    #[test]
    fn any_of_several_admin_groups() {
        let several = ["first", "second", "third"].map(String::from);
        let admin = |groups: Value| person(&json!({ "sub": "1", "groups": groups }), &oidc(), &several).unwrap().admin;
        for yes in [json!(["first"]), json!(["x", "third"]), json!([7, "second"])] {
            assert!(admin(yes.clone()), "{yes}");
        }
        for no in [json!([]), json!(["x"]), json!(["First", "second2"]), json!(["first,second"]), json!("first")] {
            assert!(!admin(no.clone()), "{no}");
        }
    }

    #[test]
    fn who_someone_is() {
        let of = |c: Value| person(&c, &oidc(), &["transfer-admins".to_string()]);
        let p = of(json!({ "sub": "1", "name": " Sam de Boer ", "email": "sam@example.com", "email_verified": true, "preferred_username": "sam", "groups": ["a", "transfer-admins"] })).unwrap();
        assert_eq!((p.name.as_str(), p.email.as_str(), p.login.as_str(), p.admin), ("Sam de Boer", "sam@example.com", "sam", true));
        let p = of(json!({ "sub": "1", "name": "sam.deboer@example.com", "email": "sam@example.com", "email_verified": "true" })).unwrap();
        assert_eq!((p.name.as_str(), p.login.as_str(), p.admin), ("sam.deboer@example.com", "sam@example.com", false));
        let p = of(json!({ "sub": "1" })).unwrap();
        assert_eq!((p.name.as_str(), p.email.as_str(), p.login.as_str()), ("1", "", "1"));
        // An address nobody checked counts for nothing, also not as the login name.
        let trusting = Oidc { trust_email: true, ..oidc() };
        let silent = json!({ "sub": "1", "email": "boss@example.com" });
        for no in [json!(false), json!("false"), json!(""), json!("yes"), json!(1), json!(["true"]), Value::Null] {
            let mut c = silent.clone();
            c["email_verified"] = no.clone();
            let p = of(c.clone()).unwrap();
            assert_eq!((p.email.as_str(), p.login.as_str()), ("", "1"), "{no}");
            assert_eq!(person(&c, &Oidc { login_claim: "email".into(), ..oidc() }, &[]).unwrap().login, "1");
            // Where addresses are trusted, only saying nothing at all is enough.
            assert_eq!(person(&c, &trusting, &[]).unwrap().email.is_empty(), !no.is_null(), "{no}");
        }
        assert_eq!(of(silent.clone()).unwrap().email, "");
        assert_eq!(person(&silent, &trusting, &[]).unwrap().login, "boss@example.com");
        // Not a name: never cut off into someone else's.
        assert_eq!(of(json!({ "sub": "1", "preferred_username": "sam\nx" })).unwrap().login, "1");
        assert_eq!(of(json!({ "sub": "1", "preferred_username": "a".repeat(MOST_CLAIM + 1) })).unwrap().login, "1");
        assert!(of(json!({ "name": "x" })).is_none() && of(json!({ "sub": "" })).is_none());
        // Only the whole name of the group, and nobody when there is none.
        for groups in [json!(["transfer-admins2", "Transfer-Admins"]), json!("transfer-admins"), Value::Null] {
            assert!(!of(json!({ "sub": "1", "groups": groups })).unwrap().admin);
        }
        assert!(!person(&json!({ "sub": "1", "groups": ["", "x"] }), &oidc(), &[]).unwrap().admin);
        // Another provider's "1" is someone else.
        assert_ne!(p.id, person(&json!({ "sub": "1" }), &Oidc { issuer: "https://other.example.com".into(), ..oidc() }, &[]).unwrap().id);
    }

    #[test]
    fn claims_are_logged_by_name_only() {
        assert_eq!(claim_names(&json!({ "email": "sam@example.com", "a\nb": 1, "sub": "1" })), "email, sub");
    }

    #[test]
    fn waiting_has_an_end() {
        let flow = Flow::default();
        let one = |began| Waiting { mode: Mode::Manual, passive: false, reply: None, browser: String::new(), nonce: String::new(), verifier: String::new(), to: String::new(), began, from: "192.0.2.1".into() };
        for n in 0..MOST_WAITING + 5 {
            lock(&flow.waiting).insert(n.to_string(), Waiting { from: n.to_string(), ..one(1000) });
        }
        lock(&flow.waiting).insert("oldest".into(), Waiting { from: "192.0.2.2".into(), ..one(999) });
        flow.wait("new", one(1001));
        assert!(!lock(&flow.waiting).contains_key("oldest"));
        flow.wait("later", one(1001 + TAKES));
        assert_eq!(lock(&flow.waiting).len(), 1);
        // One visitor who begins again and again takes nobody else's place.
        flow.wait("another's", Waiting { from: "192.0.2.2".into(), ..one(1001 + TAKES) });
        for n in 0..MOST_WAITING_EACH + 5 {
            flow.wait(&n.to_string(), one(1002 + TAKES));
        }
        let all = lock(&flow.waiting);
        assert!(all.contains_key(&digest("another's")) && all.len() == MOST_WAITING_EACH + 1);
    }

    #[test]
    fn what_the_server_starts_with() {
        let dir = crate::store::tests::Scratch::new();
        let not_a_ca = dir.0.join("ca").to_string_lossy().to_string();
        std::fs::write(&not_a_ca, "hello").unwrap();
        let start = |more: &[(&str, &str)]| {
            let base = [("ISSUER", "https://idp.example.com"), ("CLIENT_ID", "t"), ("CLIENT_SECRET", "s")].map(|(k, v)| (format!("TRANSFER_OIDC_{k}"), v));
            let get = |n: &str| {
                let more = more.iter().find(|(k, _)| format!("TRANSFER_{k}") == n).map(|(_, v)| v.to_string());
                more.or_else(|| base.iter().find(|(k, _)| k == n).map(|(_, v)| v.to_string()))
            };
            check(&crate::config::read(get)?)
        };
        let url = ("PUBLIC_URL", "https://t.example.com/");
        start(&[url]).unwrap();
        for bad in [("OIDC_ISSUER", "http://idp.example.com"), ("OIDC_ISSUER", "https://idp.example.com?x"), ("OIDC_CA_FILE", "/there/is/no/such"), ("OIDC_CA_FILE", &not_a_ca), ("DEV_USER", "sam")] {
            assert!(start(&[bad, url]).is_err(), "{bad:?}");
        }
        for bad in ["http://t.example.com", "https://t.example.com/transfer", "t.example.com"] {
            assert!(start(&[("PUBLIC_URL", bad)]).is_err(), "{bad}");
        }
        assert!(check(&crate::config::read(|_| None).unwrap()).is_err(), "neither a provider nor a dev user");
        check(&crate::config::read(|n| (n == "TRANSFER_DEV_USER").then(|| "sam:admin".into())).unwrap()).unwrap();
    }

    /// TLS for a server, by a certificate a CA of its own made for `name`; and that CA.
    pub fn vouched(name: &str) -> (Arc<rustls::ServerConfig>, String) {
        use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
        let ca_key = KeyPair::generate().unwrap();
        let mut ca = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let pem = ca.self_signed(&ca_key).unwrap().pem();
        let key = KeyPair::generate().unwrap();
        let cert = CertificateParams::new(vec![name.to_string()]).unwrap().signed_by(&key, &Issuer::new(ca, ca_key)).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(ring())).with_safe_default_protocol_versions().unwrap().with_no_client_auth();
        let config = Arc::new(config.with_single_cert(vec![cert.der().clone()], rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into())).unwrap());
        (config, pem)
    }

    /// A provider's description over TLS. Gives the CA too.
    fn over_tls(name: &str) -> (String, String) {
        use std::io::Write;
        let (config, pem) = vouched(name);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("https://localhost:{}", listener.local_addr().unwrap().port());
        let body = json!({ "issuer": at, "authorization_endpoint": format!("{at}/auth"), "token_endpoint": format!("{at}/token") }).to_string();
        std::thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                let mut tls = rustls::StreamOwned::new(rustls::ServerConnection::new(config.clone()).unwrap(), socket);
                // (Who doesn't trust the certificate goes away here.)
                if tls.read(&mut [0u8; 4096]).is_ok_and(|n| n > 0) {
                    let _ = write!(tls, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    tls.conn.send_close_notify();
                    let _ = tls.flush();
                }
            }
        });
        (at, pem)
    }

    #[test]
    fn a_private_ca_is_trusted_only_when_it_is_given() {
        let dir = crate::store::tests::Scratch::new();
        let ask = |issuer: &str, pem: Option<&str>| {
            let file = dir.0.join("ca");
            std::fs::write(&file, pem.unwrap_or("")).unwrap();
            discover(&Oidc { issuer: issuer.into(), ca_file: pem.map(|_| file), ..oidc() }).map(|p| p.token)
        };
        let (at, pem) = over_tls("localhost");
        assert_eq!(ask(&at, Some(&pem)), Ok(format!("{at}/token")));
        assert!(ask(&at, None).is_err());
        let (other, others) = over_tls("other.example.com");
        assert!(ask(&at, Some(&others)).is_err(), "another CA");
        assert!(ask(&other, Some(&others)).is_err(), "a certificate for another name");
    }
}
