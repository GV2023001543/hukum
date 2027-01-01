//! Voice, all of it on this computer:
//!
//! microphone -> speech or not -> "Hukum" -> the whole request -> text
//!
//! Sound stays in memory and is thrown away. Until "Hukum" is heard, only
//! the last few seconds are kept. They only become text if they sounded like
//! the name, to find out whether it really was the name.

mod agree;
pub mod better;
pub mod chime;
pub mod ear;
pub mod listener;
pub mod mic;
pub mod mouth;
pub mod name;
mod net;

use std::path::{Path, PathBuf};

pub use agree::agree;
pub use ear::{Ear, Said};
pub use listener::{Event, Listener};
pub use mic::Mic;
pub use mouth::Mouth;

use crate::intent::{self, Sounded};
use crate::tongue::{self, Tongue};

/// What all models here need.
pub const RATE: u32 = 16_000;

/// How a request began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// With a button.
    Button,
    /// With something that sounded like the name.
    Name(Sounded),
    /// And the text of its beginning said so too.
    Confirmed,
}

impl Start {
    /// What the user wants, without the name.
    pub fn rest(self, text: &str) -> Option<&str> {
        if Tongue::of(text).is_some() {
            return match self {
                Self::Button => Some(tongue::without_name(text).unwrap_or(text)),
                Self::Name(sounded) => tongue::after_name(text, sounded),
                Self::Confirmed => tongue::after_name(text, Sounded::Likely),
            };
        }
        match self {
            Self::Button => Some(intent::without_name(text).unwrap_or(text)),
            Self::Name(sounded) => intent::after_name(text, sounded),
            Self::Confirmed => intent::after_confirmed_name(text),
        }
    }

    /// Only the text can tell whether it was the name.
    pub fn is_open(self) -> bool {
        matches!(self, Self::Name(sounded) if sounded < Sounded::Surely)
    }
}

/// Is this certainly a whole command?
pub fn is_clear(text: &str, apps: &[&str]) -> bool {
    tongue::is_clear(text, apps)
}

/// Does the first text already show a whole request behind the name? After
/// only the name, the models make up one word at most, such as "Hukum, and".
pub fn is_whole(rest: &str, apps: &[&str]) -> bool {
    rest.split_whitespace().nth(1).is_some() || tongue::is_clear(rest, apps)
}

/// The small models for speech and the name come with Hukum.
pub fn folder() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let near = exe.parent().unwrap_or(Path::new("")).join("voice");
    let installed =
        std::env::var_os("LOCALAPPDATA").map(|base| Path::new(&base).join("Hukum").join("voice"));
    match installed {
        Some(installed) if !near.is_dir() => installed,
        _ => near,
    }
}
