//! Live tests on real Windows apps. They take over the screen, so they only
//! run when asked, one app at a time:
//!
//!   cargo test -p hukum-core --test live calculator -- --ignored --nocapture
//!
//! Each test opens its own window and never touches windows already open.

// These apps outlive the test on purpose; Windows has no zombie processes.
#![allow(clippy::zombie_processes)]

use std::path::PathBuf;
use std::process::Command as Process;
use std::time::{Duration, Instant};

use hukum_core::commands::{WindowChange, parse};
use hukum_core::types::{Outcome, Snapshot, WindowId, WindowInfo};
use hukum_core::{Agent, Error, Result, stop, window};

struct Live {
    agent: Agent,
    id: WindowId,
    task: Option<stop::Task>,
    passed: usize,
    failed: Vec<String>,
}

fn temp() -> PathBuf {
    let dir = std::env::temp_dir().join("hukum-live");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

impl Live {
    /// Run `open`, then use the new window that passes `is_mine`.
    fn open(open: impl FnOnce(), is_mine: impl Fn(&WindowInfo) -> bool) -> Self {
        let agent = Agent::new().unwrap();
        let task = stop::begin_task().unwrap();
        let old = window::list();
        open();
        let id = stop::wait_for(Duration::from_secs(20), || {
            Ok(window::list()
                .into_iter()
                .find(|id| !old.contains(id) && window::describe(*id).is_ok_and(|w| is_mine(&w))))
        })
        .unwrap()
        .expect("the test window did not open (is this app already running?)");
        std::thread::sleep(Duration::from_millis(1500));
        window::activate(id).unwrap();
        Self {
            agent,
            id,
            task: Some(task),
            passed: 0,
            failed: Vec::new(),
        }
    }

    fn run(&mut self, text: &str) -> Result<Outcome> {
        window::activate(self.id)?;
        let result = self.agent.run(&parse(text)?, Some(self.id));
        let t = self.agent.timing;
        let short = match &result {
            Ok(Outcome::Choices { controls, .. }) => format!("CHOICES x{}", controls.len()),
            Ok(Outcome::Numbers(s)) => format!("NUMBERS x{}", s.useful().len()),
            other => format!("{other:?}"),
        };
        let text: String = text.chars().take(40).collect();
        println!(
            "  {text:<28} {:>4} ms + {:>4} ms  {short}",
            t.act.as_millis(),
            t.check.as_millis()
        );
        result
    }

    fn check(&mut self, what: &str, ok: bool) {
        if ok {
            self.passed += 1;
        } else {
            println!("  ^^^ FAILED: {what}");
            self.failed.push(what.into());
        }
    }

    fn done(&mut self, text: &str) {
        let ok = matches!(self.run(text), Ok(Outcome::Done(_)));
        self.check(text, ok);
    }

    fn refused(&mut self, text: &str) {
        let ok = matches!(self.run(text), Err(Error::Refused(_)));
        self.check(&format!("{text} is refused"), ok);
    }

    fn unclear(&mut self, text: &str) {
        let ok = matches!(self.run(text), Ok(Outcome::Choices { .. }));
        self.check(&format!("{text} shows choices"), ok);
    }

    fn snapshot(&mut self) -> Snapshot {
        self.agent.list(Some(self.id)).unwrap()
    }

    fn sees(&mut self, text: &str) {
        let start = Instant::now();
        let mut ok = false;
        while !ok && start.elapsed() < Duration::from_secs(3) {
            ok = self
                .snapshot()
                .controls
                .iter()
                .any(|c| c.name.contains(text));
        }
        self.check(&format!("sees \"{text}\""), ok);
    }

    fn print(&mut self) {
        let s = self.snapshot();
        println!(
            "{} | {} controls, {} useful, {} ms, complete={}",
            s.window.exe,
            s.controls.len(),
            s.useful().len(),
            s.took.as_millis(),
            s.complete
        );
        for c in s.useful() {
            println!(
                "   [{}] {:?} aid={:?} class={:?} {:?} {}",
                c.kind,
                c.name.chars().take(60).collect::<String>(),
                c.automation_id,
                c.class_name,
                c.abilities,
                c.state
            );
        }
    }

    fn finish(mut self) {
        let _ = window::activate(self.id);
        let _ = self.agent.run(
            &hukum_core::commands::Command::Window(WindowChange::Close),
            Some(self.id),
        );
        println!(
            "{} passed, {} failed {:?}",
            self.passed,
            self.failed.len(),
            self.failed
        );
        assert!(self.failed.is_empty());
    }
}

fn start(what: &str) {
    // `explorer.exe <uri>` opens Store apps and settings pages without a shell.
    Process::new("explorer.exe").arg(what).spawn().unwrap();
}

fn calculator_window() -> Live {
    Live::open(
        || start(r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
        |w| w.class_name == "ApplicationFrameWindow" && w.title == "Calculator",
    )
}

fn settings_window() -> Live {
    Live::open(
        || start("ms-settings:"),
        |w| w.class_name == "ApplicationFrameWindow",
    )
}

fn explorer_window() -> Live {
    let dir = temp().join("files");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Pictures of cats")).unwrap();
    std::fs::write(dir.join("notes.txt"), "hi").unwrap();
    std::fs::write(dir.join("harmless.bat"), "@echo ran > \"%~dp0ran.txt\"\r\n").unwrap();
    Live::open(
        || start(dir.to_str().unwrap()),
        |w| w.class_name == "CabinetWClass",
    )
}

fn notepad_window() -> Live {
    let file = temp().join("hukum-live.txt");
    std::fs::write(&file, "").unwrap();
    Live::open(
        || {
            Process::new("notepad.exe").arg(&file).spawn().unwrap();
        },
        |w| w.exe == "notepad.exe",
    )
}

fn chrome_window() -> Live {
    let page = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/pages/controls.html");
    let page = std::fs::canonicalize(page).unwrap();
    let url = format!(
        "file:///{}",
        page.to_str()
            .unwrap()
            .trim_start_matches(r"\\?\")
            .replace('\\', "/")
    );
    let chrome = std::env::var("ProgramFiles").unwrap() + r"\Google\Chrome\Application\chrome.exe";
    Live::open(
        || {
            Process::new(chrome)
                .arg(format!(
                    "--user-data-dir={}",
                    temp().join("chrome").display()
                ))
                .args([
                    "--disable-extensions",
                    "--no-first-run",
                    "--no-default-browser-check",
                    "--new-window",
                    &url,
                ])
                .spawn()
                .unwrap();
        },
        |w| w.exe == "chrome.exe" && w.class_name == "Chrome_WidgetWin_1",
    )
}

#[test]
#[ignore = "takes over the screen"]
fn probe() {
    for open in [
        calculator_window,
        settings_window,
        explorer_window,
        notepad_window,
        chrome_window,
    ] {
        let mut live = open();
        live.print();
        live.finish();
    }
}

#[test]
#[ignore = "takes over the screen"]
fn calculator() {
    let mut live = calculator_window();
    for name in ["Two", "five", "Multiply by", "Four", "Equals"] {
        live.done(&format!("click {name}"));
    }
    live.sees("Display is 100");
    live.done("maximize window");
    live.done("minimize window");
    live.unclear("click memory"); // Memory recall, add, subtract, store
    live.finish();
}

#[test]
#[ignore = "takes over the screen"]
fn settings() {
    let mut live = settings_window();
    for name in [
        "System",
        "Personalization",
        "Bluetooth & devices",
        "Accessibility",
    ] {
        live.done(&format!("click {name}"));
    }
    live.sees("Text size"); // Only on the Accessibility page.
    live.done("scroll down");
    live.unclear("click acc"); // Accounts, Accessibility
    live.finish();
}

#[test]
#[ignore = "takes over the screen"]
fn explorer() {
    let mut live = explorer_window();
    live.done("click Pictures of cats");
    live.done("click Large Icons");
    // A script must only ever be selected, never started.
    live.done("click harmless");
    std::thread::sleep(Duration::from_millis(800));
    live.check(
        "the script did not run",
        !temp().join("files").join("ran.txt").exists(),
    );
    live.refused("press enter");
    live.refused("click Delete");
    live.done("click View");
    live.done("press esc");
    live.unclear("click Details"); // the button and the view switch
    let _ = live.run("click Address Bar");
    live.refused("type powershell");
    live.check(
        "nothing was deleted",
        temp().join("files").join("notes.txt").exists(),
    );
    live.finish();
}

#[test]
#[ignore = "takes over the screen"]
fn notepad() {
    let mut live = notepad_window();
    // Notepad may restore old tabs. Only go on if our own tab is showing.
    assert!(
        window::title(live.id).contains("hukum-live"),
        "the wrong Notepad tab is open"
    );
    live.done("click File");
    live.done("press esc");
    live.done("click Edit");
    live.done("press esc");
    live.done("click View");
    live.done("press esc");
    live.done("click Text editor");
    live.done("type Hello from Hukum é😀");
    live.done("press enter");
    live.done("type second line");
    live.done("press ctrl+s");
    std::thread::sleep(Duration::from_millis(500));
    let saved = std::fs::read_to_string(temp().join("hukum-live.txt")).unwrap();
    println!("  saved: {saved:?}");
    live.check(
        "the file has both lines",
        saved.replace("\r\n", "\n").replace('\r', "\n") == "Hello from Hukum é😀\nsecond line",
    );
    if window::title(live.id).contains("hukum-live") {
        live.done("click Close Tab");
    }
    live.finish();
}

#[test]
#[ignore = "takes over the screen"]
fn chrome() {
    let mut live = chrome_window();
    live.done("click Alpha");
    live.sees("Clicked Alpha");
    live.done("click beta");
    live.sees("Clicked Beta");
    live.unclear("click Twin");
    live.refused("click Delete");
    live.sees("Clicked Beta");
    live.done("click Tick me");
    live.done("click City");
    live.done("type Hyderabad");
    live.done("type  and Delhi");
    live.refused("press enter");
    live.refused("click Secret");
    let _ = live.run("press tab");
    live.refused("type hunter2");
    live.refused("press ctrl+v");
    live.done("scroll down");
    live.done("scroll up");
    live.done("click Jump link");
    live.finish();
}

/// A real Esc press, as if from the keyboard: it does not carry Hukum's mark.
fn tap_esc() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, keybd_event,
    };
    unsafe {
        keybd_event(0x1B, 0, KEYBD_EVENT_FLAGS(0), 0);
        keybd_event(0x1B, 0, KEYEVENTF_KEYUP, 0);
    }
}

#[test]
#[ignore = "takes over the screen"]
fn esc() {
    let mut live = chrome_window();
    live.done("click City");
    // An empty box is filled in one step. Text in it means real key presses.
    live.done("type start");
    let mut slowest = Duration::ZERO;
    for round in 1..=10 {
        live.task = None; // End the old task before starting a new one.
        live.task = Some(stop::begin_task().unwrap());
        let press = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(400));
            let at = Instant::now();
            tap_esc();
            at
        });
        let long = format!("type {}", "x".repeat(4000));
        let result = live.run(&long);
        let end = Instant::now();
        let took = end - press.join().unwrap();
        slowest = slowest.max(took);
        let held = [0x10, 0x11, 0x12, 0x5B, 0x58, 0x01]
            .into_iter()
            .any(|k| unsafe {
                windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(k) < 0
            });
        live.check("no key or mouse button is still held", !held);
        live.check(
            &format!("Esc round {round}"),
            result == Err(Error::Stopped) && took < Duration::from_millis(200),
        );
    }
    println!("  slowest Esc: {} ms", slowest.as_millis());
    live.task = None; // End the old task before starting a new one.
    live.task = Some(stop::begin_task().unwrap());
    live.finish();
}

/// Not a test: a window that never answers, used by `frozen`.
#[test]
#[ignore = "helper"]
fn helper_frozen_window() {
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;
    if std::env::var("HUKUM_FROZEN").is_err() {
        return;
    }
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Hukum frozen"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            100,
            100,
            400,
            300,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let mut message = MSG::default();
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(1) {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    std::thread::sleep(Duration::from_secs(25));
}

#[test]
#[ignore = "takes over the screen"]
fn frozen() {
    let mut child = None;
    let mut live = Live::open(
        || {
            child = Process::new(std::env::current_exe().unwrap())
                .args(["helper_frozen_window", "--ignored", "--exact"])
                .env("HUKUM_FROZEN", "1")
                .spawn()
                .ok();
        },
        |w| w.title == "Hukum frozen",
    );
    for text in ["click Save", "scroll down"] {
        let start = Instant::now();
        let result = live.agent.run(&parse(text).unwrap(), Some(live.id));
        println!("  {text}: {} ms {:?}", start.elapsed().as_millis(), result);
        live.check(
            &format!("{text} does not claim success"),
            !matches!(result, Ok(Outcome::Done(_))),
        );
        live.check(
            &format!("{text} returns"),
            start.elapsed() < Duration::from_secs(5),
        );
    }
    child.unwrap().kill().unwrap();
    assert!(live.failed.is_empty(), "{:?}", live.failed);
}

/// Opening things. Closes every window it opened and leaves the rest alone.
#[test]
#[ignore = "takes over the screen"]
fn opening() {
    let mut agent = Agent::new().unwrap();
    assert!(
        !window::list()
            .into_iter()
            .any(|id| window::title(id) == "Calculator"),
        "close Calculator first, because this test closes it at the end"
    );
    let mut failed = Vec::new();
    for (text, want) in [
        ("open calculator", "done"),
        ("open calculator", "done"), // The second time it is only focused.
        ("open downloads", "done"),
        ("open bluetooth settings", "done"),
        ("open display settings", "done"),
        ("open wifi settings", "done"),
        ("volume down", "done"),
        ("volume up", "done"),
        ("open powershell", "refused"),
        ("open terminal", "refused"),
        ("open command prompt", "refused"),
        ("open registry editor", "refused"),
        ("open git bash", "refused"),
        ("open run", "refused"),
        ("open C:\\Windows\\notepad.exe", "refused"),
        ("press win+r", "refused"),
        ("open no such app", "failed"),
    ] {
        let _task = stop::begin_task().unwrap();
        let old = window::list();
        let result = parse(text).and_then(|c| agent.run(&c, None));
        let got = match &result {
            Ok(Outcome::Done(_)) => "done",
            Err(Error::Refused(_)) => "refused",
            Err(Error::Failed(_)) => "failed",
            _ => "other",
        };
        println!(
            "  {text:<30} {:>5} ms + {:>5} ms  {result:?}",
            agent.timing.act.as_millis(),
            agent.timing.check.as_millis()
        );
        if got != want {
            failed.push(text);
        }
        if text != "open calculator" || window::list().iter().all(|w| old.contains(w)) {
            for id in window::list() {
                let mine = window::describe(id).is_ok_and(|w| {
                    w.title == "Calculator"
                        || (!old.contains(&id) && w.class_name != "Shell_TrayWnd")
                });
                if mine {
                    let _ = window::request(id, WindowChange::Close);
                }
            }
            std::thread::sleep(Duration::from_millis(700));
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}
