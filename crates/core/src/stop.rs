//! Esc stops the task, and real clicks or keys outside Hukum pause it.
//! The hooks have their own thread and never wait for UI Automation, the
//! network or the interface.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::SeqCst};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT,
    PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WM_APP, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_RBUTTONDOWN, WM_SYSKEYDOWN,
    WM_XBUTTONDOWN,
};

use crate::input;
use crate::types::{Error, Result, WindowId};
use crate::window;

const ESC: u32 = 0x1B;
const RELEASE_KEYS: u32 = WM_APP + 1;
const NEW_HOOKS: u32 = WM_APP + 2;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static STOPPED: AtomicBool = AtomicBool::new(false);
/// Notice real clicks and keys outside Hukum.
static WATCHING: AtomicBool = AtomicBool::new(false);
static TAKEN_OVER: AtomicBool = AtomicBool::new(false);
/// Hukum's own window, such as the terminal it runs in. 0 means none.
static OWN_WINDOW: AtomicIsize = AtomicIsize::new(0);
/// We hid the Esc press from the app, so hide its release too.
static HIDE_RELEASE: AtomicBool = AtomicBool::new(false);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);
/// Goes up each time both hooks were installed.
static HOOKS_INSTALLED: AtomicU32 = AtomicU32::new(0);

/// A running task. Esc works normally in other apps once this is dropped.
#[must_use]
pub struct Task(());

impl Drop for Task {
    fn drop(&mut self) {
        WATCHING.store(false, SeqCst);
        ACTIVE.store(false, SeqCst);
    }
}

/// Start listening for Esc. Refuses to start a task if Esc cannot work.
pub fn begin_task() -> Result<Task> {
    static READY: OnceLock<bool> = OnceLock::new();
    // Windows silently removes hooks it thinks are slow, so use new ones for
    // every task.
    if !*READY.get_or_init(start_thread) || !renew_hooks() {
        return Err(Error::failed(
            "the Esc stop key could not be set up, so nothing was done. Restart Hukum.",
        ));
    }
    STOPPED.store(false, SeqCst);
    TAKEN_OVER.store(false, SeqCst);
    WATCHING.store(false, SeqCst);
    ACTIVE.store(true, SeqCst);
    Ok(Task(()))
}

/// Call before every action and inside every wait.
pub fn check() -> Result<()> {
    check_esc()?;
    if TAKEN_OVER.load(SeqCst) {
        return Err(Error::TakenOver);
    }
    Ok(())
}

/// Only Esc. For waits where the user is expected to click and type.
pub fn check_esc() -> Result<()> {
    if STOPPED.load(SeqCst) {
        Err(Error::Stopped)
    } else {
        Ok(())
    }
}

/// The Stop button. The same as pressing Esc.
pub fn stop_now() {
    if ACTIVE.load(SeqCst) {
        STOPPED.store(true, SeqCst);
        tell_thread(RELEASE_KEYS);
    }
}

/// Turn takeover watching on or off. Both forget an earlier takeover.
pub fn watch_user(on: bool) {
    WATCHING.store(false, SeqCst);
    TAKEN_OVER.store(false, SeqCst);
    WATCHING.store(on, SeqCst);
}

pub fn set_own_window(id: Option<WindowId>) {
    OWN_WINDOW.store(id.unwrap_or(0), SeqCst);
}

/// Sleep that ends early when the user presses Esc.
pub fn sleep(time: Duration) -> Result<()> {
    let end = Instant::now() + time;
    loop {
        check()?;
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(10)));
    }
}

/// Check again and again until `test` gives a value, time runs out or Esc.
pub fn wait_for<T>(
    limit: Duration,
    mut test: impl FnMut() -> Result<Option<T>>,
) -> Result<Option<T>> {
    let end = Instant::now() + limit;
    loop {
        check()?;
        if let Some(value) = test()? {
            return Ok(Some(value));
        }
        if Instant::now() >= end {
            return Ok(None);
        }
        sleep(Duration::from_millis(30))?;
    }
}

fn start_thread() -> bool {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("hukum-esc".into())
        .spawn(move || unsafe {
            // A busy computer must not make Esc slow.
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            HOOK_THREAD.store(GetCurrentThreadId(), SeqCst);
            let mut hooks = Hooks::default();
            let _ = tx.send(hooks.renew());
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                match message.message {
                    RELEASE_KEYS => input::release_held(),
                    NEW_HOOKS => {
                        hooks.renew();
                    }
                    _ => {}
                }
            }
        });
    spawned.is_ok() && rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

fn tell_thread(message: u32) -> bool {
    let thread = HOOK_THREAD.load(SeqCst);
    unsafe { PostThreadMessageW(thread, message, WPARAM(0), LPARAM(0)) }.is_ok()
}

fn renew_hooks() -> bool {
    let before = HOOKS_INSTALLED.load(SeqCst);
    let end = Instant::now() + Duration::from_secs(2);
    let mut sent = false;
    while Instant::now() < end {
        // Fails until the new thread has its message queue.
        sent = sent || tell_thread(NEW_HOOKS);
        if HOOKS_INSTALLED.load(SeqCst) != before {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    false
}

#[derive(Default)]
struct Hooks(Vec<HHOOK>);

impl Hooks {
    fn renew(&mut self) -> bool {
        unsafe {
            let keys = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0);
            let mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(on_mouse), None, 0);
            for old in self.0.drain(..) {
                let _ = UnhookWindowsHookEx(old);
            }
            let ok = keys.is_ok() && mouse.is_ok();
            self.0.extend(keys);
            self.0.extend(mouse);
            if ok {
                HOOKS_INSTALLED.fetch_add(1, SeqCst);
            }
            ok
        }
    }
}

fn is_own(window: Option<WindowId>) -> bool {
    let own = OWN_WINDOW.load(SeqCst);
    window.is_some_and(|w| window::is_ours(w) || (own != 0 && window::belongs_to(w, own)))
}

/// Must stay very fast: Windows removes slow hooks.
unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let pressed = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if key.dwExtraInfo == input::OWN_INPUT {
            // Made by Hukum.
        } else if key.vkCode == ESC {
            if pressed && ACTIVE.load(SeqCst) {
                STOPPED.store(true, SeqCst);
                HIDE_RELEASE.store(true, SeqCst);
                tell_thread(RELEASE_KEYS);
                return LRESULT(1);
            }
            if !pressed && HIDE_RELEASE.swap(false, SeqCst) {
                return LRESULT(1);
            }
        } else if pressed && WATCHING.load(SeqCst) && !is_own(window::foreground()) {
            TAKEN_OVER.store(true, SeqCst);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Only button presses count. Moving the mouse does not.
unsafe extern "system" fn on_mouse(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let pressed = matches!(
        wparam.0 as u32,
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
    );
    if code == HC_ACTION as i32 && pressed && WATCHING.load(SeqCst) {
        let mouse = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        if mouse.dwExtraInfo != input::OWN_INPUT
            && !is_own(window::at_point(mouse.pt.x, mouse.pt.y))
        {
            TAKEN_OVER.store(true, SeqCst);
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
