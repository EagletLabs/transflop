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
    /// Digest of the provider and subject, or the primary linked profile id.
    pub id: String,
    /// Original profiles whose existing transfers remain encrypted with their own keys.
    pub other_owners: Vec<String>,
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
    /// Only ids returned by the filtered directory search for this sign-in.
    Linked(Vec<String>),
    /// It couldn't be asked when they signed in. What to look for.
    Unasked(String),
}

impl Place {
    pub fn includes(&self, id: &str) -> bool {
        !id.is_empty() && match self {
            Self::Known(one) => one == id,
            Self::Linked(ids) => ids.iter().any(|one| one == id),
            Self::None | Self::Unasked(_) => false,
        }
    }
}

/// Stored inside the sealed primary profile. All identifiers are scoped to this data directory.
#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Links {
    /// Digest of issuer and verified address.
    key: String,
    /// Digests of issuer and subject, including the primary subject.
    subjects: Vec<String>,
    /// Last confirmed directory ids. Used to detect reassignment, never to grant access.
    directory_ids: Vec<String>,
    /// Admin-only labels from the latest verified directory lookup.
    #[serde(default)]
    usernames: Vec<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    links: Option<Links>,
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

impl Profile {
    pub fn admin_links(&self) -> Option<(&[String], &[String])> {
        self.links.as_ref().map(|link| (link.subjects.as_slice(), link.usernames.as_slice()))
    }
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
        self.record(&mut all, who, None)
    }

    /// Enrol an OIDC subject only after a fresh verified match. Serialize simultaneous
    /// first sign-ins so only one profile becomes the primary for an address.
    pub fn join(&self, who: &mut Person, issuer: &str, usernames: Vec<String>) -> std::io::Result<()> {
        let mut all = lock(&self.all);
        let subject = who.id.clone();
        let key = crate::store::digest(&format!("{} {}", issuer, who.email.to_ascii_lowercase()));
        let mut primary = None;
        let conflict = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        for (id, p) in all.iter() {
            let Some(link) = &p.links else { continue };
            if link.subjects.contains(&subject) && link.key != key {
                return Err(conflict());
            }
            if link.key == key {
                if primary.is_some() {
                    return Err(conflict());
                }
                primary = Some((id.clone(), link.clone()));
            }
        }
        let Place::Linked(ids) = &who.place else {
            // An unlinked login can still use its own profile. Never open a shared
            // profile or overwrite a link without confirming the directory identity.
            if primary.is_some() || all.get(&subject).is_some_and(|p| p.links.is_some()) {
                return Err(conflict());
            }
            return self.record(&mut all, who, None).map(|_| ());
        };
        if ids.is_empty() || who.email.is_empty() {
            return Err(conflict());
        }
        let (id, mut links) = match primary {
            Some((id, links)) => {
                if !ids.iter().any(|v| links.directory_ids.contains(v)) {
                    return Err(conflict());
                }
                (id, links)
            }
            None => (subject.clone(), Links { key, subjects: vec![], directory_ids: vec![], usernames: vec![] }),
        };
        if !links.subjects.contains(&subject) {
            links.subjects.push(subject);
        }
        links.directory_ids.clone_from(ids);
        links.usernames = usernames;
        // A fallback to a login must not erase a readable name from a previous verified sign-in.
        if who.directory_names && who.name.contains('@') {
            if let Some(p) = all.get(&id).filter(|p| p.links.is_some() && !p.name.is_empty() && !p.name.contains('@')) {
                who.name.clone_from(&p.name);
            }
        }
        who.other_owners = links.subjects.iter().filter(|v| **v != id && all.contains_key(*v)).cloned().collect();
        who.id = id;
        self.record(&mut all, who, Some(links)).map(|_| ())
    }

    fn record(&self, all: &mut HashMap<String, Profile>, who: &Person, links: Option<Links>) -> std::io::Result<Profile> {
        let mut p = match all.get(&who.id) {
            Some(p) if p.name == who.name && p.email == who.email && p.login == who.login
                && links.as_ref().is_none_or(|link| p.links.as_ref() == Some(link)) => return Ok(p.clone()),
            Some(p) => Profile { name: who.name.clone(), email: who.email.clone(), login: who.login.clone(), ..p.clone() },
            None => Profile {
                links: None,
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
        if links.is_some() {
            p.links = links;
        }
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

    /// Legacy storage rows keep their own owner, key and quota. Only explicitly
    /// linked subjects share a display label. Never group profiles by saved email.
    pub fn admin_names(&self, linked_names: bool) -> HashMap<String, String> {
        let all = lock(&self.all);
        let mut names: HashMap<_, _> = all.iter().map(|(id, p)| (id.clone(), p.name.clone())).collect();
        if linked_names {
            for primary in all.values() {
                let Some(link) = &primary.links else { continue };
                for id in &link.subjects {
                    if let Some(name) = names.get_mut(id) {
                        name.clone_from(&primary.name);
                    }
                }
            }
        }
        names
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
    fn verified_links_survive_restart_and_preserve_preexisting_keys() {
        let s = crate::store::tests::Scratch::new();
        let keys = Arc::new(Keys::open(&s.0, None, None, true).unwrap());
        let people = People::open(&s.0, keys.clone()).unwrap();
        let login = |id: &str| Person {
            id: id.into(), name: "Noor".into(), email: "noor@example.com".into(),
            place: Place::Linked(vec!["guid-a".into(), "guid-b".into()]), ..Default::default()
        };
        let a = people.came(&login("a")).unwrap();
        let b = people.came(&login("b")).unwrap();
        people.join(&mut login("a"), "issuer", vec!["noor".into()]).unwrap();
        people.join(&mut login("b"), "issuer", vec!["noor".into()]).unwrap();
        let people = People::open(&s.0, keys).unwrap();
        assert_eq!(people.get("a").unwrap().admin_links().unwrap().1, ["noor"]);
        let mut third = login("c");
        people.join(&mut third, "issuer", vec!["noor".into()]).unwrap();
        assert_eq!((third.id.as_str(), third.other_owners), ("a", vec!["b".to_string()]));
        assert!(people.get("a").unwrap().key == a.key && people.get("b").unwrap().key == b.key);
        assert!(people.get("c").is_none());
        let mut separate = login("other");
        people.join(&mut separate, "another issuer", vec![]).unwrap();
        assert_eq!(separate.id, "other");
        let mut reassigned = login("new");
        reassigned.place = Place::Linked(vec!["new-guid".into()]);
        assert!(people.join(&mut reassigned, "issuer", vec!["noor".into()]).is_err());
        let mut removed = login("b");
        removed.place = Place::None;
        assert!(people.join(&mut removed, "issuer", vec!["noor".into()]).is_err());
        removed.email.clear();
        assert!(people.join(&mut removed, "issuer", vec!["noor".into()]).is_err());
        assert_eq!(people.all().len(), 3);
    }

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
