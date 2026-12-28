//! E-mail: a link sent to whoever it is for, and short notices to its owner and to the admins. Without
//! `TRANSFER_SMTP_HOST` there is none. Every address goes past the domains that are allowed, whoever it is of
//! (`allowed`); nothing else here hands anything to the mail server.

use crate::api::{json, read, signed, MOST_WORDS};
use crate::config::{MailTls, Smtp};
use crate::http::{Answer, App};
use crate::sealed::Keys;
use crate::store::{lock, now, word, write_whole, Note};
use crate::users::{Person, Profile};
use transflop_shared::api::*;
use transflop_shared::Why;
use lettre::address::Address;
use lettre::message::header::{HeaderName, HeaderValue};
use lettre::message::{Mailbox, MultiPart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Certificate, CertificateStore, Tls, TlsParameters};
use lettre::transport::smtp::extension::ClientId;
use lettre::{Message, SmtpTransport, Transport};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tiny_http::Request;
use transflop_shared::lang::Lang;

/// Addresses one person can send links to within an hour.
const MOST_AN_HOUR: usize = 100;
const HOUR: u64 = 3600;
/// Notices about the same thing come this far apart at least (visitors who aren't signed in can cause them).
const APART: u64 = 600;
/// Notices that wait for the mail server, at most. What comes on top of that is dropped.
const MOST_WAITING: usize = 200;
/// Seconds the mail server gets for each step. (Some look the caller up before their first word: fifteen seconds of
/// that is not unusual. A connection is kept for a while, so that it is waited for once and not for each mail.)
const PATIENCE: u64 = 30;

#[derive(Clone)]
struct Letter {
    to: Address,
    name: Option<String>,
    /// Who an answer goes to.
    reply: Option<Mailbox>,
    subject: String,
    /// What it says, each a paragraph.
    says: Vec<String>,
    /// The words on the button, and where it leads.
    link: (String, String),
    /// The small print under it.
    small: String,
    language: Lang,
    /// Not written by anyone: no "I'm on holiday" comes back.
    by_itself: bool,
}

/// What was told last about something, and what came since that still has to be told.
struct Told {
    at: u64,
    next: Option<Letter>,
}

struct Post {
    smtp: Smtp,
    server: SmtpTransport,
    from: Mailbox,
    admins: Vec<Address>,
    waiting: SyncSender<Letter>,
}

pub struct Mail {
    post: Option<Arc<Post>>,
    /// What an admin chose; None: as in the settings.
    rules: Mutex<Option<MailRules>>,
    rules_at: PathBuf,
    keys: Arc<Keys>,
    told: Mutex<HashMap<String, Told>>,
    /// When each person sent links, once for each address.
    sent: Mutex<HashMap<String, Vec<u64>>>,
}

/// Exactly one of the domains; what is under it is another one. No domains: all are allowed.
fn allowed(rules: &MailRules, to: &Address) -> bool {
    rules.on && (rules.domains.is_empty() || rules.domains.contains(&to.domain().to_ascii_lowercase()))
}

/// One bare address. Not one that names a machine by number: that has no domain to look at.
pub(crate) fn address(typed: &str) -> Option<Address> {
    let a: Address = typed.trim().parse().ok()?;
    (typed.len() <= 254 && !a.domain().starts_with('[')).then_some(a)
}

fn transport(s: &Smtp) -> Result<SmtpTransport, String> {
    let tls = || {
        let mut t = TlsParameters::builder(s.host.clone());
        if let Some(file) = &s.ca_file {
            let bad = |e: String| format!("TRANSFER_SMTP_CA_FILE: {} can't be used: {e}", file.display());
            let pem = std::fs::read(file).map_err(|e| bad(e.to_string()))?;
            t = t.certificate_store(CertificateStore::None).add_root_certificate(Certificate::from_pem(&pem).map_err(|e| bad(e.to_string()))?);
        }
        t.build().map_err(|e| format!("TRANSFER_SMTP_HOST: {e}"))
    };
    let tls = match s.tls {
        MailTls::None => Tls::None,
        MailTls::Starttls => Tls::Required(tls()?),
        MailTls::Implicit => Tls::Wrapper(tls()?),
    };
    let me = s.public_url.split_once("://").map_or("localhost", |(_, h)| h.split(':').next().unwrap_or(h));
    let mut b = SmtpTransport::builder_dangerous(&s.host).port(s.port).tls(tls).timeout(Some(Duration::from_secs(PATIENCE))).hello_name(ClientId::Domain(me.into()));
    if let Some((user, password)) = &s.login {
        b = b.credentials(Credentials::new(user.clone(), password.clone()));
    }
    Ok(b.build())
}

/// Whether it was waited for in vain. (Of a connection that is there, Unix calls that "would block".)
fn late(e: &lettre::transport::smtp::Error) -> bool {
    use std::io::{Error, ErrorKind};
    let mut from = std::error::Error::source(e);
    while let Some(e) = from {
        if let Some(e) = e.downcast_ref::<Error>() {
            return matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock);
        }
        from = e.source();
    }
    false
}

/// What went wrong, without what the mail server said: that often has the address in it.
fn why(e: &lettre::transport::smtp::Error) -> String {
    match e.status() {
        Some(code) => format!("it answered {code}"),
        None if late(e) => "it took too long".into(),
        None if e.is_tls() => "the encrypted connection failed".into(),
        None => "it can't be reached".into(),
    }
}

impl Post {
    fn message(&self, l: &Letter) -> Result<Message, lettre::error::Error> {
        let mut m = Message::builder()
            .from(self.from.clone())
            .to(Mailbox::new(l.name.clone(), l.to.clone()))
            .subject(&l.subject)
            .message_id(Some(format!("<{}@{}>", word(24), self.from.email.domain())));
        if let Some(r) = &l.reply {
            m = m.reply_to(r.clone());
        }
        if l.by_itself {
            m = m.raw_header(HeaderValue::new(HeaderName::new_from_ascii_str("Auto-Submitted"), "auto-generated".into()));
        }
        m.multipart(MultiPart::alternative_plain_html(plain(l), html(l)))
    }

    /// Err: whether trying another address is of use.
    fn send(&self, l: &Letter) -> Result<(), bool> {
        let m = self.message(l).map_err(|_| true)?;
        self.server.send(&m).map(|_| ()).map_err(|e| {
            warning!("a mail wasn't sent: {}", why(&e));
            e.status().is_some()
        })
    }
}

impl Mail {
    pub fn open(data: &Path, keys: Arc<Keys>, smtp: Option<Smtp>, again: bool) -> Result<Mail, String> {
        let rules_at = data.join("mail");
        let bad = |e: String| format!("{} can't be read: {e}", rules_at.display());
        // (What can't be read stops the start: going on without it could mail everyone.)
        let rules: Option<MailRules> = match std::fs::read(&rules_at) {
            Ok(b) => Some(keys.unseal("mail", &b).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string())).map_err(bad)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(bad(e.to_string())),
        };
        let post = smtp.map(|smtp| -> Result<Arc<Post>, String> {
            let (waiting, comes) = sync_channel::<Letter>(MOST_WAITING);
            let from: Mailbox = smtp.from.parse().map_err(|_| "TRANSFER_MAIL_FROM must be an address, or like \"Transflop <transfer@example.com>\"")?;
            let admins = smtp.admins.iter().map(|a| address(a).ok_or(format!("TRANSFER_MAIL_ADMINS: \"{a}\" is no address"))).collect::<Result<_, _>>()?;
            let post = Arc::new(Post { server: transport(&smtp)?, from, admins, waiting, smtp });
            // (One at a time, and beside the answers: nobody waits for the mail server. It ends with the server.)
            let of = Arc::downgrade(&post);
            std::thread::Builder::new()
                .name("mail".into())
                .spawn(move || {
                    while let Ok(l) = comes.recv() {
                        let Some(post) = of.upgrade() else { return };
                        let _ = post.send(&l);
                    }
                })
                .map_err(|e| e.to_string())?;
            Ok(post)
        });
        let m = Mail { post: post.transpose()?, rules: Mutex::new(rules.clone()), rules_at, keys, told: Default::default(), sent: Default::default() };
        if let Some(r) = rules.filter(|_| again) {
            m.keep(&r).map_err(|e| format!("{} can't be written: {e}", m.rules_at.display()))?;
        }
        Ok(m)
    }

    fn keep(&self, r: &MailRules) -> std::io::Result<()> {
        write_whole(&self.rules_at, &self.keys.seal("mail", &serde_json::to_vec(r).map_err(std::io::Error::other)?)?)
    }

    /// None: this server has no e-mail.
    pub fn rules(&self) -> Option<MailRules> {
        let post = self.post.as_ref()?;
        Some(lock(&self.rules).clone().unwrap_or_else(|| MailRules { on: true, domains: post.smtp.domains.clone() }))
    }

    /// For the page of who is signed in: the domains that can be sent to. None: nothing can be sent.
    pub fn shown(&self) -> Option<Vec<String>> {
        self.rules().filter(|r| r.on).map(|r| r.domains)
    }

    /// Hands a notice to the mail server when there is a moment.
    fn queue(&self, l: Letter) {
        let (Some(post), Some(rules)) = (&self.post, self.rules()) else { return };
        if !allowed(&rules, &l.to) {
            return;
        }
        if let Err(TrySendError::Full(_)) = post.waiting.try_send(l) {
            warning!("a notice was dropped: too many wait for the mail server");
        }
    }

    /// A notice `about` something. When there was one just before, one for all that follow comes later: `more`, or the
    /// last of them.
    fn tell(&self, about: String, l: Letter, more: Option<Letter>) {
        let t = now();
        {
            let mut told = lock(&self.told);
            match told.get_mut(&about) {
                Some(was) if was.at + APART > t => {
                    was.next = Some(more.unwrap_or(l));
                    return;
                }
                _ => drop(told.insert(about, Told { at: t, next: None })),
            }
        }
        self.queue(l);
    }

    /// Called each minute: what had to wait.
    pub fn settle(&self, now: u64) {
        let mut go = Vec::new();
        lock(&self.told).retain(|_, t| {
            if t.at + APART > now {
                return true;
            }
            let next = t.next.take();
            t.at = now;
            let more = next.is_some();
            go.extend(next);
            more
        });
        lock(&self.sent).retain(|_, all| {
            all.retain(|at| at + HOUR > now);
            !all.is_empty()
        });
        for l in go {
            self.queue(l);
        }
    }

    /// Counts so many addresses for someone, or says it is too much.
    fn count(&self, who: &str, many: usize) -> Result<(), Why> {
        let t = now();
        let mut sent = lock(&self.sent);
        let all = sent.entry(who.into()).or_default();
        all.retain(|at| at + HOUR > t);
        if all.len() + many > MOST_AN_HOUR {
            return Err(Why::TooManyTries);
        }
        all.extend(std::iter::repeat_n(t, many));
        Ok(())
    }
}

// ---- How it looks

fn plain(l: &Letter) -> String {
    format!("{}\n\n{}:\n{}\n\n{}\n", l.says.join("\n\n"), l.link.0, l.link.1, l.small)
}

fn safe(words: &str) -> String {
    words.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;").replace('\n', "<br>")
}

/// No pictures and nothing from elsewhere: mail programs warn about those.
fn html(l: &Letter) -> String {
    let says: String = l.says.iter().map(|p| format!("<p style=\"margin:0 0 16px\">{}</p>", safe(p))).collect();
    let (words, url) = (safe(&l.link.0), safe(&l.link.1));
    format!(
        "<!doctype html><html lang=\"{}\"><meta charset=\"utf-8\"><body style=\"margin:0;padding:24px;background:#f3f6f9;font:16px/1.5 Verdana,Arial,sans-serif;color:#1a2733\">\
         <div style=\"max-width:560px;margin:0 auto;background:#fff;border:1px solid #d5dee6;border-radius:10px;padding:28px\">{says}\
         <p style=\"margin:24px 0 8px\"><a href=\"{url}\" style=\"display:inline-block;background:#01689b;color:#fff;text-decoration:none;font-weight:bold;padding:12px 20px;border-radius:6px\">{words}</a></p>\
         <p style=\"margin:0 0 20px;font-size:13px;word-break:break-all\"><a href=\"{url}\" style=\"color:#01689b\">{url}</a></p>\
         <p style=\"margin:0;padding-top:16px;border-top:1px solid #d5dee6;font-size:13px;color:#52616e\">{}</p></div></body></html>",
        l.language.code(),
        safe(&l.small)
    )
}

/// The day as (year, month, day), from days since 1970.
fn date(days: i64) -> (i64, usize, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let m = (5 * doy + 2) / 153;
    let month = if m < 10 { m + 3 } else { m - 9 };
    (yoe + era * 400 + i64::from(month <= 2), month as usize, doy - (153 * m + 2) / 5 + 1)
}

/// "25 december 2026, 14:30" as the clocks in the Netherlands say it.
fn when(at: u64, language: Lang) -> String {
    const NL: [&str; 12] = ["januari", "februari", "maart", "april", "mei", "juni", "juli", "augustus", "september", "oktober", "november", "december"];
    const EN: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let at = at as i64;
    let (_, month, day) = date(at.div_euclid(86_400));
    // Summer time: from the last Sunday of March until that of October, at 1:00 UTC. (Day 0 was a Thursday.)
    let weekday = (at.div_euclid(86_400) + 4).rem_euclid(7);
    let sunday = day - weekday;
    let changed = sunday + 7 > 31 && (weekday > 0 || at.rem_euclid(86_400) >= 3600);
    let summer = match month {
        4..=9 => true,
        3 => changed,
        10 => !changed,
        _ => false,
    };
    let local = at + if summer { 7200 } else { 3600 };
    let ((y, m, d), clock) = (date(local.div_euclid(86_400)), local.rem_euclid(86_400));
    const DE: [&str; 12] = ["Januar", "Februar", "März", "April", "Mai", "Juni", "Juli", "August", "September", "Oktober", "November", "Dezember"];
    const FR: [&str; 12] = ["janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre"];
    const ES: [&str; 12] = ["enero", "febrero", "marzo", "abril", "mayo", "junio", "julio", "agosto", "septiembre", "octubre", "noviembre", "diciembre"];
    let month = language.pick([NL, EN, DE, FR, ES])[m - 1];
    let suffix = language.pick(["", " (Dutch time)", " (Ortszeit Amsterdam)", " (heure d’Amsterdam)", " (hora de Ámsterdam)"]);
    let day = match language {
        Lang::De => format!("{d}. {month} {y}"),
        Lang::Es => format!("{d} de {month} de {y}"),
        _ => format!("{d} {month} {y}"),
    };
    format!("{day}, {:02}:{:02}{suffix}", clock / 3600, clock % 3600 / 60)
}

// ---- A link to whoever it is for

/// `POST /api/mail`
pub fn send(req: &mut Request, app: &App) -> Result<Answer, Why> {
    let (who, _) = signed(req, app)?;
    let language = crate::sessions::language(req, app);
    let m: SendLink = read(req)?;
    let (Some(post), Some(rules)) = (&app.mail.post, app.mail.rules().filter(|r| r.on)) else { return Err(Why::Gone) };
    let note = app.store.owned(&m.id, &who)?.note();
    // (What came in is only its owner's.)
    if note.what == What::Received || m.to.is_empty() || m.to.len() > MOST_MAILED || m.to.iter().any(|a| a.len() > MOST_WORDS) {
        return Err(Why::Bad);
    }
    let mut to: Vec<(String, Option<Address>)> = Vec::new();
    for typed in &m.to {
        if !to.iter().any(|(t, _)| t.eq_ignore_ascii_case(typed.trim())) {
            to.push((typed.trim().into(), address(typed)));
        }
    }
    let good = |a: &Option<Address>| a.as_ref().is_some_and(|a| allowed(&rules, a));
    let many = to.iter().filter(|(_, a)| good(a)).count();
    if many > 0 {
        app.mail.count(&who.id, many)?;
    }
    // (When the mail server isn't there, that is found out once and not for each address.)
    let mut there = many > 0 && {
        let found = post.server.test_connection();
        if let Err(e) = &found {
            warning!("the mail server can't be used: {}", why(e));
        }
        found.unwrap_or(false)
    };
    let mut done = Vec::new();
    for (typed, a) in to {
        let how = match a {
            None => Mailing::NoAddress,
            Some(a) if !allowed(&rules, &a) => Mailing::NotAllowed,
            Some(_) if !there => Mailing::Failed,
            Some(a) => match post.send(&invitation(&app.branding().name, &post.smtp.public_url, &note, &who, a, language)) {
                Ok(()) => Mailing::Sent,
                Err(others) => {
                    there = others;
                    Mailing::Failed
                }
            },
        };
        done.push(Mailed { to: typed, how });
    }
    if done.iter().any(|d| d.how == Mailing::Sent) {
        app.log.add(&who.name, Did::Mailed, &note.title);
    }
    Ok(json(200, &done))
}

fn invitation(brand: &str, at: &str, n: &Note, who: &Person, to: Address, language: Lang) -> Letter {
    let pick = |words: [&str; 5]| language.pick(words).to_string();
    let ask = n.what == What::Request;
    let (does, button) = match n.what {
        What::Request => (pick(["vraagt u om bestanden", "asks you for files", "bittet Sie um Dateien", "vous demande des fichiers", "le solicita archivos"]), pick(["Bestanden sturen", "Send files", "Dateien senden", "Envoyer des fichiers", "Enviar archivos"])),
        What::Text => (pick(["stuurt u een beveiligde notitie", "sends you a secure note", "sendet Ihnen eine sichere Notiz", "vous envoie une note sécurisée", "le envía una nota segura"]), pick(["Notitie openen", "Open the note", "Notiz öffnen", "Ouvrir la note", "Abrir la nota"])),
        _ => (pick(["stuurt u bestanden", "sends you files", "sendet Ihnen Dateien", "vous envoie des fichiers", "le envía archivos"]), pick(["Bestanden bekijken", "View the files", "Dateien ansehen", "Voir les fichiers", "Ver archivos"])),
    };
    let mut says = vec![format!("{} {does}.", who.name)];
    // (With a password, what is behind it isn't in the mail either.)
    let open = n.password.is_none();
    if open {
        says.extend([&n.title, &n.message].into_iter().filter(|w| !w.is_empty()).cloned());
    } else {
        says.push(pick(["De link is beveiligd met een wachtwoord. Dat krijgt u apart van de afzender.", "It has a password. The sender will give you that separately.", "Der Link ist passwortgeschützt. Das Passwort erhalten Sie separat vom Absender.", "Le lien est protégé par un mot de passe que l’expéditeur vous communiquera séparément.", "El enlace está protegido con una contraseña. El remitente se la facilitará por separado."]));
    }
    if n.what == What::Text {
        says.push(pick(["De notitie kan één keer gelezen worden.", "The note can be read once.", "Die Notiz kann nur einmal gelesen werden.", "La note ne peut être lue qu’une seule fois.", "La nota solo se puede leer una vez."]));
    }
    let until = when(n.expires, language);
    let available = language.pick(["Beschikbaar tot", "Available until", "Verfügbar bis", "Disponible jusqu’au", "Disponible hasta el"]);
    says.push(format!("{available} {until}."));
    let subject = format!("{} {does}{}", who.name, if open && !n.title.is_empty() { format!(": {}", n.title) } else { String::new() });
    Letter {
        to,
        name: None,
        reply: address(&who.email).map(|a| Mailbox::new(Some(who.name.clone()), a)),
        subject,
        says,
        link: (button, format!("{at}/{}{}", if ask { "ask/" } else { "" }, n.id)),
        small: pick(["Verstuurd met {brand}. Kent u de afzender niet, open de link dan niet.", "Sent with {brand}. If you don't know the sender, don't open the link.", "Mit {brand} gesendet. Öffnen Sie den Link nur, wenn Sie den Absender kennen.", "Envoyé avec {brand}. N’ouvrez pas le lien si vous ne connaissez pas l’expéditeur.", "Enviado con {brand}. Si no conoce al remitente, no abra el enlace."]).replace("{brand}", brand),
        language,
        by_itself: false,
    }
}

// ---- Notices

/// (`Asked…`: to the admins. The others: to whose it is.)
pub enum News<'a> {
    /// Files came in through a request.
    Came(&'a Note, usize),
    /// The first time someone else had it.
    Fetched(&'a Note),
    Longer(&'a Note, bool),
    Room(u64, bool),
}

fn size(bytes: u64) -> String {
    let gb = bytes as f64 / (1u64 << 30) as f64;
    if gb >= 10.0 || gb.fract() == 0.0 { format!("{gb:.0} GB") } else { format!("{gb:.1} GB") }
}

/// Tells a person something, unless they don't want to hear it.
pub fn tell(app: &App, person: &str, news: News) {
    let Some(at) = app.mail.post.as_ref().map(|p| &p.smtp.public_url) else { return };
    let Some(p) = app.people.get(person).filter(|p| p.settings.mail != Some(false)) else { return };
    // (Only an address the sign-in provider vouches for is kept.)
    let Some(to) = address(&p.email) else { return };
    let language = app.settings.pinned_language.unwrap_or(p.language);
    let pick = |words: [&str; 5]| language.pick(words).to_owned();
    let of = |n: &Note| if n.title.is_empty() {
        pick(["zonder titel", "without a title", "ohne Titel", "sans titre", "sin título"])
    } else { format!("\"{}\"", n.title) };
    let (about, subject, says) = match news {
        News::Came(n, many) => {
            let by = n.sender.as_ref().map(|s| format!("{}{}", language.pick([" van ", " from ", " von ", " de ", " de "]), s)).unwrap_or_default();
            let title = of(n);
            let line = if many == 1 {
                pick(["Er is 1 bestand binnengekomen%% op uw verzoek ", "1 file has arrived%% for your request ", "Eine Datei ist eingegangen%% für Ihre Anfrage ", "Un fichier a été reçu%% pour votre demande ", "Se ha recibido un archivo%% para su solicitud "])
            } else {
                pick(["Er zijn # bestanden binnengekomen%% op uw verzoek ", "# files have arrived%% for your request ", "# Dateien sind eingegangen%% für Ihre Anfrage ", "# fichiers ont été reçus%% pour votre demande ", "Se han recibido # archivos%% para su solicitud "]).replace('#', &many.to_string())
            };
            (format!("came {}", n.request.as_deref().unwrap_or(&n.id)),
             pick(["U hebt bestanden ontvangen", "Files have arrived for you", "Sie haben Dateien erhalten", "Vous avez reçu des fichiers", "Ha recibido archivos"]),
             format!("{}{title}.", line.replace("%%", &by)))
        }
        News::Fetched(n) => {
            let (subject, line) = if n.what == What::Text {
                (pick(["Uw notitie is gelezen", "Your note was read", "Ihre Notiz wurde gelesen", "Votre note a été lue", "Se ha leído su nota"]),
                 pick(["Uw notitie %% is gelezen.", "Your note %% was read.", "Ihre Notiz %% wurde gelesen.", "Votre note %% a été lue.", "Se ha leído su nota %%."]))
            } else {
                (pick(["Uw bestanden zijn gedownload", "Your files were downloaded", "Ihre Dateien wurden heruntergeladen", "Vos fichiers ont été téléchargés", "Se han descargado sus archivos"]),
                 pick(["Uw transfer %% is voor het eerst gedownload.", "Your transfer %% was downloaded for the first time.", "Ihr Transfer %% wurde zum ersten Mal heruntergeladen.", "Votre transfert %% a été téléchargé pour la première fois.", "Su transferencia %% se ha descargado por primera vez."]))
            };
            (format!("fetched {}", n.id), subject, line.replace("%%", &of(n)))
        }
        News::Longer(n, yes) => {
            let (subject, line) = if yes {
                (pick(["Uw transfer is verlengd", "Your transfer stays longer", "Ihr Transfer wurde verlängert", "Votre transfert a été prolongé", "Se ha ampliado el plazo de su transferencia"]),
                 pick(["Uw aanvraag is goedgekeurd. Uw transfer %% is beschikbaar tot", "Your request was approved. Your transfer %% is available until", "Ihre Anfrage wurde genehmigt. Ihr Transfer %% ist verfügbar bis", "Votre demande a été acceptée. Votre transfert %% est disponible jusqu’au", "Su solicitud se ha aprobado. Su transferencia %% estará disponible hasta el"]))
            } else {
                (pick(["Uw transfer is niet verlengd", "Your transfer doesn't stay longer", "Ihr Transfer wurde nicht verlängert", "Votre transfert n’a pas été prolongé", "No se ha ampliado el plazo de su transferencia"]),
                 pick(["Uw aanvraag is afgewezen. Uw transfer %% blijft beschikbaar tot", "Your request wasn't approved. Your transfer %% stays available until", "Ihre Anfrage wurde abgelehnt. Ihr Transfer %% bleibt verfügbar bis", "Votre demande a été refusée. Votre transfert %% reste disponible jusqu’au", "Su solicitud se ha rechazado. Su transferencia %% seguirá disponible hasta el"]))
            };
            (format!("longer {} {}", n.id, n.expires), subject, format!("{} {}.", line.replace("%%", &of(n)), when(n.expires, language)))
        }
        News::Room(most, yes) => {
            let (subject, line) = if yes {
                (pick(["U hebt meer opslagruimte", "You have more storage", "Sie haben mehr Speicherplatz", "Vous disposez de plus d’espace", "Dispone de más espacio"]),
                 pick(["Uw aanvraag is goedgekeurd: u kunt nu %% bewaren.", "Your request was approved: you can now keep %%.", "Ihre Anfrage wurde genehmigt. Sie können jetzt %% speichern.", "Votre demande a été acceptée. Vous pouvez désormais stocker %%.", "Su solicitud se ha aprobado. Ahora puede almacenar %%."]))
            } else {
                (pick(["Uw aanvraag voor meer opslagruimte", "Your request for more storage", "Ihre Anfrage nach mehr Speicherplatz", "Votre demande d’espace supplémentaire", "Su solicitud de más espacio"]),
                 pick(["Uw aanvraag voor %% is afgewezen.", "Your request for %% wasn't approved.", "Ihre Anfrage über %% wurde abgelehnt.", "Votre demande de %% a été refusée.", "Su solicitud de %% se ha rechazado."]))
            };
            let amount = if language == Lang::En { size(most) } else { size(most).replace('.', ",") };
            (format!("room {person} {yes}"), subject, line.replace("%%", &amount))
        }
    };
    let more = match news {
        News::Came(n, _) => Some(pick(["Er zijn nog meer bestanden binnengekomen op uw verzoek %%.", "More files have arrived for your request %%.", "Weitere Dateien für Ihre Anfrage %% sind eingegangen.", "D’autres fichiers ont été reçus pour votre demande %%.", "Han llegado más archivos para su solicitud %%."]).replace("%%", &of(n))),
        _ => None,
    };
    let l = Letter {
        to,
        name: Some(p.name).filter(|n| !n.is_empty()),
        reply: None,
        subject,
        says: vec![says],
        link: (pick(["Naar Mijn transfers", "Go to My transfers", "Zu meinen Transfers", "Accéder à mes transferts", "Ir a mis transferencias"]), format!("{at}/mine")),
        small: pick(["Deze e-mails kunt u uitzetten bij Mijn instellingen.", "You can turn these e-mails off under My settings.", "Sie können diese E-Mails in Ihren Einstellungen deaktivieren.", "Vous pouvez désactiver ces e-mails dans vos paramètres.", "Puede desactivar estos correos en sus ajustes."]),
        language,
        by_itself: true,
    };
    let more = more.map(|m| Letter { says: vec![m], ..l.clone() });
    app.mail.tell(about, l, more);
}

/// Tells the admins that someone waits for their answer. (To the addresses in the settings: who is an admin is only known
/// while they are signed in.)
pub fn ask_admins(app: &App, who: &Person, what: &str) {
    let Some(post) = &app.mail.post else { return };
    for to in &post.admins {
        let l = Letter {
            to: to.clone(),
            name: None,
            reply: None,
            subject: "Er staat een aanvraag open".into(),
            says: vec![format!("{} vraagt {what} aan. Een beheerder moet dit goedkeuren.", who.name)],
            link: ("Naar Beheer".into(), format!("{}/admin", post.smtp.public_url)),
            small: format!("U krijgt deze e-mail omdat dit adres is ingesteld voor beheerders van {}.", app.branding().name),
            language: Lang::Nl,
            by_itself: true,
        };
        app.mail.tell(format!("asked {} {to}", who.id), l, None);
    }
}

/// `POST /api/admin/mail`
pub fn set(req: &mut Request, app: &App, who: &Person) -> Result<Answer, Why> {
    let new: MailRules = read(req)?;
    let was = app.mail.rules().ok_or(Why::Gone)?;
    let new = MailRules { domains: domains(&new.domains).ok_or(Why::Bad)?, ..new };
    {
        let mut rules = lock(&app.mail.rules);
        app.mail.keep(&new).map_err(|e| {
            warning!("the domains for e-mail couldn't be written: {}", e.kind());
            Why::Failed
        })?;
        *rules = Some(new.clone());
    }
    let mut changed = Vec::new();
    if new.on != was.on {
        changed.push(format!("mail={}", new.on));
    }
    if new.domains != was.domains {
        changed.push(format!("mail_domains={}", if new.domains.is_empty() { "none".into() } else { new.domains.join(",") }));
    }
    if !changed.is_empty() {
        app.log.add(&who.name, Did::Limits, &changed.join(" "));
    }
    Ok(json(200, &true))
}

/// Remembers which language someone reads, for the mail they get.
pub fn heard(app: &App, id: &str, p: Profile, language: Lang) -> Profile {
    if app.settings.pinned_language.is_some() || p.language == language {
        return p;
    }
    app.people.change(id, |p| p.language = language).unwrap_or(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_exactly_the_domains() {
        let some = |all: &[&str]| domains(&all.iter().map(|d| d.to_string()).collect::<Vec<_>>());
        assert_eq!(some(&[" @Example.NL", "example.nl", "", "a-b.example"]).unwrap(), ["example.nl", "a-b.example"]);
        for bad in ["*.example.nl", "example.nl.", "example .nl", "a@b.nl", "-a.nl", "a..nl", "münchen.de"] {
            assert!(some(&[bad]).is_none(), "{bad}");
        }
        let rules = MailRules { on: true, domains: vec!["example.nl".into()] };
        let may = |r: &MailRules, a: &str| address(a).is_some_and(|a| allowed(r, &a));
        for good in ["x@example.nl", "X@EXAMPLE.NL", " x@example.nl "] {
            assert!(may(&rules, good), "{good}");
        }
        for bad in ["x@evil-example.nl", "x@example.nl.evil.com", "x@sub.example.nl", "x@example.nl.", "\"x@example.nl\"@evil.com", "x@evil.com, y@example.nl", "x@evil.com\r\nTo: y@example.nl", "Sam <x@example.nl>", "x@[127.0.0.1]", "example.nl", ""] {
            assert!(!may(&rules, bad), "{bad}");
        }
        let all = MailRules { on: true, domains: vec![] };
        assert!(may(&all, "x@evil.com") && !may(&all, "x@[127.0.0.1]"));
        assert!(!may(&MailRules { on: false, ..all }, "x@example.nl"));
    }

    #[test]
    fn the_clock_in_the_netherlands() {
        assert_eq!(when(1_798_205_400, Lang::Nl), "25 december 2026, 14:30");
        assert_eq!(when(1_798_205_400, Lang::En), "25 December 2026, 14:30 (Dutch time)");
        // Summer time began on 29 March 2026 at 1:00 UTC, and ended on 25 October.
        assert_eq!((when(1_774_745_999, Lang::Nl).as_str(), when(1_774_746_000, Lang::Nl).as_str()), ("29 maart 2026, 01:59", "29 maart 2026, 03:00"));
        assert_eq!((when(1_792_889_999, Lang::Nl).as_str(), when(1_792_890_000, Lang::Nl).as_str()), ("25 oktober 2026, 02:59", "25 oktober 2026, 02:00"));
        assert_eq!(when(1_835_395_200, Lang::Nl), "29 februari 2028, 01:00");
    }
}
