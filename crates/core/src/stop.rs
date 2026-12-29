//! Esc stops the current task. The keyboard hook has its own thread and
//! never waits for UI Automation, the network or the interface.
//! M2 adds user takeover here.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, MSG, PostThreadMessageW,
    SetWindowsHookExW, WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_SYSKEYDOWN,
};

use crate::input;
use crate::types::{Error, Result};

const ESC: u32 = 0x1B;
const RELEASE_KEYS: u32 = WM_APP + 1;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static STOPPED: AtomicBool = AtomicBool::new(false);
/// We hid the Esc press from the app, so hide its release too.
static HIDE_RELEASE: AtomicBool = AtomicBool::new(false);
static HOOK_THREAD: AtomicU32 = AtomicU32::new(0);

/// A running task. Esc works normally in other apps once this is dropped.
#[must_use]
pub struct Task(());

impl Drop for Task {
    fn drop(&mut self) {
        ACTIVE.store(false, SeqCst);
    }
}

/// Start listening for Esc. Refuses to start a task if Esc cannot work.
pub fn begin_task() -> Result<Task> {
    static READY: OnceLock<bool> = OnceLock::new();
    if !*READY.get_or_init(start_hook) {
        return Err(Error::failed(
            "the Esc stop key could not be set up, so nothing was done. Restart Hukum.",
        ));
    }
    STOPPED.store(false, SeqCst);
    ACTIVE.store(true, SeqCst);
    Ok(Task(()))
}

/// Call before every action and inside every wait.
pub fn check() -> Result<()> {
    if STOPPED.load(SeqCst) {
        Err(Error::Stopped)
    } else {
        Ok(())
    }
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

fn start_hook() -> bool {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("hukum-esc".into())
        .spawn(move || unsafe {
            HOOK_THREAD.store(GetCurrentThreadId(), SeqCst);
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), None, 0);
            let _ = tx.send(hook.is_ok());
            if hook.is_err() {
                return;
            }
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                if message.message == RELEASE_KEYS {
                    input::release_held();
                }
            }
        });
    spawned.is_ok() && rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

/// Must stay very fast: Windows removes slow hooks.
unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if key.vkCode == ESC && key.dwExtraInfo != input::OWN_INPUT {
            let pressed = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            if pressed && ACTIVE.load(SeqCst) {
                STOPPED.store(true, SeqCst);
                HIDE_RELEASE.store(true, SeqCst);
                let thread = HOOK_THREAD.load(SeqCst);
                let _ = unsafe { PostThreadMessageW(thread, RELEASE_KEYS, WPARAM(0), LPARAM(0)) };
                return LRESULT(1);
            }
            if !pressed && HIDE_RELEASE.swap(false, SeqCst) {
                return LRESULT(1);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}
