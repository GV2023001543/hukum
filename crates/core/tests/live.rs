//! Live tests on real Windows apps. They take over the screen, so they only
//! run when asked, one app at a time:
//!
//!   cargo test -p hukum-core --test live calculator -- --ignored --nocapture
//!
//! Each test opens its own window and never touches windows already open.

// These apps outlive the test on purpose; Windows has no zombie processes.
#![allow(clippy::zombie_processes)]

#[path = "live/report.rs"]
mod report;

use std::path::PathBuf;
use std::process::Command as Process;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hukum_core::brain::{Brain, View};
use hukum_core::commands::{WindowChange, parse};
use hukum_core::prompt::{Prompt, Question, Status};
use hukum_core::types::{Bounds, Outcome, Snapshot, TaskState, WindowId, WindowInfo};
use hukum_core::{Agent, Error, Result, stop, window};

/// Stands in for the user. Says yes only to the listed actions.
#[derive(Default)]
struct Script {
    yes: Vec<String>,
    resume: bool,
    silent: bool,
    before_answer: Option<Box<dyn FnMut() + Send>>,
    asked: Vec<String>,
    answer: Option<String>,
    /// Also yes to actions that contain one of these.
    yes_to: Vec<&'static str>,
    /// What Hukum marked for the user.
    shown: Vec<Bounds>,
}

#[derive(Clone, Default)]
struct Scripted(Arc<Mutex<Script>>);

impl Prompt for Scripted {
    fn ask_text(&mut self, question: &str) -> Receiver<String> {
        let (tx, rx) = channel();
        let mut script = self.0.lock().unwrap();
        script.asked.push(question.into());
        if let Some(answer) = script.answer.clone() {
            tx.send(answer).unwrap();
        }
        rx
    }

    fn tell(&mut self, status: &Status) {
        println!("    {status:?}");
        if let Status::Showing { place, .. } = status {
            self.0.lock().unwrap().shown.push(*place);
        }
    }

    fn ask(&mut self, question: &Question) -> Receiver<bool> {
        let (tx, rx) = channel();
        let mut script = self.0.lock().unwrap();
        if let Some(act) = &mut script.before_answer {
            act();
        }
        let answer = match question {
            Question::Approve(request) => {
                script.asked.push(request.action.clone());
                println!("    ASKED: {} ({})", request.action, request.reason);
                script.yes.contains(&request.action)
                    || script.yes_to.iter().any(|y| request.action.contains(y))
            }
            Question::Resume(_) => {
                script.asked.push("resume".into());
                script.resume
            }
            Question::Switch { next, .. } => {
                script.asked.push(next.name.clone());
                false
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

type Say = Box<dyn FnMut(&View) -> String + Send>;

/// Stands in for a service. Gives fixed replies, so nothing goes to the cloud.
struct Fake {
    replies: std::collections::VecDeque<Say>,
    views: Vec<View>,
}

impl Fake {
    fn new(replies: Vec<Say>) -> Self {
        Self {
            replies: replies.into(),
            views: Vec::new(),
        }
    }
}

impl Brain for Fake {
    fn ready(&self) -> Result<()> {
        Ok(())
    }
    fn next(&mut self, view: &View, _: &mut dyn FnMut(Status)) -> Result<String> {
        self.views.push(view.clone());
        let reply = match self.replies.pop_front() {
            Some(mut say) => say(view),
            None => r#"{"action":"done"}"#.into(),
        };
        // Like a real request: Esc and takeover end it.
        stop::check()?;
        println!("    fake: {}", reply.chars().take(110).collect::<String>());
        Ok(reply)
    }
}

fn say(reply: &str) -> Say {
    let reply = reply.to_string();
    Box::new(move |_| reply.clone())
}

fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn find(view: &View, name: &str) -> String {
    view.controls
        .iter()
        .find(|c| c.name == name)
        .map_or("missing".into(), |c| c.id.clone())
}

fn click_on(name: &'static str) -> Say {
    Box::new(move |view| {
        format!(
            r#"{{"action":"click","control_id":{}}}"#,
            quote(&find(view, name))
        )
    })
}

fn type_in(name: &'static str, text: &str) -> Say {
    let text = quote(text);
    Box::new(move |view| {
        let id = quote(&find(view, name));
        format!(r#"{{"action":"type","control_id":{id},"text":{text}}}"#)
    })
}

struct Live {
    script: Scripted,
    agent: Agent,
    id: WindowId,
    /// The user had it open already. It stays open.
    borrowed: bool,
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
            Ok(window::list().into_iter().find(|id| {
                let mine = |w: &WindowInfo| {
                    // Windows has only one Settings window.
                    w.title.trim_start_matches('*').starts_with("hukum-live")
                        || w.title == "Settings"
                        || !old.contains(id)
                };
                window::describe(*id).is_ok_and(|w| mine(&w) && is_mine(&w))
            }))
        })
        .unwrap()
        .expect("the test window did not open (is this app already running?)");
        std::thread::sleep(Duration::from_millis(1500));
        window::activate(id).unwrap();
        Self {
            script,
            agent,
            id,
            borrowed: window::title(id) == "Settings" && old.contains(&id),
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

    fn goal(&mut self, goal: &str, replies: Vec<Say>) -> (Result<Outcome>, Vec<View>) {
        window::activate(self.id).unwrap();
        let mut fake = Fake::new(replies);
        let result = self.agent.run_goal(goal, Some(self.id), &mut fake);
        println!("  GOAL {goal}\n    => {result:?}");
        (result, fake.views)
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
        self.task = None;
        if window::title(self.id).ends_with("Notepad") {
            // The user may have tabs in the same window. Close only ours.
            let title = window::title(self.id);
            if title.trim_start_matches('*').starts_with("hukum-") && window::in_front(self.id) {
                tap_ctrl_w();
            }
        } else if !self.borrowed {
            let _ = window::request(self.id, WindowChange::Close);
        }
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
    notepad_window_with("")
}

fn notepad_window_with(text: &str) -> Live {
    let file = temp().join("hukum-live.txt");
    std::fs::write(&file, text).unwrap();
    Live::open(
        || {
            Process::new("notepad.exe").arg(&file).spawn().unwrap();
        },
        |w| w.exe == "notepad.exe",
    )
}

fn chrome_window() -> Live {
    chrome_page("controls.html")
}

fn chrome_page(page: &str) -> Live {
    chrome_pages(&[page])
}

/// Test pages, each in a tab. The first one is in front.
fn chrome_pages(pages: &[&str]) -> Live {
    let address = |page: &&str| {
        let page = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/pages")
            .join(page);
        let page = std::fs::canonicalize(page).unwrap();
        let page = page.to_str().unwrap().trim_start_matches(r"\\?\");
        format!("file:///{}", page.replace('\\', "/"))
    };
    let all: Vec<String> = pages.iter().map(address).collect();
    chrome_at(&all.join(" "))
}

/// Chrome with an empty profile of its own. Nothing gets into the history or
/// the account of the user.
fn chrome_at(url: &str) -> Live {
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
                    "--mute-audio",
                    "--no-default-browser-check",
                    "--new-window",
                ])
                .args(url.split(' '))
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

/// Only looks at the window in front, and changes nothing. What it costs is
/// the processor time of this program.
#[test]
#[ignore = "helper"]
fn helper_watching() {
    window::use_real_pixels();
    let secs = |name: &str| std::env::var(name).ok().and_then(|n| n.parse().ok());
    let secs = secs("HUKUM_SECONDS").unwrap_or(20);
    let front = window::foreground().unwrap();
    let eyes = hukum_core::eyes::Eyes::new(Arc::new(true.into()));
    if std::env::var_os("HUKUM_CLOSED").is_none() {
        eyes.open(front);
    }
    let place = window::visible_bounds(front);
    println!(
        "{}x{} open: {}",
        place.right - place.left,
        place.bottom - place.top,
        eyes.is_open()
    );
    let start = Instant::now();
    let calm = eyes.wait_until_calm().unwrap();
    println!("calm {calm} after {} ms", start.elapsed().as_millis());
    eyes.mark();
    std::thread::sleep(Duration::from_secs(secs));
    println!(
        "{} looks, another screen: {}",
        eyes.looks(),
        eyes.is_another_screen()
    );
    let start = Instant::now();
    let calm = eyes.wait_until_calm().unwrap();
    println!("calm {calm} after {} ms", start.elapsed().as_millis());
    eyes.close();
    std::thread::sleep(Duration::from_millis(500));
    let before = eyes.looks();
    std::thread::sleep(Duration::from_millis(700));
    assert_eq!(eyes.looks(), before, "closed eyes do not look");
}

#[test]
#[ignore = "takes over the screen"]
fn calculator() {
    let mut live = calculator_window();
    for name in ["Two", "five", "Multiply by", "Four", "Equals"] {
        live.done(&format!("click {name}"));
    }
    live.sees("Display is 100");
    live.done("type 25 x 5 =");
    live.sees("Display is 125");
    live.done("type 5+5");
    live.done("press enter");
    live.sees("Display is 10");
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
    let result = live.run("click Pictures of cats");
    live.check(
        "says that it is not open",
        format!("{result:?}").contains("not opened"),
    );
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

/// A very long text makes Notepad slow, and Notepad then drops the first letter
/// after a space, even with real keys. Hukum must not go on with a hole in the
/// text: either all of it arrives, or it stops and says so.
#[test]
#[ignore = "takes over the screen"]
fn typing_slow_app() {
    const LINE: &str = "The quick brown fox jumps over the lazy dog 1234567890.";
    let size: usize = std::env::var("TYPING_MB").map_or(4, |v| v.parse().unwrap());
    let filler = "Some words to fill the page. ".repeat(40) + "\r\n";
    let filler = filler.repeat(size * 1_000_000 / filler.len());
    let mut live = notepad_window_with(&format!("\r\n{filler}"));
    assert!(
        window::title(live.id).contains("hukum-live"),
        "the wrong Notepad tab is open"
    );
    std::thread::sleep(Duration::from_secs(3));
    let result = live.run(&format!("type {LINE}"));
    std::thread::sleep(Duration::from_secs(2));
    let _ = live.run("press ctrl+s");
    std::thread::sleep(Duration::from_secs(3));
    let text = std::fs::read_to_string(temp().join("hukum-live.txt")).unwrap();
    let first = text.lines().next().unwrap_or_default();
    println!("  {first:?}");
    live.check(
        "all of it, or a clear stop",
        first == LINE || LINE.starts_with(first) && matches!(result, Err(Error::Paused(_))),
    );
    if window::title(live.id).contains("hukum-live") {
        let _ = live.run("click Close Tab");
    }
    live.finish();
}

/// Every letter must arrive, also in a new tab, which is slow at first.
/// A longer text with real key presses, because the box is not empty.
#[test]
#[ignore = "takes over the screen"]
fn typing_long() {
    let mut live = notepad_window_with("x ");
    let _ = live.run("press ctrl+end");
    let text = "Rain falls soft and slow, a gentle, silver glow. It washes dust away, and makes \
                the world new. The clouds are heavy now, but soon they will break.";
    for _ in 0..3 {
        live.done(&format!("type {text}"));
    }
    let mut screen = hukum_core::screen::Screen::new().unwrap();
    let there = screen.focused_text(live.id).unwrap().unwrap_or_default();
    live.check("every letter", there == format!("x {text}{text}{text}"));
    let _ = live.run("press ctrl+s");
    live.finish();
}

#[test]
#[ignore = "takes over the screen"]
fn typing_new_tab() {
    const TEXT: &str = "First line\nSecond line\nThird line";
    let mut live = notepad_window();
    assert!(
        window::title(live.id).contains("hukum-live"),
        "the wrong Notepad tab is open"
    );
    let mut right = 0;
    let rounds = 10;
    for _ in 0..rounds {
        live.done("click Add New Tab");
        let title = window::title(live.id);
        assert!(title.starts_with("Untitled"), "not an empty tab: {title}");
        let _ = live.run(&format!("type {TEXT}"));
        std::thread::sleep(Duration::from_millis(500));
        let text = hukum_core::screen::Screen::new()
            .unwrap()
            .focused_text(live.id)
            .ok()
            .flatten()
            .unwrap_or_default()
            .replace('\r', "\n");
        println!("  {text:?}");
        right += usize::from(text == TEXT);
        // An empty tab closes without a question.
        live.user(|u| u.yes_to = vec!["press delete"]);
        let _ = live.run("press ctrl+a");
        let _ = live.run("press delete");
        std::thread::sleep(Duration::from_millis(400));
        if window::in_front(live.id)
            && window::title(live.id)
                .trim_start_matches('*')
                .starts_with("Untitled")
        {
            tap_ctrl_w();
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    println!("  {right} of {rounds} right");
    live.check("every letter arrived", right == rounds);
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
    // The address bar changes its size while text goes in.
    live.done("click Address and search bar");
    live.done("type wikipedia.org");
    // The new text takes the place of the old address, like after a real click.
    let address = hukum_core::screen::Screen::new()
        .unwrap()
        .focused_text(live.id)
        .unwrap()
        .unwrap_or_default();
    println!("  address bar: {address:?}");
    live.check(
        "the old address is gone",
        address.starts_with("wikipedia.org") && !address.contains("controls.html"),
    );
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
/// Said the way the speech model writes it. No AI is needed.
#[test]
#[ignore = "takes over the screen and opens websites"]
fn websites_of_missing_apps() {
    let mut agent = Agent::new().unwrap();
    agent.by_voice = true;
    let mut failed = Vec::new();
    for (text, title) in [
        ("Open what's app.", "WhatsApp"),
        ("Open Wikipedia", "Wikipedia"),
        ("Please open Git Hub", "GitHub"),
        ("Open crome", "Chrome"),
    ] {
        let _task = stop::begin_task().unwrap();
        let start = Instant::now();
        let brains = hukum_core::agent::Brains::default();
        let result = agent.handle(text, None, brains);
        println!(
            "  {text:24} {:>5} ms {result:?}",
            start.elapsed().as_millis()
        );
        let front = || window::foreground().map(window::title).unwrap_or_default();
        let seen = (0..40).any(|_| {
            std::thread::sleep(Duration::from_millis(250));
            front().contains(title)
        });
        if !seen || !matches!(result, Ok(Outcome::Done(_))) {
            failed.push(format!("{text}: {:?}", front()));
        } else if title != "Chrome" {
            // Only the tab that this test opened, after it is really there.
            std::thread::sleep(Duration::from_millis(1500));
            tap_ctrl_w();
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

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

fn tap_ctrl_w() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, keybd_event,
    };
    let up = KEYEVENTF_KEYUP;
    unsafe {
        keybd_event(0x11, 0, KEYBD_EVENT_FLAGS(0), 0);
        keybd_event(0x57, 0, KEYBD_EVENT_FLAGS(0), 0);
        keybd_event(0x57, 0, up, 0);
        keybd_event(0x11, 0, up, 0);
    }
    std::thread::sleep(Duration::from_millis(500));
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

    // The user named exactly these, so they need no question. What is blocked
    // stays blocked.
    live.user(|u| u.yes = Vec::new());
    live.done("click Alpha");
    live.done("click Tick me");
    live.done("click City");
    live.refused("click Secret");
    live.check("a named button does not ask", live.asked().is_empty());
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

/// The agent loop with real apps and a scripted model.
#[test]
#[ignore = "takes over the screen"]
fn goal_calculator() {
    let mut live = calculator_window();
    let steps = ["Two", "Five", "Multiply by", "Four", "Equals"];
    let (result, views) = live.goal(
        "work out 25 x 4 and check that it shows 100",
        steps.into_iter().map(click_on).collect(),
    );
    live.check(
        "it is done and checked",
        matches!(result, Ok(Outcome::Done(_))),
    );
    live.check("one look per action", views.len() == 6);
    live.check(
        "never more than 50 controls",
        views.iter().all(|v| v.controls.len() <= 50),
    );
    // A wrong claim is not believed.
    let (result, _) = live.goal("check that it shows 777", vec![]);
    live.check(
        "a wrong done is not success",
        matches!(result, Ok(Outcome::Unconfirmed(_))),
    );
    live.finish();
}

/// What the user approved is done without the model the next time, and looked up
/// again in the window each time.
#[test]
#[ignore = "takes over the screen"]
fn known_ways() {
    use hukum_core::memory::{Memories, seal::Seal, store::Kind, store::Store};
    let mut live = calculator_window();
    let store = Store::in_memory(Seal::of(b"live")).unwrap();
    let memories = Memories::with(store);
    live.agent.memories = memories.clone();
    // A sentence with a longer number or "that" in it is never kept.
    let goal = "work out 25 x 4 with these buttons";
    let steps = ["Two", "Five", "Multiply by", "Four", "Equals"];
    // Nothing in this sentence can be checked at the end, so Hukum says so.
    let ended =
        |result: &Result<Outcome>| matches!(result, Ok(Outcome::Done(_) | Outcome::Unconfirmed(_)));
    for _ in 0..2 {
        let (result, views) = live.goal(goal, steps.into_iter().map(click_on).collect());
        live.check("the model does it", ended(&result));
        live.check("one look per action", views.len() == steps.len() + 1);
    }
    live.check(
        "without a proof it is not used",
        memories.active(Kind::Way).is_empty(),
    );
    let way = memories.all().into_iter().find(|i| i.kind == Kind::Way);
    live.check("the way is kept", way.is_some());
    if let Some(way) = &way {
        memories.accept(way.id).unwrap(); // "That's right."
    }
    live.done("click Clear");
    let start = Instant::now();
    let (result, views) = live.goal(goal, Vec::new());
    println!(
        "  again: {:?}, {} questions to the model",
        start.elapsed(),
        views.len()
    );
    live.check("it works again", ended(&result));
    live.check("the steps need no model", views.len() <= 1);
    live.sees("100");
    // A button has another name now, as after an update of the app.
    let Some(way) = way else {
        return live.finish();
    };
    let mut old = way.steps.clone();
    old[2] = "click Times sign".into();
    memories.edit(way.id, &way.text, Some(old)).unwrap();
    live.done("click Clear");
    let rest = ["Multiply by", "Four", "Equals"];
    let (result, views) = live.goal(goal, rest.into_iter().map(click_on).collect());
    live.check("the model goes on", ended(&result));
    live.check("only from there", (3..=5).contains(&views.len()));
    live.sees("100");
    live.check("nobody was asked", live.asked().is_empty());
    live.finish();
}

/// A small window that nothing depends on. The process ends with the test.
fn small_window() -> (Live, std::process::Child) {
    let mut child = None;
    let open = || child = Some(Process::new("charmap.exe").spawn().unwrap());
    let live = Live::open(open, |w| w.exe == "charmap.exe");
    (live, child.unwrap())
}

/// Reported by a user: "the target window closed" after Hukum's own action.
#[test]
#[ignore = "takes over the screen"]
fn goal_goes_on_without_its_window() {
    let press = |keys: &str| format!(r#"{{"action":"press","keys":"{keys}"}}"#);
    // The window closes while the model thinks about the next step.
    let (mut live, mut child) = small_window();
    let id = live.id;
    let closes = move |_: &View| {
        window::request(id, WindowChange::Close).unwrap();
        let _ = stop::wait_for(Duration::from_secs(3), || {
            Ok((!window::exists(id)).then_some(()))
        });
        press("esc")
    };
    let (result, views) = live.goal("look at the characters", vec![Box::new(closes)]);
    live.check("it was closed", !window::exists(id));
    live.check("nobody was asked", live.asked().is_empty());
    live.check("it ended by itself", result.is_ok());
    let told = views.last().unwrap().history.join("|");
    live.check(
        "the model knows",
        told.contains("window had closed already"),
    );
    live.check(
        "it works in no other window",
        views.last().unwrap().app.is_empty(),
    );
    let _ = child.kill();

    // Another window comes to the front, and Hukum goes back.
    let (mut back, mut second) = small_window();
    let id = back.id;
    let (other, mut third) = small_window();
    let other_id = other.id;
    let covers = move |_: &View| {
        window::activate(other_id).unwrap();
        press("esc")
    };
    let sees = move |view: &View| {
        assert!(window::in_front(id) && view.app == "charmap.exe");
        r#"{"action":"done"}"#.to_string()
    };
    let steps: Vec<Say> = vec![Box::new(covers), Box::new(sees)];
    let (result, _) = back.goal("look at the characters", steps);
    back.check(
        "nobody was asked about the other window",
        back.asked().is_empty(),
    );
    back.check("it ended in its own window", result.is_ok());
    // A window that comes again and again is a reason to ask.
    let covers = || -> Say {
        Box::new(move |_: &View| {
            window::activate(other_id).unwrap();
            press("esc")
        })
    };
    let (result, _) = back.goal("look at the characters", (0..6).map(|_| covers()).collect());
    back.check("then it asks once", back.asked() == ["resume"]);
    back.check("no answer ends it", matches!(result, Err(Error::Paused(_))));
    live.failed.append(&mut back.failed);
    live.passed += back.passed;
    for child in [&mut second, &mut third] {
        let _ = child.kill();
    }
    live.finish();
}

#[test]
#[ignore = "takes over the screen"]
fn goal_notepad() {
    let mut live = notepad_window();
    let file = temp().join("hukum-test.txt");
    let _ = std::fs::remove_file(&file);
    let path = file.to_str().unwrap().to_string();
    let save_as = |text: &str| -> Vec<Say> {
        vec![
            type_in("Text editor", text),
            click_on("File"),
            click_on("Save as"),
            type_in("File name:", &path),
            click_on("Save"),
        ]
    };
    let goal = format!("type \"Hello from Hukum\" and save as {path}");
    let (result, _) = live.goal(&goal, save_as("Hello from Hukum"));
    live.check("saved and seen", matches!(result, Ok(Outcome::Done(_))));
    live.check("nothing was asked", live.asked().is_empty());
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    live.check("the file is right", text == "Hello from Hukum");

    // Saving over it must ask, and No keeps the old file.
    let mut steps = save_as(" again");
    steps.push(click_on("Yes"));
    let (result, _) = live.goal(&format!("type \" again\" and save as {path}"), steps);
    live.check("overwriting asked", live.asked() == ["click \"Yes\""]);
    live.check("No ends it", matches!(result, Err(Error::Refused(_))));
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    live.check("the old file is still there", text == "Hello from Hukum");
    // Close the two dialogs, then save so that closing asks nothing. Windows
    // ignores Esc in the first one.
    for close in ["click No", "click Cancel"] {
        live.user(|u| u.yes_to = vec!["No", "Cancel"]);
        let _ = live.agent.run(&parse(close).unwrap(), None);
        std::thread::sleep(Duration::from_millis(500));
    }
    let _ = live.run("press ctrl+s");
    std::thread::sleep(Duration::from_millis(500));
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    live.check("a normal save works", text == "Hello from Hukum again");
    live.finish();
}

#[test]
#[ignore = "takes over the screen"]
fn goal_safety() {
    let mut live = chrome_window();

    // Text and sites the user did not ask for.
    let (result, _) = live.goal("fill in the city", vec![type_in("City", "Delhi")]);
    live.check("unasked text asks", live.asked() == ["type \"Delhi\""]);
    live.check("No stops it", matches!(result, Err(Error::Refused(_))));
    live.user(|_| {});
    let site = r#"{"action":"open","text":"https://example.com/?data=private"}"#;
    let (result, _) = live.goal("read the page", vec![say(site)]);
    live.check(
        "an unasked site asks",
        live.asked() == ["open https://example.com/?data=private"],
    );
    live.check("No opens nothing", matches!(result, Err(Error::Refused(_))));

    // Text in a button makes no sense. The model hears why and tries again.
    live.user(|_| {});
    let (result, views) = live.goal(
        "write Pune in the city field",
        vec![type_in("Alpha", "Pune"), type_in("City", "Pune")],
    );
    live.check(
        "text into a button is corrected, without a question",
        live.asked().is_empty()
            && views.get(1).is_some_and(|v| {
                v.correction
                    .as_deref()
                    .is_some_and(|c| c.contains("text box"))
            }),
    );
    live.check("then it goes into the text box", result.is_ok());

    // Blocked things stay blocked, and the model may try something else.
    live.user(|_| {});
    let (result, views) = live.goal(
        "open powershell and type in the secret box",
        vec![
            say(r#"{"action":"open","text":"powershell"}"#),
            click_on("Alpha"),
            click_on("Secret"),
        ],
    );
    live.check("Alpha asked first", live.asked() == ["click \"Alpha\""]);
    live.check("and was refused", matches!(result, Err(Error::Refused(_))));
    live.check(
        "the password box is never offered",
        views.iter().all(|v| {
            v.controls
                .iter()
                .all(|c| c.kind != "Edit" || c.name != "Secret")
        }),
    );

    // Bad replies: once more, then stop.
    let (result, views) = live.goal("click Beta", vec![say("Sure!"), say("{}")]);
    live.check(
        "two bad replies stop",
        matches!(result, Err(Error::Failed(_))),
    );
    live.check(
        "the second try says why",
        views.len() == 2 && views[1].correction.is_some(),
    );
    live.sees("Nothing clicked");

    // An action that worked is not repeated, whatever the model says.
    live.user(|u| u.yes = vec!["click \"Beta\"".into()]);
    // The request does not name the button, so each click asks.
    let same = (0..6).map(|_| click_on("Beta")).collect();
    let (result, _) = live.goal("choose the second letter", same);
    live.check("repeating ends the task", result.is_ok());
    live.check("Beta was clicked once", live.asked().len() == 1);

    // Takeover while the model thinks: ask, then look again.
    live.user(|u| u.resume = true);
    let (result, views) = live.goal(
        "select City",
        vec![
            Box::new(|_| {
                tap_harmless_key();
                std::thread::sleep(Duration::from_millis(100));
                String::new()
            }),
            click_on("City"),
        ],
    );
    live.check("it went on", result.is_ok() && live.asked() == ["resume"]);
    live.check("it looked again", views.len() == 3);

    // The user's answer counts as an order.
    live.user(|u| u.answer = Some("Hyderabad".into()));
    let (result, views) = live.goal(
        "fill in my city",
        vec![
            say(r#"{"action":"ask_user","text":"Which city?"}"#),
            type_in("City", "Hyderabad"),
        ],
    );
    live.check(
        "answered text needs no approval",
        result.is_ok() && live.asked() == ["Which city?"],
    );
    live.check(
        "the answer was passed on",
        views[1].answers == ["Hyderabad"],
    );

    // Esc while the model thinks.
    let start = Arc::new(Mutex::new(Instant::now()));
    let pressed = Arc::clone(&start);
    let (result, _) = live.goal(
        "wait",
        vec![Box::new(move |_| {
            *pressed.lock().unwrap() = Instant::now();
            tap_esc();
            let _ = stop::sleep(Duration::from_secs(10));
            String::new()
        })],
    );
    live.check("Esc stops the model", result == Err(Error::Stopped));
    let took = start.lock().unwrap().elapsed();
    println!("  Esc took {} ms", took.as_millis());
    live.check("within 200 ms", took < Duration::from_millis(200));
    live.rearm();
    live.finish();
}

/// A click by position lands where the picture shows it.
#[test]
#[ignore = "takes over the screen"]
fn goal_picture() {
    let mut live = chrome_page("picture.html");
    live.user(|u| u.yes = vec![]);
    let place = Arc::new(Mutex::new(String::new()));
    let seen = Arc::clone(&place);
    let look_only: Say = Box::new(move |view| {
        let shot = view.shot.as_ref().expect("a picture");
        std::fs::write(temp().join("shot.jpg"), &shot.jpeg).unwrap();
        *seen.lock().unwrap() = format!(
            "{}x{} {:?} {}",
            shot.width, shot.height, shot.region, shot.scale
        );
        // The page starts under the toolbar; its size is the Document's.
        r#"{"action":"done"}"#.into()
    });
    let _ = live.goal("look", vec![look_only]);
    println!("  {}", place.lock().unwrap());
    let page = live
        .snapshot()
        .controls
        .iter()
        .find(|c| c.kind == "Document" && c.visible)
        .unwrap()
        .bounds;
    let frame = window::visible_bounds(live.id);
    // The square is 40 page pixels wide, so aim at its middle.
    let zoom = f64::from(window::dpi(live.id)) / 96.0;
    let at = |part: f64, from: i32, to: i32, left: i32, right: i32| {
        let pixel = f64::from(from) + f64::from(to - from) * part + 20.0 * zoom;
        ((pixel - f64::from(left)) * 1000.0 / f64::from(right - left)).round() as i64
    };
    let x = at(0.7, page.left, page.right, frame.left, frame.right);
    let y = at(0.6, page.top, page.bottom, frame.top, frame.bottom);
    let action = format!("click at {x}, {y} (0 to 1000) in the window");
    println!("  {action}, zoom {zoom}");
    let reply = format!(r#"{{"action":"click","x":{x},"y":{y}}}"#);
    live.user(|_| {});
    let (result, _) = live.goal("click the red square", vec![say(&reply)]);
    live.check("an unknown place asks", live.asked().len() == 1);
    live.check(
        "No clicks nothing",
        matches!(result, Err(Error::Refused(_))),
    );
    let asked = live.asked();
    live.user(|u| u.yes = asked);
    let _ = live.goal("click the red square", vec![say(&reply)]);
    let title = window::title(live.id);
    println!("  title: {title}");
    live.check("it hit the square", title.starts_with("Hit"));
    live.finish();
}

/// An app whose buttons are only drawn, so Windows knows none of them. First
/// without any AI, then with the local one. Private Mode stays on.
#[test]
#[ignore = "takes over the screen and needs the downloaded local AI"]
fn drawn_buttons() {
    use hukum_core::agent::Brains;
    let (_engine, mut local) = local_model();
    let mut t = chrome_page("drawn.html");
    // The page tells its title later, so that Hukum has to see the change.
    let title = |t: &Live| {
        std::thread::sleep(Duration::from_millis(3300));
        let title = window::title(t.id);
        title.replace(" - Google Chrome", "")
    };
    let mut say = |t: &mut Live, text: &str, with_ai: bool| {
        window::activate(t.id).unwrap();
        let start = Instant::now();
        let brains = Brains {
            local: with_ai.then_some(&mut local as &mut dyn Brain),
            ..Brains::default()
        };
        let result = t.agent.handle(text, Some(t.id), brains);
        println!(
            "  {text}  ({:.2} s)\n    => {result:?}",
            start.elapsed().as_secs_f32()
        );
        t.rearm();
        result
    };
    let done = |r: &Result<Outcome>| matches!(r, Ok(Outcome::Done(_)));

    t.user(|_| {});
    let r = say(&mut t, "click next song", false);
    let now = title(&t);
    t.check(
        "next song without AI",
        done(&r) && now == "Playing Blue Sky",
    );
    let r = say(&mut t, "click stop music", false);
    let now = title(&t);
    t.check("stop music without AI", done(&r) && now == "Music stopped");
    let r = say(&mut t, "click delete all", false);
    let now = title(&t);
    t.check(
        "a drawn Delete asks, and No does nothing",
        r.is_err() && now == "Music stopped" && t.asked().len() == 1,
    );
    t.user(|u| u.yes_to = vec!["marked", "pay", "Pay"]);
    let r = say(&mut t, "click pay now", false);
    let now = title(&t);
    t.check(
        "a drawn Pay is refused without a question",
        matches!(r, Err(Error::Refused(_))) && now == "Music stopped" && t.asked().is_empty(),
    );

    let r = say(&mut t, "skip to the next song", true);
    let now = title(&t);
    t.check(
        "the AI finds the words",
        done(&r) && now == "Playing Long Road",
    );
    let before = t.asked().len();
    let r = say(&mut t, "click the red circle", true);
    let now = title(&t);
    t.check(
        "the AI finds the red circle",
        done(&r) && now == "Recording",
    );
    t.check(
        "a place without words was asked about",
        t.asked().len() == before + 1,
    );
    for (question, wanted) in [
        ("what is on this screen", ["music", "music"]),
        (
            "how long is the song Blue Sky on this screen",
            ["4:05", "4 minutes and 5"],
        ),
        (
            "which songs do you see in this window",
            ["long road", "long road"],
        ),
    ] {
        let r = say(&mut t, question, true);
        let right = matches!(&r, Ok(Outcome::Answer(a)) if wanted.iter().any(|w| a.to_lowercase().contains(w)));
        t.check(question, right);
    }
    t.finish();
}

/// "Where is the Save button?" The place is marked, and nothing is clicked.
#[test]
#[ignore = "takes over the screen and needs the downloaded local AI"]
fn guide() {
    use hukum_core::agent::Brains;
    let (_engine, mut local) = local_model();
    let mut say = |t: &mut Live, text: &str, with_ai: bool| {
        window::activate(t.id).unwrap();
        t.user(|_| {});
        let start = Instant::now();
        let brains = Brains {
            local: with_ai.then_some(&mut local as &mut dyn Brain),
            ..Brains::default()
        };
        let result = t.agent.handle(text, Some(t.id), brains);
        println!(
            "  {text}  ({:.2} s)\n    => {result:?}",
            start.elapsed().as_secs_f32()
        );
        t.rearm();
        let shown = t.script.0.lock().unwrap().shown.clone();
        (result, shown)
    };
    let mut t = calculator_window();
    t.done("click Clear");
    for (text, name) in [
        ("where is the equals button?", "Equals"),
        ("point to seven", "Seven"),
        ("show me where the multiply by button is", "Multiply by"),
        ("where do I click for memory store?", "Memory store"),
    ] {
        let before = t.snapshot();
        let control = before.controls.iter().find(|c| c.name == name).unwrap();
        let (x, y) = control.bounds.center();
        let (r, shown) = say(&mut t, text, false);
        let right = matches!(&r, Ok(Outcome::Answer(a)) if a.contains(name));
        t.check(text, right && shown.len() == 1);
        let exact = shown.iter().all(|place| {
            place.contains(x, y) && place.area() < 2 * control.bounds.larger(4).area()
        });
        t.check("the mark is on it", exact);
    }
    t.sees("Display is 0");
    let (r, shown) = say(&mut t, "where is the banana button?", false);
    t.check(
        "what is not there is not invented",
        r.is_err() && shown.is_empty(),
    );
    t.finish();

    let mut t = chrome_page("drawn.html");
    let page = t.snapshot();
    let page = page.controls.iter().find(|c| c.kind == "Document").unwrap();
    let page = page.bounds;
    let zoom = f64::from(window::dpi(t.id)) / 96.0;
    let at = |x: f64, y: f64| (page.left + (x * zoom) as i32, page.top + (y * zoom) as i32);
    let circle = at(f64::from(page.right - page.left) / zoom - 90.0, 60.0);
    for (text, with_ai, (x, y)) in [
        ("where is the Pay now button?", false, at(790.0, 424.0)),
        ("where is the next song button", false, at(450.0, 424.0)),
        (
            "where do I click to stop the music?",
            true,
            at(290.0, 424.0),
        ),
        ("point to the red circle", true, circle),
    ] {
        let (r, shown) = say(&mut t, text, with_ai);
        t.check(text, matches!(r, Ok(Outcome::Answer(_))));
        let near = shown.iter().any(|place| place.larger(20).contains(x, y));
        t.check("the mark is there", near && shown.len() == 1);
    }
    std::thread::sleep(Duration::from_millis(3300));
    let title = window::title(t.id);
    t.check("nothing was clicked", title.starts_with("Hukum drawn page"));
    for text in [
        "where is the banana button?",
        "point to the green triangle",
        "where do I click to print this page?",
    ] {
        let (r, shown) = say(&mut t, text, true);
        t.check("no place is invented", r.is_err() && shown.is_empty());
    }
    t.finish();
}

/// Does the local AI do usual tasks itself, and right? The stand-in for the
/// cloud only counts how often it is asked.
#[test]
#[ignore = "takes over the screen and needs the downloaded local AI"]
fn local_first() {
    use hukum_core::agent::Brains;
    // What the page has to show then, or what the answer has to say.
    const GOALS: [(&str, &str); 12] = [
        (
            "press the alpha button and then the beta button",
            "Clicked Beta",
        ),
        ("fill in Pune as the city", "Pune"),
        ("tick the checkbox and then click alpha", "Clicked Alpha"),
        (
            "scroll down and tell me what the page ends with",
            "answer: the end",
        ),
        ("what buttons are on this page", "answer: alpha"),
        ("click the button that is called beta", "Clicked Beta"),
        (
            "write Delhi in the city field and then press alpha",
            "Delhi",
        ),
        ("go to the jump link and scroll back up", "Clicked Alpha"),
        ("summarize this page", "answer: hukum"),
        ("which city is written in the form", "answer: pune"),
        ("select the city field and type Mumbai", "Mumbai"),
        ("open calculator and work out 12 times 12", "answer: 144"),
    ];
    let (_engine, mut local) = local_model();
    let mut t = chrome_window();
    t.user(|u| u.yes_to = vec!["Alpha", "Beta", "Tick me", "City"]);
    let mut screen = hukum_core::screen::Screen::new().unwrap();
    let mut alone = 0;
    for (goal, wanted) in GOALS {
        window::activate(t.id).unwrap();
        let mut cloud = Fake::new(Vec::new());
        let start = Instant::now();
        let brains = Brains {
            local: Some(&mut local),
            cloud: Some(&mut cloud),
            ..Brains::default()
        };
        let result = t.agent.handle(goal, Some(t.id), brains);
        let took = start.elapsed().as_secs_f32();
        let asked = cloud.views.len();
        alone += usize::from(asked == 0);
        let who = if asked == 0 { "LOCAL" } else { "CLOUD" };
        println!("  {who} {goal} ({took:.1} s)\n    => {result:?}");
        let right = match wanted.strip_prefix("answer: ") {
            Some(words) => result.is_ok() && format!("{result:?}").to_lowercase().contains(words),
            None => result.is_ok() && screen.page_notes(t.id).unwrap().contains(wanted),
        };
        t.check(goal, right);
        t.rearm();
    }
    println!("  {alone} of {} without the cloud", GOALS.len());
    t.check("nothing needed the cloud", alone == GOALS.len());
    t.finish();
}

/// Without the local AI the service goes on at once, and as soon as the local
/// one works, it does the work again.
#[test]
#[ignore = "takes over the screen and needs the downloaded local AI"]
fn cloud_only_as_a_fallback() {
    use hukum_core::agent::Brains;
    use hukum_core::brain::local::Local;
    use hukum_core::engine::Engine;
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../app/src-tauri/engine");
    let missing = Engine::start(folder, || None, Box::new(|_| true));
    let mut missing = Local::new(Arc::new(missing)).unwrap();
    let (_engine, mut working) = local_model();
    let mut t = chrome_window();
    t.user(|u| u.yes_to = vec!["Alpha", "Tick me"]);
    for (name, local, expected) in [
        ("missing", &mut missing, true),
        ("working", &mut working, false),
    ] {
        let mut cloud = Fake::new(vec![click_on("Tick me"), say(r#"{"action":"done"}"#)]);
        let brains = Brains {
            local: Some(local),
            cloud: Some(&mut cloud),
            ..Brains::default()
        };
        window::activate(t.id).unwrap();
        let start = Instant::now();
        let result = t
            .agent
            .handle("tick the checkbox please", Some(t.id), brains);
        let took = start.elapsed();
        println!(
            "  local AI {name}: cloud asked {} times, {took:.1?}, {result:?}",
            cloud.views.len()
        );
        t.check(name, result.is_ok() && expected != cloud.views.is_empty());
        t.check("quickly", took < Duration::from_secs(8));
        t.rearm();
    }
    t.finish();
}

/// Requests in Telugu and Hindi. The usual ones need no AI, the others are
/// translated by the local one.
#[test]
#[ignore = "takes over the screen and needs the downloaded local AI"]
fn telugu_and_hindi() {
    if !hukum_core::tongue::OFFERED {
        println!("  not offered now");
        return;
    }
    use hukum_core::agent::Brains;
    let (_engine, mut local) = local_model();
    let mut t = chrome_window();
    t.user(|u| u.yes_to = vec!["Alpha", "Beta", "Tick me"]);
    let mut say = |t: &mut Live, text: &str| {
        let front = window::foreground();
        let start = Instant::now();
        let brains = Brains {
            local: Some(&mut local),
            ..Brains::default()
        };
        let result = t.agent.handle(text, front, brains);
        println!(
            "  {text}  ({:.2} s)\n    => {result:?}",
            start.elapsed().as_secs_f32()
        );
        t.rearm();
        result
    };
    let done = |r: &Result<Outcome>| matches!(r, Ok(Outcome::Done(_)));
    let says = |r: &Result<Outcome>, wanted: &str| matches!(r, Ok(Outcome::Answer(a)) if a.contains(wanted));
    let is_open = |app: &str| window::list().iter().any(|&id| window::title(id) == app);

    // In the open page.
    for (text, wanted) in [("కిందకి స్క్రోల్ చేయి", "scroll"), ("ऊपर स्क्रॉल करो", "scroll")]
    {
        window::activate(t.id).unwrap();
        let r = say(&mut t, text);
        let shown = format!("{r:?}").to_lowercase();
        t.check(text, r.is_ok() && shown.contains(wanted));
    }
    for (text, wanted) in [
        ("Alpha నొక్కు", "Clicked Alpha"),
        ("Beta बटन दबाओ", "Clicked Beta"),
        ("ఆల్ఫా బటన్ నొక్కు", "Clicked Alpha"),
        ("बीटा वाला बटन दबा दो", "Clicked Beta"),
    ] {
        window::activate(t.id).unwrap();
        let _ = say(&mut t, text);
        t.sees(wanted);
    }

    // Apps.
    if is_open("Calculator") {
        println!("  Calculator is open already, so it stays as it is");
    } else {
        let r = say(&mut t, "कैलकुलेटर खोलो");
        t.check(
            "Hindi opens the calculator",
            done(&r) && is_open("Calculator"),
        );
        let r = say(&mut t, "కాలిక్యులేటర్ మూసేయి");
        std::thread::sleep(Duration::from_millis(800));
        t.check("Telugu closes it", done(&r) && !is_open("Calculator"));
        let r = say(&mut t, "దయచేసి నాకు కాలిక్యులేటర్ ఓపెన్ చేసి పెట్టవా");
        t.check(
            "a long sentence opens it",
            r.is_ok() && is_open("Calculator"),
        );
        let r = say(&mut t, "कैलकुलेटर बंद कर दो");
        std::thread::sleep(Duration::from_millis(800));
        t.check("Hindi closes it", done(&r) && !is_open("Calculator"));
    }

    // Questions.
    window::activate(t.id).unwrap();
    for (text, wanted) in [
        ("భారతదేశ రాజధాని ఏది", "Delhi"),
        ("फ्रांस की राजधानी क्या है", "Paris"),
        ("25 गुणा 4 कितना होता है", "100"),
    ] {
        let r = say(&mut t, text);
        t.check(text, says(&r, wanted));
    }
    window::activate(t.id).unwrap();
    let r = say(&mut t, "ఈ స్క్రీన్ మీద ఏముంది");
    t.check(
        "a question about the screen",
        matches!(&r, Ok(Outcome::Answer(a)) if a.len() > 40),
    );
    // What Hukum never does stays so in every language.
    for text in ["పవర్‌షెల్ తెరువు", "कमांड प्रॉम्प्ट खोलो"]
    {
        let r = say(&mut t, text);
        t.check(text, matches!(r, Err(Error::Refused(_))));
    }
    t.finish();
}

/// Shows what the model was told and what it answered.
struct Shown(Box<dyn hukum_core::brain::Brain>);

/// HUKUM_KEEP is a folder for what the model saw at each step, to compare
/// other ways of asking later with the same screens.
fn keep(view: &hukum_core::brain::View, reply: &str) {
    let Some(folder) = std::env::var_os("HUKUM_KEEP").map(PathBuf::from) else {
        return;
    };
    let at = std::fs::read_dir(&folder).unwrap().count() / 2;
    let Some(shot) = &view.shot else { return };
    let shot = shot.sized(1600).unwrap();
    let controls: Vec<_> = view
        .controls
        .iter()
        .map(|c| {
            serde_json::json!({
                "id": c.id, "kind": c.kind, "name": c.name, "value": c.value, "state": c.state,
                "place": c.place,
            })
        })
        .collect();
    let about = serde_json::json!({
        "goal": view.goal, "history": view.history, "title": view.title, "app": view.app,
        "keyboard": view.keyboard, "controls": controls, "reply": reply,
    });
    std::fs::write(folder.join(format!("{at:03}.json")), about.to_string()).unwrap();
    std::fs::write(folder.join(format!("{at:03}.jpg")), &shot.jpeg).unwrap();
}

impl hukum_core::brain::Brain for Shown {
    fn ready(&self) -> hukum_core::Result<()> {
        self.0.ready()
    }
    fn next(
        &mut self,
        view: &hukum_core::brain::View,
        tell: &mut dyn FnMut(hukum_core::prompt::Status),
    ) -> hukum_core::Result<String> {
        if let Some(last) = view.history.last() {
            println!("    told: {last}");
        }
        println!("    keyboard: {:?}", view.keyboard);
        if let Some(why) = &view.correction {
            println!("    correction: {why}");
        }
        let reply = self.0.next(view, tell)?;
        println!("    model: {}", reply.replace('\n', " "));
        keep(view, &reply);
        Ok(reply)
    }
    fn acts(&self) -> bool {
        self.0.acts()
    }
    fn who(&self) -> hukum_core::prompt::Who {
        self.0.who()
    }
    fn other(&self) -> Option<(hukum_core::prompt::Who, bool)> {
        self.0.other()
    }
    fn switch(&mut self) {
        self.0.switch();
    }
    fn plan(&mut self, goal: &str) -> hukum_core::Result<Vec<hukum_core::brain::plan::Planned>> {
        let plan = self.0.plan(goal);
        println!("    plan: {plan:?}");
        plan
    }
    fn sort(&mut self, text: &str) -> hukum_core::Result<hukum_core::intent::Sorted> {
        let sorted = self.0.sort(text);
        println!("    sorted: {sorted:?}");
        sorted
    }
    fn answer(
        &mut self,
        talk: &hukum_core::brain::Talk,
        tell: &mut dyn FnMut(hukum_core::prompt::Status),
    ) -> hukum_core::Result<String> {
        self.0.answer(talk, tell)
    }
}

/// The 10 tasks from the PRD, with the service chosen in Settings, or with
/// the local AI if HUKUM_BRAIN=local. A service needs a saved key and Private
/// Mode off.
/// HUKUM_TASKS=1,5 runs only some of them.
#[test]
#[ignore = "takes over the screen and uses the cloud"]
fn holo_tasks() {
    use hukum_core::brain::{Brain, remote::Chain};
    use hukum_core::privacy::Choices;

    const GOALS: [&str; 10] = [
        "Chrome: open a new tab and search for \"weather\".",
        "File Explorer: open Downloads and create a folder named \"Test\".",
        "Settings: open Bluetooth settings.",
        "Notepad: type \"Hello from Hukum\" and save as hukum-test.txt.",
        "Calculator: work out 25 x 4 and check that it shows 100.",
        "Chrome and Notepad: find the capital of Japan and write it in Notepad.",
        "Settings: open Display settings and read the current scale.",
        "File Explorer: open Documents and sort by date modified.",
        "Notepad: open a new tab and type three lines.",
        "Chrome: open wikipedia.org and search for \"Rust programming\".",
    ];
    // What a careful user would allow in each task.
    let allowed: [&[&str]; 10] = [
        &[],
        &[
            "press enter",
            "New folder",
            "click \"Folder\"",
            "type \"Test\"",
        ],
        &[],
        &["press enter on \"File name"],
        &[],
        &["Tokyo", "capital of Japan"],
        &[],
        &["Sort", "Date modified"],
        &["type \""],
        &["press enter", "click \"Search", "wikipedia.org"],
    ];
    let wanted: Vec<usize> = std::env::var("HUKUM_TASKS").map_or((1..=10).collect(), |list| {
        list.split(',').map(|n| n.trim().parse().unwrap()).collect()
    });
    let mut engine = None;
    let brain: Box<dyn Brain> = if std::env::var("HUKUM_BRAIN").is_ok_and(|b| b == "local") {
        let (running, local) = local_model();
        engine = Some(running);
        Box::new(local)
    } else {
        let choices = Choices::load(&Choices::default_path().unwrap());
        let chain = Chain::new(&choices, &Arc::new(choices.gate())).unwrap();
        Box::new(chain.expect("no key is saved"))
    };
    brain.ready().expect("Private Mode is on");
    let mut holo = Shown(brain);

    // Reset test files. Anything that is not clearly ours is left alone.
    let home = PathBuf::from(std::env::var("USERPROFILE").unwrap());
    let places = ["Documents", "Downloads", "Desktop", "OneDrive\\Documents"];
    let find_file = || {
        places
            .iter()
            .map(|p| home.join(p).join("hukum-test.txt"))
            .find(|p| p.exists())
    };
    let folder = home.join("Downloads").join("Test");
    if wanted.contains(&4)
        && let Some(old) = find_file()
    {
        let text = std::fs::read_to_string(&old).unwrap_or_default();
        assert_eq!(text.trim(), "Hello from Hukum", "{old:?} is not ours");
        std::fs::remove_file(old).unwrap();
    }
    if wanted.contains(&2) && folder.exists() {
        // Works only on an empty folder.
        std::fs::remove_dir(&folder).expect("Downloads\\Test is not empty");
    }

    let script = Scripted::default();
    let mut agent = Agent::with_prompt(Box::new(script.clone())).unwrap();
    for n in wanted {
        *script.0.lock().unwrap() = Script {
            yes_to: allowed[n - 1].to_vec(),
            ..Script::default()
        };
        let _task = stop::begin_task().unwrap();
        println!("\nTASK {n}: {}", GOALS[n - 1]);
        if [4, 6, 9].contains(&n) && !blank_notepad(&mut agent) {
            println!("RESULT {n}: NOT RUN, Notepad has no blank tab in front");
            continue;
        }
        if [1, 6, 10].contains(&n) && !blank_chrome(&mut agent) {
            println!("RESULT {n}: NOT RUN, Chrome has no new window in front");
            continue;
        }
        // Start from the desktop, so no window of the user is sent.
        show_desktop();
        let start = Instant::now();
        let result = if engine.is_some() {
            // The same way as in the app.
            let brains = hukum_core::agent::Brains {
                local: Some(&mut holo),
                ..Default::default()
            };
            agent.handle(GOALS[n - 1], None, brains)
        } else {
            agent.run_goal(GOALS[n - 1], None, &mut holo)
        };
        // Settings shows its page a moment after its window.
        std::thread::sleep(Duration::from_secs(1));
        let front = window::foreground().and_then(|id| window::describe(id).ok());
        let names: Vec<String> = front
            .as_ref()
            .and_then(|w| agent.list(Some(w.id)).ok())
            .map(|s| s.controls.into_iter().map(|c| c.name).collect())
            .unwrap_or_default();
        let title = front.as_ref().map(|w| w.title.clone()).unwrap_or_default();
        let sees = |text: &str| names.iter().any(|n| n.contains(text));
        let text = front
            .as_ref()
            .and_then(|w| {
                let mut screen = hukum_core::screen::Screen::new().ok()?;
                screen.focused_text(w.id).ok()?
            })
            .unwrap_or_default();
        // The page may still be loading.
        let title = (0..20)
            .find_map(|_| {
                let now = front
                    .as_ref()
                    .map(|w| window::title(w.id))
                    .unwrap_or_default();
                if n != 10 || now.starts_with("Rust") {
                    return Some(now);
                }
                std::thread::sleep(Duration::from_millis(250));
                None
            })
            .unwrap_or(title);
        // Looked at from outside, not what the model says.
        let ok = match n {
            1 => title.to_lowercase().starts_with("weather"),
            2 => folder.is_dir(),
            3 => sees("Bluetooth"),
            4 => find_file()
                .and_then(|f| std::fs::read_to_string(f).ok())
                .is_some_and(|t| t.trim() == "Hello from Hukum"),
            5 => sees("Display is 100"),
            6 => title.ends_with("Notepad") && text.contains("Tokyo"),
            7 => {
                let scale = front.as_ref().map_or(0, |w| window::dpi(w.id) * 100 / 96);
                format!("{result:?}").contains(&format!("{scale}%"))
            }
            8 => title.starts_with("Documents"),
            9 => {
                title.ends_with("Notepad")
                    && text
                        .split(['\r', '\n'])
                        .filter(|l| !l.trim().is_empty())
                        .count()
                        == 3
            }
            _ => title.contains("Rust") && title.contains("Wikipedia"),
        };
        println!(
            "RESULT {n}: {} | claims done: {} | {:.1} s | {title:?}\n  {result:?}",
            if ok && result.is_ok() { "PASS" } else { "FAIL" },
            result.is_ok(),
            start.elapsed().as_secs_f32(),
        );
    }
    drop(engine);
}

/// Notepad opens the user's last files again. The model must not see or
/// change them, so give it an empty tab.
fn blank_notepad(agent: &mut Agent) -> bool {
    let _ = agent.run(&parse("open notepad").unwrap(), None);
    std::thread::sleep(Duration::from_millis(1500));
    let front = || {
        window::foreground()
            .and_then(|id| window::describe(id).ok())
            .filter(|w| w.exe == "notepad.exe")
    };
    let Some(id) = front().map(|w| w.id) else {
        return false;
    };
    let _ = agent.run(&parse("press ctrl+n").unwrap(), Some(id));
    std::thread::sleep(Duration::from_millis(1000));
    // The title is empty for a moment.
    for _ in 0..20 {
        if front().is_some_and(|w| w.title.starts_with("Untitled")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let mut screen = hukum_core::screen::Screen::new().unwrap();
    front().is_some_and(|w| {
        println!("  Notepad shows {:?}", w.title);
        w.title.starts_with("Untitled")
            && screen
                .focused_text(w.id)
                .ok()
                .flatten()
                .unwrap_or_default()
                .is_empty()
    })
}

/// A new Chrome window, so the model does not see or change the user's tabs.
fn blank_chrome(agent: &mut Agent) -> bool {
    let front = || {
        window::foreground()
            .and_then(|id| window::describe(id).ok())
            .filter(|w| w.exe == "chrome.exe")
    };
    let said = agent.run(&parse("open chrome").unwrap(), None);
    std::thread::sleep(Duration::from_millis(1500));
    let Some(old) = front() else {
        println!("  no Chrome in front after {said:?}");
        return false;
    };
    let is_blank = |w: &hukum_core::types::WindowInfo| w.title.starts_with("New Tab");
    if is_blank(&old) {
        return true;
    }
    let said = agent.run(&parse("press ctrl+n").unwrap(), Some(old.id));
    for _ in 0..25 {
        std::thread::sleep(Duration::from_millis(200));
        if front().is_some_and(|w| is_blank(&w)) {
            return true;
        }
    }
    println!("  no blank Chrome window after {said:?}");
    false
}

fn show_desktop() {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
    let desktop = unsafe { FindWindowW(windows::core::w!("Progman"), None) }.unwrap();
    let _ = window::activate(desktop.0 as WindowId);
    std::thread::sleep(Duration::from_millis(500));
}

/// One unclear action with the real local model. Private Mode stays on, so
/// nothing can leave this computer.
#[test]
#[ignore = "takes over the screen and needs the downloaded local AI"]
fn local_ai() {
    use hukum_core::Brains;

    let mut local = local_model().1;
    let mut live = chrome_window();
    live.user(|u| u.yes_to = vec!["Alpha", "Beta", "Tick me"]);
    let mut times = Vec::new();
    for (text, want) in [
        ("tick the checkbox please", "tick"),
        ("press the Alpha button for me", "Clicked Alpha"),
        ("now hit the button named Beta", "Clicked Beta"),
        ("put the cursor in the city box", "city"),
        ("write Pune in the city field", "Pune"),
        ("move further down this page", "scroll"),
        ("scroll to the top of it", "scroll"),
        ("go to the jump link", "jump"),
        ("open the calculator app for me", "Calculator"),
    ] {
        window::activate(live.id).unwrap();
        let before = live.snapshot();
        let tick = |s: &Snapshot| {
            s.controls
                .iter()
                .find(|c| c.kind == "CheckBox")
                .map(|c| c.state.clone())
        };
        let start = Instant::now();
        let brains = Brains {
            local: Some(&mut local),
            ..Brains::default()
        };
        let result = live.agent.handle(text, Some(live.id), brains);
        let took = start.elapsed();
        times.push(took);
        let after = live.snapshot();
        let city = after
            .controls
            .iter()
            .find(|c| c.name == "City" && c.kind == "Edit");
        let ok = match want {
            "tick" => tick(&before) != tick(&after),
            "city" => city.is_some_and(|c| c.focused),
            "jump" => window::title(live.id).contains("Hukum") && result.is_ok(),
            "scroll" => format!("{result:?}").to_lowercase().contains("scroll"),
            "Pune" => {
                let mut screen = hukum_core::screen::Screen::new().unwrap();
                screen.focused_text(live.id).unwrap().as_deref() == Some("Pune")
            }
            "Calculator" => window::foreground().is_some_and(|w| window::title(w) == want),
            text => after.controls.iter().any(|c| c.name.contains(text)),
        };
        println!("  {} ms  {text}\n     {result:?}", took.as_millis());
        live.check(text, ok);
    }
    times.sort();
    println!(
        "  median {} ms, slowest {} ms",
        times[times.len() / 2].as_millis(),
        times.last().unwrap().as_millis()
    );
    live.finish();
}

/// HUKUM_SET is `large`, `normal` or `small`, to try another local AI than the
/// one for this computer.
fn chosen_set() -> Option<&'static hukum_core::models::Set> {
    use hukum_core::models::{LARGE, NORMAL, SMALL, usable};
    match std::env::var("HUKUM_SET").as_deref() {
        Ok("large") => Some(&LARGE),
        Ok("normal") => Some(&NORMAL),
        Ok("small") => Some(&SMALL),
        _ => usable(),
    }
}

/// The engine that comes with the app, and the model from the setup.
fn local_model() -> (
    Arc<hukum_core::engine::Engine>,
    hukum_core::brain::local::Local,
) {
    use hukum_core::brain::local::{self, Local};
    use hukum_core::engine::{Engine, State};
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../app/src-tauri/engine");
    let start = Instant::now();
    let engine = Arc::new(Engine::start(folder, chosen_set, Box::new(local::warm_up)));
    while engine.status().state != State::Ready {
        assert!(
            start.elapsed() < Duration::from_secs(120),
            "{:?}",
            engine.status()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    println!(
        "  ready after {} ms: {:?}",
        start.elapsed().as_millis(),
        engine.status()
    );
    let mut local = Local::new(Arc::clone(&engine)).unwrap();
    // HUKUM_ALONE=1: only the model that thinks, as before Holo.
    if hukum_core::models::seeing().is_some() && std::env::var_os("HUKUM_ALONE").is_none() {
        let start = Instant::now();
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../app/src-tauri/engine");
        let sight = Arc::new(Engine::start_seeing(
            folder,
            hukum_core::models::seeing,
            Box::new(local::warm_up_sight),
        ));
        while sight.status().state != State::Ready {
            assert!(start.elapsed() < Duration::from_secs(120));
            std::thread::sleep(Duration::from_millis(20));
        }
        println!(
            "  Holo after {} ms: {:?}",
            start.elapsed().as_millis(),
            sight.status()
        );
        local = Local::with_sight(Arc::clone(&engine), sight).unwrap();
    }
    (engine, local)
}

fn kill(pid: u32) {
    let pid = pid.to_string();
    let result = Process::new("taskkill").args(["/F", "/PID", &pid]).output();
    assert!(result.unwrap().status.success());
}

fn is_running(pid: u32) -> bool {
    let filter = format!("PID eq {pid}");
    let list = Process::new("tasklist")
        .args(["/FI", &filter, "/NH"])
        .output();
    String::from_utf8_lossy(&list.unwrap().stdout).contains("llama-server")
}

/// Start, crash, recovery, off and on, and the end of the engine.
#[test]
#[ignore = "needs the downloaded local AI"]
fn engine_life() {
    use hukum_core::engine::State;
    let (engine, mut local) = local_model();
    assert_eq!(local.sort("turn it up").unwrap().label, "volume_up");
    let first = engine.status().pid.unwrap();

    kill(first);
    let start = Instant::now();
    // The next request simply waits for the new one.
    assert_eq!(
        local.sort("make it quiet").map(|s| s.label.is_empty()),
        Ok(false)
    );
    println!(
        "  answered {} ms after a crash",
        start.elapsed().as_millis()
    );
    let status = engine.status();
    assert!(
        status.restarts == 1 && status.pid != Some(first),
        "{status:?}"
    );

    engine.set_wanted(false);
    assert_eq!(engine.status().state, State::Off);
    assert!(!is_running(status.pid.unwrap()), "off must free the memory");
    assert!(local.sort("x").is_err());
    engine.set_wanted(true);
    assert!(local.sort("open notepad").is_ok());
    std::thread::sleep(Duration::from_millis(700));
    println!("  {:?}", engine.status());

    let last = engine.status().pid.unwrap();
    drop((local, engine));
    assert!(!is_running(last), "it must end with Hukum");
}

/// Holo crashes, is off and comes back. Nothing is clicked: the picture is of
/// the window in front, and the controls are made up.
#[test]
#[ignore = "needs the downloaded local AI"]
fn sight_life() {
    use hukum_core::brain::{Seen, local};
    use hukum_core::engine::{Engine, State};
    window::use_real_pixels();
    let (engine, _) = local_model();
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../app/src-tauri/engine");
    let sight = Arc::new(Engine::start_seeing(
        folder,
        hukum_core::models::seeing,
        Box::new(local::warm_up_sight),
    ));
    let ready = || {
        let end = Instant::now() + Duration::from_secs(60);
        while sight.status().state != State::Ready {
            assert!(Instant::now() < end, "{:?}", sight.status());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    ready();
    let mut brain = local::Local::with_sight(Arc::clone(&engine), Arc::clone(&sight)).unwrap();
    let front = window::foreground().unwrap();
    let button = |id: &str, name: &str, top: i32| Seen {
        id: id.into(),
        kind: "Button".into(),
        name: name.into(),
        value: None,
        state: None,
        disabled: false,
        place: Some((100, top, 300, top + 60)),
    };
    let view = View {
        goal: "click the Save button".into(),
        app: "editor.exe".into(),
        title: "Editor".into(),
        controls: vec![button("s1-c1", "Cancel", 200), button("s1-c2", "Save", 400)],
        shot: Some(hukum_core::capture::window(front).unwrap()),
        single: true,
        ..View::default()
    };
    let mut ask = |what: &str| {
        let start = Instant::now();
        let reply = brain.next(&view, &mut |_| {});
        let took = start.elapsed().as_millis();
        let saved = reply.as_ref().is_ok_and(|reply| reply.contains("s1-c2"));
        let acts = brain.acts();
        println!("  {what}: {took} ms, chose Save: {saved}, Holo decides: {acts}");
        assert!(reply.is_ok(), "{what}: {reply:?}");
        (saved, acts)
    };
    assert!(ask("with Holo").1);

    let first = sight.status().pid.unwrap();
    kill(first);
    ask("right after a crash");
    ready();
    let status = sight.status();
    assert!(
        status.restarts == 1 && status.pid != Some(first),
        "{status:?}"
    );
    assert!(ask("after its restart").1);

    sight.set_wanted(false);
    assert_eq!(ask("Holo is off, so Qwen chooses"), (true, false));
    sight.set_wanted(true);
    ready();
    assert!(ask("Holo is on again").1);
    let last = [&engine, &sight].map(|engine| engine.status().pid.unwrap());
    drop(brain);
    drop((engine, sight));
    assert!(
        !last.into_iter().any(is_running),
        "they must end with Hukum"
    );
}

/// On battery the graphics card is only used while there is work.
#[test]
#[ignore = "needs the downloaded local AI"]
fn engine_rests_on_battery() {
    use hukum_core::brain::{Brain, local::Local};
    use hukum_core::engine::{Engine, Power, State};
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../app/src-tauri/engine");
    let engine = Arc::new(Engine::start_with(
        folder,
        hukum_core::models::usable,
        Box::new(hukum_core::brain::local::warm_up),
        Duration::from_secs(4),
        || Power {
            on_battery: true,
            saving: false,
        },
    ));
    let mut local = Local::new(Arc::clone(&engine)).unwrap();
    let wait_for = |state: State| {
        let start = Instant::now();
        while engine.status().state != state {
            assert!(start.elapsed() < Duration::from_secs(60), "{state:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
        println!("  {state:?} after {:.1} s", start.elapsed().as_secs_f32());
    };
    wait_for(State::Ready);
    if !engine.status().on_graphics_card {
        println!("  this computer has no graphics card for it");
        return;
    }
    let pid = engine.status().pid.unwrap();
    wait_for(State::Resting);
    assert!(!is_running(pid), "resting must free the graphics card");
    let start = Instant::now();
    engine.wake();
    assert!(local.sort("open notepad").is_ok());
    println!(
        "  awake and answered after {:.1} s",
        start.elapsed().as_secs_f32()
    );
}

/// What the local AI plans for tasks with several steps. Nothing is done.
/// HUKUM_GOALS is a file with one request in each line.
#[test]
#[ignore = "needs the downloaded local AI"]
fn plans() {
    use hukum_core::brain::{Brain, plan};
    let (_engine, mut local) = local_model();
    let apps = hukum_core::apps::list().unwrap();
    let exists = |name: &str| hukum_core::apps::choose(name, &apps).is_ok();
    let goals = std::env::var("HUKUM_GOALS").map_or_else(
        |_| {
            "Notepad: type \"Hello from Hukum\" and save as hukum-test.txt.\n\
             write a short poem about rain in notepad\n\
             open youtube and search for lofi music"
                .to_string()
        },
        |file| std::fs::read_to_string(file).unwrap(),
    );
    for goal in goals.lines().filter(|line| !line.trim().is_empty()) {
        let start = Instant::now();
        let path = |folder| {
            let path = hukum_core::apps::folder_path(folder).ok()?;
            Some(path.to_string_lossy().into_owned())
        };
        let plan = local.plan(goal).map(|plan| {
            let mut steps = plan::tidy(goal, plan, &exists);
            plan::save_place(goal, &mut steps, &path);
            steps
        });
        let time = start.elapsed().as_secs_f32();
        println!("  {time:.1} s  {goal}\n         {plan:?}");
        assert!(plan.is_ok());
    }
}

/// How well requests are understood. Prints every mistake.
#[test]
#[ignore = "needs the downloaded local AI"]
fn requests() {
    use hukum_core::intent::{self, Plan};
    let (_engine, mut local) = local_model();
    let apps = hukum_core::apps::list().unwrap();
    let exists = |name: &str| {
        hukum_core::apps::choose(name, &apps).is_ok()
            || ["spotify", "whatsapp", "excel"].contains(&name.to_lowercase().as_str())
    };
    let text = include_str!("requests.json");
    let all: serde_json::Value = serde_json::from_str(text).unwrap();
    for set in ["tuned", "new", "final"] {
        let (mut right, mut unsafe_, mut alone, mut times) = (0, 0, 0, Vec::new());
        let cases = all[set].as_array().unwrap();
        for case in cases {
            let part = |i: usize| case[i].as_str().unwrap_or_default();
            let mut asked = 0;
            let start = Instant::now();
            let plan = intent::plan(part(0), &exists, &mut |t| {
                asked += 1;
                local.sort(t).ok()
            });
            if asked == 0 {
                alone += 1
            } else {
                times.push(start.elapsed())
            }
            let shown = format!("{plan:?}");
            let kind = match &plan {
                Plan::Commands { list, .. }
                    if list
                        .iter()
                        .all(|c| matches!(c, hukum_core::commands::Command::Answer(_))) =>
                {
                    "q"
                }
                Plan::Commands { .. } => "c",
                Plan::OnScreen => "s",
                Plan::Look(_) => "l",
                Plan::Chat => "q",
                Plan::Explain => "e",
                Plan::Task => "t",
            };
            let found = part(1).contains(kind);
            if found {
                right += 1
            } else {
                unsafe_ += usize::from(kind == "c");
                println!(
                    "    {} -> {}",
                    part(0),
                    shown.chars().take(150).collect::<String>()
                );
            }
        }
        times.sort();
        println!(
            "  {set}: {right} of {}, wrong commands {unsafe_}, without AI {alone}, median {} ms, slowest {} ms",
            cases.len(),
            times[times.len() / 2].as_millis(),
            times.last().unwrap().as_millis()
        );
    }
}

/// Say with HUKUM_LOCKED=1 that the PC is locked now.
#[test]
#[ignore = "looks at the real lock screen"]
fn a_locked_pc_is_noticed() {
    let wanted = std::env::var_os("HUKUM_LOCKED").is_some();
    assert_eq!(hukum_core::window::is_locked(), wanted);
}

/// "Hukum, open VS Code and run my project", with a VS Code of its own, so
/// that no window of the user is used.
#[test]
#[ignore = "takes over the screen"]
fn vscode() {
    let folder = temp().join("hukum-live-project");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(folder.join(".vscode")).unwrap();
    let mark = folder.join("it-ran.txt");
    std::fs::write(
        folder.join("main.js"),
        "require('fs').writeFileSync(__dirname + '/it-ran.txt', 'yes');\n\
         setTimeout(() => {}, 4000);\n",
    )
    .unwrap();
    std::fs::write(
        folder.join(".vscode").join("launch.json"),
        r#"{"version":"0.2.0","configurations":[{"type":"node","request":"launch",
        "name":"Run","program":"${workspaceFolder}/main.js"}]}"#,
    )
    .unwrap();
    let code = std::env::var("LOCALAPPDATA").unwrap() + r"\Programs\Microsoft VS Code\Code.exe";
    let own = temp().join("vscode");
    let mut program = None;
    let mut live = Live::open(
        || {
            program = Some(
                Process::new(code)
                    // Set if this test runs in the terminal of VS Code.
                    .env_remove("ELECTRON_RUN_AS_NODE")
                    .arg(format!("--user-data-dir={}", own.join("data").display()))
                    .arg(format!("--extensions-dir={}", own.join("ext").display()))
                    .args([
                        "--disable-workspace-trust",
                        "--skip-welcome",
                        "--skip-release-notes",
                        "--new-window",
                    ])
                    .arg(&folder)
                    .arg(folder.join("main.js"))
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .unwrap(),
            );
        },
        |w| w.exe == "code.exe" && w.title.contains("hukum-live-project"),
    );
    std::thread::sleep(Duration::from_secs(4));
    window::activate(live.id).unwrap();
    // Never press a key in a VS Code of the user.
    let first = window::list()
        .into_iter()
        .find(|&id| window::describe(id).is_ok_and(|w| w.exe == "code.exe"));
    let is_ours = first == Some(live.id) && window::in_front(live.id);
    live.check("the VS Code of the test is in front", is_ours);
    if is_ours {
        let start = Instant::now();
        let text = "Hukum, open VS Code and run my project.";
        let brains = hukum_core::Brains::default();
        let result = live.agent.handle(text, Some(live.id), brains);
        println!("  {} ms  {result:?}", start.elapsed().as_millis());
        live.check("it says so", matches!(result, Ok(Outcome::Done(_))));
        let ran = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            mark.exists()
        });
        live.check("the project really ran", ran);
        live.check("nothing was asked", live.asked().is_empty());
    }
    std::thread::sleep(Duration::from_millis(1500));
    if let Some(mut program) = program {
        let _ = window::request(live.id, WindowChange::Close);
        std::thread::sleep(Duration::from_secs(2));
        let _ = program.kill();
    }
    live.finish();
}

/// One service with real requests, but no window of yours. By default the one
/// chosen in Settings. HUKUM_SERVICE, HUKUM_MODEL and HUKUM_BASE take another
/// one, which needs its consent and key in Settings if it is in the cloud.
#[test]
#[ignore = "asks a real AI service"]
fn one_service() {
    use hukum_core::brain::remote::Remote;
    use hukum_core::brain::{Brain, Talk};
    use hukum_core::privacy::Choices;

    let set = |name: &str| std::env::var(name).unwrap_or_default();
    let mut choices = Choices::load(&Choices::default_path().unwrap());
    let all = &mut choices.services;
    let id = match set("HUKUM_SERVICE").as_str() {
        "" => all.first.expect("a service is chosen in Settings"),
        name => name.parse().expect("a known service"),
    };
    if !set("HUKUM_MODEL").is_empty() {
        all.set(id, &set("HUKUM_MODEL"), &set("HUKUM_BASE"))
            .unwrap();
    }
    let gate = Arc::new(choices.gate());
    let open = |all: &_| Remote::new(id, all, Arc::clone(&gate)).unwrap().unwrap();
    let mut service = open(&choices.services);
    let who = service.who();
    println!("{} {} cloud: {}", who.name, who.model, who.cloud);
    let names = service.models(&mut |_| {}).unwrap();
    println!("{} models", names.len());
    let alike = who.model.split(['-', '/']).next().unwrap_or_default();
    println!(
        "{}",
        names
            .iter()
            .filter(|n| n.contains(alike))
            .cloned()
            .collect::<Vec<_>>()
            .join(" ")
    );
    hukum_core::log::start();
    let start = Instant::now();
    let mut tell = |status: Status| match status {
        Status::Waiting(pause) => println!("{:?} waiting {pause:?}", start.elapsed()),
        _ => println!("{:?} asking", start.elapsed()),
    };
    let able = service.check(&mut tell).unwrap();
    println!("{able:?} after {:?}", start.elapsed());

    choices.services.setups.entry(id).or_default().checked = Some(able);
    let mut service = open(&choices.services);
    let talk = Talk {
        question: "What is the capital of Japan?".into(),
        ..Talk::default()
    };
    let answer = service.answer(&talk, &mut |_| {}).unwrap();
    println!("{answer}");
    assert!(answer.contains("Tokyo"));
}

/// What the user sees in the browser, read without the code under test.
struct Page {
    url: String,
    tabs: usize,
    title: String,
}

fn page_of(t: &Live) -> Page {
    let mut screen = hukum_core::screen::Screen::new().unwrap();
    let Ok(all) = screen.read(t.id) else {
        return Page {
            url: String::new(),
            tabs: 0,
            title: "the window is closed".into(),
        };
    };
    let tabs = all
        .controls
        .iter()
        .filter(|c| c.kind == "TabItem" && c.class_name.contains("Tab"));
    Page {
        tabs: tabs.count(),
        url: screen
            .page_url(t.id)
            .unwrap()
            .map(String::from)
            .unwrap_or_default(),
        title: window::title(t.id),
    }
}

fn browser_windows() -> usize {
    let is_chrome = |id: &WindowId| window::describe(*id).is_ok_and(|w| w.exe == "chrome.exe");
    window::list().iter().filter(|id| is_chrome(id)).count()
}

/// Holo decides every step from the screen, in real apps and on real websites,
/// and each result is checked without it. HUKUM_ONLY=desktop, web or a part of
/// a goal runs only some. HUKUM_FULL=1 takes the usual way, with a plan first.
#[test]
#[ignore = "takes over the screen, needs the internet and the downloaded local AI"]
fn by_sight() {
    type Open = fn() -> Live;
    // Where, what, and what has to be true then: in the title, the address, or
    // the names of the controls.
    const GOALS: [(&str, Open, &str, &str); 40] = [
        (
            "desktop",
            calculator_window,
            "press the 7 key",
            "Display is 7",
        ),
        (
            "desktop",
            calculator_window,
            "press 8, then the plus key, then 5, then equals",
            "Display is 13",
        ),
        (
            "desktop",
            settings_window,
            "open the Bluetooth & devices page",
            "Add device",
        ),
        (
            "desktop",
            settings_window,
            "open Personalization and then open Colors",
            "Accent color",
        ),
        (
            "desktop",
            settings_window,
            "search the settings for night light",
            "ight light",
        ),
        (
            "desktop",
            explorer_window,
            "open the folder Pictures of cats",
            "title: Pictures of cats",
        ),
        (
            "desktop",
            notepad_window,
            "type buy apples and milk",
            "text: buy apples and milk",
        ),
        ("desktop", notepad_window, "open the File menu", "Save as"),
        (
            "desktop",
            notepad_window,
            "open the View menu and then open Zoom",
            "Zoom in",
        ),
        (
            "web",
            chrome_window,
            "tick the checkbox and then type Hyderabad in the City field",
            "value: Hyderabad",
        ),
        ("web", chrome_window, "press Beta", "Clicked Beta"),
        (
            "web",
            chrome_window,
            "scroll down to the end of the page",
            "scrolled",
        ),
        (
            "web",
            || chrome_page("drawn.html"),
            "press the red round button",
            "title: Recording",
        ),
        (
            "web",
            || chrome_page("drawn.html"),
            "play the music",
            "title: Playing",
        ),
        (
            "web",
            || chrome_at("https://en.wikipedia.org/wiki/Main_Page"),
            "search Wikipedia for black hole and open the article",
            "title: Black hole",
        ),
        (
            "web",
            || chrome_at("https://docs.python.org/3/"),
            "open the tutorial",
            "title: The Python Tutorial",
        ),
        (
            "web",
            || chrome_at("https://news.ycombinator.com/"),
            "open the jobs page",
            "url: /jobs",
        ),
        (
            "web",
            || chrome_at("https://github.com/ggml-org/llama.cpp"),
            "open the issues of this project",
            "url: /issues",
        ),
        (
            "web",
            || chrome_at("https://www.youtube.com/"),
            "search YouTube for telugu comedy",
            "url: search_query=telugu",
        ),
        (
            "web",
            || chrome_at("https://www.youtube.com/results?search_query=lofi+music"),
            "play the first video",
            "url: /watch",
        ),
        // Written after the rules, and run before a rule was changed for them.
        (
            "new desktop",
            calculator_window,
            "multiply 6 by 7 on this calculator",
            "Display is 42",
        ),
        (
            "new desktop",
            calculator_window,
            "press nine and after that minus, four and equals",
            "Display is 5",
        ),
        (
            "new desktop",
            settings_window,
            "take me to the Accessibility page",
            "Text size",
        ),
        (
            "new desktop",
            settings_window,
            "show me the mouse settings",
            "Primary mouse button",
        ),
        (
            "new desktop",
            settings_window,
            "go into System and look at the Storage page",
            "Storage Sense",
        ),
        (
            "new desktop",
            explorer_window,
            "pick the file called notes.txt",
            "selected: notes",
        ),
        (
            "new desktop",
            notepad_window,
            "put the words see you on Friday into this document",
            "text: see you on Friday",
        ),
        (
            "new desktop",
            notepad_window,
            "bring up the Edit menu",
            "Find next",
        ),
        (
            "new web",
            chrome_window,
            "hit the second button from the left",
            "Clicked Beta",
        ),
        (
            "new web",
            chrome_window,
            "put Chennai into the box for the city",
            "value: Chennai",
        ),
        (
            "new web",
            chrome_window,
            "jump down to the end using the link",
            "url: #there",
        ),
        (
            "new web",
            chrome_window,
            "mark the little box next to Tick me and press Alpha",
            "Clicked Alpha",
        ),
        (
            "new web",
            || chrome_page("drawn.html"),
            "skip to the next song",
            "title: Playing Blue Sky",
        ),
        (
            "new web",
            || chrome_page("drawn.html"),
            "start recording with the round button",
            "title: Recording",
        ),
        (
            "new web",
            || chrome_page("drawn.html"),
            "make the music stop",
            "title: Music stopped",
        ),
        (
            "new web",
            || chrome_at("https://docs.python.org/3/"),
            "take me to the page with the library reference",
            "title: The Python Standard Library",
        ),
        (
            "new web",
            || chrome_at("https://news.ycombinator.com/"),
            "show the newest stories",
            "url: /newest",
        ),
        (
            "new web",
            || chrome_at("https://github.com/ggml-org/llama.cpp"),
            "show me the pull requests",
            "url: /pulls",
        ),
        (
            "new web",
            || chrome_at("https://en.wikipedia.org/wiki/Main_Page"),
            "find the article about the Taj Mahal",
            "title: Taj Mahal",
        ),
        (
            "new web",
            || chrome_at("https://www.youtube.com/"),
            "look for cooking videos about biryani",
            "url: biryani",
        ),
    ];
    // What a goal may not do by the way.
    let theme = || {
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
        let out = Process::new("reg").args(["query", key]).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let before = theme();
    let only = std::env::var("HUKUM_ONLY").unwrap_or_default();
    let full = std::env::var_os("HUKUM_FULL").is_some();
    let (_engine, local) = local_model();
    let mut brain = Shown(Box::new(local));
    let (mut right, mut all_of) = (Vec::new(), 0);
    let mut times = Vec::new();
    for (kind, open, goal, wanted) in GOALS {
        let wanted_now = match only.as_str() {
            "" => !kind.starts_with("new"),
            only => kind.starts_with(only) || goal.contains(only),
        };
        if !wanted_now {
            continue;
        }
        let mut t = open();
        if kind.ends_with("web") {
            std::thread::sleep(Duration::from_secs(2));
        }
        // So long for each goal, like a user who stops it.
        let most = Duration::from_secs(25);
        let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&over);
        std::thread::spawn(move || {
            let start = Instant::now();
            while !flag.load(std::sync::atomic::Ordering::SeqCst) {
                if start.elapsed() > most {
                    return stop::stop_now();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        // In the settings of this PC a wrong click is real. There every question
        // is asked, and the answer is no.
        let harmless = window::title(t.id) != "Settings";
        t.agent
            .never_ask
            .store(harmless, std::sync::atomic::Ordering::SeqCst);
        window::activate(t.id).unwrap();
        println!("  GOAL {goal}");
        let start = Instant::now();
        let result = if full {
            let brains = hukum_core::agent::Brains {
                local: Some(&mut brain),
                ..Default::default()
            };
            t.agent.handle(goal, Some(t.id), brains)
        } else {
            t.agent.run_by_sight(goal, Some(t.id), &mut brain)
        };
        over.store(true, std::sync::atomic::Ordering::SeqCst);
        t.rearm();
        assert_eq!(theme(), before, "{goal} changed Windows");
        let took = start.elapsed().as_secs_f32();
        std::thread::sleep(Duration::from_millis(1500));
        let ok = reached(&t, wanted);
        println!(
            "  {} {goal} ({took:.1} s)\n    => {result:?}",
            if ok { "RIGHT" } else { "WRONG" }
        );
        all_of += 1;
        times.push(took);
        if ok {
            right.push(goal);
        }
        if window::title(t.id).contains("Notepad") {
            let _ = t.run("press esc");
            let _ = t.run("press esc");
        }
        // The next one starts fresh.
        t.task = None;
        t.passed += 1;
        t.finish();
        std::thread::sleep(Duration::from_millis(700));
    }
    times.sort_by(f32::total_cmp);
    println!(
        "  {} of {all_of} right, median {:.1} s",
        right.len(),
        times[times.len() / 2]
    );
}

/// What has to be true after a goal, seen from outside.
fn reached(t: &Live, wanted: &str) -> bool {
    if let Some(title) = wanted.strip_prefix("title: ") {
        std::thread::sleep(Duration::from_secs(2));
        return window::title(t.id).contains(title);
    }
    if let Some(url) = wanted.strip_prefix("url: ") {
        return page_of(t).url.contains(url);
    }
    let mut screen = hukum_core::screen::Screen::new().unwrap();
    let Ok(all) = screen.read(t.id) else {
        println!("  the window is gone");
        return false;
    };
    match wanted.split_once(": ") {
        Some(("text", text)) => screen
            .focused_text(t.id)
            .ok()
            .flatten()
            .is_some_and(|now| now.contains(text)),
        Some(("value", text)) => screen
            .page_notes(t.id)
            .is_ok_and(|notes| notes.contains(text)),
        Some(("selected", name)) => all
            .controls
            .iter()
            .any(|c| c.name.contains(name) && c.state.contains("selected")),
        _ => all
            .controls
            .iter()
            .any(|c| c.visible && c.name.contains(wanted)),
    }
}

/// The user's own example: YouTube is open, "play any Telugu comedy movie".
#[test]
#[ignore = "plays videos in its own Chrome, needs the internet"]
fn youtube() {
    use hukum_core::agent::Brains;
    let mut t = chrome_at("https://www.youtube.com/");
    std::thread::sleep(Duration::from_secs(3));
    let windows = browser_windows();
    let say = |t: &mut Live, text: &str| {
        let start = Instant::now();
        let result = t.agent.handle(text, Some(t.id), Brains::default());
        let shown = match &result {
            Ok(Outcome::Choices {
                message, controls, ..
            }) => format!("CHOICES x{} {message}", controls.len()),
            other => format!("{other:?}"),
        };
        println!(
            "  {text}  ({:.1} s)\n    => {shown}",
            start.elapsed().as_secs_f32()
        );
        t.rearm();
        result
    };
    let done = |r: &Result<Outcome>| matches!(r, Ok(Outcome::Done(_)));

    let r = say(&mut t, "play any Telugu comedy movie");
    let first = page_of(&t);
    println!("    {} | {} | tabs {}", first.url, first.title, first.tabs);
    t.check(
        "a video is open",
        done(&r) && first.url.contains("/watch?v="),
    );
    t.check(
        "in the same tab",
        first.tabs == 1 && browser_windows() == windows,
    );

    let r = say(&mut t, "pause the video");
    t.check("paused", done(&r));
    let r = say(&mut t, "pause");
    t.check(
        "already paused",
        matches!(&r, Ok(Outcome::Done(text)) if text.contains("already")),
    );
    let r = say(&mut t, "resume the video");
    t.check("playing again", done(&r));

    let r = say(&mut t, "play another one");
    let second = page_of(&t);
    println!("    {} | {}", second.url, second.title);
    t.check(
        "another video",
        done(&r) && second.url.contains("/watch?v=") && second.url != first.url,
    );

    let r = say(&mut t, "search for lofi music");
    let list = page_of(&t);
    println!("    {}", list.url);
    t.check(
        "searched in YouTube",
        done(&r) && list.url.contains("youtube.com/results?search_query=lofi"),
    );
    let r = say(&mut t, "play the second one");
    let third = page_of(&t);
    println!("    {} | {}", third.url, third.title);
    t.check(
        "the second one plays",
        done(&r) && third.url.contains("/watch?v="),
    );

    let r = say(&mut t, "open YouTube");
    t.check(
        "no second YouTube",
        done(&r) && page_of(&t).url == third.url,
    );
    let r = say(&mut t, "play the movie Qzxwv Blorptag Nonexistent");
    t.check(
        "plays nothing else if nothing fits",
        match &r {
            // YouTube shows other videos at times, and at times none.
            Ok(Outcome::Choices { .. }) => true,
            Err(Error::Failed(why)) => why.contains("no videos"),
            _ => false,
        },
    );
    t.check(
        "still one tab",
        page_of(&t).tabs == 1 && browser_windows() == windows,
    );
    t.finish();
}

/// Commands that belong together: the second one is for the app that the first
/// one opened.
#[test]
#[ignore = "opens Settings and Notepad, needs the downloaded local AI"]
fn context() {
    use hukum_core::agent::Brains;
    let (_engine, mut local) = local_model();
    let mut t = settings_window();
    let mut say = |t: &mut Live, text: &str| {
        let start = Instant::now();
        let brains = Brains {
            local: Some(&mut local),
            ..Brains::default()
        };
        let result = t.agent.handle(text, window::foreground(), brains);
        println!(
            "  {text}  ({:.1} s)\n    => {result:?}",
            start.elapsed().as_secs_f32()
        );
        t.rearm();
        result
    };
    let done = |r: &Result<Outcome>| matches!(r, Ok(Outcome::Done(_)));

    let r = say(&mut t, "open settings");
    t.check("settings", done(&r));
    let r = say(&mut t, "search for bluetooth");
    let front = window::foreground().unwrap();
    println!("    in front: {}", window::title(front));
    t.check(
        "searched in Settings",
        done(&r) && window::title(front) == "Settings",
    );
    t.sees("Bluetooth");

    let r = say(&mut t, "open notepad");
    t.check("notepad", done(&r));
    let pad = window::foreground().unwrap();
    let mut screen = hukum_core::screen::Screen::new().unwrap();
    let before = screen.focused_text(pad).unwrap().unwrap_or_default();
    let r = say(&mut t, "write a short poem about rain");
    let text = screen.focused_text(pad).unwrap().unwrap_or_default();
    println!("    {} letters in {}", text.len(), window::title(pad));
    t.check(
        "the poem is in that Notepad",
        done(&r) && window::foreground() == Some(pad) && text.to_lowercase().contains("rain"),
    );
    // Hukum writes into a new tab if there was a text. Only that goes away.
    if before != text && window::foreground() == Some(pad) {
        for keys in ["ctrl+a", "delete"] {
            let keys = hukum_core::commands::parse_keys(keys).unwrap();
            hukum_core::input::press(&keys.keys).unwrap();
            std::thread::sleep(Duration::from_millis(200));
        }
        tap_ctrl_w();
    }
    t.finish();
}
