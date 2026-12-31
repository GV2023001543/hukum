//! A thin frame around what Hukum looks at, and a ring around the place of
//! the next click. So the user always sees it when pictures are taken. The
//! mouse goes through them, and they are never part of a picture.

use std::cell::RefCell;

use hukum_core::types::Bounds;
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

/// Stays until the next one, or until `hide`.
pub fn show(app: &AppHandle, mark: Mark, place: Bounds) {
    if place.is_empty() {
        return;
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

/// Hukum does not look any more.
pub fn hide(app: &AppHandle) {
    let _ = app.run_on_main_thread(|| {
        WINDOWS.with_borrow(|windows| {
            for window in windows.iter().flatten() {
                let _ = unsafe { ShowWindow(*window, SW_HIDE) };
            }
        });
    });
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
