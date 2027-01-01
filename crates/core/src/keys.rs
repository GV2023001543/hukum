//! The key of each AI service, kept in Windows Credential Manager and nowhere else.

use keyring::Entry;

use crate::brain::services::Id;
use crate::types::{Error, Result};

const SERVICE: &str = "Hukum";

/// Has no Debug or Display, so it cannot be printed by accident.
pub struct Key(String);

impl Key {
    pub fn new(text: &str) -> Result<Self> {
        let text = text.trim();
        let ok = (8..=500).contains(&text.len()) && text.chars().all(|c| c.is_ascii_graphic());
        ok.then(|| Self(text.to_string()))
            .ok_or_else(|| Error::failed("that does not look like an API key. Copy it again."))
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_same(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

fn entry(name: &str) -> Result<Entry> {
    Entry::new(SERVICE, name)
        .map_err(|_| Error::failed("Windows Credential Manager is not available. Try again."))
}

fn save_as(name: &str, key: &Key) -> Result<()> {
    entry(name)?
        .set_password(&key.0)
        .map_err(|_| Error::failed("Windows Credential Manager did not save the key. Try again."))
}

fn load_from(name: &str) -> Result<Option<Key>> {
    match entry(name)?.get_password() {
        Ok(text) => Key::new(&text).map(Some),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(_) => Err(Error::failed(
            "Windows Credential Manager did not return the key. Save it again in Settings.",
        )),
    }
}

/// Returns false if there was no key.
fn delete_from(name: &str) -> Result<bool> {
    match entry(name)?.delete_credential() {
        Ok(()) => Ok(true),
        Err(keyring::Error::NoEntry) => Ok(false),
        Err(_) => Err(Error::failed(
            "Windows Credential Manager did not delete the key. Try again.",
        )),
    }
}

pub fn save(id: Id, key: &Key) -> Result<()> {
    save_as(id.about().key_name, key)
}

pub fn load(id: Id) -> Result<Option<Key>> {
    load_from(id.about().key_name)
}

pub fn delete(id: Id) -> Result<bool> {
    delete_from(id.about().key_name)
}

/// Further keys for H Company have a number behind the name.
fn extra(number: u32) -> String {
    format!("{} {number}", Id::Holo.about().key_name)
}

pub fn save_extra(number: u32, key: &Key) -> Result<()> {
    save_as(&extra(number), key)
}

pub fn load_extra(number: u32) -> Result<Option<Key>> {
    load_from(&extra(number))
}

pub fn delete_extra(number: u32) -> Result<bool> {
    delete_from(&extra(number))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_can_be_saved_read_and_deleted() {
        // Its own name, so a real key is never touched.
        let name = format!("test {}", std::process::id());
        assert!(load_from(&name).unwrap().is_none());
        save_as(&name, &Key::new(" not-a-real-key ").unwrap()).unwrap();
        assert_eq!(
            load_from(&name).unwrap().unwrap().expose(),
            "not-a-real-key"
        );
        assert!(delete_from(&name).unwrap());
        assert!(!delete_from(&name).unwrap());
    }

    #[test]
    fn every_service_has_its_own_key() {
        let names: std::collections::BTreeSet<&str> = crate::brain::services::ALL
            .iter()
            .filter(|about| about.id.takes_key())
            .map(|about| about.key_name)
            .collect();
        assert_eq!(names.len(), 7);
        // Keys of earlier versions must still be found.
        assert_eq!(Id::Holo.about().key_name, "H Company API key");
    }

    #[test]
    fn nonsense_is_not_a_key() {
        for text in ["", "short", "two words here", "line\nbreak-in-key"] {
            assert!(Key::new(text).is_err(), "{text}");
        }
    }
}
