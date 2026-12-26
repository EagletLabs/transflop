//! Mailing a link. The usual way is someone's own mail program, with the message written for them (`local`). When an admin
//! set up a mail server and allows it, the server can send it as well: a box over the page (`open`), which says for each
//! address how that went.

use crate::app::View;
use crate::net::{self, No};
use crate::terms::names;
use crate::theme::*;
use crate::widgets::*;
use transflop_shared::api::{Mailed, Mailing, SendLink, Terms, What, Who, MOST_MAILED};
use transflop_shared::Why;

pub struct Letter {
    id: String,
    to: String,
    has_password: bool,
    busy: bool,
    /// How it went the last time, for the addresses that are still in the field.
    said: Vec<Mailed>,
    no: Option<No>,
    /// It has just opened: the field wants to be typed in.
    new: bool,
}

/// What a mail about a link has to say.
pub struct Invite<'a> {
    pub what: What,
    pub terms: &'a Terms,
    pub until: u64,
    pub has_password: bool,
}

/// Letters of the sender's own message that go along: Windows cuts off an address of more than about 2000.
const MOST_ALONG: usize = 400;

/// The new message in someone's own mail program, ready to send.
pub fn local(v: &View, url: &str, i: &Invite) -> String {
    if !v.config.mail_template.is_empty() && i.what != What::Request {
        return v.config.mail_template.replace("%%URL%%", url);
    }
    let (subject, says, here) = match i.what {
        What::Request => ("send.mailAskSubject", "send.mailAskSays", "send.mailAskHere"),
        What::Text => ("send.mailTextSubject", "send.mailTextSays", "send.mailTextHere"),
        What::Files | What::Received => ("send.mailFilesSubject", "send.mailFilesSays", "send.mailFilesHere"),
    };
    // (What is behind a password isn't in the mail either.)
    let named = if i.has_password { "" } else { i.terms.title.trim() };
    let message = if i.has_password { "" } else { i.terms.message.trim() };
    let subject = if named.is_empty() { v.t(subject).to_string() } else { format!("{}: {named}", v.t(subject)) };
    let mut parts = vec![v.t("send.mailHello").to_string(), v.t(says).to_string()];
    if !message.is_empty() {
        let short: String = message.chars().take(MOST_ALONG).collect();
        parts.push(if short.len() < message.len() { format!("{}…", short.trim_end()) } else { short });
    }
    parts.push(format!("{}\n{url}", v.t(here)));
    let mut know = vec![v.words.with("send.mailUntil", &[&v.words.when(i.until)])];
    if i.what == What::Text {
        know.push(v.t("send.mailOnce").into());
    }
    if i.has_password {
        know.push(v.t("send.mailPassword").into());
    }
    parts.push(know.join("\n"));
    let me = v.me.as_ref().map_or("", |m| m.name.as_str());
    parts.push(format!("{}\n{me}", v.t("send.mailBye")).trim_end().to_string());
    let to = addresses(i.terms).iter().map(|a| encoded(a)).collect::<Vec<_>>().join(",");
    format!("mailto:{to}?subject={}&body={}", encoded(&subject), encoded(&parts.join("\n\n").replace("\r\n", "\n").replace('\n', "\r\n")))
}

/// For in an address: all but the plainest letters as "%20".
fn encoded(words: &str) -> String {
    words.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~@".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The addresses among those who may open something.
pub fn addresses(t: &Terms) -> Vec<String> {
    match &t.who {
        Who::Named(all) => all.iter().filter_map(|w| w.mail().map(String::from)).collect(),
        _ => Vec::new(),
    }
}

/// Whether the server sends mail, for who is signed in.
pub fn there(v: &View) -> bool {
    v.me.as_ref().is_some_and(|m| m.mail.is_some())
}

pub fn open(v: &View, id: &str, to: &[String], has_password: bool) {
    *v.letter.borrow_mut() = Some(Letter { id: id.into(), to: to.join(", "), has_password, busy: false, said: Vec::new(), no: None, new: true });
    v.repaint();
}

async fn send(v: View, what: SendLink) {
    let got = v.ask::<Vec<Mailed>>("/api/mail", &what).await;
    let mut letter = v.letter.borrow_mut();
    v.repaint();
    let Some(l) = letter.as_mut().filter(|l| l.id == what.id) else { return };
    l.busy = false;
    match got {
        Ok(all) => {
            let sent = all.iter().filter(|m| m.how == Mailing::Sent).count();
            if sent > 0 {
                v.toast(if sent == 1 { v.t("send.mailedOne").to_string() } else { v.words.with("send.mailedMore", &[&sent.to_string()]) });
            }
            // (Who has it is taken out: sending again reaches only the others.)
            l.said = all.into_iter().filter(|m| m.how != Mailing::Sent).collect();
            l.to = l.said.iter().map(|m| m.to.as_str()).collect::<Vec<_>>().join(", ");
            if l.said.is_empty() {
                *letter = None;
            }
        }
        Err(no) => l.no = Some(no),
    }
}

/// Where can be mailed to, in words; None: everywhere.
fn only(v: &View) -> Option<String> {
    let all = v.me.as_ref()?.mail.as_ref().filter(|d| !d.is_empty())?;
    let named = all.iter().take(6).map(|d| format!("@{d}")).collect::<Vec<_>>().join(", ");
    Some(if all.len() > 6 { v.words.with("send.mailOnlyMore", &[&named, &(all.len() - 6).to_string()]) } else { v.words.with("send.mailOnly", &[&named]) })
}

/// Drawn over whatever screen there is.
pub fn show(ctx: &egui::Context, v: &View) {
    let mut letter = v.letter.borrow_mut();
    let Some(l) = letter.as_mut() else { return };
    let mut close = false;
    let shut = over(ctx, "mail a link", 520.0, |ui| {
        text(ui, v.t("send.mailTitle"), house(25.0), pal().deep);
        ui.add_space(8.0);
        usual(ui, v.t(if l.has_password { "send.mailLeadPassword" } else { "send.mailLead" }));
        ui.add_space(18.0);
        setting(ui, v.t("send.mailTo"), "");
        let all = names(&l.to);
        let many = all.len() > MOST_MAILED;
        let r = Field::new("mail to").hint(v.t("send.mailHint")).most(6000).wrong(many || !l.said.is_empty()).on(!l.busy).show(ui, &mut l.to);
        if std::mem::take(&mut l.new) {
            r.request_focus();
        }
        if r.changed() {
            (l.said, l.no) = (Vec::new(), None);
        }
        ui.add_space(6.0);
        if let Some(only) = only(v) {
            fine(ui, only);
        }
        if many {
            text(ui, v.words.with("send.mailTooMany", &[&MOST_MAILED.to_string()]), font(FINE), pal().bad);
        }
        for (how, key) in [(Mailing::NotAllowed, "send.mailNotAllowed"), (Mailing::NoAddress, "send.mailNoAddress"), (Mailing::Failed, "send.mailFailed")] {
            let those: Vec<&str> = l.said.iter().filter(|m| m.how == how).map(|m| m.to.as_str()).collect();
            if !those.is_empty() {
                text(ui, v.words.with(key, &[&those.join(", ")]), font(FINE), pal().bad);
            }
        }
        if let Some(no) = l.no {
            text(ui, if no == No::Why(Why::TooManyTries) { v.t("send.mailEnough") } else { v.said(no) }, font(FINE), pal().bad);
        }
        ui.add_space(20.0);
        let on = !all.is_empty() && !many && !l.busy;
        let go = row(ui, 10.0, |ui| {
            let go = Button::new(v.t(if l.busy { "send.mailing" } else { "send.mailSend" })).blue().on(on).show(ui).clicked();
            close = Button::new(v.t("cancel")).show(ui).clicked();
            go
        });
        if on && (go || entered(ui, &r)) {
            (l.busy, l.no) = (true, None);
            l.said.clear();
            net::spawn(send(v.clone(), SendLink { id: l.id.clone(), to: all }));
        }
    });
    if close || shut {
        *letter = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::tests::{me, painted};
    use crate::lang::Lang;
    use std::rc::Rc;

    #[test]
    fn says_where_it_may_go_and_what_went_wrong() {
        let drawn = |domains: &[&str], said: Vec<Mailed>, password| {
            painted(Lang::Nl, 390.0, |ui, v| {
                let mut v = v.clone();
                v.me = Some(Rc::new(transflop_shared::api::Me { mail: Some(domains.iter().map(|d| d.to_string()).collect()), ..me() }));
                open(&v, "k7", &["a@x.nl".into()], password);
                v.letter.borrow_mut().as_mut().unwrap().said = said.clone();
                show(ui.ctx(), &v);
            })
        };
        let plain = drawn(&[], vec![], false);
        assert!(plain.contains("Direct versturen") && !plain.contains("Alleen naar") && !plain.contains("wachtwoord"), "{plain}");
        let some = drawn(&["example.nl"], vec![Mailed { to: "a@x.nl".into(), how: Mailing::NotAllowed }], true);
        assert!(some.contains("@example.nl") && some.contains("Niet toegestaan: a@x.nl") && some.contains("wachtwoord"), "{some}");
        assert!(drawn(&["1.nl", "2.nl", "3.nl", "4.nl", "5.nl", "6.nl", "7.nl", "8.nl"], vec![], false).contains("nog 2"));
    }

    #[test]
    fn a_message_for_someones_own_mail_program() {
        let t = Terms { title: "Foto's & één?".into(), message: "Van zaterdag.\nEen concept.".into(), keep: 60, limit: None, who: Who::Named(vec!["a@x.nl".into(), "sam".into()]), password: None };
        let said = |lang, what, has_password, t: &Terms| {
            let mut mail = String::new();
            painted(lang, 390.0, |_, v| {
                let mut v = v.clone();
                (v.me, v.config) = (Some(Rc::new(me())), Rc::new(transflop_shared::api::Config { mail_template: String::new(), ..(*v.config).clone() }));
                mail = local(&v, "https://t.nl/k7", &Invite { what, terms: t, until: 0, has_password });
            });
            assert!(mail.len() < 2000, "{}", mail.len());
            mail
        };
        let open = said(Lang::Nl, What::Files, false, &t);
        assert!(open.starts_with("mailto:a@x.nl?subject=Bestanden%20voor%20u%3A%20Foto%27s%20%26%20%C3%A9%C3%A9n%3F&body=Hallo%2C%0D%0A%0D%0A"), "{open}");
        assert!(open.contains("%0D%0Ahttps%3A%2F%2Ft.nl%2Fk7%0D%0A") && open.contains("Van%20zaterdag.%0D%0AEen%20concept.") && open.ends_with("Sam%20de%20Boer"), "{open}");
        let locked = said(Lang::En, What::Files, true, &t);
        assert!(!locked.contains("Foto") && !locked.contains("zaterdag") && locked.contains("password"), "{locked}");
        said(Lang::Nl, What::Text, false, &Terms { title: "x".repeat(200), message: "a b ".repeat(1000), ..t.clone() });
        assert!(said(Lang::Nl, What::Request, false, &t).contains("Wilt%20u%20mij%20bestanden%20sturen"));
    }

    #[test]
    fn only_addresses_are_filled_in() {
        let t = |who| Terms { title: String::new(), message: String::new(), keep: 60, limit: None, who, password: None };
        assert_eq!(addresses(&t(Who::Named(vec!["Noor Bakker".into(), "a@x.nl".into(), "sam".into()]))), ["a@x.nl"]);
        assert!(addresses(&t(Who::Anyone)).is_empty());
    }
}
