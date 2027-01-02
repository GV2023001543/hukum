//! Where Hukum's own windows are, and which window of the user it works in.
//! The two floating windows never change their size. Their pages say which
//! part of them exists.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering::SeqCst};

use hukum_core::safety;
use hukum_core::types::{Bounds, WindowId};
use hukum_core::window::{self, Shape};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewWindow, WebviewWindowBuilder};

use crate::{Hukum, glass};

/// From the top of the window of the drop to the end of the pill.
const PILL_ENDS: f64 = 111.0;

/// The last window of the user that Hukum may work in.
static LAST: AtomicIsize = AtomicIsize::new(0);
/// The user does not want to see the drop. It still comes when needed.
static HIDDEN: AtomicBool = AtomicBool::new(false);
/// The user pulled the drop to another place, so it stays there.
static PULLED: AtomicBool = AtomicBool::new(false);
/// How far the window was lifted, so that a long answer fits on the screen.
static LIFT: AtomicI32 = AtomicI32::new(0);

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

pub fn start() {
    window::watch_front(|id| {
        if may_be_target(id) {
            LAST.store(id, SeqCst);
        }
    });
}

/// The window the user worked in last, even if Hukum has the keyboard now.
pub fn target() -> Option<WindowId> {
    window::foreground()
        .into_iter()
        .chain(Some(LAST.load(SeqCst)))
        .find(|&id| may_be_target(id))
        .or_else(|| window::list().into_iter().find(|&id| may_be_target(id)))
}

/// For the page with the drop.
pub fn tell<T: Serialize + Clone>(app: &AppHandle, event: &str, what: T) {
    let _ = app.emit_to("bar", event, what);
}

pub fn is_shown(app: &AppHandle, label: &str) -> bool {
    app.get_webview_window(label)
        .and_then(|page| id_of(&page))
        .is_some_and(window::is_visible)
}

/// Put the drop at the top of the screen the user works on.
pub fn place(app: &AppHandle) {
    let Some(page) = app.get_webview_window("bar") else {
        return;
    };
    if PULLED.load(SeqCst) && page.current_monitor().is_ok_and(|screen| screen.is_some()) {
        return;
    }
    let middle = target().map(|id| window::bounds(id).center());
    let screen = middle
        .and_then(|(x, y)| page.monitor_from_point(x.into(), y.into()).ok()?)
        .or_else(|| page.primary_monitor().ok()?);
    let (Some(screen), Ok(size)) = (screen, page.outer_size()) else {
        return;
    };
    // The size is right only after it was on that screen.
    let now = page.scale_factor().unwrap_or(1.0);
    let width = f64::from(size.width) / now * screen.scale_factor();
    let area = screen.work_area();
    let x = f64::from(area.position.x) + (f64::from(area.size.width) - width) / 2.0;
    let _ = page.set_position(PhysicalPosition::new(x as i32, area.position.y));
    LIFT.store(0, SeqCst);
}

/// The question comes right below the pill.
pub fn place_question(app: &AppHandle) {
    let (Some(bar), Some(ask)) = (app.get_webview_window("bar"), app.get_webview_window("ask"))
    else {
        return;
    };
    let (Ok(from), Ok(size), Ok(Some(screen))) = (
        bar.outer_position(),
        bar.outer_size(),
        bar.current_monitor(),
    ) else {
        return;
    };
    let scale = screen.scale_factor();
    // Its own size follows only after it was on that screen.
    let now = ask.scale_factor().unwrap_or(1.0);
    let own = ask.outer_size().unwrap_or_default();
    let (width, height) = (
        f64::from(own.width) / now * scale,
        f64::from(own.height) / now * scale,
    );
    let area = screen.work_area();
    let lowest = f64::from(area.position.y) + f64::from(area.size.height) - height;
    let x = f64::from(from.x) + (f64::from(size.width) - width) / 2.0;
    let y = (f64::from(from.y) + PILL_ENDS * scale).min(lowest);
    let _ = ask.set_position(PhysicalPosition::new(x as i32, y as i32));
}

/// Show or hide without taking the keyboard from the user's window.
pub fn show(app: &AppHandle, label: &str, on: bool) {
    let Some(id) = app.get_webview_window(label).and_then(|page| id_of(&page)) else {
        return;
    };
    if on {
        window::show_quietly(id);
    } else {
        window::hide(id);
    }
}

/// The user called: follow what happens in the window they work in, so that
/// Hukum knows it when the request comes.
pub fn watch(app: &AppHandle) {
    if let Some(target) = target() {
        app.state::<Hukum>().eyes.open(target);
    }
}

/// Nobody needs Hukum now.
fn rest(app: &AppHandle) {
    let hukum = app.state::<Hukum>();
    if !hukum.worker.busy.load(SeqCst) {
        hukum.eyes.close();
    }
}

/// The user called: show the pill, ready for typing.
pub fn open(app: &AppHandle) {
    app.state::<Hukum>().engine.wake();
    watch(app);
    HIDDEN.store(false, SeqCst);
    place(app);
    if let Some(bar) = app.get_webview_window("bar") {
        bring_front(&bar);
        let _ = bar.emit_to("bar", "opened", ());
    }
}

/// Hukum heard its name: show it, but leave the keyboard alone.
pub fn appear(app: &AppHandle) {
    place(app);
    if !is_shown(app, "bar") {
        show(app, "bar", true);
    }
}

/// Nothing on the screen. Hukum is in the tray and still hears its name.
pub fn hide(app: &AppHandle) {
    HIDDEN.store(true, SeqCst);
    crate::frame::hide(app);
    rest(app);
    show(app, "bar", false);
}

pub fn bring_front(page: &WebviewWindow) {
    if let Some(id) = id_of(page) {
        window::show_quietly(id);
        let _ = window::activate(id);
    }
    let _ = page.set_focus();
}

/// Settings is a normal window, made only when needed.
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
    /// Windows blurs what is behind it.
    glass: bool,
    /// Space around it for its shine.
    light: f64,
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
    let panes = parts.iter().filter(|part| part.glass);
    let inside: Vec<Shape> = panes.map(|part| make(part, 0.0)).collect();
    let outside: Vec<Shape> = parts.iter().map(|part| make(part, part.light)).collect();
    if page.label() == "bar" {
        let lowest = inside.iter().map(|shape| shape.place.bottom).max();
        lift(&page, lowest.unwrap_or(0));
    }
    window::never_paint_frame(id);
    glass::set(id, &inside);
    window::set_shapes(id, &outside);
}

/// How bright the screen is beside the glass, from 0 to 1. The page makes the
/// glass clearer or darker, so that its text can always be read. Hukum's own
/// windows end before these places, and nothing but this number is kept.
#[tauri::command(async)]
pub fn behind(page: WebviewWindow, parts: Vec<Part>) -> Option<f32> {
    let window = page.outer_position().ok()?;
    let scale = page.scale_factor().unwrap_or(1.0);
    let mut sides = Vec::new();
    for part in parts.iter().filter(|part| part.glass) {
        let near = part.light + 4.0;
        for left in [part.x - near - 40.0, part.x + part.width + near] {
            sides.push(Bounds {
                left: window.x + (left * scale) as i32,
                top: window.y + (part.y * scale) as i32,
                right: window.x + ((left + 40.0) * scale) as i32,
                bottom: window.y + ((part.y + part.height) * scale) as i32,
            });
        }
    }
    window::brightness(&sides)
}

/// Move up while an answer would end below the screen, and back after that.
fn lift(page: &WebviewWindow, lowest: i32) {
    let (Ok(now), Ok(Some(screen))) = (page.outer_position(), page.current_monitor()) else {
        return;
    };
    let area = screen.work_area();
    let end = area.position.y + area.size.height as i32;
    let old = LIFT.load(SeqCst);
    let new = (now.y + old + lowest - end).max(0);
    if new != old {
        LIFT.store(new, SeqCst);
        let _ = page.set_position(PhysicalPosition::new(now.x, now.y + old - new));
    }
}

/// The user pulls the drop to another place.
#[tauri::command]
pub fn pull(page: WebviewWindow) {
    PULLED.store(true, SeqCst);
    LIFT.store(0, SeqCst);
    if let Some(id) = id_of(&page) {
        std::thread::spawn(move || window::follow_mouse(id));
    }
}

/// The same menu as in the tray.
#[tauri::command]
pub fn menu(app: AppHandle, page: WebviewWindow) {
    // It stays open until the user chose, so it cannot run inside a request.
    std::thread::spawn(move || {
        let _ = page.popup_menu(&app.state::<Hukum>().menu);
    });
}

/// The drop is small now, and nothing is left to read.
#[tauri::command]
pub fn bar_done(app: AppHandle) {
    rest(&app);
    if HIDDEN.load(SeqCst) {
        show(&app, "bar", false);
    }
}
