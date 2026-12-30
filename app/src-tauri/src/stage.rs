//! Where Hukum's own windows are, and which window of the user it works in.
//! The three floating windows never change their size. Their pages say which
//! part of them exists.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, Ordering::SeqCst};

use hukum_core::types::{Bounds, WindowId, plain};
use hukum_core::window::{self, Shape};
use hukum_core::{safety, voice};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewWindow, WebviewWindowBuilder};

use crate::{Hukum, glass, lock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    /// The name at the top and the bar at the bottom.
    Full,
    /// Only the small round sign at the top.
    Small,
    /// Nothing. Hukum is in the tray and still hears its name.
    Hidden,
}

const FLOATING: [&str; 3] = ["head", "bar", "ask"];
/// Space around the page for its soft light.
const LIGHT: f64 = 10.0;
/// From the bottom of the screen to the bottom of the bar window.
const BELOW: f64 = 2.0;

static APP: OnceLock<AppHandle> = OnceLock::new();
/// The last window of the user that Hukum may work in.
static LAST: AtomicIsize = AtomicIsize::new(0);

pub fn id_of(page: &WebviewWindow) -> Option<WindowId> {
    page.hwnd().ok().map(|handle| handle.0 as WindowId)
}

fn may_be_target(id: WindowId) -> bool {
    !window::is_ours(id)
        && window::is_open(id)
        && !window::is_minimized(id)
        && !window::title(id).is_empty()
        && window::describe(id).is_ok_and(|w| !safety::is_launcher(&w))
}

pub fn start(app: &AppHandle) {
    if APP.set(app.clone()).is_ok() {
        window::watch_front(|id| {
            if may_be_target(id) {
                LAST.store(id, SeqCst);
            }
            if let Some(app) = APP.get() {
                tell_target(app);
            }
        });
    }
}

/// The window the user worked in last, even if Hukum has the keyboard now.
pub fn target() -> Option<WindowId> {
    window::foreground()
        .into_iter()
        .chain(Some(LAST.load(SeqCst)))
        .find(|&id| may_be_target(id))
        .or_else(|| window::list().into_iter().find(|&id| may_be_target(id)))
}

#[derive(Clone, Serialize)]
pub struct Target {
    name: String,
    title: String,
    /// Hukum can work there.
    ok: bool,
}

pub fn shown_target() -> Option<Target> {
    let id = target()?;
    let title = plain(&window::title(id));
    let info = window::describe(id).ok()?;
    Some(Target {
        name: window::app_name(&title).to_string(),
        ok: safety::check_window(&info).is_ok(),
        title,
    })
}

fn tell_target(app: &AppHandle) {
    if is_shown(app, "bar") {
        let _ = app.emit_to("bar", "target", shown_target());
    }
}

/// For the two windows that show what Hukum does.
pub fn tell<T: Serialize + Clone>(app: &AppHandle, event: &str, what: T) {
    for page in ["head", "bar"] {
        let _ = app.emit_to(page, event, what.clone());
    }
}

pub fn is_shown(app: &AppHandle, label: &str) -> bool {
    app.get_webview_window(label)
        .and_then(|page| id_of(&page))
        .is_some_and(window::is_visible)
}

/// Put the floating windows on the screen the user works on.
pub fn place(app: &AppHandle) {
    let middle = target().map(|id| window::bounds(id).center());
    for label in FLOATING {
        let Some(page) = app.get_webview_window(label) else {
            continue;
        };
        let screen = middle
            .and_then(|(x, y)| page.monitor_from_point(x.into(), y.into()).ok()?)
            .or_else(|| page.primary_monitor().ok()?);
        let (Some(screen), Ok(size)) = (screen, page.outer_size()) else {
            continue;
        };
        // The size is right only after it was on that screen.
        let now = page.scale_factor().unwrap_or(1.0);
        let scale = screen.scale_factor();
        let (width, height) = (
            f64::from(size.width) / now * scale,
            f64::from(size.height) / now * scale,
        );
        let area = screen.work_area();
        let bottom = f64::from(area.position.y) + f64::from(area.size.height);
        let x = f64::from(area.position.x) + (f64::from(area.size.width) - width) / 2.0;
        let y = match label {
            "head" => f64::from(area.position.y),
            _ => bottom - height - BELOW * scale,
        };
        let _ = page.set_position(PhysicalPosition::new(x as i32, y as i32));
    }
}

/// Show or hide without taking the keyboard from the user's window.
pub fn show(app: &AppHandle, label: &str, on: bool) {
    let Some(id) = app.get_webview_window(label).and_then(|page| id_of(&page)) else {
        return;
    };
    if on {
        window::show_quietly(id);
        if label == "bar" {
            tell_target(app);
        }
    } else {
        window::hide(id);
    }
}

pub fn set(app: &AppHandle, stage: Stage) {
    let hukum = app.state::<Hukum>();
    *lock(&hukum.stage) = stage;
    if stage == Stage::Full {
        place(app);
    }
    show(app, "head", stage != Stage::Hidden);
    show(app, "bar", stage == Stage::Full);
    tell(app, "stage", stage);
}

/// The user called: show the bar, ready for typing.
pub fn open(app: &AppHandle) {
    set(app, Stage::Full);
    if let Some(bar) = app.get_webview_window("bar") {
        bring_front(&bar);
        let _ = bar.emit_to("bar", "opened", ());
    }
}

/// Hukum heard its name: show the bar, but leave the keyboard alone.
pub fn appear(app: &AppHandle) {
    if !is_shown(app, "bar") {
        place(app);
        show(app, "bar", true);
    }
}

/// The bar only came for one spoken request. Is it not needed any more?
pub fn retire(app: &AppHandle) {
    if *lock(&app.state::<Hukum>().stage) != Stage::Full {
        show(app, "bar", false);
    }
}

pub fn bring_front(page: &WebviewWindow) {
    if let Some(id) = id_of(page) {
        window::show_quietly(id);
        let _ = window::activate(id);
    }
    let _ = page.set_focus();
}

/// Settings and Setup are normal windows, made only when needed.
pub fn open_page(app: &AppHandle, label: &'static str) {
    let app = app.clone();
    // Making a window from inside a page's request would hang.
    std::thread::spawn(move || {
        if let Some(page) = app.get_webview_window(label) {
            let _ = page.unminimize();
            let _ = page.show();
            let _ = page.set_focus();
            let _ = page.emit_to(label, "opened", ());
            return;
        }
        let config = app.config().app.windows.iter().find(|w| w.label == label);
        if let Some(config) = config
            && let Ok(builder) = WebviewWindowBuilder::from_config(&app, config)
            && let Ok(page) = builder.build()
        {
            let _ = page.show();
            let _ = page.set_focus();
        }
    });
}

// ----- What the pages ask for -----

#[derive(Deserialize)]
pub struct Part {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    corner: f64,
}

/// Runs on the main thread, as all commands that are not async.
#[tauri::command]
pub fn shape(page: WebviewWindow, parts: Vec<Part>) {
    let Some(id) = id_of(&page) else { return };
    let scale = page.scale_factor().unwrap_or(1.0);
    let make = |part: &Part, more: f64| Shape {
        place: Bounds {
            left: ((part.x - more) * scale).round() as i32,
            top: ((part.y - more) * scale).round() as i32,
            right: ((part.x + part.width + more) * scale).round() as i32,
            bottom: ((part.y + part.height + more) * scale).round() as i32,
        },
        corner: ((part.corner + more) * scale).round() as i32,
    };
    let inside: Vec<Shape> = parts.iter().map(|part| make(part, 0.0)).collect();
    let outside: Vec<Shape> = parts.iter().map(|part| make(part, LIGHT)).collect();
    window::never_paint_frame(id);
    glass::set(id, &inside);
    window::set_shapes(id, &outside);
}

#[tauri::command]
pub fn set_stage(app: AppHandle, stage: Stage) {
    set(&app, stage);
}

/// From the page of the bar, when nothing is left to read.
#[tauri::command]
pub fn bar_done(app: AppHandle) {
    retire(&app);
}

/// Show the whole conversation, or only the last answer.
#[tauri::command]
pub fn expand(app: AppHandle) {
    set(&app, Stage::Full);
    let _ = app.emit_to("bar", "expand", ());
}

#[tauri::command]
pub fn open_settings(app: AppHandle, consent: Option<bool>) {
    let note = if consent == Some(true) { "consent" } else { "" };
    crate::show_settings(&app, note);
}

#[tauri::command]
pub fn open_setup(app: AppHandle) {
    open_page(&app, "setup");
}

#[derive(Serialize)]
pub struct Overview {
    private: bool,
    wake: bool,
    /// Empty if the microphone works or is not used.
    mic_problem: String,
    mic_denied: bool,
    local: &'static str,
    has_speech: bool,
    hotkey: String,
    stage: Stage,
}

/// For the menu at the top.
#[tauri::command]
pub fn overview(hukum: tauri::State<Hukum>) -> Overview {
    use hukum_core::engine::State;
    let choices = lock(&hukum.choices).clone();
    Overview {
        private: hukum.gate.private_mode(),
        wake: choices.wake,
        mic_problem: lock(&hukum.mic_problem).clone(),
        mic_denied: !voice::mic::is_allowed(),
        local: match hukum.engine.status().state {
            State::Off => "off",
            State::Missing => "missing",
            State::Starting => "starting",
            State::Ready => "ready",
            State::LowMemory => "memory",
            State::Damaged => "damaged",
            State::Failed(_) => "failed",
        },
        has_speech: hukum_core::models::SPEECH.is_ready(),
        hotkey: choices.hotkey,
        stage: *lock(&hukum.stage),
    }
}
