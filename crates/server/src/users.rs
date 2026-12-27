//! Who is who, and what is kept about them. One sealed file each, `<data>/users/<id>`.

use crate::room::{OwnRoom, RoomNote};
use crate::sealed::{Keys, Locked};
use crate::store::{lock, now, write_whole};
use transflop_shared::api::MySettings;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Someone who is signed in.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Person {
    /// A digest of the provider and what it calls them: the same at every sign-in.
    pub id: String,
    pub name: String,
    /// When LDAP display names are enabled, a full name never grants access, even during an outage.
    pub directory_names: bool,
    pub email: String,
    pub login: String,
    pub admin: bool,
    pub place: Place,
}

/// Who someone is in the directory (`directory.rs`).
#[derive(Clone, Debug, PartialEq, Default)]
pub enum Place {
    /// They aren't in it, or there is none.
    #[default]
    None,
    /// The id of a `Colleague`.
    Known(String),
    /// It couldn't be asked when they signed in. What to look for.
    Unasked(String),
}

use transflop_shared::lang::Lang;

// Older encrypted profiles stored a boolean under "english".
fn profile_language<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Lang, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved { Code(Lang), English(bool) }
    Ok(match Saved::deserialize(d)? {
        Saved::Code(lang) => lang,
        Saved::English(true) => Lang::En,
        Saved::English(false) => Lang::Nl,
    })
}

/// What is kept about them, sealed. (Their name is kept too: admins see whose a transfer is.)
#[derive(Serialize, Deserialize, Clone)]
pub struct Profile {
    pub name: String,
    pub email: String,
    pub login: String,
    pub key: Locked,
    pub key_made: u64,
    /// While their key is being replaced: the one before, until every file is locked with the new one.
    pub old_key: Option<Locked>,
    pub settings: MySettings,
    pub zip_password: Option<String>,
    /// How much they may keep, when that isn't what everyone gets.
    pub room: Option<OwnRoom>,
    pub room_asked: Option<RoomNote>,
    /// An admin once refused more: from then on nothing is allowed by itself.
    #[serde(default)]
    pub room_refused: bool,
    #[serde(default, alias = "english", deserialize_with = "profile_language")]
    pub language: Lang,
}

pub struct People {
    dir: PathBuf,
    keys: Arc<Keys>,
    all: Mutex<HashMap<String, Profile>>,
}

impl People {
    pub fn open(data: &Path, keys: Arc<Keys>) -> Result<People, String> {
        let dir = data.join("users");
        std::fs::create_dir_all(&dir).map_err(|e| format!("{} can't be made: {e}", dir.display()))?;
        let mut all = HashMap::new();
        let failed = |e| format!("{} can't be read: {e}", dir.display());
        for entry in std::fs::read_dir(&dir).map_err(failed)? {
            // (One that is passed over would get a new key at the next sign-in, and lose what the old one opens.)
            let entry = entry.map_err(failed)?;
            let id = entry.file_name().to_string_lossy().to_string();
            if id.contains('.') {
                continue;
            }
            // (Without a profile its person's files can't be opened: better not to start than to make a new key.)
            let bytes = std::fs::read(entry.path()).and_then(|b| keys.unseal(&format!("user {id}"), &b)).map_err(|e| format!("a person's profile can't be opened: {e}"))?;
            all.insert(id, serde_json::from_slice(&bytes).map_err(|e| format!("a person's profile can't be read: {e}"))?);
        }
        Ok(People { dir, keys, all: Mutex::new(all) })
    }

    fn save(&self, id: &str, p: &Profile) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(p).map_err(std::io::Error::other)?;
        write_whole(&self.dir.join(id), &self.keys.seal(&format!("user {id}"), &bytes)?)
    }

    /// Makes the profile, with its key, the first time someone comes; later renews name and e-mail.
    pub fn came(&self, who: &Person) -> std::io::Result<Profile> {
        let mut all = lock(&self.all);
        let p = match all.get(&who.id) {
            Some(p) if p.name == who.name && p.email == who.email && p.login == who.login => return Ok(p.clone()),
            Some(p) => Profile { name: who.name.clone(), email: who.email.clone(), login: who.login.clone(), ..p.clone() },
            None => Profile {
                name: who.name.clone(),
                email: who.email.clone(),
                login: who.login.clone(),
                key: self.keys.new_person()?,
                key_made: now(),
                old_key: None,
                settings: MySettings::default(),
                zip_password: None,
                room: None,
                room_asked: None,
                room_refused: false,
                language: Lang::Nl,
            },
        };
        self.save(&who.id, &p)?;
        all.insert(who.id.clone(), p.clone());
        Ok(p)
    }

    pub fn get(&self, id: &str) -> Option<Profile> {
        lock(&self.all).get(id).cloned()
    }

    pub fn all(&self) -> Vec<(String, Profile)> {
        lock(&self.all).iter().map(|(id, p)| (id.clone(), p.clone())).collect()
    }

    /// Changes a profile, one at a time, and keeps it.
    pub fn change(&self, id: &str, how: impl FnOnce(&mut Profile)) -> std::io::Result<Profile> {
        let mut all = lock(&self.all);
        let mut p = all.get(id).cloned().ok_or(std::io::ErrorKind::NotFound)?;
        how(&mut p);
        self.save(id, &p)?;
        all.insert(id.to_string(), p.clone());
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_profile_stays_with_its_person() {
        let s = crate::store::tests::Scratch::new();
        let keys = Arc::new(Keys::open(&s.0, None, None, true).unwrap());
        let people = People::open(&s.0, keys.clone()).unwrap();
        let mut sam = Person { id: "1a".into(), name: "Sam".into(), email: "sam@example.com".into(), login: "sam".into(), ..Default::default() };
        let first = people.came(&sam).unwrap();
        people.change("1a", |p| p.zip_password = Some("geheim123".into())).unwrap();
        // Another name later: the same key and settings.
        sam.name = "Sam de Boer".into();
        people.came(&sam).unwrap();
        let again = People::open(&s.0, keys.clone()).unwrap().get("1a").unwrap();
        assert_eq!((again.name.as_str(), again.zip_password.as_deref()), ("Sam de Boer", Some("geheim123")));
        assert!(again.key == first.key && again.key_made == first.key_made);
        assert!(people.change("2b", |_| ()).is_err() && people.get("2b").is_none());
        // Half a file from a broken-off write is passed over; a damaged profile stops the start.
        std::fs::write(s.0.join("users/1a.part"), "x").unwrap();
        assert!(People::open(&s.0, keys.clone()).is_ok());
        std::fs::write(s.0.join("users/1a"), "x").unwrap();
        assert!(People::open(&s.0, keys).is_err());
    }
}
