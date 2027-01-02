//! Hukum core. Shared by the CLI (now) and the desktop app (M5).
//! This crate must never depend on Tauri.

#[cfg(not(windows))]
compile_error!("Hukum only supports Windows 11 x64.");

pub mod adapt;
pub mod agent;
pub mod apps;
pub mod brain;
pub mod capture;
pub mod commands;
pub mod context;
pub mod engine;
pub mod eyes;
pub mod files;
pub mod history;
pub mod input;
pub mod intent;
pub mod keys;
pub mod limits;
pub mod log;
pub mod media;
pub mod memory;
pub mod models;
pub mod ocr;
pub mod privacy;
pub mod prompt;
pub mod router;
pub mod safety;
pub mod screen;
pub mod stop;
pub mod tongue;
pub mod types;
pub mod verify;
#[cfg(feature = "voice")]
pub mod voice;
pub mod window;

pub use agent::{Agent, Brains};
pub use types::{Error, Outcome, Result};
