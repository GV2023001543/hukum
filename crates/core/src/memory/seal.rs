//! What Hukum remembers is locked with the Windows account of its user. With
//! a copy of the file, another account still cannot read it.

use sha2::{Digest, Sha256};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::Win32::Security::{
    GetLengthSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::PCWSTR;

use crate::types::{Error, Result};

/// The lock for one owner.
#[derive(Clone)]
pub struct Seal([u8; 32]);

impl Seal {
    /// For the Windows account that runs Hukum.
    pub fn of_this_account() -> Result<Self> {
        account()
            .map(|id| Self::of(&id))
            .ok_or_else(|| Error::failed("Windows did not say which account this is."))
    }

    /// Windows itself keeps accounts apart. The name of the owner is part of
    /// the lock too, so that a mix-up is noticed.
    pub fn of(owner: &[u8]) -> Self {
        let mut hash = Sha256::new();
        hash.update(b"Hukum memories 1 ");
        hash.update(owner);
        Self(hash.finalize().into())
    }

    pub fn lock(&self, text: &[u8]) -> Result<Vec<u8>> {
        let (data, owner) = (blob(text), blob(&self.0));
        let mut locked = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptProtectData(
                &data,
                PCWSTR::null(),
                Some(&owner),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut locked,
            )
        }
        .map_err(|_| Error::failed("Windows could not lock this memory, so it was not saved."))?;
        Ok(unsafe { take(locked) })
    }

    /// `None`: it belongs to somebody else, or the file is damaged.
    pub fn open(&self, locked: &[u8]) -> Option<Vec<u8>> {
        let (data, owner) = (blob(locked), blob(&self.0));
        let mut text = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(
                &data,
                None,
                Some(&owner),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut text,
            )
        }
        .ok()?;
        Some(unsafe { take(text) })
    }

    /// A short mark for a name. It finds the same name again, and says nothing
    /// about it.
    pub fn mark(&self, name: &str) -> Vec<u8> {
        let mut hash = Sha256::new();
        hash.update(self.0);
        hash.update(name.as_bytes());
        hash.finalize()[..16].to_vec()
    }
}

/// Windows only reads from it.
fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
    CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    }
}

/// Copy what Windows made, then clear and free it.
unsafe fn take(data: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    if data.pbData.is_null() {
        return Vec::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts_mut(data.pbData, data.cbData as usize) };
    let copy = bytes.to_vec();
    bytes.fill(0);
    unsafe { LocalFree(Some(HLOCAL(data.pbData.cast()))) };
    copy
}

/// The number of the account, as Windows stores it.
fn account() -> Option<Vec<u8>> {
    struct Token(HANDLE);
    impl Drop for Token {
        fn drop(&mut self) {
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.ok()?;
    let token = Token(token);
    // Eight bytes each, so that the structure at its start is aligned.
    let mut room = [0u64; 32];
    let mut len = 0;
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(room.as_mut_ptr().cast()),
            size_of_val(&room) as u32,
            &mut len,
        )
    }
    .ok()?;
    let user = unsafe { &*room.as_ptr().cast::<TOKEN_USER>() };
    let id = user.User.Sid;
    let len = unsafe { GetLengthSid(id) } as usize;
    Some(unsafe { std::slice::from_raw_parts(id.0.cast::<u8>(), len) }.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_owner_can_open_it() {
        let mine = Seal::of_this_account().unwrap();
        let locked = mine.lock("My manager is Priya".as_bytes()).unwrap();
        assert!(!locked.windows(5).any(|part| part == b"Priya"));
        assert_eq!(mine.open(&locked).unwrap(), b"My manager is Priya");

        let other = Seal::of(b"somebody else");
        assert_eq!(other.open(&locked), None);
        assert_ne!(other.mark("manager"), mine.mark("manager"));
    }

    #[test]
    fn a_damaged_text_is_not_opened() {
        let seal = Seal::of(b"me");
        let mut locked = seal.lock(b"hello").unwrap();
        let last = locked.len() - 1;
        locked[last] ^= 1;
        assert_eq!(seal.open(&locked), None);
        assert_eq!(seal.open(b"no lock at all"), None);
    }
}
