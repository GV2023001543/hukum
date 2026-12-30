//! What the windows can ask for. Each window may only use its own commands,
//! see the folder `capabilities`.

use std::str::FromStr;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::mpsc;

use hukum_core::history::{History, Row};
use hukum_core::keys::{self, Key};
use hukum_core::privacy::CONSENT;
use hukum_core::types::{Error, Result};
use hukum_core::{engine, stop};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Modifiers, Shortcut};

use crate::prompt;
use crate::worker::Job;
use crate::{Hukum, Reply, glass, lock, said, stage};

// ----- Command bar -----

#[derive(Serialize)]
pub struct BarState {
    target: Option<stage::Target>,
    busy: bool,
    /// Saying "Hukum" works.
    hears: bool,
}

#[tauri::command]
pub fn bar_state(hukum: State<Hukum>) -> BarState {
    BarState {
        target: stage::shown_target(),
        busy: hukum.worker.busy.load(SeqCst),
        hears: lock(&hukum.choices).wake
            && hukum_core::models::SPEECH.is_ready()
            && lock(&hukum.mic_problem).is_empty(),
    }
}

#[tauri::command]
pub fn run(app: AppHandle, hukum: State<Hukum>, text: String) -> Reply<()> {
    if text.trim().is_empty() {
        return Err("Type what you want, such as: open notepad".into());
    }
    hukum.mouth.stop();
    hukum.start(Job::Run {
        text,
        target: stage::target(),
        by_voice: false,
    })?;
    crate::phase(&app, "working", "");
    Ok(())
}

#[tauri::command]
pub fn pick(app: AppHandle, hukum: State<Hukum>, number: usize) -> Reply<()> {
    hukum.start(Job::Pick {
        number,
        by_voice: false,
    })?;
    crate::phase(&app, "working", "");
    Ok(())
}

#[tauri::command]
pub fn stop(hukum: State<Hukum>) {
    stop::stop_now();
    hukum.mouth.stop();
}

/// The user cleared the conversation.
#[tauri::command]
pub fn forget(hukum: State<Hukum>) -> Reply<()> {
    hukum.start(Job::Forget)
}

/// Is there glass, or should the page be darker?
#[tauri::command]
pub fn has_glass() -> bool {
    glass::is_wanted()
}

#[tauri::command]
pub fn quit(app: AppHandle) {
    stop::stop_now();
    app.exit(0);
}

/// Returns the consent text if the user has to read it first.
#[tauri::command]
pub fn set_private(app: AppHandle, hukum: State<Hukum>, on: bool) -> Reply<Option<&'static str>> {
    if !on && !lock(&hukum.choices).cloud_consent {
        return Ok(Some(CONSENT));
    }
    hukum.change(|c| c.private_mode = on).map_err(said)?;
    private_changed(&app, &hukum);
    Ok(None)
}

#[tauri::command]
pub fn give_consent(app: AppHandle, hukum: State<Hukum>) -> Reply<()> {
    hukum
        .change(|c| {
            c.cloud_consent = true;
            c.private_mode = false;
        })
        .map_err(said)?;
    private_changed(&app, &hukum);
    Ok(())
}

pub fn private_changed(app: &AppHandle, hukum: &Hukum) {
    let _ = hukum.private_item.set_checked(hukum.gate.private_mode());
    stage::tell(app, "changed", ());
    let _ = app.emit_to("settings", "changed", ());
}

// ----- Approval -----

#[tauri::command]
pub fn question(hukum: State<Hukum>) -> Option<prompt::Shown> {
    hukum.waiting.shown()
}

#[tauri::command]
pub fn answer(hukum: State<Hukum>, id: u64, yes: bool) {
    hukum.waiting.answer(id, yes);
}

#[tauri::command]
pub fn answer_text(hukum: State<Hukum>, id: u64, text: String) {
    hukum.waiting.answer_text(id, text);
}

// ----- Settings and history -----

#[derive(Serialize)]
pub struct Settings {
    hotkey: String,
    private: bool,
    wake: bool,
    speak: bool,
    has_key: bool,
    mic_problem: String,
    note: String,
}

#[tauri::command]
pub fn settings(hukum: State<Hukum>) -> Settings {
    let choices = lock(&hukum.choices).clone();
    Settings {
        hotkey: choices.hotkey,
        private: hukum.gate.private_mode(),
        wake: choices.wake,
        speak: choices.speak,
        has_key: matches!(keys::load(), Ok(Some(_))),
        mic_problem: lock(&hukum.mic_problem).clone(),
        note: std::mem::take(&mut *lock(&hukum.note)),
    }
}

#[derive(Serialize)]
pub struct LocalStatus {
    text: String,
    ready: bool,
    memory: u64,
    on_graphics_card: bool,
    restarts: u32,
}

#[tauri::command]
pub fn local_status(hukum: State<Hukum>) -> LocalStatus {
    let status = hukum.engine.status();
    LocalStatus {
        text: said(Error::failed(engine::explain(&status.state))),
        ready: status.state == engine::State::Ready,
        memory: status.memory,
        on_graphics_card: status.on_graphics_card,
        restarts: status.restarts,
    }
}

/// A single letter as hotkey would take that letter from every app.
pub fn check_hotkey(text: &str) -> Reply<Shortcut> {
    let shortcut =
        Shortcut::from_str(text).map_err(|_| "That is not a key combination.".to_string())?;
    if !shortcut
        .mods
        .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER)
    {
        return Err("Use Ctrl or Alt together with another key.".into());
    }
    Ok(shortcut)
}

#[tauri::command]
pub fn set_hotkey(app: AppHandle, hukum: State<Hukum>, hotkey: String) -> Reply<()> {
    let new = check_hotkey(&hotkey)?;
    let old = Shortcut::from_str(&lock(&hukum.choices).hotkey).ok();
    if old == Some(new) && app.global_shortcut().is_registered(new) {
        return Ok(());
    }
    app.global_shortcut()
        .register(new)
        .map_err(|_| "Another app already uses this. Choose a different one.".to_string())?;
    if let Err(error) = hukum.change(|c| c.hotkey = hotkey) {
        let _ = app.global_shortcut().unregister(new);
        return Err(said(error));
    }
    if let Some(old) = old.filter(|old| *old != new) {
        let _ = app.global_shortcut().unregister(old);
    }
    Ok(())
}

#[tauri::command]
pub fn save_key(key: String) -> Reply<()> {
    Key::new(&key)
        .and_then(|key| keys::save(&key))
        .map_err(said)
}

#[tauri::command(async)]
pub fn test_key(hukum: State<Hukum>) -> Reply<()> {
    let (tx, rx) = mpsc::channel();
    hukum.start(Job::TestKey(tx))?;
    rx.recv()
        .unwrap_or_else(|_| Err(Error::failed("the test did not finish. Try again.")))
        .map_err(said)
}

#[tauri::command]
pub fn delete_key() -> Reply<()> {
    keys::delete().map(drop).map_err(said)
}

fn open_history() -> Result<History> {
    let path = History::default_path()
        .ok_or_else(|| Error::failed("Windows did not say where the history is."))?;
    History::open(&path)
}

#[tauri::command]
pub fn history() -> Reply<Vec<Row>> {
    open_history().and_then(|h| h.list()).map_err(said)
}

#[tauri::command]
pub fn history_delete(id: i64) -> Reply<()> {
    open_history().and_then(|h| h.delete(id)).map_err(said)
}

#[tauri::command]
pub fn history_clear() -> Reply<()> {
    open_history().and_then(|h| h.delete_all()).map_err(said)
}
