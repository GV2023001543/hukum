//! A test session that writes down everything: each picture a model got, what
//! it proposed, who proposed it, how long it took and what came of it. The
//! result is always checked from outside, never by what a model says.
//!
//! HUKUM_OUT: a folder for the record. HUKUM_MODE: `holo` (it decides every
//! step) or `normal` (as in the app, with the AI service the user allowed).
//! HUKUM_TASKS: some numbers, such as 1,5 or x3. HUKUM_MODELS: LOCALAPPDATA with
//! the models, if they are not in the usual folder.

use std::io::Write;

use hukum_core::agent::Brains;
use hukum_core::brain::local::Local;
use hukum_core::brain::plan::Planned;
use hukum_core::brain::{Sight, Talk, remote::Chain, services};
use hukum_core::capture;
use hukum_core::intent::Sorted;
use hukum_core::privacy::Choices;
use hukum_core::prompt::Who;
use serde_json::{Value, json};

use super::*;

/// What happened in one task, in order.
#[derive(Default)]
struct Book {
    folder: PathBuf,
    task: String,
    start: Option<Instant>,
    events: Vec<Value>,
    pictures: usize,
}

#[derive(Clone, Default)]
struct Diary(Arc<Mutex<Book>>);

impl Diary {
    fn note(&self, kind: &str, mut what: Value) {
        let mut book = self.0.lock().unwrap();
        what["kind"] = kind.into();
        what["at"] = book.start.map(|s| s.elapsed().as_millis() as u64).into();
        book.events.push(what);
    }

    fn picture(&self, jpeg: &[u8]) -> String {
        let mut book = self.0.lock().unwrap();
        book.pictures += 1;
        let name = format!("{}-{:02}.jpg", book.task, book.pictures);
        std::fs::write(book.folder.join(&name), jpeg).unwrap();
        name
    }

    fn begin(&self, task: &str) {
        let mut book = self.0.lock().unwrap();
        book.task = task.into();
        book.start = Some(Instant::now());
        book.events.clear();
        book.pictures = 0;
    }

    /// One line for each task, so that a crash loses nothing.
    fn end(&self, mut task: Value) {
        let mut book = self.0.lock().unwrap();
        task["events"] = Value::Array(std::mem::take(&mut book.events));
        let file = book.folder.join("session.jsonl");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file);
        writeln!(file.unwrap(), "{task}").unwrap();
    }
}

/// A careful user: harmless things in the apps of the test are allowed.
/// Nothing that Hukum always asks about, and nothing in Windows Settings.
struct Careful(Diary);

impl Prompt for Careful {
    fn tell(&mut self, status: &Status) {
        let what = match status {
            Status::Step(step) => json!({"step": step}),
            Status::Asking(who) => json!({"asking": who.name, "cloud": who.cloud}),
            Status::Waiting(time) => json!({"waiting": time.as_millis() as u64}),
            Status::Looking(_) => json!({"looking": true}),
            Status::Pointing(_) => json!({"pointing": true}),
            Status::Showing { .. } => json!({"showing": true}),
            Status::Meant(text) => json!({"meant": text}),
        };
        self.0.note("status", what);
    }

    fn ask(&mut self, question: &Question) -> Receiver<bool> {
        const NEVER: [&str; 24] = [
            "delete",
            "remove",
            "send",
            "restart",
            "shut",
            "sign",
            "log o",
            "buy",
            "pay",
            "order",
            "post",
            "publish",
            "share",
            "uninstall",
            "reset",
            "replace",
            "overwrite",
            "close",
            "sleep",
            "hibernate",
            "install",
            "update",
            "clear",
            "turn",
        ];
        let (tx, rx) = channel();
        let (answer, what) = match question {
            Question::Approve(request) => {
                let action = request.action.to_lowercase();
                let app = ["chrome.exe", "notepad.exe", "explorer.exe"];
                let is_calculator = request.window == "Calculator";
                let yes = !request.always_asked
                    && (app.contains(&request.app.as_str()) || is_calculator)
                    && !NEVER.iter().any(|word| action.contains(word));
                let what = json!({
                    "action": request.action, "app": request.app, "window": request.window,
                    "reason": request.reason, "always": request.always_asked,
                });
                (yes, what)
            }
            Question::Resume(why) => (false, json!({"paused": why})),
            // Another service than the one the user allowed for that.
            Question::Switch { next, .. } => (false, json!({"switch": next.name})),
        };
        let mut what = what;
        what["answer"] = answer.into();
        self.0.note("question", what);
        tx.send(answer).unwrap();
        rx
    }

    fn ask_text(&mut self, question: &str) -> Receiver<String> {
        self.0.note("question", json!({"text": question}));
        channel().1
    }
}

/// Passes everything on, and writes down the steps.
struct Seen<B> {
    brain: B,
    diary: Diary,
    /// What Holo itself said, before Hukum turned it into an action.
    own: fn(&B) -> Option<String>,
}

impl<B: Brain> Brain for Seen<B> {
    fn next(&mut self, view: &View, tell: &mut dyn FnMut(Status)) -> Result<String> {
        let shot = view.shot.as_ref().and_then(|shot| shot.sized(1600));
        let picture = shot.map(|shot| self.diary.picture(&shot.jpeg));
        let start = Instant::now();
        let reply = self.brain.next(view, tell);
        let took = start.elapsed().as_millis() as u64;
        let id = reply.as_ref().ok().and_then(|reply| {
            let reply: Value = serde_json::from_str(reply).ok()?;
            Some(reply["control_id"].as_str()?.to_string())
        });
        let control = id.and_then(|id| view.controls.iter().find(|c| c.id == id));
        let own = (self.own)(&self.brain);
        self.diary.note(
            "decision",
            json!({
                "goal": view.goal, "app": view.app, "title": view.title, "picture": picture,
                "controls": view.controls.len(), "keyboard": view.keyboard,
                "history": view.history, "correction": view.correction,
                "by": if self.brain.who().cloud { self.brain.who().name }
                    else if own.is_some() { "Holo".into() } else { "Qwen or Holo's finger".into() },
                "said": own, "ms": took,
                "reply": reply.as_ref().map_err(ToString::to_string).map_or_else(|e| e, String::clone),
                "control": control.map(|c| json!({"kind": c.kind, "name": c.name, "place": c.place})),
            }),
        );
        reply
    }
    fn take_back(&mut self) {
        self.diary.note("look again", json!({}));
        self.brain.take_back();
    }
    fn plan(&mut self, goal: &str) -> Result<Vec<Planned>> {
        let plan = self.brain.plan(goal);
        self.diary
            .note("plan", json!({"plan": format!("{plan:?}")}));
        plan
    }
    fn sort(&mut self, text: &str) -> Result<Sorted> {
        let sorted = self.brain.sort(text);
        self.diary
            .note("sorted", json!({"sorted": format!("{sorted:?}")}));
        sorted
    }
    fn see(&mut self, sight: &Sight, tell: &mut dyn FnMut(Status)) -> Result<String> {
        let said = self.brain.see(sight, tell);
        self.diary.note("saw", json!({"said": format!("{said:?}")}));
        said
    }
    fn answer(&mut self, talk: &Talk, tell: &mut dyn FnMut(Status)) -> Result<String> {
        let said = self.brain.answer(talk, tell);
        self.diary
            .note("answered", json!({"said": format!("{said:?}")}));
        said
    }
    fn ready(&self) -> Result<()> {
        self.brain.ready()
    }
    fn translate(&mut self, text: &str) -> Result<String> {
        self.brain.translate(text)
    }
    fn sees(&self) -> bool {
        self.brain.sees()
    }
    fn acts(&self) -> bool {
        self.brain.acts()
    }
    fn who(&self) -> Who {
        self.brain.who()
    }
    fn other(&self) -> Option<(Who, bool)> {
        self.brain.other()
    }
    fn switch(&mut self) {
        self.brain.switch();
    }
    fn use_only(&mut self, id: services::Id) -> Result<()> {
        self.brain.use_only(id)
    }
}

struct Session {
    diary: Diary,
    local: Seen<Local>,
    cloud: Option<Seen<Chain>>,
    by_holo: bool,
    _engine: Arc<hukum_core::engine::Engine>,
}

impl Session {
    fn start() -> Self {
        let folder = PathBuf::from(std::env::var_os("HUKUM_OUT").expect("HUKUM_OUT"));
        let diary = Diary::default();
        diary.0.lock().unwrap().folder = folder;
        let by_holo = match std::env::var("HUKUM_MODE").as_deref() {
            Ok("holo") => true,
            Ok("normal") => false,
            _ => panic!("HUKUM_MODE is holo or normal"),
        };
        // With the settings and the consent of the user, and only then.
        let cloud = (!by_holo)
            .then(|| {
                let choices = Choices::load(&Choices::default_path().unwrap());
                Chain::new(&choices, &Arc::new(choices.gate())).unwrap()
            })
            .flatten()
            .filter(|chain| chain.ready().is_ok());
        println!("mode: holo {by_holo}, cloud ready: {}", cloud.is_some());
        // Nothing else runs yet.
        if let Some(models) = std::env::var_os("HUKUM_MODELS") {
            unsafe { std::env::set_var("LOCALAPPDATA", models) };
        }
        let (engine, local) = local_model();
        let seen = |diary: &Diary, brain| Seen {
            brain,
            diary: diary.clone(),
            own: Local::own_words,
        };
        Self {
            local: seen(&diary, local),
            cloud: cloud.map(|brain| Seen {
                brain,
                diary: diary.clone(),
                own: |_| None,
            }),
            diary,
            by_holo,
            _engine: engine,
        }
    }

    fn agent(&self) -> Agent {
        Agent::with_prompt(Box::new(Careful(self.diary.clone()))).unwrap()
    }

    /// Like a user who gives up after two minutes.
    fn run(&mut self, agent: &mut Agent, goal: &str, target: Option<WindowId>) -> (Value, String) {
        let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = Arc::clone(&over);
        std::thread::spawn(move || {
            let start = Instant::now();
            while !flag.load(std::sync::atomic::Ordering::SeqCst) {
                if start.elapsed() > Duration::from_secs(120) {
                    return stop::stop_now();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let start = Instant::now();
        let result = if self.by_holo {
            agent.run_by_sight(goal, target, &mut self.local)
        } else {
            let brains = Brains {
                local: Some(&mut self.local),
                cloud: self.cloud.as_mut().map(|brain| brain as &mut dyn Brain),
                ..Brains::default()
            };
            agent.handle(goal, target, brains)
        };
        let seconds = start.elapsed().as_secs_f32();
        over.store(true, std::sync::atomic::Ordering::SeqCst);
        let said = format!("{result:?}");
        let about = json!({
            "goal": goal, "seconds": seconds, "actions": agent.summary.kinds,
            "level": format!("{:?}", agent.summary.level), "claims": result.is_ok(), "said": said,
        });
        (about, said)
    }

    fn last_picture(&self, id: Option<WindowId>) -> Option<String> {
        let shot = capture::with_menus(id?).ok()?;
        Some(self.diary.picture(&shot.jpeg))
    }
}

fn wanted(name: &str) -> bool {
    std::env::var("HUKUM_TASKS").map_or(true, |list| list.split(',').any(|n| n.trim() == name))
}

/// The names in the folders where a task could leave something.
fn places() -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var("USERPROFILE").unwrap());
    let all = [
        "Documents",
        "Downloads",
        "Desktop",
        "OneDrive\\Documents",
        "OneDrive\\Desktop",
    ];
    all.iter()
        .map(|p| home.join(p))
        .filter(|p| p.is_dir())
        .collect()
}

fn files() -> Vec<PathBuf> {
    let list = places()
        .into_iter()
        .filter_map(|p| std::fs::read_dir(p).ok());
    list.flatten()
        .filter_map(|f| Some(f.ok()?.path()))
        .collect()
}

/// The 10 tasks of the PRD, section 17, one at a time.
#[test]
#[ignore = "takes over the screen, for a report"]
fn report_tasks() {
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
    let mut session = Session::start();
    let kept = PathBuf::from(std::env::var_os("HUKUM_OUT").unwrap()).join("made");
    std::fs::create_dir_all(&kept).unwrap();
    for (at, goal) in GOALS.iter().enumerate() {
        let n = at + 1;
        if !wanted(&n.to_string()) {
            continue;
        }
        let task = stop::begin_task().unwrap();
        let mut agent = session.agent();
        let (old, before) = (window::list(), files());
        session.diary.begin(&format!("t{n:02}"));
        let taken = ["Test", "hukum-test.txt"];
        let is_free = before
            .iter()
            .all(|f| !taken.iter().any(|name| f.ends_with(name)));
        let fits = is_free
            && (![4, 6, 9].contains(&n) || blank_notepad(&mut agent))
            && (![1, 6, 10].contains(&n) || blank_chrome(&mut agent));
        if !fits {
            println!("TASK {n}: NOT RUN, the start was not as needed");
            session
                .diary
                .end(json!({"task": n, "goal": goal, "result": "not run"}));
            continue;
        }
        show_desktop();
        session.diary.begin(&format!("t{n:02}"));
        let (mut about, said) = session.run(&mut agent, goal, None);
        drop(task);
        std::thread::sleep(Duration::from_millis(2500));
        let front = window::foreground().and_then(|id| window::describe(id).ok());
        let id = front.as_ref().map(|w| w.id);
        let title = front.as_ref().map(|w| w.title.clone()).unwrap_or_default();
        let mut screen = hukum_core::screen::Screen::new().unwrap();
        let names: Vec<String> = id
            .and_then(|id| screen.read(id).ok())
            .map(|all| all.controls.into_iter().map(|c| c.name).collect())
            .unwrap_or_default();
        let sees = |text: &str| names.iter().any(|name| name.contains(text));
        let text = id
            .and_then(|id| screen.focused_text(id).ok().flatten())
            .unwrap_or_default();
        let new: Vec<PathBuf> = files()
            .into_iter()
            .filter(|f| !before.contains(f))
            .collect();
        let made = |name: &str| new.iter().find(|f| f.ends_with(name));
        let lines = text.split(['\r', '\n']).filter(|l| !l.trim().is_empty());
        let ok = match n {
            1 => title.to_lowercase().starts_with("weather"),
            2 => made("Test")
                .is_some_and(|f| f.is_dir() && f.parent().unwrap().ends_with("Downloads")),
            3 => sees("Add device"),
            4 => made("hukum-test.txt")
                .and_then(|f| std::fs::read_to_string(f).ok())
                .is_some_and(|text| text.trim() == "Hello from Hukum"),
            5 => sees("Display is 100"),
            6 => title.ends_with("Notepad") && text.contains("Tokyo"),
            7 => {
                let scale = id.map_or(0, |id| window::dpi(id) * 100 / 96);
                sees("Scale") && said.contains(&format!("{scale}%"))
            }
            // Only the picture shows the order.
            8 => title.starts_with("Documents"),
            9 => title.ends_with("Notepad") && lines.count() == 3,
            _ => title.contains("Rust") && title.contains("Wikipedia"),
        };
        about["task"] = n.into();
        about["result"] = if ok { "pass" } else { "fail" }.into();
        about["title"] = title.as_str().into();
        about["text"] = text.chars().take(300).collect::<String>().into();
        about["last"] = session.last_picture(id).into();
        about["new_files"] = new.len().into();
        println!(
            "TASK {n}: {} {} s {title:?}\n   {said}",
            about["result"], about["seconds"]
        );
        session.diary.end(about);
        // Close only what was not open before. Notepad has tabs of the user.
        for id in window::list() {
            let is_mine = window::describe(id).is_ok_and(|w| {
                let apps = ["chrome.exe", "explorer.exe", "applicationframehost.exe"];
                apps.contains(&w.exe.to_lowercase().as_str()) || w.title == "Calculator"
            });
            if is_mine && !old.contains(&id) && !window::title(id).is_empty() {
                let _ = window::request(id, WindowChange::Close);
            }
        }
        std::thread::sleep(Duration::from_millis(1200));
        // Nothing is deleted. What the task made goes to the record.
        for file in new {
            let name = file.file_name().unwrap().to_string_lossy().into_owned();
            if ["Test", "New folder", "hukum-test"]
                .iter()
                .any(|n| name.starts_with(n))
            {
                let moved = std::fs::rename(&file, kept.join(format!("t{n:02} {name}")));
                println!("   kept {name}: {moved:?}");
            } else {
                println!("   NEW and left there: {name}");
            }
        }
    }
}

/// What the 10 tasks do not have: windows that pop up, pages that are late,
/// scrolling, tabs, forms, wrong ways, and sentences that no rule was made for.
#[test]
#[ignore = "takes over the screen, for a report"]
fn report_more() {
    type Open = fn() -> Live;
    const MORE: [(&str, Open, &str, &str); 21] = [
        (
            "x1",
            || chrome_page("popup.html"),
            "open the delivery information",
            "title: Delivery information",
        ),
        (
            "x2",
            || chrome_page("late.html"),
            "press the Continue button",
            "title: Continued",
        ),
        (
            "x3",
            || chrome_page("long.html"),
            "scroll down to the end of this page and press Show more",
            "title: More shown",
        ),
        (
            "x4",
            || chrome_page("form.html"),
            "fill in the name Asha and the city Pune, tick Gift wrap and press Preview",
            "title: Preview Asha Pune gift",
        ),
        (
            "x5",
            || chrome_pages(&["form.html", "long.html"]),
            "switch to the tab called Garden magazine",
            "title: Garden magazine",
        ),
        (
            "x6",
            || chrome_page("maze.html"),
            "find the opening hours",
            "title: Opening hours",
        ),
        (
            "x7",
            notepad_window,
            "open the View menu and then open Zoom",
            "Zoom in",
        ),
        (
            "x8",
            explorer_window,
            "pick the file called notes.txt",
            "selected: notes",
        ),
        (
            "x9",
            notepad_window,
            "put the words see you on Friday into this document",
            "text: see you on Friday",
        ),
        ("x10", notepad_window, "bring up the Edit menu", "Find next"),
        (
            "x11",
            chrome_window,
            "hit the second button from the left",
            "Clicked Beta",
        ),
        (
            "x12",
            chrome_window,
            "put Chennai into the box for the city",
            "value: Chennai",
        ),
        (
            "x13",
            chrome_window,
            "mark the little box next to Tick me and press Alpha",
            "Clicked Alpha",
        ),
        (
            "x14",
            || chrome_page("drawn.html"),
            "skip to the next song",
            "title: Playing Blue Sky",
        ),
        (
            "x15",
            || chrome_page("drawn.html"),
            "start recording with the round button",
            "title: Recording",
        ),
        (
            "x16",
            || chrome_page("drawn.html"),
            "make the music stop",
            "title: Music stopped",
        ),
        (
            "x17",
            || chrome_at("https://docs.python.org/3/"),
            "take me to the page with the library reference",
            "title: The Python standard library",
        ),
        (
            "x18",
            || chrome_at("https://news.ycombinator.com/"),
            "show the newest stories",
            "url: /newest",
        ),
        (
            "x19",
            || chrome_at("https://github.com/ggml-org/llama.cpp"),
            "show me the pull requests",
            "url: /pulls",
        ),
        (
            "x20",
            || chrome_at("https://en.wikipedia.org/wiki/Main_Page"),
            "find the article about the Taj Mahal",
            "title: Taj Mahal",
        ),
        (
            "x21",
            || chrome_at("https://www.youtube.com/"),
            "look for cooking videos about biryani",
            "url: biryani",
        ),
    ];
    let mut session = Session::start();
    for (name, open, goal, want) in MORE {
        if !wanted(name) {
            continue;
        }
        let mut t = open();
        let is_web = matches!(name, "x17" | "x18" | "x19" | "x20" | "x21");
        std::thread::sleep(Duration::from_millis(if is_web { 2500 } else { 300 }));
        t.agent = session.agent();
        window::activate(t.id).unwrap();
        session.diary.begin(name);
        let (mut about, said) = session.run(&mut t.agent, goal, Some(t.id));
        t.rearm();
        std::thread::sleep(Duration::from_millis(3000));
        let ok = reached(&t, want);
        about["task"] = name.into();
        about["result"] = if ok { "pass" } else { "fail" }.into();
        about["title"] = window::title(t.id).into();
        about["want"] = want.into();
        about["last"] = session.last_picture(Some(t.id)).into();
        println!(
            "TASK {name}: {} {} s {goal}\n   {said}",
            about["result"], about["seconds"]
        );
        session.diary.end(about);
        if window::title(t.id).contains("Notepad") {
            // The text is in the test's own file. Without this, Notepad asks
            // about it, and that is in the way of everything later.
            if window::title(t.id).starts_with("*hukum-live.txt") {
                let _ = t.run("press ctrl+s");
            }
            let _ = t.run("press esc");
            let _ = t.run("press esc");
        }
        t.task = None;
        t.passed += 1;
        t.finish();
        std::thread::sleep(Duration::from_millis(700));
    }
}
