use super::*;
use crate::{oidc, tests::serve};
use serde_json::json;

const SECRET: &str = "example-session-key-for-testing-123456";

#[test]
fn explicit_settings_only() {
    let bad = |key: &str, secret: &str, aud: &str| {
        Config::new(key.into(), secret.into(), aud.into()).is_err()
    };
    assert!(bad("", SECRET, "portal"));
    assert!(bad("__Host-transfer", SECRET, "portal"));
    for blank in ["", "  ", "undefined", "null"] {
        assert!(bad("example", blank, "portal"), "{blank:?}");
    }
    assert!(
        !bad("example", "short", "portal"),
        "the parent app chooses the length"
    );
    assert!(bad("example", SECRET, "*"));
    assert!(bad("example", SECRET, "portal,"));
    assert!(crate::config::read(
        |key| (key == "TRANSFER_SHARED_SESSION_ENABLED").then(|| "true".into())
    )
    .is_err());
}

#[test]
fn audience_issuer_subject_and_both_expirations_are_required_to_match() {
    let c = Config::new("example".into(), SECRET.into(), "portal, files".into()).unwrap();
    let mut claims =
        json!({"aud":["portal","other"],"azp":"portal","iss":"issuer","sub":"123","exp":900});
    assert_eq!(c.expires(&claims, "issuer", Some(500), 300), Some(500));
    assert_eq!(c.expires(&claims, "issuer", None, 300), Some(900));
    assert_eq!(c.expires(&claims, "issuer", Some(300), 300), None);
    for (field, bad) in [
        ("iss", json!("different")),
        ("sub", json!("")),
        ("aud", json!("other")),
        ("azp", json!("other")),
        ("azp", Value::Null),
        ("exp", json!(300)),
        ("exp", Value::Null),
        ("nbf", json!(301)),
        ("iat", json!(400)),
    ] {
        let mut wrong = claims.clone();
        wrong[field] = bad;
        assert_eq!(c.expires(&wrong, "issuer", None, 300), None, "{field}");
    }
    claims.as_object_mut().unwrap().remove("azp");
    assert_eq!(c.expires(&claims, "issuer", None, 300), None);
    claims["aud"] = json!("files");
    assert_eq!(c.expires(&claims, "issuer", None, 300), Some(900));
}

const ORIGINAL: [(&str, &str); 8] = [
    ("OIDC_ISSUER", "https://issuer.example"),
    ("OIDC_CLIENT_ID", "transfer"),
    ("OIDC_CLIENT_SECRET", "test"),
    ("PUBLIC_URL", "https://files.example"),
    ("ADMIN_GROUP", "admins"),
    ("SHARED_SESSION_COOKIE", "example"),
    ("SHARED_SESSION_SECRET", SECRET),
    ("SHARED_SESSION_AUDIENCES", "portal"),
];

fn provider(fixture: &Value) -> Provider {
    let agent = oidc::agent(None).unwrap();
    let keys = Keys::new("https://issuer.example/keys".into());
    {
        let mut cached = lock(&keys.cache);
        cached.keys = fixture["keys"].as_array().unwrap().clone();
        cached.refresh = now() + 300;
    }
    Provider {
        agent,
        keys,
        sign_in: "https://issuer.example/auth".into(),
        token: "https://issuer.example/token".into(),
        names_itself: false,
    }
}

fn signed_cookie(config: &Config, jwt: &str, end: u64) -> String {
    let p = STANDARD.encode(json!({"access_token":jwt,"jwt_expiration":end}).to_string());
    let mac = hmac::sign(&config.key, p.as_bytes());
    format!("example={p}.{}", STANDARD_NO_PAD.encode(mac.as_ref()))
}

#[test]
fn shared_login_needs_the_claims_used_for_admin_and_directory_linking() {
    // Additional synthetic RS256 tokens, signed with a discarded test key.
    let fixture: Value = serde_json::from_str(include_str!("fixture.json")).unwrap();
    let mut vars = ORIGINAL.to_vec();
    vars.push(("SHARED_SESSION_ENABLED", "true"));
    let provider = provider(&fixture);
    let login = |server: &crate::tests::Running, token: &str| {
        *lock(&server.app.sessions.flow.provider) = Some((now() + 300, Ok(provider.clone())));
        let config = server
            .app
            .settings
            .oidc
            .as_ref()
            .unwrap()
            .shared
            .as_ref()
            .unwrap();
        let cookie = signed_cookie(config, fixture[token].as_str().unwrap(), now() + 300);
        let response = server.get_as(&cookie, "/sign-in?to=%2Fmine");
        (response, cookie)
    };
    let fallback = |server: &crate::tests::Running, token: &str| {
        let (response, _) = login(server, token);
        let location = response.header("Location")[0];
        assert!(location.starts_with("https://issuer.example/auth?"));
        assert!(location.contains("scope=openid%20profile%20email%20groups"));
        assert!(server.app.people.all().is_empty());
    };
    let s = serve(&vars);
    fallback(&s, "profile_only");
    // An explicit empty list is a valid answer. It grants no privileges.
    let (response, parent) = login(&s, "non_member");
    assert_eq!(response.header("Location"), ["/mine"]);
    let local = response.header("Set-Cookie")[0].split(';').next().unwrap();
    let me: Value = s.get_as(&format!("{local}; {parent}"), "/api/me").json();
    assert_eq!(me["admin"], false);
    // Any one of several groups, also by the parent's token.
    for (groups, admin) in [("other, admins", true), ("other,another", false)] {
        let mut several = vars.clone();
        several.retain(|(k, _)| *k != "ADMIN_GROUP");
        several.push(("ADMIN_GROUP", groups));
        let s = serve(&several);
        let (response, parent) = login(&s, "no_verification");
        let local = response.header("Set-Cookie")[0].split(';').next().unwrap();
        let me: Value = s.get_as(&format!("{local}; {parent}"), "/api/me").json();
        assert_eq!(me["admin"], admin, "{groups}");
    }

    vars.retain(|(k, _)| *k != "ADMIN_GROUP");
    assert_eq!(
        login(&serve(&vars), "profile_only").0.header("Location"),
        ["/mine"]
    );
    vars.extend([
        ("LDAP_ADDRESS", "ldap://127.0.0.1:1"),
        ("LDAP_BASE", "dc=example"),
        ("LDAP_JOIN_CLAIM", "email"),
        ("LDAP_JOIN_ATTRIBUTE", "mail"),
    ]);
    fallback(&serve(&vars), "profile_only");
    vars.extend([
        ("LDAP_JOIN_PROVIDER", "true"),
        ("OIDC_TRUST_EMAIL", "true"),
        ("ADMIN_GROUP", "admins"),
        ("LDAP_LINK_ADMIN", "true"),
    ]);
    fallback(&serve(&vars), "no_verification");
}

#[test]
fn real_router_cookie_starts_a_bound_session_and_cannot_override_token_identity() {
    // React Router 8 createCookieSessionStorage, synthetic RS256 token and public key.
    // The signing key was discarded after generating the fixture.
    let fixture: Value = serde_json::from_str(include_str!("fixture.json")).unwrap();
    let cookie = fixture["cookie"].as_str().unwrap();
    let disabled = serve(&ORIGINAL);
    assert!(disabled
        .app
        .settings
        .oidc
        .as_ref()
        .unwrap()
        .shared
        .is_none());
    let mut enabled = ORIGINAL.to_vec();
    enabled.push(("SHARED_SESSION_ENABLED", "true"));
    let s = serve(&enabled);
    let provider = provider(&fixture);
    for server in [&s, &disabled] {
        *lock(&server.app.sessions.flow.provider) = Some((now() + 300, Ok(provider.clone())));
    }
    let visit = |server: &crate::tests::Running, path: &str, cookie: &str| {
        server.ask(
            "GET",
            path,
            &[("Accept", "text/html"), ("Cookie", cookie)],
            b"",
        )
    };
    assert_eq!(visit(&disabled, "/", cookie).status, 200);
    assert!(visit(&disabled, "/sign-in", cookie).header("Location")[0]
        .starts_with("https://issuer.example/auth?"));
    for public in ["/ask/example", "/example", "/signed-out"] {
        assert_eq!(visit(&s, public, cookie).status, 200);
    }
    for path in ["/", "/mine", "/admin", "/text", "/settings", "/ask"] {
        let r = visit(&s, path, cookie);
        assert!(r.header("Location")[0].starts_with("/sign-in?to="));
        assert!(r.body.is_empty());
    }
    let raw = cookie.strip_prefix("example=").unwrap();
    let config = s
        .app
        .settings
        .oidc
        .as_ref()
        .unwrap()
        .shared
        .as_ref()
        .unwrap();
    let token = config.open(raw).unwrap().access_token;
    let sign = |jwt: &str, end: u64| signed_cookie(config, jwt, end);
    let wrong = token.replacen('.', ".A", 1);
    for bad in [
        String::new(),
        format!("{cookie}x"),
        format!("{cookie}; {cookie}"),
        sign(&wrong, now() + 60),
        sign(&token, now() - 1),
    ] {
        let r = visit(&s, "/sign-in", &bad);
        assert!(r.header("Location")[0].starts_with("https://issuer.example/auth?"));
        assert!(s.app.people.all().is_empty());
    }
    let r = visit(&s, "/sign-in?to=%2Fmine", cookie);
    assert_eq!(r.header("Location"), ["/mine"]);
    let local = r.header("Set-Cookie")[0].split(';').next().unwrap();
    assert!(local.starts_with("__Host-transfer="));
    let both = format!("{local}; {cookie}");
    assert_eq!(visit(&s, "/mine", &both).status, 200);
    let me: Value = s.get_as(&both, "/api/me").json();
    assert_eq!(me["name"], "Morgan");
    assert_eq!(me["admin"], true);
    let updated = format!("{local}; {}", sign(&token, now() + 120));
    assert_eq!(s.get_as(&updated, "/api/me").status, 200);
    let changed = format!("{local}; {}", sign(&wrong, now() + 120));
    assert_eq!(s.get_as(&changed, "/api/me").status, 401);
    assert_eq!(s.get_as(local, "/api/me").status, 401);
    assert_eq!(s.get_as(&format!("{both}x"), "/api/me").status, 401);
    let out = s.post_as(&both, "/api/sign-out", &());
    let marker = out.header("Set-Cookie")[1].split(';').next().unwrap();
    assert_eq!(s.get_as(&both, "/api/me").status, 401);
    let signed_out = format!("{marker}; {cookie}");
    assert_eq!(
        visit(&s, "/", &signed_out).header("Location"),
        ["/signed-out"]
    );
    assert_eq!(visit(&s, "/sign-in", &signed_out).header("Location"), ["/"]);
}
