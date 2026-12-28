//! Optional, read-only sign-in from a React Router cookie. The cookie signature
//! and the provider's JWT signature are independent checks. Neither the cookie's
//! profile fields nor the JWT header can supply an identity or a verification key.
use super::{read_json, safe, Oidc, Provider};
use crate::store::{lock, now};
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use ring::{hmac, signature};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::{Arc, Mutex};
use tiny_http::Request;

#[derive(Clone)]
pub struct Config {
    cookie: String,
    key: hmac::Key,
    audiences: Vec<String>,
}

impl Config {
    pub fn new(cookie: String, secret: String, audiences: String) -> Result<Self, String> {
        if cookie.is_empty()
            || cookie.len() > 128
            || !cookie
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
            || matches!(
                cookie.trim_start_matches("__Host-"),
                "transfer" | "transfer-signed-out"
            )
            || cookie
                .trim_start_matches("__Host-")
                .starts_with("transfer-in-")
        {
            return Err("TRANSFER_SHARED_SESSION_COOKIE must be a distinct cookie name".into());
        }
        // The parent app chose this secret, so any length is taken. Only blanks are refused,
        // and what an unset variable turns into: anyone could guess those.
        if matches!(secret.trim(), "" | "undefined" | "null") {
            return Err("TRANSFER_SHARED_SESSION_SECRET is needed: the parent app's cookie signing secret".into());
        }
        let audiences: Vec<_> = audiences.split(',').map(|s| s.trim().to_owned()).collect();
        if audiences
            .iter()
            .any(|a| a.is_empty() || a.contains('*') || a.contains(char::is_whitespace))
        {
            return Err(
                "TRANSFER_SHARED_SESSION_AUDIENCES requires explicit comma-separated audiences"
                    .into(),
            );
        }
        Ok(Self {
            cookie,
            key: hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes()),
            audiences,
        })
    }

    pub(super) fn authenticate(
        self: &Arc<Self>,
        req: &Request,
        oidc: &Oidc,
        provider: &Provider,
    ) -> Option<(Value, Binding)> {
        let raw = unique_cookie(req, &self.cookie)?;
        let session = self.open(raw)?;
        let mut claims = provider
            .keys
            .verify(&provider.agent, &session.access_token)?;
        let ends = self.expires(&claims, &oidc.issuer, session.jwt_expiration, now())?;
        claims["exp"] = ends.into();
        Some((
            claims,
            Binding {
                config: Arc::clone(self),
                token: Sha256::digest(session.access_token).into(),
                cookie: Sha256::digest(raw).into(),
            },
        ))
    }

    fn open(&self, raw: &str) -> Option<Envelope> {
        let decoded = percent_encoding::percent_decode_str(raw)
            .decode_utf8()
            .ok()?;
        let (payload, tag) = decoded.rsplit_once('.')?;
        let tag = STANDARD_NO_PAD.decode(tag).ok()?;
        hmac::verify(&self.key, payload.as_bytes(), &tag).ok()?;
        serde_json::from_slice(&STANDARD.decode(payload).ok()?).ok()
    }

    fn expires(
        &self,
        claims: &Value,
        issuer: &str,
        session_end: Option<u64>,
        now: u64,
    ) -> Option<u64> {
        let trusted = |a: &Value| {
            a.as_str()
                .is_some_and(|s| self.audiences.iter().any(|v| v == s))
        };
        let audience_ok = match &claims["aud"] {
            Value::Array(values) => {
                values.iter().all(Value::is_string)
                    && values.iter().any(trusted)
                    && (values.len() == 1 || trusted(&claims["azp"]))
            }
            value => trusted(value),
        };
        if !audience_ok
            || claims.get("azp").is_some_and(|v| !trusted(v))
            || claims["iss"].as_str()? != issuer
            || claims["sub"].as_str()?.trim().is_empty()
            || claims
                .get("nbf")
                .is_some_and(|n| n.as_u64().is_none_or(|t| t > now))
            || claims
                .get("iat")
                .is_some_and(|n| n.as_u64().is_none_or(|t| t > now + 60))
        {
            return None;
        }
        let until = claims["exp"].as_u64()?.min(session_end.unwrap_or(u64::MAX));
        (until > now).then_some(until)
    }
}

#[derive(Deserialize)]
struct Envelope {
    access_token: String,
    jwt_expiration: Option<u64>,
}

fn unique_cookie<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    let mut values = req
        .headers()
        .iter()
        .filter(|h| h.field.equiv("Cookie"))
        .flat_map(|h| h.value.as_str().split(';'))
        .filter_map(|s| s.trim().split_once('='))
        .filter_map(|(k, v)| (k == name).then_some(v));
    let raw = values.next()?;
    (raw.len() <= 8192 && values.next().is_none()).then_some(raw)
}

/// A local session must not survive the parent site's logout or account switch.
#[derive(Clone)]
pub struct Binding {
    config: Arc<Config>,
    token: [u8; 32],
    cookie: [u8; 32],
}

impl Binding {
    pub fn matches(&self, req: &Request) -> bool {
        let Some(raw) = unique_cookie(req, &self.config.cookie) else {
            return false;
        };
        if self.cookie == <[u8; 32]>::from(Sha256::digest(raw)) {
            return true;
        }
        // Other frontends can update unrelated session fields without changing
        // the login. Accept a new envelope only for the same verified token.
        self.config.open(raw).is_some_and(|s| {
            s.jwt_expiration.is_none_or(|t| t > now())
                && self.token == <[u8; 32]>::from(Sha256::digest(s.access_token))
        })
    }
}

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
    crit: Option<Value>,
}

#[derive(Default)]
struct Cache {
    refresh: u64,
    keys: Vec<Value>,
}

/// Shared by all clones of one discovery response. Only consult the discovered
/// URI after a valid cookie MAC. Bound fetches even for repeated unknown kids.
#[derive(Clone)]
pub(super) struct Keys {
    uri: String,
    cache: Arc<Mutex<Cache>>,
}

impl Keys {
    pub(super) fn new(uri: String) -> Self {
        Self {
            uri,
            cache: Default::default(),
        }
    }

    fn verify(&self, agent: &ureq::Agent, token: &str) -> Option<Value> {
        let (signed, sig) = token.rsplit_once('.')?;
        let (head, payload) = signed.split_once('.')?;
        let header: Header = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(head).ok()?).ok()?;
        if header.alg != "RS256"
            || header.kid.is_empty()
            || header.crit.is_some()
            || !safe(&self.uri)
        {
            return None;
        }
        let key = {
            let mut cache = lock(&self.cache);
            if now() >= cache.refresh {
                cache.keys.clear();
                cache.refresh = now() + super::UNREACHED;
                let response = agent.get(&self.uri).call().ok()?;
                if response.status() != 200 {
                    return None;
                }
                let mut set = read_json(response)?;
                cache.keys = serde_json::from_value(set["keys"].take()).ok()?;
                cache.refresh = now() + 300;
            }
            let mut found = cache.keys.iter().filter(|k| k["kid"] == header.kid);
            let one = found.next()?.clone();
            if found.next().is_some() {
                return None;
            }
            one
        };
        verify_rs256(&key, signed, sig)?;
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()
    }
}

fn verify_rs256(key: &Value, signed: &str, sig: &str) -> Option<()> {
    if key["kty"] != "RSA"
        || key.get("alg").is_some_and(|alg| alg != "RS256")
        || key.get("use").is_some_and(|purpose| purpose != "sig")
        || key.get("key_ops").is_some_and(|ops| {
            !ops.as_array()
                .is_some_and(|v| v.iter().any(|op| op == "verify"))
        })
    {
        return None;
    }
    let bytes = |s: &str| URL_SAFE_NO_PAD.decode(s).ok();
    let public = signature::RsaPublicKeyComponents {
        n: bytes(key["n"].as_str()?)?,
        e: bytes(key["e"].as_str()?)?,
    };
    public
        .verify(
            &signature::RSA_PKCS1_2048_8192_SHA256,
            signed.as_bytes(),
            &bytes(sig)?,
        )
        .ok()
}

#[cfg(test)]
mod tests;
