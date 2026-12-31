//! Optional Dex SAML bridge. Never render Dex's active form or follow arbitrary
//! redirects. Recognize its unsigned request and send only a passive request to
//! the administrator's pinned ADFS endpoint. Dex still validates the assertion.
use super::{bare, Oidc};
use base64::{engine::general_purpose::STANDARD, Engine};
use flate2::{write::DeflateEncoder, Compression};
use std::io::{Read, Write};
use std::time::Duration;
use url::Url;

const LIMIT: u64 = 32 * 1024;

pub(super) fn attempt(agent: &ureq::Agent, oidc: &Oidc, authorization: &str) -> Option<String> {
    let endpoint = oidc.passive_adfs.as_deref()?;
    let issuer = bare(&oidc.issuer);
    let auth = Url::parse(authorization).ok()?;
    if authorization.split_once('?')?.0 != format!("{issuer}/auth") {
        return None;
    }
    let get = |url: &str| agent.get(url).timeout(Duration::from_secs(1)).call().ok();
    let redirect = get(authorization)?;
    if redirect.status() != 302 { return None }
    let connector = auth.join(redirect.header("Location")?).ok()?;
    // Only the configured issuer's single-connector Dex route. In particular
    // never fetch the ADFS URL, arbitrary redirects or the user's callback.
    if connector.as_str().split_once('?')?.0 != format!("{issuer}/auth/saml") {
        return None;
    }
    let form = get(connector.as_str())?;
    if form.status() != 200 { return None }
    let mut html = String::new();
    form.into_reader().take(LIMIT + 1).read_to_string(&mut html).ok()?;
    if html.len() as u64 > LIMIT { return None }
    passive_url(&html, issuer, endpoint)
}

fn passive_url(html: &str, issuer: &str, endpoint: &str) -> Option<String> {
    let field = |marker: &str| html.split_once(marker)?.1.split_once('"').map(|(value, _)| value);
    if field(r#"<form method="post" action=""#)? != endpoint { return None }
    let relay = field(r#"name="RelayState" value=""#)?;
    if relay.is_empty() || relay.len() > 80 || !relay.bytes().all(|c| c.is_ascii_alphanumeric()) { return None }
    let xml = String::from_utf8(STANDARD.decode(field(r#"name="SAMLRequest" value=""#)?).ok()?).ok()?;
    let attrs = xml.split_once('>')?.0;
    if !attrs.starts_with(r#"<AuthnRequest xmlns="urn:oasis:names:tc:SAML:2.0:protocol" "#)
        || !attrs.contains(&format!(" ID=\"{relay}\""))
        || !attrs.contains(&format!(" Destination=\"{endpoint}\""))
        || !attrs.contains(&format!(" AssertionConsumerServiceURL=\"{issuer}/callback\""))
        || xml.contains("IsPassive") || xml.contains("ForceAuthn") || xml.contains("Signature")
        || !xml.ends_with("</AuthnRequest>")
    {
        return None;
    }
    // ADFS accepts HTTP-Redirect binding and returns its answer by POST to Dex.
    // No provider-supplied markup or inline script enters the upload page.
    let xml = xml.replacen("<AuthnRequest ", "<AuthnRequest IsPassive=\"true\" ", 1);
    let mut deflate = DeflateEncoder::new(Vec::new(), Compression::fast());
    deflate.write_all(xml.as_bytes()).ok()?;
    let mut url = Url::parse(endpoint).ok()?;
    url.query_pairs_mut().append_pair("SAMLRequest", &STANDARD.encode(deflate.finish().ok()?)).append_pair("RelayState", relay);
    Some(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::DeflateDecoder;

    const ISSUER: &str = "https://dex.example";
    const ENDPOINT: &str = "https://login.example/adfs/ls";
    const REQUEST: &str = r#"<AuthnRequest xmlns="urn:oasis:names:tc:SAML:2.0:protocol" ID="abc123" Destination="https://login.example/adfs/ls" AssertionConsumerServiceURL="https://dex.example/callback"><Issuer>https://dex.example/</Issuer></AuthnRequest>"#;

    fn form(request: &str) -> String {
        format!(r#"<form method="post" action="{ENDPOINT}" >
            <input type="hidden" name="SAMLRequest" value="{}" />
            <input type="hidden" name="RelayState" value="abc123" /></form>"#, STANDARD.encode(request))
    }

    #[test]
    fn only_a_passive_request_goes_to_the_pinned_endpoint() {
        let url = passive_url(&form(REQUEST), ISSUER, ENDPOINT).unwrap();
        let url = Url::parse(&url).unwrap();
        let params: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(params["RelayState"], "abc123");
        let bytes = STANDARD.decode(params["SAMLRequest"].as_bytes()).unwrap();
        let mut xml = String::new();
        DeflateDecoder::new(bytes.as_slice()).read_to_string(&mut xml).unwrap();
        assert_eq!(xml, REQUEST.replacen("<AuthnRequest ", "<AuthnRequest IsPassive=\"true\" ", 1));
    }

    #[test]
    fn refuse_other_destinations_signed_or_active_requests_and_mismatched_state() {
        for html in [
            form(REQUEST).replace(ENDPOINT, "https://other.example/adfs/ls"),
            form(&REQUEST.replace(ENDPOINT, "https://other.example/adfs/ls")),
            form(&REQUEST.replace(ISSUER, "https://elsewhere.example")),
            form(&REQUEST.replace("abc123", "different")),
            form(&REQUEST.replace("<Issuer>", "<Signature/> <Issuer>")),
            form(&REQUEST.replace("ID=", "ForceAuthn=\"true\" ID=")),
            form(&REQUEST.replace("ID=", "IsPassive=\"false\" ID=")),
            "<form><input type=password></form>".into(),
        ] {
            assert!(passive_url(&html, ISSUER, ENDPOINT).is_none());
        }
    }
}
