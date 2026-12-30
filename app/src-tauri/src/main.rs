//! Hukum desktop app: hotkey, windows and tray. All decisions about what is
//! safe are made in hukum-core.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod prompt;
mod voice;
mod worker;

use std::str::FromStr;
use std::sync::atomic::Ordering::SeqCst;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::Duration;

use hukum_core::brain::Brain;
use hukum_core::brain::qwen::Qwen;
use hukum_core::history::{History, Row};
use hukum_core::keys::{self, Key};
use hukum_core::privacy::{CONSENT, Choices, Gate};
use hukum_core::types::{Error, Result, WindowId, plain};
use hukum_core::{log, safety, stop, window};
use serde::Serialize;
use tauri::menu::{CheckMenuItem, Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, DeviceEventFilter, Emitter, LogicalSize, Manager, PhysicalPosition, State,
    WebviewWindow, WebviewWindowBuilder, WindowEvent, Wry,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

use prompt::{Shown, Waiting};
use voice::Voice;
use worker::{Job, Worker};

/// Errors go to the interface as plain sentences.
type Reply<T> = std::result::Result<T, String>;

struct Hukum {
    gate: Arc<Gate>,
    choices: Mutex<Choices>,
    target: Mutex<Option<WindowId>>,
    waiting: Arc<Waiting>,
    /// Something Settings has to tell the user when it opens.
    note: Mutex<String>,
    voice: Voice,
    worker: Worker,
    private_item: CheckMenuItem<Wry>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// The reason as a sentence.
fn said(error: Error) -> String {
    match error {
        Error::Failed(why) | Error::Refused(why) | Error::Paused(why) => {
            let mut letters = why.chars();
            letters.next().map_or(String::new(), |first| {
                first.to_uppercase().chain(letters).collect()
            })
        }
        other => other.to_string(),
    }
}

impl Hukum {
    fn change(&self, change: impl FnOnce(&mut Choices)) -> Result<()> {
        let path = Choices::default_path()
            .ok_or_else(|| Error::failed("Windows did not say where to save settings."))?;
        let mut choices = lock(&self.choices);
        let mut new = choices.clone();
        change(&mut new);
        // Turning Private Mode on must work even if the disk is full.
        if new.private_mode {
            self.gate.set_private_mode(true);
        }
        new.save(&path)?;
        self.gate.set_cloud_consent(new.cloud_consent);
        self.gate.set_private_mode(new.private_mode);
        *choices = new;
        Ok(())
    }

    fn start(&self, job: Job) -> Reply<()> {
        if self.worker.busy.swap(true, SeqCst) {
            return Err("Hukum is still working. Press Esc to stop it first.".into());
        }
        self.worker.jobs.send(job).map_err(|_| {
            self.worker.busy.store(false, SeqCst);
            "Hukum stopped working. Close it from the tray and start it again.".into()
        })
    }
}

// ----- Command bar -----

#[derive(Serialize)]
struct BarState {
    target: String,
    private: bool,
    busy: bool,
}

#[tauri::command]
fn bar_state(hukum: State<Hukum>) -> BarState {
    let target = *lock(&hukum.target);
    BarState {
        target: target
            .map(window::title)
            .map(|t| plain(&t))
            .unwrap_or_default(),
        private: hukum.gate.private_mode(),
        busy: hukum.worker.busy.load(SeqCst),
    }
}

#[tauri::command]
fn run(app: AppHandle, hukum: State<Hukum>, text: String) -> Reply<()> {
    if text.trim().is_empty() {
        return Err("Type what you want, such as: open notepad".into());
    }
    let target = lock(&hukum.target).filter(|&id| window::is_open(id));
    hukum.start(Job::Run { text, target })?;
    place_bar(&app, Place::Working);
    Ok(())
}

#[tauri::command]
fn pick(app: AppHandle, hukum: State<Hukum>, number: usize) -> Reply<()> {
    hukum.start(Job::Pick(number))?;
    place_bar(&app, Place::Working);
    Ok(())
}

#[tauri::command]
fn stop() {
    stop::stop_now();
}

#[tauri::command]
fn hide_bar(app: AppHandle, hukum: State<Hukum>) {
    // Never keep listening when the user cannot see it.
    hukum.voice.finish();
    if !hukum.worker.busy.load(SeqCst)
        && let Some(bar) = app.get_webview_window("bar")
    {
        let _ = bar.hide();
    }
}

#[tauri::command]
fn open_settings(app: AppHandle) {
    show_settings(&app, "");
}

/// Returns the consent text if the user has to read it first.
#[tauri::command]
fn set_private(app: AppHandle, hukum: State<Hukum>, on: bool) -> Reply<Option<&'static str>> {
    if !on && !lock(&hukum.choices).cloud_consent {
        return Ok(Some(CONSENT));
    }
    hukum.change(|c| c.private_mode = on).map_err(said)?;
    private_changed(&app, &hukum);
    Ok(None)
}

#[tauri::command]
fn give_consent(app: AppHandle, hukum: State<Hukum>) -> Reply<()> {
    hukum
        .change(|c| {
            c.cloud_consent = true;
            c.private_mode = false;
        })
        .map_err(said)?;
    private_changed(&app, &hukum);
    Ok(())
}

fn private_changed(app: &AppHandle, hukum: &Hukum) {
    let private = hukum.gate.private_mode();
    let _ = hukum.private_item.set_checked(private);
    let _ = app.emit_to("bar", "private", private);
    let _ = app.emit_to("settings", "private", private);
}

// ----- Approval -----

#[tauri::command]
fn question(hukum: State<Hukum>) -> Option<Shown> {
    hukum.waiting.shown()
}

#[tauri::command]
fn answer(hukum: State<Hukum>, id: u64, yes: bool) {
    hukum.waiting.answer(id, yes);
}

#[tauri::command]
fn answer_text(hukum: State<Hukum>, id: u64, text: String) {
    hukum.waiting.answer_text(id, text);
}

// ----- Settings and history -----

#[derive(Serialize)]
struct Settings {
    hotkey: String,
    private: bool,
    has_key: bool,
    note: String,
}

#[tauri::command]
fn settings(hukum: State<Hukum>) -> Settings {
    Settings {
        hotkey: lock(&hukum.choices).hotkey.clone(),
        private: hukum.gate.private_mode(),
        has_key: matches!(keys::load(), Ok(Some(_))),
        note: std::mem::take(&mut *lock(&hukum.note)),
    }
}

/// A single letter as hotkey would take that letter from every app.
fn check_hotkey(text: &str) -> Reply<Shortcut> {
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
fn set_hotkey(app: AppHandle, hukum: State<Hukum>, hotkey: String) -> Reply<()> {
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
fn save_key(key: String) -> Reply<()> {
    Key::new(&key)
        .and_then(|key| keys::save(&key))
        .map_err(said)
}

#[tauri::command(async)]
fn test_key(hukum: State<Hukum>) -> Reply<()> {
    let (tx, rx) = mpsc::channel();
    hukum.start(Job::TestKey(tx))?;
    rx.recv()
        .unwrap_or_else(|_| Err(Error::failed("the test did not finish. Try again.")))
        .map_err(said)
}

#[tauri::command]
fn delete_key() -> Reply<()> {
    keys::delete().map(drop).map_err(said)
}

#[tauri::command(async)]
fn local_status(hukum: State<Hukum>) -> Reply<()> {
    let gate = Arc::clone(&hukum.gate);
    // Tauri runs this inside its own async runtime, where the core may not
    // wait for the network. A plain thread may.
    std::thread::spawn(move || Qwen::new(gate)?.ready())
        .join()
        .unwrap_or_else(|_| Err(Error::failed("the check did not finish. Try again.")))
        .map_err(said)
}

fn open_history() -> Result<History> {
    let path = History::default_path()
        .ok_or_else(|| Error::failed("Windows did not say where the history is."))?;
    History::open(&path)
}

#[tauri::command]
fn history() -> Reply<Vec<Row>> {
    open_history().and_then(|h| h.list()).map_err(said)
}

#[tauri::command]
fn history_delete(id: i64) -> Reply<()> {
    open_history().and_then(|h| h.delete(id)).map_err(said)
}

#[tauri::command]
fn history_clear() -> Reply<()> {
    open_history().and_then(|h| h.delete_all()).map_err(said)
}

// ----- Windows -----

enum Place {
    /// In the middle, ready for typing.
    Asking,
    /// With a list of choices below.
    List,
    /// Small and out of the way while the task uses other windows.
    Working,
    /// Still out of the way, with room for the whole message.
    Result,
}

fn place_bar(app: &AppHandle, place: Place) {
    let Some(bar) = app.get_webview_window("bar") else {
        return;
    };
    let (width, height) = match place {
        Place::Asking => (640.0, 124.0),
        Place::List => (640.0, 460.0),
        Place::Working => (380.0, 124.0),
        Place::Result => (640.0, 176.0),
    };
    let _ = bar.set_size(LogicalSize::new(width, height));
    let Ok(Some(monitor)) = bar.current_monitor().or_else(|_| bar.primary_monitor()) else {
        return;
    };
    let area = monitor.work_area();
    let scale = monitor.scale_factor();
    let (width, height) = ((width * scale) as i32, (height * scale) as i32);
    let (left, top) = (area.position.x, area.position.y);
    let (full_width, full_height) = (area.size.width as i32, area.size.height as i32);
    let gap = (16.0 * scale) as i32;
    let (x, y) = match place {
        Place::Asking | Place::List => (left + (full_width - width) / 2, top + full_height / 5),
        Place::Working | Place::Result => (
            left + full_width - width - gap,
            top + full_height - height - gap,
        ),
    };
    let _ = bar.set_position(PhysicalPosition::new(x, y));
}

/// Called by the worker at the end of a task.
fn finished(app: &AppHandle, has_list: bool) {
    if !has_list {
        return place_bar(app, Place::Result);
    }
    place_bar(app, Place::List);
    if let Some(bar) = app.get_webview_window("bar") {
        bring_front(&bar);
    }
}

fn bring_front(webview: &WebviewWindow) {
    let _ = webview.show();
    let _ = webview.unminimize();
    if let Ok(handle) = webview.hwnd() {
        let _ = window::activate(handle.0 as WindowId);
    }
    let _ = webview.set_focus();
}

fn may_be_target(id: WindowId) -> bool {
    !window::is_ours(id)
        && !window::is_minimized(id)
        && !window::title(id).is_empty()
        && window::describe(id).is_ok_and(|w| !safety::is_launcher(&w))
}

/// Remember the user's window before the bar takes the keyboard.
fn open_bar(app: &AppHandle, from_tray: bool) {
    let hukum = app.state::<Hukum>();
    let Some(bar) = app.get_webview_window("bar") else {
        return;
    };
    if hukum.worker.busy.load(SeqCst) {
        let _ = bar.show();
        return;
    }
    let front = window::foreground();
    if !front.is_some_and(window::is_ours) {
        *lock(&hukum.target) = if from_tray {
            // The taskbar has the keyboard now. Take the window behind it.
            window::list().into_iter().find(|&id| may_be_target(id))
        } else {
            front.filter(|&id| may_be_target(id))
        };
    }
    place_bar(app, Place::Asking);
    let _ = bar.emit_to("bar", "opened", ());
    bring_front(&bar);
}

fn show_settings(app: &AppHandle, note: &str) {
    if let Some(settings) = app.get_webview_window("settings") {
        *lock(&app.state::<Hukum>().note) = note.into();
        bring_front(&settings);
        let _ = settings.emit_to("settings", "opened", ());
    }
}

fn build_tray(app: &AppHandle, private: &CheckMenuItem<Wry>) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, private, &settings, &quit])?;
    let mut tray = TrayIconBuilder::with_id("hukum")
        .tooltip("Hukum")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => open_bar(app, true),
            "settings" => show_settings(app, ""),
            "private" => {
                let hukum = app.state::<Hukum>();
                let on = !hukum.gate.private_mode();
                match set_private(app.clone(), app.state(), on) {
                    Ok(None) => {}
                    Ok(Some(_)) => {
                        private_changed(app, &hukum);
                        show_settings(app, "consent");
                    }
                    Err(why) => {
                        private_changed(app, &hukum);
                        show_settings(app, &why);
                    }
                }
            }
            "quit" => {
                stop::stop_now();
                if let Ok(qwen) = Qwen::new(Arc::clone(&app.state::<Hukum>().gate)) {
                    let _ = qwen.ready().and_then(|()| qwen.unload());
                }
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                open_bar(tray.app_handle(), true);
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn set_up(app: &AppHandle) -> tauri::Result<()> {
    let choices = Choices::default_path()
        .map(|path| Choices::load(&path))
        .unwrap_or_default();
    let gate = Arc::new(choices.gate());
    let waiting = Arc::new(Waiting::default());
    let private_item = CheckMenuItem::with_id(
        app,
        "private",
        "Private Mode",
        true,
        choices.private_mode,
        None::<&str>,
    )?;
    build_tray(app, &private_item)?;
    let hotkey = choices.hotkey.clone();
    app.manage(Hukum {
        worker: worker::start(app.clone(), Arc::clone(&gate), Arc::clone(&waiting)),
        gate: Arc::clone(&gate),
        choices: Mutex::new(choices),
        target: Mutex::new(None),
        waiting,
        note: Mutex::default(),
        voice: Voice::default(),
        private_item,
    });
    // Only now: a page asks for its state as soon as it loads.
    for config in &app.config().app.windows {
        // Just after an update or a restart, WebView2 can still be busy closing.
        let mut tries = 20;
        while let Err(error) = WebviewWindowBuilder::from_config(app, config)?.build() {
            tries -= 1;
            if tries == 0 {
                return Err(error);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    // Load the local model early, so the first command is fast.
    std::thread::spawn(move || {
        if let Ok(qwen) = Qwen::new(gate) {
            let _ = qwen.warm_up();
        }
    });

    let registered =
        check_hotkey(&hotkey).is_ok_and(|key| app.global_shortcut().register(key).is_ok());
    if !registered {
        show_settings(
            app,
            &format!("Another app already uses {hotkey}. Choose a different hotkey below."),
        );
    }
    Ok(())
}

fn main() {
    log::start();
    let hotkeys = tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, _, event| {
            if event.state() == ShortcutState::Pressed {
                open_bar(app, false);
            }
        })
        .build();
    let result = tauri::Builder::default()
        // Otherwise Windows skips our Esc hook while a Hukum window has the
        // keyboard, because the window library reads raw keyboard input.
        .device_event_filter(DeviceEventFilter::Always)
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            open_bar(app, true);
        }))
        .plugin(hotkeys)
        .invoke_handler(tauri::generate_handler![
            bar_state,
            run,
            pick,
            stop,
            hide_bar,
            open_settings,
            set_private,
            give_consent,
            question,
            answer,
            answer_text,
            settings,
            set_hotkey,
            save_key,
            test_key,
            delete_key,
            local_status,
            history,
            history_delete,
            history_clear,
            voice::voice_ready,
            voice::voice_download,
            voice::voice_delete,
            voice::voice_finish,
            voice::listen,
        ])
        .setup(|app| Ok(set_up(app.handle())?))
        .on_window_event(|window, event| {
            // Closing a window only hides it. Quit is in the tray.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                if window.label() == "ask" {
                    window.state::<Hukum>().waiting.dismiss();
                }
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!());
    if result.is_err() {
        std::process::exit(1);
    }
}
