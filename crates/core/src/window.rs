//! Finding, describing and changing top-level windows.

use std::sync::OnceLock;
use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmFlush, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CombineRgn, CreateCompatibleBitmap,
    CreateCompatibleDC, CreateRectRgn, CreateRoundRectRgn, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    GetDC, GetDIBits, GetMonitorInfoW, GetWindowRgn, GetWindowRgnBox, HALFTONE, HDC, HMONITOR,
    HRGN, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, RGN_DIFF, RGN_ERROR, RGN_OR,
    ReleaseDC, SRCCOPY, SelectObject, SetStretchBltMode, SetWindowRgn, StretchBlt,
};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Console::GetConsoleWindow;
use windows::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_LOCK, WTSEnumerateProcessesW,
    WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetUserObjectInformationW,
    OpenInputDesktop, UOI_NAME,
};
use windows::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, EVENT_SYSTEM_FOREGROUND, EnumWindows, GA_ROOT, GA_ROOTOWNER, GW_OWNER,
    GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindow,
    GetWindowDisplayAffinity, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HWND_TOP,
    HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, IsZoomed, PostMessageW, SM_SWAPBUTTON,
    SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, ShowWindowAsync, WDA_EXCLUDEFROMCAPTURE,
    WDA_NONE, WINEVENT_OUTOFCONTEXT, WM_CLOSE, WM_NCACTIVATE, WM_NCPAINT, WindowFromPoint,
};
use windows::core::{BOOL, PWSTR};

use crate::commands::WindowChange;
use crate::input;
use crate::stop;
use crate::types::{Bounds, Error, Result, WindowId, WindowInfo};

fn hwnd(id: WindowId) -> HWND {
    HWND(id as *mut _)
}

/// Use real pixels on every monitor. Call once, before anything else.
pub fn use_real_pixels() {
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

pub fn foreground() -> Option<WindowId> {
    let window = unsafe { GetForegroundWindow() };
    (!window.is_invalid()).then_some(window.0 as WindowId)
}

pub fn exists(id: WindowId) -> bool {
    unsafe { IsWindow(Some(hwnd(id))) }.as_bool()
}

pub fn is_open(id: WindowId) -> bool {
    exists(id) && unsafe { IsWindowVisible(hwnd(id)) }.as_bool() && !is_cloaked(id)
}

pub fn is_minimized(id: WindowId) -> bool {
    unsafe { IsIconic(hwnd(id)) }.as_bool()
}

pub fn is_maximized(id: WindowId) -> bool {
    unsafe { IsZoomed(hwnd(id)) }.as_bool()
}

/// Suspended apps keep a hidden ("cloaked") window.
fn is_cloaked(id: WindowId) -> bool {
    let mut cloaked = 0u32;
    let result =
        unsafe { DwmGetWindowAttribute(hwnd(id), DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4) };
    result.is_ok() && cloaked != 0
}

pub fn title(id: WindowId) -> String {
    let mut text = [0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd(id), &mut text) };
    String::from_utf16_lossy(&text[..len.max(0) as usize])
}

fn class_name(id: WindowId) -> String {
    let mut text = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd(id), &mut text) };
    String::from_utf16_lossy(&text[..len.max(0) as usize])
}

pub fn bounds(id: WindowId) -> Bounds {
    let mut r = windows::Win32::Foundation::RECT::default();
    let _ = unsafe { GetWindowRect(hwnd(id), &mut r) };
    Bounds {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

/// Without the invisible border that Windows adds around a window.
pub fn visible_bounds(id: WindowId) -> Bounds {
    let mut r = windows::Win32::Foundation::RECT::default();
    let size = size_of_val(&r) as u32;
    let result = unsafe {
        DwmGetWindowAttribute(
            hwnd(id),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut r).cast(),
            size,
        )
    };
    if result.is_err() {
        return bounds(id);
    }
    Bounds {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

pub fn monitor(id: WindowId) -> isize {
    unsafe { MonitorFromWindow(hwnd(id), MONITOR_DEFAULTTONEAREST) }.0 as isize
}

pub fn dpi(id: WindowId) -> u32 {
    unsafe { GetDpiForWindow(hwnd(id)) }
}

fn process_id(id: WindowId) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd(id), Some(&mut pid)) };
    pid
}

/// Closes the handle when it goes out of scope.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn open_process(pid: u32) -> Option<Handle> {
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .ok()
        .map(Handle)
}

fn process_path(process: &Handle) -> Option<String> {
    let mut text = [0u16; 1024];
    let mut len = text.len() as u32;
    unsafe {
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            PWSTR(text.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    Some(String::from_utf16_lossy(&text[..len as usize]))
}

/// Windows hides an administrator process from normal ones, so "cannot tell"
/// counts as administrator.
fn is_elevated(process: Option<&Handle>) -> bool {
    let Some(process) = process else { return true };
    let mut token = HANDLE::default();
    if unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) }.is_err() {
        return true;
    }
    let token = Handle(token);
    let mut info = TOKEN_ELEVATION::default();
    let mut len = 0;
    let result = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&raw mut info).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
    };
    result.is_err() || info.TokenIsElevated != 0
}

pub fn exe_path(id: WindowId) -> Option<String> {
    process_path(&open_process(process_id(id))?)
}

pub fn describe(id: WindowId) -> Result<WindowInfo> {
    if !exists(id) {
        return Err(Error::paused(
            "the target window is closed. Open it and try again.",
        ));
    }
    let pid = process_id(id);
    let process = open_process(pid);
    let path = process.as_ref().and_then(process_path).unwrap_or_default();
    Ok(WindowInfo {
        id,
        pid,
        title: title(id),
        class_name: class_name(id),
        exe: path.rsplit('\\').next().unwrap_or("").to_lowercase(),
        elevated: is_elevated(process.as_ref()),
    })
}

/// Visible top-level windows, front to back.
pub fn list() -> Vec<WindowId> {
    let mut all = top_windows();
    all.retain(|&id| is_open(id));
    all
}

fn top_windows() -> Vec<WindowId> {
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
        let list = unsafe { &mut *(list.0 as *mut Vec<WindowId>) };
        list.push(window.0 as WindowId);
        true.into()
    }
    let mut all: Vec<WindowId> = Vec::new();
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut all as isize)) };
    all
}

/// The first window that fits. Apps also have small windows for a moment, such
/// as the hint over a tab in Chrome. They have no title or belong to another
/// window, so they only count if there is nothing else.
pub fn main_window(fits: impl Fn(WindowId) -> bool) -> Option<WindowId> {
    let minor = |&id: &WindowId| {
        let owned = unsafe { GetWindow(hwnd(id), GW_OWNER) }.is_ok_and(|w| !w.is_invalid());
        (title(id).trim().is_empty(), owned)
    };
    list().into_iter().filter(|&id| fits(id)).min_by_key(minor)
}

/// True if `id` is `target`, sits inside it, or is a dialog or menu it owns.
pub fn belongs_to(id: WindowId, target: WindowId) -> bool {
    let mut current = unsafe { GetAncestor(hwnd(id), GA_ROOT) };
    for _ in 0..10 {
        if current.is_invalid() {
            return false;
        }
        if current.0 as WindowId == target {
            return true;
        }
        current = unsafe { GetWindow(current, GW_OWNER) }.unwrap_or_default();
    }
    false
}

/// Open dialogs and menus owned by the target, not the target itself.
pub fn owned_by(target: WindowId) -> Vec<WindowId> {
    list()
        .into_iter()
        .filter(|&id| id != target && belongs_to(id, target))
        .collect()
}

pub fn in_front(target: WindowId) -> bool {
    foreground().is_some_and(|front| belongs_to(front, target))
}

pub fn at_point(x: i32, y: i32) -> Option<WindowId> {
    let found = unsafe { WindowFromPoint(POINT { x, y }) };
    (!found.is_invalid()).then_some(found.0 as WindowId)
}

/// Is this window, and not something covering it, at this point?
pub fn is_at_point(target: WindowId, x: i32, y: i32) -> bool {
    at_point(x, y).is_some_and(|found| belongs_to(found, target))
}

/// Is the PC locked, or does Windows show a secure screen? Then nobody may
/// be there, and a voice must not be obeyed.
pub fn is_locked() -> bool {
    if says_locked() || !has_normal_desktop() {
        return true;
    }
    // While windows change there is none in front for a moment.
    for _ in 0..12 {
        if let Some(front) = foreground() {
            // The lock screen is an app too, and Windows calls this unlocked.
            return exe_path(front).is_some_and(|path| {
                let path = path.to_lowercase();
                path.ends_with("\\lockapp.exe") || path.ends_with("\\logonui.exe")
            });
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    // After closing an app, Windows can stay without a front window. Only the
    // locked PC also runs this program.
    has_password_screen()
}

/// Is LogonUI running for this user? If nobody can tell, say yes.
fn has_password_screen() -> bool {
    let mut own = 0;
    let mut list = std::ptr::null_mut();
    let mut count = 0;
    unsafe {
        if ProcessIdToSessionId(std::process::id(), &mut own).is_err()
            || WTSEnumerateProcessesW(None, 0, 1, &mut list, &mut count).is_err()
            || list.is_null()
        {
            return true;
        }
        let found = std::slice::from_raw_parts(list, count as usize)
            .iter()
            .any(|process| {
                process.SessionId == own
                    && !process.pProcessName.is_null()
                    && process
                        .pProcessName
                        .to_string()
                        .is_ok_and(|name| name.eq_ignore_ascii_case("LogonUI.exe"))
            });
        WTSFreeMemory(list.cast());
        found
    }
}

fn says_locked() -> bool {
    let mut data = PWSTR::null();
    let mut size = 0;
    unsafe {
        let asked = WTSQuerySessionInformationW(
            None,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut data,
            &mut size,
        );
        if asked.is_err() || data.is_null() {
            return true;
        }
        let locked = size as usize >= size_of::<WTSINFOEXW>() && {
            let info = &*data.0.cast::<WTSINFOEXW>();
            info.Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK as i32
        };
        WTSFreeMemory(data.0.cast());
        locked
    }
}

/// The lock screen and administrator questions have a desktop of their own.
fn has_normal_desktop() -> bool {
    unsafe {
        let Ok(desktop) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)
        else {
            return false;
        };
        let mut name = [0_u16; 64];
        let read = GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of_val(&name) as u32,
            None,
        );
        let _ = CloseDesktop(desktop);
        read.is_ok() && String::from_utf16_lossy(&name).starts_with("Default\0")
    }
}

/// A window with its own shape gets an old title bar painted by Windows, each
/// time it gets or loses the keyboard. Call this on the thread of the window.
/// More than once is fine.
pub fn never_paint_frame(id: WindowId) {
    unsafe extern "system" fn answer(
        window: HWND,
        message: u32,
        wide: WPARAM,
        long: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        match message {
            WM_NCPAINT => LRESULT(0),
            // -1 means: change the state, but paint nothing.
            WM_NCACTIVATE => unsafe { DefWindowProcW(window, message, wide, LPARAM(-1)) },
            _ => unsafe { DefSubclassProc(window, message, wide, long) },
        }
    }
    let _ = unsafe { SetWindowSubclass(hwnd(id), Some(answer), 1, 0) };
}

/// Move the window with the mouse until the button is let go. The way of
/// Windows itself paints a line of that old title bar.
pub fn follow_mouse(id: WindowId) {
    let mouse = || {
        let mut at = POINT::default();
        unsafe { GetCursorPos(&mut at) }.ok().map(|()| at)
    };
    let left = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } == 0 {
        VK_LBUTTON
    } else {
        VK_RBUTTON
    };
    let mut place = RECT::default();
    let (Some(from), Ok(())) = (mouse(), unsafe { GetWindowRect(hwnd(id), &mut place) }) else {
        return;
    };
    while unsafe { GetAsyncKeyState(i32::from(left.0)) } < 0 && is_open(id) {
        if let Some(now) = mouse() {
            let (x, y) = (place.left + now.x - from.x, place.top + now.y - from.y);
            let how = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS;
            let _ = unsafe { SetWindowPos(hwnd(id), None, x, y, 0, 0, how) };
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

static ON_FRONT: OnceLock<fn(WindowId)> = OnceLock::new();

unsafe extern "system" fn front_changed(
    _: HWINEVENTHOOK,
    _: u32,
    window: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if let Some(callback) = ON_FRONT.get() {
        callback(window.0 as WindowId);
    }
}

/// Tell `callback` whenever another window comes to the front. Call it once,
/// on a thread that handles window messages.
pub fn watch_front(callback: fn(WindowId)) {
    if ON_FRONT.set(callback).is_ok() {
        unsafe {
            let _ = SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(front_changed),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            );
        }
    }
}

/// "report.txt - Notepad" is "Notepad" for the user.
pub fn app_name(title: &str) -> &str {
    let parts = title.rsplit([' ', '\u{a0}']).scan(0, |at, word| {
        *at += word.len() + 1;
        Some((word, *at))
    });
    for (word, end) in parts {
        if matches!(word, "-" | "\u{2013}" | "\u{2014}") {
            let start = title.len() + 1 - end + word.len();
            let name = title.get(start..).unwrap_or(title).trim();
            if !name.is_empty() {
                return name;
            }
        }
    }
    title.trim()
}

/// The free way for the mouse to a window. It closes when dropped.
#[must_use]
pub struct Way(Option<(WindowId, HRGN)>);

/// The way to this point of `target`, if nothing covers it. Hukum's own bar
/// may be on top. It gets a small hole there for a moment.
pub fn way_to(target: WindowId, x: i32, y: i32) -> Option<Way> {
    if is_at_point(target, x, y) {
        return Some(Way(None));
    }
    let ours = at_point(x, y).filter(|&id| is_ours(id))?;
    let root = unsafe { GetAncestor(hwnd(ours), GA_ROOT) };
    let place = bounds(root.0 as WindowId);
    let (x_in, y_in) = (x - place.left, y - place.top);
    let way = unsafe {
        let (width, height) = (place.right - place.left, place.bottom - place.top);
        let old = CreateRectRgn(0, 0, width, height);
        let _ = GetWindowRgn(root, old);
        let new = CreateRectRgn(0, 0, 0, 0);
        let hole = CreateRectRgn(x_in - 4, y_in - 4, x_in + 5, y_in + 5);
        CombineRgn(Some(new), Some(old), Some(hole), RGN_DIFF);
        let _ = DeleteObject(hole.into());
        // Windows owns the new shape now.
        SetWindowRgn(root, Some(new), true);
        Way(Some((root.0 as WindowId, old)))
    };
    is_at_point(target, x, y).then_some(way)
}

impl Drop for Way {
    fn drop(&mut self) {
        if let Some((id, shape)) = self.0.take() {
            unsafe { SetWindowRgn(hwnd(id), Some(shape), true) };
        }
    }
}

/// A part of a window with round corners, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub place: Bounds,
    pub corner: i32,
}

/// Only these parts of Hukum's own window exist. Everywhere else the mouse
/// reaches the windows behind it.
pub fn set_shapes(id: WindowId, shapes: &[Shape]) {
    unsafe {
        let all = CreateRectRgn(0, 0, 0, 0);
        for Shape { place, corner } in shapes {
            let part = CreateRoundRectRgn(
                place.left,
                place.top,
                place.right + 1,
                place.bottom + 1,
                corner * 2,
                corner * 2,
            );
            CombineRgn(Some(all), Some(all), Some(part), RGN_OR);
            let _ = DeleteObject(part.into());
        }
        SetWindowRgn(hwnd(id), Some(all), true);
    }
}

/// Show Hukum's own window above the others. The user's window keeps the
/// keyboard.
pub fn show_quietly(id: WindowId) {
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
    let _ = unsafe { SetWindowPos(hwnd(id), Some(HWND_TOPMOST), 0, 0, 0, 0, flags) };
}

pub fn hide(id: WindowId) {
    let _ = unsafe { ShowWindow(hwnd(id), SW_HIDE) };
}

pub fn is_visible(id: WindowId) -> bool {
    unsafe { IsWindowVisible(hwnd(id)) }.as_bool()
}

/// The terminal window this program runs in, if it has a visible one.
pub fn terminal() -> Option<WindowId> {
    let console = unsafe { GetConsoleWindow() };
    if console.is_invalid() {
        return None;
    }
    // Windows Terminal keeps a hidden console window that it owns.
    let owner = unsafe { GetAncestor(console, GA_ROOTOWNER) };
    Some(owner.0 as WindowId).filter(|&id| is_open(id))
}

/// Does this window belong to the Hukum process? The web view inside a Hukum
/// window has its own process, so look at the outer window.
pub fn is_ours(id: WindowId) -> bool {
    let root = unsafe { GetAncestor(hwnd(id), GA_ROOT) };
    process_id(if root.is_invalid() {
        id
    } else {
        root.0 as WindowId
    }) == std::process::id()
}

/// The Start menu identity of the app that owns this window, if it has one.
pub fn app_id(id: WindowId) -> Option<String> {
    unsafe {
        if let Ok(store) = SHGetPropertyStoreForWindow::<IPropertyStore>(hwnd(id))
            && let Ok(value) = store.GetValue(&PKEY_AppUserModel_ID)
        {
            let value = value.to_string();
            if !value.is_empty() {
                return Some(value);
            }
        }
        let process = open_process(process_id(id))?;
        let mut text = [0u16; 512];
        let mut len = text.len() as u32;
        let result = GetApplicationUserModelId(process.0, &mut len, Some(PWSTR(text.as_mut_ptr())));
        (result.0 == 0 && len > 1).then(|| String::from_utf16_lossy(&text[..len as usize - 1]))
    }
}

/// Move the window above the others and tell it so.
///
/// A window can have the keyboard and still be drawn behind another one.
/// Chrome then hides its page and only checks again on certain events; a
/// "frame changed" event is one, and it changes nothing visible.
/// Asynchronous, so a frozen app cannot block Hukum.
fn raise(id: WindowId) {
    let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS;
    let _ = unsafe { SetWindowPos(hwnd(id), Some(HWND_TOP), 0, 0, 0, 0, flags) };
}

fn is_covered(id: WindowId) -> bool {
    let (x, y) = bounds(id).center();
    !is_at_point(id, x, y)
}

/// Bring a window to the front and confirm it. Safe to repeat, so it retries
/// once.
pub fn activate(id: WindowId) -> Result<()> {
    if in_front(id) && !is_minimized(id) {
        if is_covered(id) {
            raise(id);
        }
        return Ok(());
    }
    if is_minimized(id) {
        let _ = unsafe { ShowWindowAsync(hwnd(id), SW_RESTORE) };
    }
    for _ in 0..2 {
        input::nudge();
        let _ = unsafe { SetForegroundWindow(hwnd(id)) };
        let ready = stop::wait_for(Duration::from_millis(500), || {
            Ok((in_front(id) && !is_minimized(id)).then_some(()))
        })?;
        if ready.is_some() {
            raise(id);
            return Ok(());
        }
    }
    Err(Error::failed(
        "Windows did not bring that window to the front. Click it and try again.",
    ))
}

/// Ask the window to change. This never force-closes anything.
pub fn request(id: WindowId, change: WindowChange) -> Result<()> {
    let sent = match change {
        WindowChange::Minimize => unsafe { ShowWindowAsync(hwnd(id), SW_MINIMIZE) }.as_bool(),
        WindowChange::Maximize => unsafe { ShowWindowAsync(hwnd(id), SW_MAXIMIZE) }.as_bool(),
        WindowChange::Close => {
            unsafe { PostMessageW(Some(hwnd(id)), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_ok()
        }
    };
    if sent {
        Ok(())
    } else {
        Err(Error::failed(
            "Windows did not accept the request. Try it yourself.",
        ))
    }
}

/// The part of the desk that one screen shows.
pub fn screen_bounds(monitor: isize) -> Option<Bounds> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(HMONITOR(monitor as *mut _), &mut info) }
        .as_bool()
        .then_some(Bounds {
            left: info.rcMonitor.left,
            top: info.rcMonitor.top,
            right: info.rcMonitor.right,
            bottom: info.rcMonitor.bottom,
        })
}

/// While this lives, Hukum's own windows are not in pictures of the screen.
/// The user still sees them.
pub struct Unseen(Vec<WindowId>);

impl Unseen {
    pub fn ours() -> Self {
        // The frame around the window is never in a picture anyway, and it
        // has to stay like that.
        let is_shown = |id: WindowId| {
            let mut now = 0;
            unsafe { GetWindowDisplayAffinity(hwnd(id), &mut now) }.is_ok() && now == WDA_NONE.0
        };
        let ours: Vec<WindowId> = top_windows()
            .into_iter()
            .filter(|&id| is_visible(id) && is_ours(id) && is_shown(id))
            .filter(|&id| {
                unsafe { SetWindowDisplayAffinity(hwnd(id), WDA_EXCLUDEFROMCAPTURE) }.is_ok()
            })
            .collect();
        if !ours.is_empty() {
            // It counts from the next picture that Windows puts together.
            let _ = unsafe { DwmFlush() };
            let _ = unsafe { DwmFlush() };
        }
        Self(ours)
    }
}

impl Drop for Unseen {
    fn drop(&mut self) {
        for &id in &self.0 {
            let _ = unsafe { SetWindowDisplayAffinity(hwnd(id), WDA_NONE) };
        }
    }
}

/// Where Hukum's own windows can be seen now. Most of them are larger than
/// what they show.
pub fn ours_on_screen() -> Vec<Bounds> {
    let ours = top_windows()
        .into_iter()
        .filter(|&id| is_visible(id) && !is_cloaked(id) && is_ours(id));
    ours.filter_map(|id| {
        let all = bounds(id);
        let mut shape = windows::Win32::Foundation::RECT::default();
        let has_shape = unsafe { GetWindowRgnBox(hwnd(id), &mut shape) } != RGN_ERROR;
        let place = if has_shape {
            Bounds {
                left: all.left + shape.left,
                top: all.top + shape.top,
                right: all.left + shape.right,
                bottom: all.top + shape.bottom,
            }
        } else {
            all
        };
        (!place.is_empty()).then_some(place)
    })
    .collect()
}

/// The pixels of a part of the screen as red, green, blue and nothing.
pub fn copy_screen(place: Bounds) -> Option<Vec<u8>> {
    let (width, height) = (place.right - place.left, place.bottom - place.top);
    if width <= 0 || height <= 0 {
        return None;
    }
    let mut pixels = read_screen(width, height, |memory, screen| {
        unsafe {
            BitBlt(
                memory,
                0,
                0,
                width,
                height,
                Some(screen),
                place.left,
                place.top,
                SRCCOPY,
            )
        }
        .is_ok()
    })?;
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(pixels)
}

/// Copy from the screen into a picture of this size, from the top down. Its
/// pixels have the order blue, green, red, nothing.
fn read_screen(width: i32, height: i32, copy: impl FnOnce(HDC, HDC) -> bool) -> Option<Vec<u8>> {
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let read = unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let picture = CreateCompatibleBitmap(screen, width, height);
        let old = SelectObject(memory, picture.into());
        let good = copy(memory, screen);
        SelectObject(memory, old);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // From the top down.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let lines = GetDIBits(
            memory,
            picture,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(picture.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        good && lines == height
    };
    read.then_some(pixels)
}

/// How bright these parts of the screen are on average, from 0 to 1.
pub fn brightness(places: &[Bounds]) -> Option<f32> {
    const SIDE: i32 = 8;
    let count = i32::try_from(places.len())
        .ok()
        .filter(|n| (1..=16).contains(n))?;
    let pixels = read_screen(SIDE, SIDE * count, |memory, screen| {
        unsafe { SetStretchBltMode(memory, HALFTONE) };
        (0..).zip(places).all(|(at, place)| {
            unsafe {
                StretchBlt(
                    memory,
                    0,
                    at * SIDE,
                    SIDE,
                    SIDE,
                    Some(screen),
                    place.left,
                    place.top,
                    place.right - place.left,
                    place.bottom - place.top,
                    SRCCOPY,
                )
            }
            .as_bool()
        })
    })?;
    Some(average(&pixels))
}

/// Of pixels in the order blue, green, red, nothing.
fn average(pixels: &[u8]) -> f32 {
    let sum: f32 = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|[b, g, r, _]| 0.114 * f32::from(*b) + 0.587 * f32::from(*g) + 0.299 * f32::from(*r))
        .sum();
    sum / (pixels.len() as f32 / 4.0) / 255.0
}

#[cfg(test)]
mod tests {
    use super::{app_name, has_password_screen};

    #[test]
    fn the_app_is_the_last_part_of_a_title() {
        for (title, name) in [
            ("report.txt - Notepad", "Notepad"),
            (
                "main.rs - my-app - Visual Studio Code",
                "Visual Studio Code",
            ),
            ("Settings", "Settings"),
            ("a \u{2013} b \u{2014} Mozilla Firefox", "Mozilla Firefox"),
            ("well-known", "well-known"),
            ("x - ", "x -"),
        ] {
            assert_eq!(app_name(title), name, "{title}");
        }
    }

    /// Say with HUKUM_LOCKED=1 that the PC is locked now.
    #[test]
    #[ignore = "looks at the real lock screen"]
    fn only_a_locked_pc_has_a_password_screen() {
        let wanted = std::env::var_os("HUKUM_LOCKED").is_some();
        assert_eq!(has_password_screen(), wanted);
    }
}
