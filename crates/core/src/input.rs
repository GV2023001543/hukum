//! Mouse, keyboard and volume, through SendInput. The caller must have
//! confirmed that the target window is in front.

use std::sync::Mutex;
use std::time::Duration;

use windows::Win32::Foundation::POINT;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSE_EVENT_FLAGS,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
    VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos};

use crate::commands::{Direction, Volume};
use crate::stop;
use crate::types::{Error, Result};

/// Marks input made by Hukum, so the Esc hook can ignore it.
pub const OWN_INPUT: usize = 0x4855_4B55;

const ENTER: u16 = 0x0D;

/// The shortest time between two events. It is not enough for an app that has
/// fallen behind: the agent also waits until each letter can be seen.
const KEY_GAP: Duration = Duration::from_millis(8);

/// Keys that are down right now because of Hukum. `None` is the mouse button.
static HELD: Mutex<Vec<Option<u16>>> = Mutex::new(Vec::new());

fn key(code: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(code),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: OWN_INPUT,
            },
        },
    }
}

fn virtual_key(code: u16, up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    // Page keys, End, Home, arrows, Insert, Delete and media keys.
    if matches!(code, 0x21..=0x28 | 0x2D | 0x2E | 0xAD..=0xB7) {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    key(code, 0, flags)
}

fn mouse(flags: MOUSE_EVENT_FLAGS, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: OWN_INPUT,
            },
        },
    }
}

fn send(inputs: &[INPUT]) -> Result<()> {
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() {
        return Ok(());
    }
    release_held();
    Err(Error::failed(
        "Windows blocked the key press or click. The app may run as administrator.",
    ))
}

fn held() -> std::sync::MutexGuard<'static, Vec<Option<u16>>> {
    HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Release every key and mouse button Hukum is holding.
pub fn release_held() {
    let keys: Vec<_> = held().drain(..).collect();
    let ups: Vec<INPUT> = keys
        .into_iter()
        .rev()
        .map(|k| {
            k.map_or_else(
                || mouse(MOUSEEVENTF_LEFTUP, 0),
                |code| virtual_key(code, true),
            )
        })
        .collect();
    if !ups.is_empty() {
        unsafe { SendInput(&ups, size_of::<INPUT>() as i32) };
    }
}

/// Press a combination. Down and up go in one batch, so nothing stays held.
pub fn press(keys: &[u16]) -> Result<()> {
    stop::check()?;
    let batch: Vec<INPUT> = keys
        .iter()
        .map(|&k| virtual_key(k, false))
        .chain(keys.iter().rev().map(|&k| virtual_key(k, true)))
        .collect();
    *held() = keys.iter().map(|&k| Some(k)).collect();
    let result = send(&batch);
    held().clear();
    result
}

/// When `type_text` asks the caller.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Moment {
    /// Before a character. An error means it is not sent.
    Before,
    /// The key is down. An app that has fallen behind loses the letter if the
    /// key goes up too early, so wait here until the letter can be seen.
    Down,
}

/// Type one character at a time. `typed` counts sent characters, so typing
/// can go on after a pause.
pub fn type_text(
    text: &[char],
    typed: &mut usize,
    mut check: impl FnMut(Moment) -> Result<()>,
) -> Result<()> {
    while let Some(&c) = text.get(*typed) {
        stop::check()?;
        check(Moment::Before)?;
        let shown = if c == '\n' || c == '\r' {
            press(&[ENTER])?;
            check(Moment::Down)
        } else {
            let mut units = [0u16; 2];
            let units = c.encode_utf16(&mut units);
            let batch = |flags| units.iter().map(|&u| key(0, u, flags)).collect::<Vec<_>>();
            send(&batch(KEYEVENTF_UNICODE))?;
            std::thread::sleep(KEY_GAP);
            // The key goes up in any case.
            let shown = check(Moment::Down);
            send(&batch(KEYEVENTF_UNICODE | KEYEVENTF_KEYUP))?;
            shown
        };
        *typed += 1;
        shown?;
        std::thread::sleep(KEY_GAP);
    }
    Ok(())
}

fn at_point(x: i32, y: i32, inputs: &[INPUT]) -> Result<()> {
    stop::check()?;
    let mut old = POINT::default();
    let saved = unsafe { GetCursorPos(&mut old) }.is_ok();
    unsafe { SetCursorPos(x, y) }
        .map_err(|_| Error::failed("Windows did not let Hukum move the mouse. Try again."))?;
    stop::sleep(Duration::from_millis(20))?;
    let result = send(inputs);
    std::thread::sleep(Duration::from_millis(30));
    if saved {
        let _ = unsafe { SetCursorPos(old.x, old.y) };
    }
    result
}

pub fn click_at(x: i32, y: i32) -> Result<()> {
    *held() = vec![None];
    let result = at_point(
        x,
        y,
        &[mouse(MOUSEEVENTF_LEFTDOWN, 0), mouse(MOUSEEVENTF_LEFTUP, 0)],
    );
    held().clear();
    result
}

pub fn wheel_at(x: i32, y: i32, direction: Direction) -> Result<()> {
    let amount = match direction {
        Direction::Up => 120 * 3,
        Direction::Down => -120 * 3,
    };
    at_point(x, y, &[mouse(MOUSEEVENTF_WHEEL, amount)])
}

/// A tiny input that does nothing. Windows then lets Hukum change the front
/// window, which it only allows for the program that sent the last input.
pub fn nudge() {
    let _ = send(&[mouse(MOUSE_EVENT_FLAGS(0x0001), 0)]);
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolumeState {
    pub level: f32,
    pub muted: bool,
}

fn speakers() -> Option<IAudioEndpointVolume> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        device.Activate(CLSCTX_ALL, None).ok()
    }
}

pub fn read_volume() -> Option<VolumeState> {
    let volume = speakers()?;
    unsafe {
        Some(VolumeState {
            level: volume.GetMasterVolumeLevelScalar().ok()?,
            muted: volume.GetMute().ok()?.as_bool(),
        })
    }
}

pub fn press_volume(change: Volume) -> Result<()> {
    press(&[match change {
        Volume::Mute | Volume::Unmute => 0xAD,
        Volume::Down => 0xAE,
        Volume::Up => 0xAF,
        Volume::To(percent) => return set_volume(percent),
    }])
}

fn set_volume(percent: u8) -> Result<()> {
    let level = f32::from(percent.min(100)) / 100.0;
    speakers()
        .and_then(|volume| unsafe {
            volume
                .SetMasterVolumeLevelScalar(level, std::ptr::null())
                .ok()?;
            // Asking for a level means wanting to hear it.
            (percent == 0 || volume.SetMute(false, std::ptr::null()).is_ok()).then_some(())
        })
        .ok_or_else(|| Error::failed("Windows did not change the volume. Is a speaker connected?"))
}
