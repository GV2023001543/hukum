//! What the windows can ask for. Each window may only use its own commands,
//! see the folder `capabilities`.

use std::str::FromStr;
use std::sync::atomic::Ordering::SeqCst;

use hukum_core::brain::services::{Id, consent};
use hukum_core::history::{History, Row};
use hukum_core::types::{Error, Result};
use hukum_core::{engine, keys, stop};
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Modifiers, Shortcut};

use crate::parts;
use crate::prompt;
use crate::worker::Job;
use crate::{Hukum, Reply, glass, lock, said, stage};

// ----- Command bar -----

#[derive(Serialize)]
pub struct BarState {
    busy: bool,
    /// Saying "Hukum" works.
    hears: bool,
    /// Empty if the microphone works or is not used.
    mic_problem: String,
    mic_denied: bool,
}

#[tauri::command]
pub fn bar_state(hukum: State<Hukum>) -> BarState {
    let mic_problem = lock(&hukum.mic_problem).clone();
    BarState {
        busy: hukum.worker.busy.load(SeqCst),
        hears: lock(&hukum.choices).wake && mic_problem.is_empty(),
        mic_denied: !hukum_core::voice::mic::is_allowed(),
        mic_problem,
    }
}

/// Once, after the installation: what Hukum does now, and the only thing that
/// the user can do. `None` if it was there, or if there is a key already.
#[tauri::command(async)]
pub fn first_note(hukum: State<Hukum>) -> Option<String> {
    let choices = lock(&hukum.choices).clone();
    let has_key = || matches!(keys::load(Id::Holo), Ok(Some(_)));
    (!choices.setup_seen && !has_key()).then(|| hukum.downloads.about(choices.get_models))
}

#[tauri::command(async)]
pub fn first_note_done(hukum: State<Hukum>) -> Reply<()> {
    hukum
        .change(|choices| choices.setup_seen = true)
        .map_err(said)
}

/// Settings, at the place for the keys of H Company.
#[tauri::command]
pub fn open_keys(app: AppHandle) {
    crate::show_settings(&app, "keys");
}

#[tauri::command]
pub fn run(app: AppHandle, hukum: State<Hukum>, text: String, heard: Option<String>) -> Reply<()> {
    if text.trim().is_empty() {
        return Err("Type what you want, such as: open notepad".into());
    }
    hukum.mouth.stop();
    stage::watch(&app);
    hukum.start(Job::Run {
        text,
        target: stage::target(),
        by_voice: false,
        heard,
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

/// Is there glass, or should the page be darker?
#[tauri::command]
pub fn has_glass() -> bool {
    glass::is_wanted()
}

pub fn quit(app: AppHandle) {
    stop::stop_now();
    app.exit(0);
}

/// What the user has to read and agree to first.
#[derive(Serialize)]
pub struct Consent {
    id: Id,
    text: String,
}

/// Turning it off needs consent for the service that the user chose.
#[tauri::command]
pub fn set_private(app: AppHandle, hukum: State<Hukum>, on: bool) -> Reply<Option<Consent>> {
    let all = lock(&hukum.choices).services.clone();
    let missing = all
        .first
        .filter(|&id| !on && !all.is_local(id) && !all.agreed(id));
    if let Some(id) = missing {
        let text = consent(id, all.base(id));
        return Ok(Some(Consent { id, text }));
    }
    hukum.change(|c| c.private_mode = on).map_err(said)?;
    private_changed(&app, &hukum);
    Ok(None)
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

/// `always`: and never ask again.
#[tauri::command]
pub fn answer(app: AppHandle, hukum: State<Hukum>, id: u64, yes: bool, always: bool) {
    if yes && always {
        // If it cannot be saved, this one answer still counts.
        let _ = set_never_ask(app, hukum.clone(), true);
    }
    hukum.waiting.answer(id, yes);
}

/// Only the user turns this on, in Settings or with the button in a question.
#[tauri::command]
pub fn set_never_ask(app: AppHandle, hukum: State<Hukum>, on: bool) -> Reply<()> {
    hukum
        .change(|choices| choices.never_ask = on)
        .map_err(said)?;
    let _ = app.emit_to("settings", "changed", ());
    Ok(())
}

/// May Hukum take pictures of the screen when it needs them?
#[tauri::command]
pub fn set_look(hukum: State<Hukum>, on: bool) -> Reply<()> {
    hukum.change(|choices| choices.look = on).map_err(said)
}

/// Does the AI service work first, or the AI on this PC?
#[tauri::command]
pub fn set_cloud_first(hukum: State<Hukum>, on: bool) -> Reply<()> {
    hukum
        .change(|choices| choices.cloud_first = on)
        .map_err(said)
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
    never_ask: bool,
    look: bool,
    wake: bool,
    speak: bool,
    mic_problem: String,
    note: String,
}

#[tauri::command]
pub fn settings(hukum: State<Hukum>) -> Settings {
    let choices = lock(&hukum.choices).clone();
    Settings {
        hotkey: choices.hotkey,
        private: hukum.gate.private_mode(),
        never_ask: choices.never_ask,
        look: choices.look,
        wake: choices.wake,
        speak: choices.speak,
        mic_problem: lock(&hukum.mic_problem).clone(),
        note: std::mem::take(&mut *lock(&hukum.note)),
    }
}

#[derive(Serialize)]
pub struct LocalStatus {
    text: String,
    ready: bool,
    /// Which model works.
    title: &'static str,
    /// It can look at the screen.
    sees: bool,
    memory: u64,
    on_graphics_card: bool,
    restarts: u32,
    /// It stopped, and does not go on without help.
    problem: bool,
    /// The model that looks at the screen, if it has one of its own.
    sight: Option<Sight>,
}

#[derive(Serialize)]
pub struct Sight {
    text: String,
    ready: bool,
    title: &'static str,
    memory: u64,
    on_graphics_card: bool,
    restarts: u32,
}

fn sight_of(status: &engine::Status) -> Option<Sight> {
    (status.state != engine::State::Missing).then(|| Sight {
        text: said(Error::failed(engine::explain(&status.state))),
        ready: status.state == engine::State::Ready,
        title: status.title,
        memory: status.memory,
        on_graphics_card: status.on_graphics_card,
        restarts: status.restarts,
    })
}

/// "Start it again" in Settings.
#[tauri::command]
pub fn local_retry(hukum: State<Hukum>) {
    hukum.try_again();
}

#[tauri::command]
pub fn local_parts(hukum: State<Hukum>) -> Vec<parts::Row> {
    hukum.parts.rows()
}

/// "Test it now" in Settings.
#[tauri::command]
pub fn test_parts(hukum: State<Hukum>) {
    hukum.parts.test_again();
}

#[tauri::command]
pub fn local_status(hukum: State<Hukum>) -> LocalStatus {
    let status = hukum.engine.status();
    let sight = hukum.sight.status();
    LocalStatus {
        text: said(Error::failed(engine::explain(&status.state))),
        ready: status.state == engine::State::Ready,
        title: status.title,
        sees: status.sees,
        memory: status.memory,
        on_graphics_card: status.on_graphics_card,
        restarts: status.restarts,
        problem: matches!(
            status.state,
            engine::State::Failed(_) | engine::State::LowMemory | engine::State::Damaged
        ),
        sight: sight_of(&sight),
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
