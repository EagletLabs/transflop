//! What the server and the page of the new version say to each other; the plans are built on this. Every `POST`
//! carries `HEADER`. Times are seconds since 1970, sizes are bytes. Errors are a `Problem`.
//!
//! | Route | Takes | Gives | For |
//! | --- | --- | --- | --- |
//! | `GET /api/config` | | `Config` | anyone |
//! | `GET /api/maintenance` | | active notice and refresh interval | anyone |
//! | `GET /api/me` | | `Me` | signed in, else `SignIn` |
//! | `GET /sign-in?to=/path`, `GET /oidc-callback` | | a way on | anyone |
//! | `POST /api/sign-out` | `null` | `true` | signed in |
//! | `/api/draft` | `NewDraft` | `Draft` | signed in, or with a request |
//! | `/api/files?id=` + token | `Vec<NewFile>` | `Vec<String>`, a key each | its sender |
//! | `/api/have?id=&key=`, `/api/piece?id=&key=&at=` + token | bytes | `Have` | its sender |
//! | `/api/remove-file?id=&key=` + token | `null` | `true` | its sender |
//! | `/api/finish?id=` + token | `Finish` | `Link` | its sender |
//! | `/api/text` | `NewText` | `Link` | signed in |
//! | `/api/ask` | `Terms` | `Link` | signed in |
//! | `/api/asked` | `Open` | `Asked` | who may open it |
//! | `/api/mine` | `null` | `Mine` | signed in |
//! | `/api/publish-draft` | `PublishDraft` | `Link` | its owner |
//! | `/api/discard-draft` | `Id` | `true` | its owner |
//! | `/api/change` | `Change` | `true` | its owner |
//! | `/api/more?id=` | `null` | `Draft`: add files to a finished one, then finish again | its owner |
//! | `/api/longer` | `Longer` | `true` | its owner |
//! | `/api/stop` | `Id` | `true` | its owner |
//! | `/api/mail` | `SendLink` | `Vec<Mailed>`, one for each address | its owner |
//! | `/api/open` | `Open` | `Opened` | who may open it |
//! | `/api/read-text` | `Open` | `String`, once | who may open it |
//! | `/api/ticket` | `Ask` | `Ticket`; then `GET /t/<ticket>` | who may open it |
//! | `GET /d/<id>/<key>`, `/d/<id>/all.zip`, `/d/<id>/all.tar.gz` | | the bytes | who may open it |
//! | `/api/settings` | `MySettings` | `true` | signed in |
//! | `/api/more-room` | `MoreRoom` | `true` | signed in |
//! | `/api/zip-password` | `Option<String>` | `true` | signed in |
//! | `/api/new-key` | `null` | `true` | signed in |
//! | `/api/admin/overview` | `null` | `Overview` | admins |
//! | `/api/admin/unread` | `null` | `Unread` | admins |
//! | `/api/admin/transfers` | `null` | `Vec<Held>` | admins |
//! | `/api/admin/decide` | `Decide` | `true` | admins |
//! | `/api/admin/decide-room` | `Decide`, with a person's id | `true` | admins |
//! | `/api/admin/room` | `SetRoom` | `true` | admins |
//! | `/api/admin/delete` | `Id` | `true` | admins |
//! | `/api/admin/maintenance` | get, set or clear | current or scheduled notice | admins |
//! | `/api/admin/limits` | `Limits` | `true` | admins |
//! | `/api/admin/mail` | `MailRules` | `true` | admins |
//! | `/api/admin/log` | `LogAsk` | `Vec<Event>`, newest first | admins |

use crate::{Keep, NewFile};
use serde::{Deserialize, Serialize};

/// The bytes of a block, as files are sealed. A piece is a whole number of them, but for a file's last.
pub const BLOCK: u64 = 64 * 1024;
/// How a file goes up.
pub const PIECE: u64 = 80 * BLOCK;
pub const ZIP_PASSWORD_LEAST: usize = 8;
pub const ZIP_PASSWORD_MOST: usize = 200;
pub const MOST_TITLE: usize = 200;
pub const MOST_MESSAGE: usize = 4000;
pub const MOST_TEXT: usize = 100_000;
pub const MOST_NAMED: usize = 100;
/// Addresses a link is mailed to at once.
pub const MOST_MAILED: usize = 20;
/// Domains mail can be limited to.
pub const MOST_DOMAINS: usize = 200;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Config {
    #[serde(default)]
    pub anonymous_uploads: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_anonymous_session: Option<u64>,
    /// What can be chosen without asking, and what is chosen at first.
    pub keeps: Vec<Keep>,
    pub usual_keep: Keep,
    /// What can be asked for.
    pub longer: Vec<Keep>,
    pub max_file: Option<u64>,
    pub max_transfer: Option<u64>,
    pub password_required: bool,
    /// `mailto:…` with `%%URL%%` where the link goes; empty: the page writes the message.
    pub mail_template: String,
    pub max_preview: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Me {
    pub name: String,
    pub email: String,
    pub admin: bool,
    pub settings: MySettings,
    pub zip_password_set: bool,
    pub key_made: u64,
    /// Transfers and requests that are still there.
    pub transfers: u32,
    /// For admins: requests nobody decided on yet.
    pub waiting: u32,
    pub used: u64,
    /// What this person may keep. None: no limit.
    pub most: Option<u64>,
    pub room: Room,
    /// The domains links can be mailed to; empty: all. None: this server doesn't mail.
    #[serde(default)]
    pub mail: Option<Vec<String>>,
    /// People are chosen from a directory (`/api/people`).
    #[serde(default)]
    pub directory: bool,
}

/// Asking for more storage.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Room {
    /// Whether an amount of their own can be asked for: there is a limit.
    #[serde(default)]
    pub own: bool,
    /// What can be asked for: only what is more than there is now.
    pub offers: Vec<RoomOffer>,
    pub asked: Option<RoomAsked>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct RoomOffer {
    /// So many times what everyone gets.
    pub times: u8,
    pub most: u64,
    /// It is allowed by itself after so many seconds, unless an admin decides sooner. None: an admin has to.
    pub after: Option<u64>,
}

/// The last time someone asked.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct RoomAsked {
    pub most: u64,
    pub state: Wish,
    /// The moment it is allowed by itself.
    pub by_itself: Option<u64>,
}

/// `POST /api/more-room`
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct MoreRoom {
    /// One of `ROOM_TIMES`, or 0: as much as `most` says.
    pub times: u8,
    /// Bytes in all, more than they have now and at most `MOST_ROOM`. Only read when `times` is 0.
    #[serde(default)]
    pub most: Option<u64>,
    pub reason: String,
}

/// How many times what everyone gets can be asked for. Only the first can be allowed by itself.
pub const ROOM_TIMES: [u8; 2] = [2, 4];

/// The most bytes someone can ask for: a million GB, so that a slip of the finger isn't one an admin has to read.
pub const MOST_ROOM: u64 = 1_000_000 << 30;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct MySettings {
    pub keep: Option<Keep>,
    pub lock: LockDownloads,
    /// Whether they get notices by e-mail. None: nothing was chosen, and then they do; sent, it changes nothing.
    #[serde(default)]
    pub mail: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum LockDownloads {
    #[default]
    Never,
    Zips,
    Always,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Who {
    #[default]
    Anyone,
    /// Can't be chosen any more; what was sent to them before stays theirs.
    SignedIn,
    Named(Vec<Whom>),
}

/// One of those it is for.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum Whom {
    /// An e-mail address, a login name, or someone's own name in full ("Noor Bakker"). Where there is a directory only
    /// what is from before that.
    Typed(String),
    Known(Colleague),
}

/// Someone in the directory.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Colleague {
    /// The directory's own, which stays the same whatever they are called: "objectguid:0a1b…". The rest is only to show.
    pub id: String,
    pub name: String,
    pub mail: String,
    pub department: String,
}

impl From<&str> for Whom {
    fn from(typed: &str) -> Whom {
        Whom::Typed(typed.into())
    }
}

impl Whom {
    /// How they are called.
    pub fn words(&self) -> &str {
        match self {
            Whom::Typed(t) => t,
            Whom::Known(c) => &c.name,
        }
    }

    pub fn mail(&self) -> Option<&str> {
        match self {
            Whom::Typed(t) => Some(t.as_str()).filter(|t| t.contains('@')),
            Whom::Known(c) => Some(c.mail.as_str()).filter(|m| !m.is_empty()),
        }
    }

    pub fn same(&self, other: &Whom) -> bool {
        match (self, other) {
            (Whom::Typed(a), Whom::Typed(b)) => a.to_lowercase() == b.to_lowercase(),
            (Whom::Known(a), Whom::Known(b)) => a.id == b.id,
            _ => false,
        }
    }
}

/// `/api/people`: who in the directory is called something like this.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Search {
    pub text: String,
}

/// Letters it takes at least to search.
pub const LEAST_SEARCHED: usize = 3;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Colleagues {
    pub people: Vec<Colleague>,
    /// There are more than these.
    pub more: bool,
}

/// What its owner decides about a transfer, a text or a request.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Terms {
    pub title: String,
    pub message: String,
    pub keep: Keep,
    /// Downloads of each file; None: no limit.
    pub limit: Option<u32>,
    pub who: Who,
    /// Some(""): none. None: as it was (only when changing).
    pub password: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct NewDraft {
    /// The request this answers.
    pub request: Option<String>,
    /// The password of that request.
    pub password: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Draft {
    pub id: String,
    /// Goes in `TOKEN_HEADER`.
    pub token: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Finish {
    /// None for what answers a request: its owner decided.
    pub terms: Option<Terms>,
    /// Notes for the recipient: a file's key and the words.
    pub comments: Vec<(String, String)>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct NewText {
    pub terms: Terms,
    pub text: String,
}

/// Its page is `/<id>`, a request's `/ask/<id>`.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Link {
    pub id: String,
    pub expires: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Id {
    pub id: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Change {
    pub id: String,
    pub terms: Terms,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Longer {
    pub id: String,
    pub keep: Keep,
    pub reason: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Wish {
    Waiting,
    Allowed,
    Refused,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Asked {
    pub title: String,
    pub message: String,
    /// Who asks.
    pub from: String,
    pub expires: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct FileShown {
    pub key: String,
    pub name: String,
    /// The folders it is in ("Photos/2026"), or empty.
    pub path: String,
    pub size: u64,
    pub kind: String,
    pub comment: String,
    pub downloads: u32,
    pub last_download: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Files,
    Text,
    Request,
    /// Files that came in through a request.
    Received,
}

/// One line of "My transfers".
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct MyTransfer {
    pub id: String,
    pub what: What,
    pub terms: Terms,
    pub has_password: bool,
    pub created: u64,
    pub expires: u64,
    pub files: Vec<FileShown>,
    /// When its page was first opened by someone else, or its text read.
    pub opened: Option<u64>,
    pub wish: Option<(Keep, Wish)>,
    /// Received: the request it answers, and who sent it when that is known.
    pub request: Option<String>,
    pub sender: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Mine {
    pub transfers: Vec<MyTransfer>,
    #[serde(default)]
    pub drafts: Vec<UploadDraft>,
}

/// An unpublished outgoing transfer. No upload credentials are returned.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct UploadDraft {
    pub id: String,
    pub files: Vec<FileShown>,
    pub arrived: u64,
    pub delete_at: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PublishDraft {
    pub id: String,
    /// Exactly the files the owner reviewed, in order.
    pub keys: Vec<String>,
    pub terms: Terms,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Opened {
    pub what: What,
    pub title: String,
    pub message: String,
    pub from: String,
    pub expires: u64,
    pub limit: Option<u32>,
    /// Empty for a text: that comes with `/api/read-text`.
    pub files: Vec<FileShown>,
    pub mine: bool,
}

/// `POST /api/ticket`
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Ask {
    pub id: String,
    /// None: everything.
    pub keys: Option<Vec<String>>,
    pub how: How,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// One file as it is, several as a zip.
    Plain,
    TarGz,
    Locked(ZipPassword),
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum ZipPassword {
    /// The person's fixed one.
    Mine,
    /// The server makes one and says it once.
    Make,
    Typed(String),
}

// (A password never gets into a message by accident.)
impl std::fmt::Debug for ZipPassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ZipPassword(…)")
    }
}
impl std::fmt::Debug for How {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            How::Plain => "Plain",
            How::TarGz => "TarGz",
            How::Locked(_) => "Locked(…)",
        })
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Ticket {
    pub ticket: String,
    pub name: String,
    /// Only one the server made: shown once.
    pub password: Option<String>,
    /// How many files won't be in it: their last downloads are on their way to others.
    #[serde(default)]
    pub left_out: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Limits {
    /// The longest time that can be chosen without asking.
    pub longest: Keep,
    pub per_person: Option<u64>,
    /// Admins are warned when the disk is this full, in percent.
    pub warn_at: u8,
    /// What the version before left goes once its time is over.
    #[serde(default = "yes")]
    pub remove_old: bool,
    /// Who asks for twice the storage gets it after so many seconds, unless an admin decides sooner. None: an admin
    /// always has to.
    #[serde(default = "ten_minutes")]
    pub double_after: Option<u64>,
}

fn ten_minutes() -> Option<u64> {
    Some(600)
}

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Overview {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sign_in_test: bool,
    /// Distinct profiles with at least one unexpired server session.
    #[serde(default)]
    pub signed_in: Option<usize>,
    #[serde(default)]
    pub activity: Option<Activity>,
    pub used: u64,
    pub disk: u64,
    pub free: u64,
    pub transfers: u32,
    /// Bytes that go within a day.
    pub going: u64,
    /// The start of a day and the most that was used on it, oldest first, at most 366.
    pub days: Vec<(u64, u64)>,
    pub wishes: Vec<Wished>,
    /// Who waits for more storage, who asked first last.
    pub rooms: Vec<RoomWished>,
    /// Everyone who ever signed in, who uses most first.
    pub people: Vec<PersonUse>,
    pub limits: Limits,
    /// None: this server has no mail server.
    #[serde(default)]
    pub mail: Option<MailRules>,
}

/// Counts from the retained audit log. No identities or transfer titles are needed.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Activity {
    pub at: u64,
    pub days: u64,
    /// Start of each nonempty UTC hour and its event counts, oldest first.
    pub hours: Vec<(u64, Actions)>,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, Debug, PartialEq)]
pub struct Actions {
    pub sign_ins: u64,
    /// Sent, requested or received through a request.
    pub shares: u64,
    /// File downloads and text reads, including guests.
    pub reads: u64,
}

/// Transfers on the disk that the server found at its start and can do nothing with: they are in none of the figures.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Unread {
    /// Their note can't be read: the disk has a problem, or something was changed.
    pub damaged: u32,
    /// Of the version before.
    pub old: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Wished {
    /// (See `Held`.)
    pub id: String,
    pub title: String,
    pub owner: String,
    pub size: u64,
    pub expires: u64,
    pub keep: Keep,
    pub reason: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RoomWished {
    /// The person's.
    pub id: String,
    pub name: String,
    pub used: u64,
    pub most: Option<u64>,
    /// What they ask for.
    pub wants: u64,
    pub reason: String,
    pub by_itself: Option<u64>,
}

/// Where mail may go: every address, of whoever it is.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MailRules {
    pub on: bool,
    /// Exactly these ("example.com" isn't "mail.example.com"). Empty: everywhere.
    pub domains: Vec<String>,
}

/// Domains as they are compared: small letters, each once. None: one of them isn't a domain.
pub fn domains(all: &[String]) -> Option<Vec<String>> {
    let mut clean = Vec::new();
    for d in all.iter().map(|d| d.trim().trim_start_matches('@').to_ascii_lowercase()).filter(|d| !d.is_empty()) {
        let part = |p: &str| !p.is_empty() && p.len() <= 63 && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && !p.starts_with('-') && !p.ends_with('-');
        if d.len() > 253 || !d.split('.').all(part) {
            return None;
        }
        if !clean.contains(&d) {
            clean.push(d);
        }
    }
    (clean.len() <= MOST_DOMAINS).then_some(clean)
}

/// `POST /api/mail`: the link of something of one's own.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SendLink {
    pub id: String,
    pub to: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Mailed {
    /// As it was typed.
    pub to: String,
    pub how: Mailing,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Mailing {
    Sent,
    /// Its domain isn't one of those mail may go to.
    NotAllowed,
    NoAddress,
    Failed,
}

/// `POST /api/admin/room`
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SetRoom {
    pub id: String,
    /// None: what everyone gets.
    pub most: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PersonUse {
    /// Primary profile. Changes to storage limits are addressed to this id.
    pub id: String,
    /// Short directory usernames, only for the admin list.
    #[serde(default)]
    pub usernames: Vec<String>,
    /// Portion of used that is still charged to pre-link storage profiles.
    #[serde(default)]
    pub legacy_used: u64,
    pub name: String,
    pub email: String,
    pub transfers: u32,
    pub used: u64,
    /// What they may keep. None: no limit.
    pub most: Option<u64>,
    /// That is something else than what everyone gets.
    pub own: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Held {
    #[serde(default)]
    pub anonymous: bool,
    /// Not its real one, which is its link: only to decide about it and to delete it.
    pub id: String,
    pub what: What,
    pub title: String,
    pub owner: String,
    pub files: u32,
    pub size: u64,
    pub created: u64,
    pub expires: u64,
    pub finished: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Decide {
    pub id: String,
    pub allow: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LogAsk {
    /// Only what came before this event; None: the newest.
    pub before: Option<u64>,
    pub most: u32,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Did {
    SignedIn,
    Sent,
    Received,
    Asked,
    Downloaded,
    ReadText,
    Changed,
    Stopped,
    AskedLonger,
    Allowed,
    Refused,
    Deleted,
    Limits,
    /// Of these four `Event.what` is "most=<bytes>" and, when it is about someone else, " who=<name>" after it.
    AskedRoom,
    /// (By nobody: it went by itself.)
    RoomAllowed,
    RoomRefused,
    /// "most=none": back to what everyone gets.
    RoomSet,
    /// Its link, by the server.
    Mailed,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Event {
    /// Counts up, so a page of the log starts where the last ended.
    pub number: u64,
    pub at: u64,
    /// Empty: someone who wasn't signed in.
    pub who: String,
    pub did: Did,
    /// The transfer's title, or what was changed.
    pub what: String,
}

/// What `/api/files` takes.
pub type NewFiles = Vec<NewFile>;
