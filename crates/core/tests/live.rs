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
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hukum_core::commands::{WindowChange, parse};
use hukum_core::prompt::{Prompt, Question};
use hukum_core::types::{Outcome, Snapshot, TaskState, WindowId, WindowInfo};
use hukum_core::{Agent, Error, Result, stop, window};

/// Stands in for the user. Says yes only to the listed actions.
#[derive(Default)]
struct Script {
    yes: Vec<String>,
    resume: bool,
    silent: bool,
    before_answer: Option<Box<dyn FnMut() + Send>>,
    asked: Vec<String>,
}

#[derive(Clone, Default)]
struct Scripted(Arc<Mutex<Script>>);

impl Prompt for Scripted {
    fn ask(&mut self, question: &Question) -> Receiver<bool> {
        let (tx, rx) = channel();
        let mut script = self.0.lock().unwrap();
        if let Some(act) = &mut script.before_answer {
            act();
        }
        let answer = match question {
            Question::Approve(request) => {
                script.asked.push(request.action.clone());
                script.yes.contains(&request.action)
            }
            Question::Resume => {
                script.asked.push("resume".into());
                script.resume
            }
        };
        if script.silent {
            std::mem::forget(tx); // Never answers.
        } else {
            tx.send(answer).unwrap();
        }
        rx
    }
}

struct Live {
    script: Scripted,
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
        let script = Scripted::default();
        let agent = Agent::with_prompt(Box::new(script.clone())).unwrap();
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
            script,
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

    /// Change how the stand-in user behaves. Forgets old questions.
    fn user(&mut self, change: impl FnOnce(&mut Script)) {
        let mut script = Script::default();
        change(&mut script);
        *self.script.0.lock().unwrap() = script;
    }

    fn asked(&self) -> Vec<String> {
        self.script.0.lock().unwrap().asked.clone()
    }

    /// A new task, as after an Esc.
    fn rearm(&mut self) {
        self.task = None; // End the old task before starting a new one.
        self.task = Some(stop::begin_task().unwrap());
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
    live.user(|u| u.yes = vec!["click \"Alpha\"".into(), "click \"Beta\"".into()]);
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
        live.rearm();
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
    live.rearm();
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
    // This test closes the app at the end, so use one that is not open yet.
    let app = ["Calculator", "Character Map"]
        .into_iter()
        .find(|app| {
            !window::list()
                .into_iter()
                .any(|id| window::title(id) == *app)
        })
        .expect("close Calculator or Character Map first");
    let open_app = format!("open {}", app.to_lowercase());
    let mut failed = Vec::new();
    for (text, want) in [
        (open_app.as_str(), "done"),
        (open_app.as_str(), "done"), // The second time it is only focused.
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
        if text != open_app || window::list().iter().all(|w| old.contains(w)) {
            for id in window::list() {
                let mine = window::describe(id).is_ok_and(|w| {
                    w.title == app || (!old.contains(&id) && w.class_name != "Shell_TrayWnd")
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

/// A real key or click, as if from the user: it does not carry Hukum's mark.
fn tap_harmless_key() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, keybd_event,
    };
    const F15: u8 = 0x7E;
    unsafe {
        keybd_event(F15, 0, KEYBD_EVENT_FLAGS(0), 0);
        keybd_event(F15, 0, KEYEVENTF_KEYUP, 0);
    }
}

fn later(ms: u64, act: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ms));
        act();
    });
}

#[test]
#[ignore = "takes over the screen"]
fn approval() {
    const DELETE: &str = "click \"Delete\"";
    let mut live = chrome_window();

    // No, silence and a closed prompt all mean no.
    live.refused("click Delete");
    live.check("it asked once", live.asked() == [DELETE]);
    live.agent.approval_limit = Duration::from_secs(1);
    live.user(|u| u.silent = true);
    let start = Instant::now();
    live.refused("click Delete");
    live.check(
        "it expired after its limit",
        start.elapsed() >= Duration::from_secs(1),
    );
    live.agent.approval_limit = Duration::from_secs(60);
    live.sees("Nothing clicked");

    // The window title changes while the question is open.
    let id = live.id;
    live.user(|u| {
        u.yes = vec![DELETE.into()];
        u.before_answer = Some(Box::new(move || {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::SetWindowTextW;
            let _ = unsafe { SetWindowTextW(HWND(id as *mut _), windows::core::w!("Other")) };
        }));
    });
    let old = window::title(id);
    let result = live.run("click Delete");
    live.check(
        "a changed title ends the approval",
        matches!(result, Err(Error::Paused(_))),
    );
    let title = windows::core::HSTRING::from(old);
    unsafe {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::SetWindowTextW;
        let _ = SetWindowTextW(HWND(id as *mut _), &title);
    }

    // The button moves while the question is open.
    live.user(|u| {
        u.yes = vec![DELETE.into()];
        u.before_answer = Some(Box::new(move || {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::*;
            let b = window::bounds(id);
            let flags = SWP_NOSIZE | SWP_NOZORDER;
            unsafe {
                SetWindowPos(
                    HWND(id as *mut _),
                    None,
                    b.left + 60,
                    b.top + 40,
                    0,
                    0,
                    flags,
                )
            }
            .unwrap();
            std::thread::sleep(Duration::from_millis(300));
        }));
    });
    let _ = window::request(id, WindowChange::Minimize);
    window::activate(id).unwrap();
    let result = live.run("click Delete");
    live.check(
        "a moved button ends the approval",
        matches!(result, Err(Error::Paused(_))),
    );
    live.sees("Nothing clicked");

    // Esc while the question is open.
    live.user(|u| u.silent = true);
    later(300, tap_esc);
    let result = live.run("click Delete");
    live.check("Esc ends the question", result == Err(Error::Stopped));
    live.check(
        "the state is Stopped",
        live.agent.state() == TaskState::Stopped,
    );
    live.rearm();
    live.sees("Nothing clicked");

    // Yes runs it, once per question.
    live.user(|u| u.yes = vec![DELETE.into()]);
    live.done("click Delete");
    live.sees("Clicked Delete");
    let _ = live.run("click Delete");
    live.check("every action asks again", live.asked() == [DELETE, DELETE]);

    // Unknown buttons ask, ordinary ones do not, blocked ones never ask.
    live.user(|u| u.yes = vec!["click \"Alpha\"".into()]);
    live.done("click Alpha");
    live.done("click Tick me");
    live.done("click City");
    live.refused("click Secret");
    live.check(
        "only the unknown button asked",
        live.asked() == ["click \"Alpha\""],
    );
    live.finish();
}

#[test]
#[ignore = "takes over the screen"]
fn takeover() {
    let mut live = chrome_window();
    live.done("click City");
    live.done("type start");
    let text = "abcdefghij".repeat(6);
    let read = |live: &Live| {
        let mut screen = hukum_core::screen::Screen::new().unwrap();
        screen.focused_text(live.id).unwrap().unwrap_or_default()
    };

    // A key press pauses. After "go on" the text is complete, not doubled.
    live.user(|u| u.resume = true);
    later(400, tap_harmless_key);
    live.done(&format!("type {text}"));
    live.check("it asked to go on", live.asked() == ["resume"]);
    let now = read(&live);
    live.check("nothing is lost or doubled", now == format!("start{text}"));

    // Without "go on" it stays stopped.
    live.user(|_| {});
    later(400, tap_harmless_key);
    let result = live.run(&format!("type {text}"));
    live.check("it stopped", matches!(result, Err(Error::Paused(_))));
    live.check(
        "the state is Paused",
        live.agent.state() == TaskState::Paused,
    );
    let part = read(&live).len();
    std::thread::sleep(Duration::from_millis(500));
    live.check("no more text arrives", read(&live).len() == part);

    // A real click in an empty part of the page.
    let (x, y) = window::bounds(live.id).center();
    let click = move || unsafe {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, SetCursorPos};
        let mut old = windows::Win32::Foundation::POINT::default();
        let _ = GetCursorPos(&mut old);
        SetCursorPos(x, y + 100).unwrap();
        mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
        mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
        std::thread::sleep(Duration::from_millis(30));
        let _ = SetCursorPos(old.x, old.y);
    };
    live.user(|u| u.resume = true);
    later(400, click);
    let result = live.run(&format!("type {text}"));
    live.check("a click pauses", live.asked() == ["resume"]);
    live.check(
        "a new place gets no text",
        matches!(result, Err(Error::Paused(_))),
    );

    // Moving the mouse is not a takeover.
    live.done("click City");
    live.user(|_| {});
    later(200, || unsafe {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        for step in [3, -3, 3, -3] {
            mouse_event(MOUSEEVENTF_MOVE, step, step, 0, 0);
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    live.done(&format!("type {text}"));
    live.check("moving the mouse did not ask", live.asked().is_empty());

    // The page itself jumps to the password field in the middle of typing.
    live.done("click Trap");
    live.done("type start");
    let result = live.run(&format!("type {text}"));
    live.check(
        "typing stops at a jump",
        matches!(result, Err(Error::Paused(_))),
    );
    let snapshot = live.snapshot();
    let secret = snapshot
        .controls
        .iter()
        .find(|c| c.name == "Secret")
        .unwrap();
    live.check("the jump was to the password field", secret.focused);
    live.done("click Trap");
    let kept = read(&live);
    println!("  Trap holds {kept:?}");
    live.check(
        "no letter went to the password field",
        kept == "startabcdefg",
    );
    live.done("click City");

    // Keys in Hukum's own window do not count either.
    stop::set_own_window(Some(live.id));
    later(200, tap_harmless_key);
    live.done(&format!("type {text}"));
    live.check("Hukum's own window did not ask", live.asked().is_empty());
    stop::set_own_window(None);
    live.finish();
}
