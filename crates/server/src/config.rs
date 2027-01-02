//! The settings, all from the environment (`TRANSFER_…`; docs/CONFIGURATION.md). One that can't be read stops
//! the start: better than running with another than was meant.

use transflop_shared::api::Config;
use transflop_shared::lang::Lang;
use transflop_shared::Keep;
use std::path::PathBuf;

const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

#[derive(Clone)]
pub struct Settings {
    pub data: PathBuf,
    pub web: PathBuf,
    pub pinned_language: Option<Lang>,
    pub branding_dir: Option<PathBuf>,
    /// What the page is told, as long as no admin changed the limits (`api::config`).
    pub page: Config,
    /// Bytes that stay free on the disk.
    pub min_free: u64,
    pub uploaded_hook: Option<String>,
    pub downloaded_hook: Option<String>,
    pub oidc: Option<Oidc>,
    /// None: no e-mail.
    pub smtp: Option<Smtp>,
    /// Whoever is a member of one of them is an admin. Empty: nobody is.
    pub admin_groups: Vec<String>,
    pub link_admin: bool,
    /// For tests and building: everyone is this person (and whether they are an admin). Never together with `oidc`.
    pub dev_user: Option<(String, bool)>,
    /// Where the master key is, and one that came before it.
    pub key_file: Option<PathBuf>,
    pub old_key_file: Option<PathBuf>,
    /// Bytes one person may keep, until an admin changes it.
    pub per_person: Option<u64>,
    pub log_days: u64,
    /// A proxy in front says who asks (`X-Forwarded-For`).
    pub trust_proxy: bool,
    /// None: people are named by typing.
    pub ldap: Option<Ldap>,
    /// None: nothing goes to an OpenTelemetry collector.
    pub otel: Option<Otel>,
}

/// The directory of who can be sent something by name. (The names of these as Fileflop has them.)
#[derive(Clone)]
pub struct Ldap {
    /// "ldaps://…", or "ldap://…" that goes on with TLS.
    pub address: String,
    pub starttls: bool,
    pub ca_file: Option<PathBuf>,
    /// The account that looks people up, and its password.
    pub bind: Option<(String, String)>,
    pub base: String,
    /// Who of the directory can be chosen.
    pub filter: String,
    pub id_attribute: String,
    pub name_attribute: String,
    /// Use prefix searches over AD name and account fields in the recipient picker.
    pub ad_search: bool,
    pub use_display_name: bool,
    /// Optional claim-to-attribute pairs for display only, in order.
    pub display_name_lookups: Vec<(String, String)>,
    /// Local display labels for verified, linked accounts. Never used to identify a recipient.
    pub linked_names: std::collections::HashMap<String, String>,
    /// Someone who signs in is who has the value of this claim in this attribute.
    pub join_provider: bool,
    pub join_claim: String,
    pub join_attribute: String,
}

/// Where the logs go, by OpenTelemetry's own variables (`OTEL_…`).
#[derive(Clone)]
pub struct Otel {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub service: String,
    /// What is said about the server with each line.
    pub resource: Vec<(String, String)>,
    pub ca_file: Option<PathBuf>,
}

/// The sign-in provider.
#[derive(Clone)]
pub struct Oidc {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    /// Where people reach this server ("https://transfer.example.com"): the provider sends them back there.
    pub public_url: String,
    pub ca_file: Option<PathBuf>,
    /// The claim that has someone's login name.
    pub login_claim: String,
    /// An e-mail address counts also when the provider doesn't say whether it was checked.
    pub trust_email: bool,
    pub shared: Option<std::sync::Arc<crate::oidc::shared::Config>>,
    pub early_login: bool,
    pub passive_adfs: Option<String>,
}

/// The mail server, and who it is for.
#[derive(Clone)]
pub struct Smtp {
    pub host: String,
    pub port: u16,
    pub tls: MailTls,
    /// A name and its password.
    pub login: Option<(String, String)>,
    pub ca_file: Option<PathBuf>,
    pub from: String,
    /// Who hears that a request waits for an admin.
    pub admins: Vec<String>,
    /// Where mail may go, until an admin changes it. Empty: everywhere.
    pub domains: Vec<String>,
    /// As in `Oidc`: links in a mail start with it.
    pub public_url: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum MailTls {
    None,
    /// Begins without, and goes no further when the server can't encrypt.
    Starttls,
    Implicit,
}

/// Settings of the version before, and what is there instead.
const NO_LONGER: [(&str, &str); 3] = [
    ("UPLOAD_PASSWORD", "who sends signs in now: set TRANSFER_OIDC_ISSUER"),
    ("ADMIN_PASSWORD", "admins sign in now: name their group in TRANSFER_ADMIN_GROUP"),
    ("MAX_AGE", "the longest of TRANSFER_RETENTIONS is the limit, and TRANSFER_LONGER is what an admin can allow"),
];

/// "a=1,b=2", with `%20` and such in it for what can't be written plainly.
fn pairs(list: &str) -> Option<Vec<(String, String)>> {
    let plain = |v: &str| -> Option<String> {
        let (mut out, mut rest) = (Vec::new(), v.trim().as_bytes());
        while let Some((first, more)) = rest.split_first() {
            rest = more;
            out.push(match first {
                b'%' => {
                    let hex = more.get(..2).filter(|h| h.iter().all(u8::is_ascii_hexdigit))?;
                    rest = &more[2..];
                    u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?
                }
                b => *b,
            });
        }
        String::from_utf8(out).ok().filter(|v| !v.contains(char::is_control))
    };
    let one = |p: &str| p.split_once('=').and_then(|(k, v)| Some((plain(k).filter(|k| !k.is_empty())?, plain(v)?)));
    list.split(',').filter(|p| !p.trim().is_empty()).map(one).collect()
}

/// `text`: a variable's value without what is around it, or none.
fn otel(text: impl Fn(&str) -> Option<String>) -> Result<Option<Otel>, String> {
    if text("OTEL_SDK_DISABLED").is_some_and(|v| v.eq_ignore_ascii_case("true")) || text("OTEL_LOGS_EXPORTER").as_deref() == Some("none") {
        return Ok(None);
    }
    // (What is said for logs alone goes before what is said for everything.)
    let either = |name: &str| ["LOGS_", ""].iter().find_map(|of| Some((format!("OTEL_EXPORTER_OTLP_{of}{name}"), text(&format!("OTEL_EXPORTER_OTLP_{of}{name}"))?)));
    let Some((name, address)) = either("ENDPOINT") else { return Ok(None) };
    if address.strip_prefix("https://").or(address.strip_prefix("http://")).is_none_or(|h| h.is_empty() || h.starts_with('/') || h.contains([' ', '@'])) {
        return Err(format!("{name} must be like http://collector:4318"));
    }
    if let Some((name, v)) = either("PROTOCOL").filter(|(_, v)| v != "http/json") {
        return Err(format!("{name} can only be http/json, not \"{v}\""));
    }
    let headers = match either("HEADERS_FILE") {
        Some((name, file)) => Some((name.clone(), std::fs::read_to_string(&file).map_err(|e| format!("{name}: {file} can't be read: {e}"))?)),
        None => either("HEADERS"),
    };
    let headers = match headers {
        // (Not what is in it: that is a password.)
        Some((name, list)) => pairs(&list).filter(|all| all.iter().all(|(k, _)| k.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)))).ok_or(format!("{name} must be like name=value,other=value"))?,
        None => vec![],
    };
    let mut resource = text("OTEL_RESOURCE_ATTRIBUTES").map_or(Some(vec![]), |list| pairs(&list)).ok_or("OTEL_RESOURCE_ATTRIBUTES must be like name=value,other=value")?;
    let named = resource.iter().find(|(k, _)| k == "service.name").map(|(_, v)| v.clone());
    // (Those the server says itself: each is there once.)
    resource.retain(|(k, _)| k != "service.name" && k != "service.version");
    Ok(Some(Otel {
        url: if name.contains("_LOGS_") { address } else { format!("{}/v1/logs", address.trim_end_matches('/')) },
        headers,
        service: text("OTEL_SERVICE_NAME").or(named).unwrap_or_else(|| "transflop".into()),
        resource,
        ca_file: either("CERTIFICATE").map(|(_, file)| file.into()),
    }))
}

/// `get`: a variable's value, or none.
pub fn read(get: impl Fn(&str) -> Option<String>) -> Result<Settings, String> {
    let text = |name: &str| get(&format!("TRANSFER_{name}")).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    for (name, instead) in NO_LONGER {
        for name in [name.to_string(), format!("{name}_FILE")] {
            if text(&name).is_some() {
                return Err(format!("TRANSFER_{name} no longer exists: {instead}"));
            }
        }
    }
    let number = |name: &str| text(name).map(|v| v.parse::<u64>().map_err(|_| format!("TRANSFER_{name} must be a whole number, not \"{v}\""))).transpose();
    let yes = |name: &str| match text(name).as_deref() {
        None | Some("0" | "false" | "no") => Ok(false),
        Some("1" | "true" | "yes") => Ok(true),
        Some(v) => Err(format!("TRANSFER_{name} must be true or false, not \"{v}\"")),
    };
    // (A secret can also be in a file, as Kubernetes and Docker mount them.)
    let secret = |name: &str| match text(&format!("{name}_FILE")) {
        Some(file) => match std::fs::read_to_string(&file) {
            Ok(v) if !v.trim().is_empty() => Ok(Some(v.trim().to_string())),
            Ok(_) => Err(format!("TRANSFER_{name}_FILE: {file} is empty")),
            Err(e) => Err(format!("TRANSFER_{name}_FILE: {file} can't be read: {e}")),
        },
        None => Ok(text(name)),
    };
    let keep = |v: &str| -> Result<Keep, String> {
        match v.trim() {
            "one-time" => Err("one-time no longer exists: a sender chooses how many times each file can be downloaded".to_string()),
            n => n.parse().ok().filter(|n| *n > 0).ok_or_else(|| format!("\"{n}\" is no time: use whole seconds")),
        }
    };
    let hook = |name: &str| match text(name) {
        Some(u) if !u.starts_with("http://") && !u.starts_with("https://") => Err(format!("TRANSFER_{name} must start with http:// or https://")),
        u => Ok(u),
    };
    let retentions = match text("RETENTIONS") {
        Some(list) => list.split(',').map(keep).collect::<Result<Vec<_>, _>>().map_err(|e| format!("TRANSFER_RETENTIONS: {e}"))?,
        None => vec![HOUR, DAY, 3 * DAY, 7 * DAY, 14 * DAY, 28 * DAY],
    };
    let default_retention = match text("DEFAULT_RETENTION") {
        Some(v) => keep(&v).map_err(|e| format!("TRANSFER_DEFAULT_RETENTION: {e}"))?,
        None if retentions.contains(&(3 * DAY)) => 3 * DAY,
        None => retentions[0],
    };
    if !retentions.contains(&default_retention) {
        return Err("TRANSFER_DEFAULT_RETENTION isn't one of TRANSFER_RETENTIONS".into());
    }
    let longest = retentions.iter().copied().max().unwrap_or(0);
    let longer = match text("LONGER") {
        Some(list) => list.split(',').map(keep).collect::<Result<Vec<_>, _>>().map_err(|e| format!("TRANSFER_LONGER: {e}"))?,
        None => [61 * DAY, 91 * DAY, 365 * DAY].into_iter().filter(|l| *l > longest).collect(),
    };
    if let Some(short) = longer.iter().find(|l| **l <= longest) {
        return Err(format!("TRANSFER_LONGER has {short}, which isn't longer than what TRANSFER_RETENTIONS has ({longest})"));
    }
    let needed = |name: &str, v: Option<String>| v.ok_or_else(|| format!("TRANSFER_{name} is needed with TRANSFER_OIDC_ISSUER"));
    let shared = if yes("SHARED_SESSION_ENABLED")? {
        if text("OIDC_ISSUER").is_none() {
            return Err("TRANSFER_SHARED_SESSION_ENABLED requires TRANSFER_OIDC_ISSUER".into());
        }
        Some(crate::oidc::shared::Config::new(
            text("SHARED_SESSION_COOKIE").unwrap_or_default(),
            secret("SHARED_SESSION_SECRET")?.unwrap_or_default(),
            text("SHARED_SESSION_AUDIENCES").unwrap_or_default(),
        )?)
    } else {
        None
    };
    let oidc = match text("OIDC_ISSUER") {
        Some(issuer) => Some(Oidc {
            issuer,
            client_id: needed("OIDC_CLIENT_ID", text("OIDC_CLIENT_ID"))?,
            client_secret: needed("OIDC_CLIENT_SECRET", secret("OIDC_CLIENT_SECRET")?)?,
            public_url: needed("PUBLIC_URL", text("PUBLIC_URL"))?.trim_end_matches('/').to_string(),
            ca_file: text("OIDC_CA_FILE").map(Into::into),
            login_claim: text("OIDC_LOGIN_CLAIM").unwrap_or_else(|| "preferred_username".into()),
            trust_email: yes("OIDC_TRUST_EMAIL")?,
            passive_adfs: text("OIDC_PASSIVE_ADFS_URL"),
            early_login: yes("OIDC_EARLY_LOGIN")? || shared.is_some(),
            shared: shared.map(std::sync::Arc::new),
        }),
        None => None,
    };
    let list = |name: &str| text(name).map(|v| v.split(',').map(|d| d.trim().to_string()).collect::<Vec<_>>()).unwrap_or_default();
    let smtp = match text("SMTP_HOST") {
        Some(host) => {
            let needed = |name: &str| text(name).ok_or_else(|| format!("TRANSFER_{name} is needed with TRANSFER_SMTP_HOST"));
            let tls = match text("SMTP_TLS").as_deref() {
                None | Some("starttls") => MailTls::Starttls,
                Some("implicit") => MailTls::Implicit,
                Some("none") => MailTls::None,
                Some(v) => return Err(format!("TRANSFER_SMTP_TLS must be starttls, implicit or none, not \"{v}\"")),
            };
            let usual = match tls {
                MailTls::None => 25,
                MailTls::Starttls => 587,
                MailTls::Implicit => 465,
            };
            let port = number("SMTP_PORT")?.unwrap_or(usual);
            let login = match (text("SMTP_USER"), secret("SMTP_PASSWORD")?) {
                (Some(_), Some(_)) if tls == MailTls::None => return Err("TRANSFER_SMTP_TLS is none: a password isn't sent where others can read it".into()),
                (Some(user), Some(password)) => Some((user, password)),
                (None, None) => None,
                _ => return Err("TRANSFER_SMTP_USER and TRANSFER_SMTP_PASSWORD go together".into()),
            };
            let public_url = needed("PUBLIC_URL")?.trim_end_matches('/').to_string();
            if public_url.strip_prefix("https://").or(public_url.strip_prefix("http://")).is_none_or(|h| h.is_empty() || h.contains(['/', '?', '#', '@', ' '])) {
                return Err("TRANSFER_PUBLIC_URL must be like https://transfer.example.com, without a path".into());
            }
            // (A list with nothing in it would allow everyone, and that isn't what someone who writes "," means.)
            let domains = list("MAIL_DOMAINS");
            let domains = transflop_shared::api::domains(&domains).filter(|d| domains.is_empty() || !d.is_empty()).ok_or("TRANSFER_MAIL_DOMAINS must be domains with commas between them, like example.com,example.org")?;
            Some(Smtp {
                host,
                port: u16::try_from(port).ok().filter(|p| *p > 0).ok_or(format!("TRANSFER_SMTP_PORT: {port} is no port"))?,
                tls,
                login,
                ca_file: text("SMTP_CA_FILE").map(Into::into),
                from: needed("MAIL_FROM")?,
                admins: list("MAIL_ADMINS").into_iter().filter(|a| !a.is_empty()).collect(),
                domains,
                public_url,
            })
        }
        None => None,
    };
    let ldap = match text("LDAP_ADDRESS") {
        Some(address) => {
            let needed = |name: &str, v: Option<String>| v.ok_or_else(|| format!("TRANSFER_{name} is needed with TRANSFER_LDAP_ADDRESS"));
            let bind = match (text("LDAP_BIND_DN"), secret("LDAP_BIND_PASSWORD")?) {
                (Some(dn), Some(password)) => Some((dn, password)),
                (None, None) => None,
                _ => return Err("TRANSFER_LDAP_BIND_DN and TRANSFER_LDAP_BIND_PASSWORD go together".into()),
            };
            let or = |name: &str, usual: &str| text(name).unwrap_or_else(|| usual.into());
            let mut linked_names = std::collections::HashMap::new();
            if let Some(raw) = secret("LDAP_LINKED_NAMES")? {
                let invalid = "TRANSFER_LDAP_LINKED_NAMES expects a JSON object mapping unique email addresses to display names";
                let names: std::collections::HashMap<String, String> = serde_json::from_str(&raw).map_err(|_| invalid)?;
                for (email, name) in names {
                    let email = email.trim().to_ascii_lowercase();
                    let name = name.trim();
                    if crate::mail::address(&email).is_none() || name.is_empty() || name.chars().count() > 200
                        || !name.chars().all(crate::store::seen) || linked_names.insert(email, name.to_owned()).is_some() {
                        return Err(invalid.into());
                    }
                }
            }
            Some(Ldap {
                linked_names,
                address,
                starttls: text("LDAP_STARTTLS").is_none() || yes("LDAP_STARTTLS")?,
                ca_file: text("LDAP_CA_CERT").map(Into::into),
                bind,
                base: needed("LDAP_BASE", text("LDAP_BASE"))?,
                filter: or("LDAP_FILTER", "(objectClass=person)"),
                id_attribute: or("LDAP_ID_ATTRIBUTE", "entryUUID"),
                name_attribute: or("LDAP_NAME_ATTRIBUTE", "cn"),
                ad_search: yes("LDAP_AD_SEARCH")?,
                use_display_name: yes("LDAP_USE_DISPLAY_NAME")?,
                display_name_lookups: list("LDAP_DISPLAY_NAME_LOOKUPS").iter().map(|pair| {
                    let (claim, attr) = pair.split_once('=').ok_or("TRANSFER_LDAP_DISPLAY_NAME_LOOKUPS expects claim=attribute pairs")?;
                    Ok::<_, String>((claim.trim().into(), attr.trim().into()))
                }).collect::<Result<_, _>>()?,
                join_provider: yes("LDAP_JOIN_PROVIDER")?,
                join_claim: or("LDAP_JOIN_CLAIM", "preferred_username"),
                join_attribute: or("LDAP_JOIN_ATTRIBUTE", "uid"),
            })
        }
        None => None,
    };
    let dev_user = text("DEV_USER").map(|v| match v.strip_suffix(":admin") {
        Some(name) => (name.to_string(), true),
        None => (v, false),
    });
    if oidc.is_some() && dev_user.is_some() {
        return Err("TRANSFER_DEV_USER is only for tests: it can't be there together with TRANSFER_OIDC_ISSUER".into());
    }
    // Several groups are separated by commas, so no name can have one in it.
    let mut admin_groups: Vec<String> = Vec::new();
    for group in text("ADMIN_GROUP").iter().flat_map(|all| all.split(',')).map(str::trim).filter(|g| !g.is_empty()) {
        if !admin_groups.iter().any(|g| g == group) {
            admin_groups.push(group.into());
        }
    }
    let link_admin = yes("LDAP_LINK_ADMIN")?;
    if link_admin && (!ldap.as_ref().is_some_and(|d| d.join_provider) || admin_groups.is_empty() || oidc.is_none()) {
        return Err("TRANSFER_LDAP_LINK_ADMIN requires OIDC, TRANSFER_LDAP_JOIN_PROVIDER and TRANSFER_ADMIN_GROUP".into());
    }
    let pinned_language = text("PINNED_LANGUAGE").map(|code| {
        Lang::ALL.into_iter().find(|lang| lang.code().eq_ignore_ascii_case(&code))
            .ok_or("TRANSFER_PINNED_LANGUAGE must be nl, en, de, fr or es")
    }).transpose()?;
    let anonymous_uploads = yes("ANONYMOUS_UPLOADS")?;
    let max_anonymous_session = if anonymous_uploads {
        Some(number("MAX_ANONYMOUS_SESSION_SIZE")?.unwrap_or(10 << 30)).filter(|&n| n != 0)
    } else {
        None
    };
    Ok(Settings {
        pinned_language,
        link_admin,
        data: text("DATA").unwrap_or_else(|| "data".into()).into(),
        branding_dir: text("BRANDING_DIR").map(PathBuf::from),
        web: text("WEB").unwrap_or_else(|| "target/web".into()).into(),
        page: Config {
            anonymous_uploads,
            max_anonymous_session,
            keeps: retentions,
            usual_keep: default_retention,
            longer,
            max_file: number("MAX_FILE_SIZE")?,
            max_transfer: number("MAX_TRANSFER_SIZE")?,
            password_required: yes("REQUIRE_PASSWORD")?,
            mail_template: text("MAIL_TEMPLATE").unwrap_or_default(),
            max_preview: number("MAX_PREVIEW_SIZE")?.unwrap_or(2 << 20),
        },
        min_free: number("MIN_FREE")?.unwrap_or(1 << 30),
        uploaded_hook: hook("UPLOADED_WEBHOOK")?,
        downloaded_hook: hook("DOWNLOADED_WEBHOOK")?,
        oidc,
        smtp,
        admin_groups,
        dev_user,
        key_file: text("ENCRYPTION_KEY_FILE").map(Into::into),
        old_key_file: text("ENCRYPTION_OLD_KEY_FILE").map(Into::into),
        per_person: number("PER_PERSON")?,
        log_days: number("LOG_DAYS")?.unwrap_or(184),
        trust_proxy: yes("TRUST_PROXY")?,
        ldap,
        otel: otel(|name| get(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(vars: &[(&str, &str)]) -> Result<Settings, String> {
        read(|n| vars.iter().find(|(k, _)| *k == n).map(|(_, v)| v.to_string()))
    }

    #[test]
    fn language_pin_is_optional_and_validated() {
        for code in ["", "  "] {
            assert_eq!(with(&[("TRANSFER_PINNED_LANGUAGE", code)]).unwrap().pinned_language, None);
        }
        for lang in Lang::ALL {
            assert_eq!(with(&[("TRANSFER_PINNED_LANGUAGE", &lang.code().to_uppercase())]).unwrap().pinned_language, Some(lang));
        }
        assert!(with(&[("TRANSFER_PINNED_LANGUAGE", "xx")]).is_err());
    }

    #[test]
    fn what_is_there_without_anything_set() {
        let s = with(&[]).unwrap();
        assert_eq!(s.page.keeps, [3600, 86400, 259200, 604800, 1209600, 2419200]);
        assert_eq!(s.page.longer, [5270400, 7862400, 31536000]);
        assert_eq!(s.page.usual_keep, 259200);
        assert_eq!(with(&[("TRANSFER_RETENTIONS", "60, 5270400")]).unwrap().page.longer, [7862400, 31536000]);
    }

    #[test]
    fn what_cannot_be_read_stops_the_start() {
        for (k, v) in [
            ("TRANSFER_RETENTIONS", "60,0"),
            ("TRANSFER_DEFAULT_RETENTION", "7"),
            ("TRANSFER_LONGER", "60"),
            ("TRANSFER_PER_PERSON", "10 GB"),
            ("TRANSFER_REQUIRE_PASSWORD", "maybe"),
            ("TRANSFER_UPLOADED_WEBHOOK", "example.com"),
        ] {
            assert!(with(&[(k, v)]).is_err(), "{k}={v}");
        }
    }

    #[test]
    fn a_mail_server() {
        let base = [("TRANSFER_SMTP_HOST", "mail.example.com"), ("TRANSFER_MAIL_FROM", "t@example.com"), ("TRANSFER_PUBLIC_URL", "https://t.example.com/")];
        assert!(with(&base[1..]).unwrap().smtp.is_none(), "without a host there is none");
        let s = with(&base).unwrap().smtp.unwrap();
        assert_eq!((s.port, s.tls, s.public_url.as_str(), s.domains.len()), (587, MailTls::Starttls, "https://t.example.com", 0));
        assert!(with(&base[..2]).is_err() && with(&[base[0], base[2]]).is_err(), "an address and a sender are needed");
        let more = |k, v| with(&[base[0], base[1], base[2], (k, v)]);
        assert_eq!(more("TRANSFER_MAIL_DOMAINS", "Example.com, @b.org").unwrap().smtp.unwrap().domains, ["example.com", "b.org"]);
        for (k, v) in [("TRANSFER_MAIL_DOMAINS", ","), ("TRANSFER_MAIL_DOMAINS", "*.a.nl"), ("TRANSFER_SMTP_TLS", "ssl"), ("TRANSFER_SMTP_PORT", "70000"), ("TRANSFER_SMTP_USER", "x")] {
            assert!(more(k, v).is_err(), "{k}={v}");
        }
        assert!(with(&[base[0], base[1], base[2], ("TRANSFER_SMTP_TLS", "none"), ("TRANSFER_SMTP_USER", "x"), ("TRANSFER_SMTP_PASSWORD", "y")]).is_err());
    }

    #[test]
    fn a_collector() {
        let of = |vars: &[(&str, &str)]| with(vars).map(|s| s.otel);
        let base = ("OTEL_EXPORTER_OTLP_ENDPOINT", "http://collector:4318/");
        assert!(of(&[("OTEL_SERVICE_NAME", "x")]).unwrap().is_none(), "without an address nothing goes out");
        assert!(of(&[base, ("OTEL_SDK_DISABLED", "true")]).unwrap().is_none() && of(&[base, ("OTEL_LOGS_EXPORTER", "none")]).unwrap().is_none());
        let o = of(&[base]).unwrap().unwrap();
        assert_eq!((o.url.as_str(), o.service.as_str(), o.headers.len()), ("http://collector:4318/v1/logs", "transflop", 0));
        let o = of(&[base, ("OTEL_EXPORTER_OTLP_LOGS_ENDPOINT", "https://c/x"), ("OTEL_EXPORTER_OTLP_HEADERS", "Authorization=Bearer%20a=b, x=1"), ("OTEL_RESOURCE_ATTRIBUTES", "service.name=t,team=a%2Cb")]).unwrap().unwrap();
        assert_eq!((o.url.as_str(), o.service.as_str()), ("https://c/x", "t"));
        assert_eq!(o.headers, [("Authorization".into(), "Bearer a=b".into()), ("x".into(), "1".into())]);
        assert_eq!(o.resource, [("team".into(), "a,b".into())]);
        for (k, v) in [
            ("OTEL_EXPORTER_OTLP_LOGS_ENDPOINT", "collector:4318"),
            ("OTEL_EXPORTER_OTLP_PROTOCOL", "grpc"),
            ("OTEL_EXPORTER_OTLP_HEADERS", "secret-word"),
            ("OTEL_EXPORTER_OTLP_HEADERS", "a=secret-word%0d%0ax"),
            ("OTEL_EXPORTER_OTLP_HEADERS_FILE", "/there/is/no/such"),
            ("OTEL_RESOURCE_ATTRIBUTES", "x"),
        ] {
            let said = of(&[base, (k, v)]).err().unwrap();
            assert!(said.contains(k) && !said.contains("secret-word"), "{said}");
        }
    }

    #[test]
    fn admin_groups_are_separated_by_commas() {
        let of = |v: &str| with(&[("TRANSFER_ADMIN_GROUP", v)]).unwrap().admin_groups;
        assert_eq!(of("transfer-admins"), ["transfer-admins"]);
        assert_eq!(of(" Transfer Admins "), ["Transfer Admins"]);
        assert_eq!(of("a,b,c"), ["a", "b", "c"]);
        assert_eq!(of(" a,, b ,"), ["a", "b"]);
        // A name said again counts once; another spelling is another name.
        assert_eq!(of("b,a, b ,A,a"), ["b", "a", "A"]);
        for none in ["", "  ", ",", " , ,"] {
            assert!(of(none).is_empty(), "{none:?}");
        }
        assert!(with(&[]).unwrap().admin_groups.is_empty());
    }

    #[test]
    fn a_setting_that_went_says_what_to_use() {
        for (k, v, instead) in [
            ("TRANSFER_UPLOAD_PASSWORD", "secret-word", "TRANSFER_OIDC_ISSUER"),
            ("TRANSFER_ADMIN_PASSWORD_FILE", "/run/secret-word", "TRANSFER_ADMIN_GROUP"),
            ("TRANSFER_MAX_AGE", "604800", "TRANSFER_RETENTIONS"),
            ("TRANSFER_RETENTIONS", "one-time,60", "how many times"),
        ] {
            let said = with(&[(k, v)]).err().unwrap();
            assert!(said.contains(k) && said.contains(instead) && !said.contains("secret-word"), "{said}");
        }
    }
}
