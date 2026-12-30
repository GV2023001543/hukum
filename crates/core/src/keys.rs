//! The provider key, kept in Windows Credential Manager and nowhere else.

use keyring::Entry;

use crate::types::{Error, Result};

const SERVICE: &str = "Hukum";
const HOLO: &str = "H Company API key";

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
            "Windows Credential Manager did not return the key. Save it again in Settings or with: hukum-cli key set",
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

pub fn save(key: &Key) -> Result<()> {
    save_as(HOLO, key)
}

pub fn load() -> Result<Option<Key>> {
    load_from(HOLO)
}

pub fn delete() -> Result<bool> {
    delete_from(HOLO)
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
    fn nonsense_is_not_a_key() {
        for text in ["", "short", "two words here", "line\nbreak-in-key"] {
            assert!(Key::new(text).is_err(), "{text}");
        }
    }
}
