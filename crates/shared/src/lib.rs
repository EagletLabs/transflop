//! What the server and the page say to each other. Times are seconds since 1970, sizes are bytes.

use serde::{Deserialize, Serialize};

pub mod api;
pub mod branding;
pub mod lang;

/// Every request that changes something carries this header: a page on another site can't send it.
pub const HEADER: &str = "X-Transfer-Request";
/// Carries the word that lets one browser add to the transfer it started.
pub const TOKEN_HEADER: &str = "X-Transfer-Token";
/// The largest piece the server takes.
pub const PIECE_MOST: u64 = 32_000_000;
/// Files in one transfer, at most.
pub const MOST_FILES: usize = 1000;
/// Letters in a comment, at most.
pub const MOST_COMMENT: usize = 1000;
/// Bytes in a file's name, at most.
pub const MOST_NAME: usize = 255;

/// How long a transfer is kept, in seconds; `ONCE`: each file until it was downloaded once.
pub type Keep = u64;
pub const ONCE: Keep = 0;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct NewFile {
    pub name: String,
    /// The folders it is in ("Photos/2026"), or empty.
    #[serde(default)]
    pub path: String,
    pub size: u64,
    /// What the browser says it is ("image/png"), or empty.
    pub kind: String,
    pub comment: String,
}

/// How much of a file the server has.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Have {
    pub have: u64,
}

/// `POST /api/open`
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Open {
    pub id: String,
    pub password: String,
}

/// Why the server said no, for the page to put in words.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    Bad,
    /// No such transfer or file, or no longer.
    Gone,
    PasswordNeeded,
    WrongPassword,
    TooManyTries,
    FileTooBig,
    TransferTooBig,
    AnonymousSessionTooBig,
    /// The server's disk is full.
    NoRoom,
    Busy,
    Failed,
    /// Only for who is signed in.
    SignIn,
    /// Signed in, but not one of the people it is for.
    NotForYou,
    /// More than one person may keep.
    OverQuota,
    /// The directory has nobody, or more than one, who is called that.
    NotKnown,
    /// The directory can't be asked now.
    NoDirectory,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Problem {
    pub why: Why,
}

const NEVER_SHOWN: [&str; 1] = ["image/svg+xml"];
const TEXT_ENDINGS: &[&str] = &[
    "txt", "md", "csv", "tsv", "json", "xml", "yml", "yaml", "toml", "ini", "conf", "cfg", "log", "sh", "bat", "cmd", "ps1", "js", "jsx", "ts", "tsx", "vue", "pug", "css", "less", "scss", "sass",
    "html", "htm", "c", "h", "cpp", "hpp", "cs", "java", "lua", "py", "php", "rb", "go", "rs", "sql", "svg",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preview {
    Image,
    Text,
}

/// How a file can be looked at on the page: small pictures and texts, never one that goes after one download.
pub fn preview(name: &str, kind: &str, size: u64, retention: Keep, most: u64) -> Option<Preview> {
    if retention == ONCE || size > most {
        return None;
    }
    let ending = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    if kind.starts_with("image/") && !NEVER_SHOWN.contains(&kind) {
        return Some(Preview::Image);
    }
    let text = kind.starts_with("text/") || ["xml", "json", "javascript", "x-sh"].iter().any(|k| kind.contains(k)) && !kind.contains("officedocument");
    (text || TEXT_ENDINGS.contains(&ending.as_str())).then_some(Preview::Text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_can_be_looked_at() {
        assert_eq!(preview("a.png", "image/png", 10, 60, 100), Some(Preview::Image));
        assert_eq!(preview("a.png", "image/png", 101, 60, 100), None, "too big");
        assert_eq!(preview("a.png", "image/png", 10, ONCE, 100), None, "goes after one download");
        assert_eq!(preview("notes.MD", "", 10, 60, 100), Some(Preview::Text));
        assert_eq!(preview("a.svg", "image/svg+xml", 10, 60, 100), Some(Preview::Text));
        assert_eq!(preview("a.docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document", 10, 60, 100), None);
        assert_eq!(preview("a.exe", "application/octet-stream", 10, 60, 100), None);
    }
}
