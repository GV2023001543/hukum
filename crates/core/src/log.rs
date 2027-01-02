//! Safe logs. These functions only take fixed words and numbers, so typed
//! text, commands, window titles, file names and keys cannot get in.
//! Messages from other libraries are dropped, because they might.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use tracing::level_filters::LevelFilter;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::{Layer, fmt};

use crate::safety::Risk;
use crate::types::{Error, Outcome, TaskState};

const TARGET: &str = "hukum";
const MAX_BYTES: u64 = 1_000_000;

/// `%LOCALAPPDATA%\Hukum\logs\hukum.log`
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(
        Path::new(&base)
            .join("Hukum")
            .join("logs")
            .join("hukum.log"),
    )
}

fn open(path: &Path) -> std::io::Result<File> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    // Start over instead of growing forever.
    let too_big = fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES);
    if too_big {
        fs::remove_file(path)?;
    }
    OpenOptions::new().create(true).append(true).open(path)
}

fn subscriber(file: File) -> impl tracing::Subscriber + Send + Sync {
    let only_hukum = Targets::new().with_target(TARGET, LevelFilter::INFO);
    let layer = fmt::layer().with_ansi(false).with_writer(Mutex::new(file));
    tracing_subscriber::registry().with(layer.with_filter(only_hukum))
}

/// Hukum works without a log, so problems here are ignored.
pub fn start() {
    if let Some(file) = default_path().and_then(|path| open(&path).ok()) {
        let _ = tracing::subscriber::set_global_default(subscriber(file));
    }
}

pub fn command(kind: &'static str) {
    tracing::info!(target: TARGET, kind, "command");
}

pub fn state(from: TaskState, to: TaskState) {
    tracing::info!(target: TARGET, ?from, ?to, "state");
}

pub fn action(risk: Risk) {
    tracing::info!(target: TARGET, ?risk, "action allowed");
}

/// What a service answered: the number, and its word for a problem.
pub fn status(number: u16, reason: &str) {
    tracing::info!(target: TARGET, number, reason, "service answered");
}

pub fn network(what: &'static str) {
    tracing::info!(target: TARGET, what, "AI service");
}

pub fn engine(what: &'static str) {
    tracing::info!(target: TARGET, what, "local AI");
}

/// Did a part of the local AI pass its test?
pub fn part(part: &'static str, works: bool, took: Duration) {
    let ms = took.as_millis() as u64;
    tracing::info!(target: TARGET, part, works, ms, "test");
}

/// The engine for speech.
pub fn hearing(what: &'static str) {
    tracing::info!(target: TARGET, what, "ears");
}

/// The engine for the screen.
pub fn seeing(what: &'static str) {
    tracing::info!(target: TARGET, what, "eyes");
}

pub fn voice(what: &'static str) {
    tracing::info!(target: TARGET, what, "voice");
}

/// What the memory did. Never what is in it.
pub fn memory(what: &'static str) {
    tracing::info!(target: TARGET, what, "memory");
}

pub fn answer(what: &'static str) {
    tracing::info!(target: TARGET, what, "question");
}

pub fn word<T>(result: &Result<T, Error>) -> &'static str {
    match result {
        Ok(_) => "finished",
        Err(Error::Stopped) => "stopped",
        Err(Error::TakenOver | Error::Paused(_)) => "paused",
        Err(Error::Refused(_)) => "refused",
        Err(Error::Failed(_)) => "failed",
    }
}

pub fn result<T>(result: &Result<T, Error>, act: Duration, check: Duration) {
    let result = word(result);
    let (act_ms, check_ms) = (act.as_millis() as u64, check.as_millis() as u64);
    tracing::info!(target: TARGET, result, act_ms, check_ms, "result");
}

pub fn outcome(outcome: &Outcome) -> &'static str {
    let outcome = match outcome {
        Outcome::Done(_) => "done",
        Outcome::Unconfirmed(_) => "not confirmed",
        Outcome::Choices { .. } => "choices shown",
        Outcome::Numbers(_) => "numbers shown",
        Outcome::Answer(_) => "answered",
    };
    tracing::info!(target: TARGET, outcome, "outcome");
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_text_never_reaches_the_log() {
        const SECRET: &str = "sk-SECRET-hunter2";
        let folder = std::env::temp_dir().join(format!("hukum-log-test-{}", std::process::id()));
        let path = folder.join("test.log");
        tracing::subscriber::with_default(subscriber(open(&path).unwrap()), || {
            command(crate::commands::Command::Type(SECRET.into()).kind());
            state(TaskState::Planning, TaskState::Acting);
            result::<()>(&Err(Error::failed(SECRET)), Duration::ZERO, Duration::ZERO);
            outcome(&Outcome::Done(SECRET.into()));
            // Another library that logs too much.
            tracing::error!(target: "reqwest", "Authorization: Bearer {SECRET}");
        });
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        assert!(text.contains("type") && text.contains("failed") && text.contains("Acting"));
        assert!(
            !text.contains("hunter2") && !text.contains("Bearer"),
            "{text}"
        );
    }
}
