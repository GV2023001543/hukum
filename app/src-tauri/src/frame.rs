//! A thin frame around what Hukum looks at, and a ring around the place of
//! the next click. So the user always sees it when pictures are taken. The
//! mouse goes through them, and they are never part of a picture.

use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering::SeqCst};
use std::time::{Duration, Instant};

use hukum_core::types::{Bounds, WindowId};
use hukum_core::window;
use tauri::{AppHandle, Manager};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRoundRectRgn, CreateSolidBrush, DeleteObject, RGN_DIFF, SetWindowRgn,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, HWND_TOPMOST, LWA_ALPHA, RegisterClassW, SW_HIDE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowDisplayAffinity,
    SetWindowPos, ShowWindow, WDA_EXCLUDEFROMCAPTURE, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{Result, w};

use crate::stage;

/// The blue of the app, as Windows writes colors: blue, green, red.
const BLUE: COLORREF = COLORREF(0x00FF_C335);
const LINE: f64 = 3.0;
const CORNER: f64 = 8.0;
const ALPHA: u8 = 225;

#[derive(Clone, Copy)]
pub enum Mark {
    /// Hukum looks at this part of the screen.
    Look = 0,
    /// It wants to click here.
    Point = 1,
}

thread_local!(static WINDOWS: RefCell<[Option<HWND>; 2]> = const { RefCell::new([None; 2]) });
/// Every mark has its own number, so that an old one never hides a new one.
static TURN: AtomicU64 = AtomicU64::new(0);
/// The window with the place that the user asked for.
static SHOWN_IN: AtomicIsize = AtomicIsize::new(0);
const MARK_STAYS: Duration = Duration::from_secs(8);

/// Stays until the next one, or until `hide`.
pub fn show(app: &AppHandle, mark: Mark, place: Bounds) {
    if place.is_empty() {
        return;
    }
    if matches!(mark, Mark::Point) {
        TURN.fetch_add(1, SeqCst);
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let bar = handle.get_webview_window("bar");
        let below = bar.and_then(|page| page.hwnd().ok()).map(|id| HWND(id.0));
        WINDOWS.with_borrow_mut(|windows| {
            let window = &mut windows[mark as usize];
            if window.is_none() {
                *window = make().ok();
            }
            if let Some(window) = *window {
                draw(window, mark, place, below.unwrap_or(HWND_TOPMOST));
            }
        });
    });
}

/// What the user asked for is here. The mark stays for a while after the task,
/// so that they can find the place with their own mouse.
pub fn point_out(app: &AppHandle, window: WindowId, place: Bounds) {
    show(app, Mark::Point, place);
    SHOWN_IN.store(window, SeqCst);
}

/// The task is over.
pub fn finish(app: &AppHandle) {
    let target = SHOWN_IN.swap(0, SeqCst);
    if target == 0 {
        return hide(app);
    }
    hide_mark(app, Mark::Look, None);
    let turn = TURN.load(SeqCst);
    let app = app.clone();
    std::thread::spawn(move || {
        let (start, at) = (Instant::now(), window::visible_bounds(target));
        // In a window that moved or closed, the mark would be in a wrong place.
        let is_right = || {
            let front = window::foreground();
            window::is_open(target)
                && window::visible_bounds(target) == at
                && (window::in_front(target) || front.is_none_or(window::is_ours))
        };
        while start.elapsed() < MARK_STAYS && TURN.load(SeqCst) == turn && is_right() {
            std::thread::sleep(Duration::from_millis(100));
        }
        hide_mark(&app, Mark::Point, Some(turn));
    });
}

/// `turn`: only if there is no newer mark.
fn hide_mark(app: &AppHandle, mark: Mark, turn: Option<u64>) {
    let _ = app.run_on_main_thread(move || {
        if turn.is_some_and(|turn| TURN.load(SeqCst) != turn) {
            return;
        }
        WINDOWS.with_borrow(|windows| {
            if let Some(window) = windows[mark as usize] {
                let _ = unsafe { ShowWindow(window, SW_HIDE) };
            }
        });
    });
}

/// Hukum does not look any more.
pub fn hide(app: &AppHandle) {
    TURN.fetch_add(1, SeqCst);
    SHOWN_IN.store(0, SeqCst);
    hide_mark(app, Mark::Look, None);
    hide_mark(app, Mark::Point, None);
}

extern "system" fn answer(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(window, message, w, l) }
}

fn make() -> Result<HWND> {
    let class = w!("HukumFrame");
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        // The second time it already exists, which is fine.
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(answer),
            hInstance: instance,
            lpszClassName: class,
            hbrBackground: CreateSolidBrush(BLUE),
            ..Default::default()
        });
        let window = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("Hukum looks here"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )?;
        SetLayeredWindowAttributes(window, COLORREF(0), ALPHA, LWA_ALPHA)?;
        SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE)?;
        Ok(window)
    }
}

/// The window is only a ring. `below`: the drop and its answers stay above it.
fn draw(window: HWND, mark: Mark, place: Bounds, below: HWND) {
    let (width, height) = (place.right - place.left, place.bottom - place.top);
    unsafe {
        let _ = SetWindowPos(
            window,
            Some(below),
            place.left,
            place.top,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        let scale = f64::from(window::dpi(window.0 as isize)) / 96.0;
        let line = (LINE * scale).round() as i32;
        let corner = match mark {
            Mark::Look => (2.0 * CORNER * scale).round() as i32,
            Mark::Point => width.max(height),
        };
        let ring = CreateRoundRectRgn(0, 0, width + 1, height + 1, corner, corner);
        let hole = CreateRoundRectRgn(
            line,
            line,
            width + 1 - line,
            height + 1 - line,
            corner - 2 * line,
            corner - 2 * line,
        );
        CombineRgn(Some(ring), Some(ring), Some(hole), RGN_DIFF);
        let _ = DeleteObject(hole.into());
        // Windows owns the shape now.
        SetWindowRgn(window, Some(ring), true);
    }
}

/// For the page: the eye is open while Hukum looks.
pub fn look_at(app: &AppHandle, place: Bounds) {
    show(app, Mark::Look, place);
    stage::tell(
        app,
        "status",
        serde_json::json!({"kind": "looking", "text": "Looking at the screen..."}),
    );
}
