//! Voice, all of it on this computer:
//!
//! microphone -> speech or not -> "Hukum" -> the whole request -> text
//!
//! Sound stays in memory and is thrown away. Until "Hukum" is heard, only
//! the last few seconds are kept. They only become text if they sounded like
//! the name, to find out whether it really was the name.

pub mod chime;
pub mod ear;
pub mod listener;
pub mod mic;
pub mod mouth;
pub mod name;
mod net;

use std::path::{Path, PathBuf};

pub use ear::Ear;
pub use listener::{Event, Listener};
pub use mic::Mic;
pub use mouth::Mouth;

/// What all models here need.
pub const RATE: u32 = 16_000;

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
