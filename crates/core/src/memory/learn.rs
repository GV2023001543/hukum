//! The learning engine. After each request it gets a short note about what
//! happened, and learns from it in a thread of its own: what was done and how
//! it went, which apps are used, and which are opened together. What it
//! notices by itself is only a suggestion until the user says yes.
//!
//! A task never waits for it. If it breaks, Hukum works on without it.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU8, Ordering::SeqCst};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

use super::store::{Item, Kind, New};
use super::{Memories, guard, now, recall, steps, teach, words};
use crate::engine;
use crate::intent::plain;
use crate::log;
use crate::types::Result;

const DAY: i64 = 24 * 60 * 60;
/// A diary entry is kept this long.
const KEEP_TASK: i64 = 90 * DAY;
const KEEP_SUGGESTION: i64 = 30 * DAY;
/// Apps that are opened with shorter breaks belong together.
const TOGETHER: i64 = 10 * 60;
/// So often, before Hukum suggests a workflow.
const OFTEN: u32 = 3;
const MOST_APPS: usize = 6;
/// Between two times of cleaning up.
const TIDY: i64 = 6 * 60 * 60;
/// The user does nothing for so long.
const IDLE: Duration = Duration::from_secs(120);
const FREE_MEMORY: u64 = 1536 * 1024 * 1024;
/// Questions that may have a fact about the user in them. Only in memory.
const MOST_WAITING: usize = 5;
/// It breaks again and again, so it stops.
const MOST_PROBLEMS: u32 = 3;

/// How a request ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    Done,
    /// It was done, but not seen to work.
    Unsure,
    Answered,
    Failed,
    Refused,
    /// The user stopped it, or has to choose.
    Open,
}

impl Ending {
    pub fn word(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Unsure => "not sure",
            Self::Answered => "answered",
            Self::Failed => "failed",
            Self::Refused => "refused",
            Self::Open => "stopped",
        }
    }
}

/// What the engine learns from. It never has a text that was typed.
#[derive(Debug, Clone)]
pub struct Event {
    /// Seconds since 1970, UTC, and the day on the clock of the user.
    pub at: i64,
    pub day: i64,
    pub said: String,
    pub ending: Ending,
    pub why: String,
    /// Who did it, see [`LOCAL`].
    pub by: &'static str,
    /// Names of apps that were opened.
    pub opened: Vec<String>,
    /// A workflow opened them, so they say nothing about a habit.
    pub by_flow: bool,
}

/// The AI on this PC did it, or tried it first.
pub const LOCAL: &str = "Local AI";
pub const HANDED_OVER: &str = "Local AI, then Cloud AI";

enum Message {
    Did(Event),
    /// The user said that the last request was done right, or wrong.
    Judged {
        said: String,
        good: bool,
    },
}

/// Finds facts about the user in a sentence. The AI on this PC can do it.
pub trait Reader: Send {
    /// Only if this costs nothing now.
    fn is_ready(&self) -> bool;
    fn facts(&mut self, sentence: &str) -> Result<Vec<String>>;
}

/// Every part of Hukum has a copy of this handle.
#[derive(Clone)]
pub struct Learner(Arc<Inner>);

struct Inner {
    way: Way,
    health: AtomicU8,
}

enum Way {
    /// Nothing is learned.
    Off,
    /// At once, in the same thread.
    Here(Box<Mutex<Engine>>),
    Thread(Mutex<Sender<Message>>),
}

const FINE: u8 = 0;
const BROKEN: u8 = 1;

impl Learner {
    fn new(way: Way) -> Self {
        Self(Arc::new(Inner {
            way,
            health: AtomicU8::new(FINE),
        }))
    }

    pub fn none() -> Self {
        Self::new(Way::Off)
    }

    /// Without a thread, for tests and for the program without windows.
    pub fn here(memories: Memories) -> Self {
        Self::new(Way::Here(Box::new(Mutex::new(Engine::new(memories, None)))))
    }

    /// In the background, with a low priority.
    pub fn start(memories: Memories, reader: Option<Box<dyn Reader>>) -> Self {
        let (sender, inbox) = mpsc::channel();
        let learner = Self::new(Way::Thread(Mutex::new(sender)));
        // Without a strong handle, the thread ends with the last user of it.
        let inner = Arc::downgrade(&learner.0);
        let started = std::thread::Builder::new()
            .name("hukum-learning".into())
            .spawn(move || {
                let _ =
                    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
                // The first look into the dictionary takes a moment.
                let _ = words::is_common("hello");
                let mut engine = Engine::new(memories, reader);
                let mut problems = 0;
                loop {
                    let message = match inbox.recv_timeout(Duration::from_secs(60)) {
                        Ok(message) => Some(message),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => return,
                    };
                    let work = AssertUnwindSafe(|| match &message {
                        Some(message) => engine.hear(message),
                        None => engine.rest(now(), is_quiet),
                    });
                    if catch_unwind(work).is_err() {
                        problems += 1;
                        log::memory("the learning had a problem");
                        if problems >= MOST_PROBLEMS {
                            if let Some(inner) = inner.upgrade() {
                                inner.health.store(BROKEN, SeqCst);
                            }
                            return;
                        }
                    }
                }
            });
        if started.is_err() {
            learner.0.health.store(BROKEN, SeqCst);
        }
        learner
    }

    /// It stopped because of a problem. Everything else still works.
    pub fn is_broken(&self) -> bool {
        self.0.health.load(SeqCst) == BROKEN
    }

    /// A request is over.
    pub fn did(&self, event: Event) {
        self.tell(Message::Did(event));
    }

    pub fn judged(&self, said: &str, good: bool) {
        self.tell(Message::Judged {
            said: said.into(),
            good,
        });
    }

    fn tell(&self, message: Message) {
        match &self.0.way {
            Way::Off => {}
            Way::Here(engine) => {
                let mut engine = engine.lock().unwrap_or_else(|p| p.into_inner());
                if catch_unwind(AssertUnwindSafe(|| engine.hear(&message))).is_err() {
                    self.0.health.store(BROKEN, SeqCst);
                }
            }
            Way::Thread(sender) => {
                let _ = sender
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .send(message);
            }
        }
    }

    /// As if some quiet time passed.
    #[cfg(test)]
    pub(crate) fn rest(&self, now: i64) {
        if let Way::Here(engine) = &self.0.way {
            engine.lock().unwrap().rest(now, || true);
        }
    }
}

/// Is it a good moment for work that can wait?
fn is_quiet() -> bool {
    let mut last = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    let known = unsafe { GetLastInputInfo(&mut last) }.as_bool();
    // Both start again at 0 after 49 days.
    let quiet = unsafe { GetTickCount() }.wrapping_sub(last.dwTime);
    known
        && quiet >= IDLE.as_millis() as u32
        && !engine::saves_power()
        && engine::free_memory() >= FREE_MEMORY
}

/// Apps that were opened one after the other.
#[derive(Default)]
struct Session {
    apps: Vec<String>,
    last: i64,
}

struct Engine {
    memories: Memories,
    reader: Option<Box<dyn Reader>>,
    session: Session,
    tidied: i64,
    /// Sentences for the reader.
    sentences: VecDeque<String>,
}

impl Engine {
    fn new(memories: Memories, reader: Option<Box<dyn Reader>>) -> Self {
        Self {
            memories,
            reader,
            session: Session::default(),
            tidied: 0,
            sentences: VecDeque::new(),
        }
    }

    fn hear(&mut self, message: &Message) {
        if !self.memories.learns() {
            self.session = Session::default();
            self.sentences.clear();
            return;
        }
        match message {
            Message::Did(event) => self.learn(event),
            Message::Judged { said, good } => self.judge(said, *good),
        }
    }

    fn learn(&mut self, event: &Event) {
        self.close_session(event.at);
        if event.ending == Ending::Answered {
            if self.reader.is_some() && may_have_a_fact(&event.said) {
                self.sentences.truncate(MOST_WAITING - 1);
                self.sentences.push_front(event.said.clone());
            }
            return;
        }
        self.write_diary(event);
        if !matches!(event.ending, Ending::Done | Ending::Unsure) {
            return;
        }
        for app in &event.opened {
            self.count(New::noticed(Kind::Habit, plain(app), app), event.at);
            if !event.by_flow {
                if !self.session.apps.contains(app) {
                    self.session.apps.push(app.clone());
                }
                self.session.last = event.at;
            }
        }
    }

    /// Nothing happens now.
    fn rest(&mut self, now: i64, is_quiet: impl Fn() -> bool) {
        if !self.memories.learns() {
            self.sentences.clear();
            return;
        }
        self.close_session(now);
        let is_due = now - self.tidied >= TIDY;
        if !(is_due || !self.sentences.is_empty()) || !is_quiet() {
            return;
        }
        if is_due {
            self.tidied = now;
            if let Ok(gone @ 1..) = self.memories.write(|store| store.tidy(now)) {
                log::memory("old memories were removed or put together");
                let _ = gone;
            }
        }
        self.read_sentence();
    }

    /// One row for each request and day, in short. What the user wrote to
    /// somebody is not in it.
    fn write_diary(&self, event: &Event) {
        let said = guard::outline(&event.said);
        if plain(&said).is_empty() {
            return;
        }
        let key = task_key(event.day, &said);
        let steps = vec![
            event.ending.word().to_string(),
            guard::outline(&event.why),
            event.by.to_string(),
        ];
        let good = event.ending == Ending::Done;
        let bad = event.ending == Ending::Failed;
        let new = New::noticed(Kind::Task, key.clone(), said).steps(steps.clone());
        let new = new.lasts(KEEP_TASK);
        let _ = self.memories.write(|store| {
            let old = store.named(Kind::Task, &key).map(|item| item.id);
            let id = match old {
                Some(id) => id,
                None => {
                    if super::may_be_noticed(&new).is_err() {
                        return Ok(());
                    }
                    store.save(new, event.at)?.id()
                }
            };
            store.change(id, |item| {
                item.steps = steps;
                item.uses += 1;
                item.good += u32::from(good);
                item.bad += u32::from(bad);
                item.updated = event.at;
            })
        });
    }

    /// The user said whether it was right.
    fn judge(&self, said: &str, good: bool) {
        let said = guard::outline(said);
        let _ = self.memories.write(|store| {
            let newest = store.of(Kind::Task).filter(|item| item.text == said);
            let Some(id) = newest.max_by_key(|item| item.updated).map(|item| item.id) else {
                return Ok(());
            };
            store.change(id, |item| {
                item.importance = item.importance.max(0.6);
                match good {
                    true => item.good += 1,
                    false => {
                        item.good = item.good.saturating_sub(1);
                        item.bad += 1;
                        if item.steps.len() < 2 {
                            item.steps.resize(2, String::new());
                        }
                        item.steps[0] = Ending::Failed.word().into();
                        item.steps[1] = "You said that it was wrong.".into();
                    }
                }
            })
        });
    }

    /// Once more.
    fn count(&self, new: New, now: i64) {
        let _ = self.memories.write(|store| {
            super::may_be_noticed(&new)?;
            let id = store.save(new, now)?.id();
            store.change(id, |item| {
                item.uses += 1;
                item.used = Some(now);
            })
        });
    }

    // ----- Apps that belong together -----

    fn close_session(&mut self, now: i64) {
        if self.session.apps.is_empty() || now - self.session.last < TOGETHER {
            return;
        }
        let mut apps = std::mem::take(&mut self.session).apps;
        apps.sort();
        if (2..=MOST_APPS).contains(&apps.len()) {
            self.count(set_of(&apps), now);
            self.suggest(&apps, now);
        }
    }

    /// A part of these apps was opened together often enough.
    fn suggest(&self, apps: &[String], now: i64) {
        let Some(found) = self.memories.read(|store| {
            let sets: Vec<&Item> = store
                .of(Kind::Habit)
                .filter(|i| i.steps.len() > 1)
                .collect();
            let names = |item: &Item| -> Vec<String> {
                let names = item.steps.iter().filter_map(|step| steps::opens(step));
                names.map(str::to_string).collect()
            };
            let sets: Vec<(Vec<String>, &Item)> =
                sets.into_iter().map(|item| (names(item), item)).collect();
            let has = |all: &[String], some: &[String]| some.iter().all(|app| all.contains(app));
            let known: Vec<Vec<String>> = store.of(Kind::Workflow).map(names).collect();
            let mut best: Option<Vec<String>> = None;
            for (other, _) in &sets {
                let both: Vec<String> = apps
                    .iter()
                    .filter(|app| other.contains(app))
                    .cloned()
                    .collect();
                let times: u32 = sets
                    .iter()
                    .filter(|(set, _)| has(set, &both))
                    .map(|(_, item)| item.uses)
                    .sum();
                let refused = sets.iter().any(|(set, item)| *set == both && item.bad > 0);
                let is_known = known
                    .iter()
                    .any(|flow| flow.len() == both.len() && has(flow, &both));
                let larger = both.len() > best.as_ref().map_or(1, Vec::len);
                if times >= OFTEN && larger && !refused && !is_known {
                    best = Some(both);
                }
            }
            let name = (1..)
                .map(|number| match number {
                    1 => "usual apps".to_string(),
                    _ => format!("usual apps {number}"),
                })
                .find(|name| store.named(Kind::Workflow, name).is_none())?;
            Some((best?, name))
        }) else {
            return;
        };
        let Some((apps, name)) = found else {
            return;
        };
        let steps = apps.iter().map(|app| format!("open {app}")).collect();
        let new = New::noticed(Kind::Workflow, name.clone(), name).steps(steps);
        let _ = self
            .memories
            .save_at(new.sure(0.7).waits().lasts(KEEP_SUGGESTION), now);
    }

    // ----- Facts in what the user said -----

    /// The AI on this PC looks for a fact about the user. It is only kept if
    /// every word of it was really said, and only as a suggestion.
    fn read_sentence(&mut self) {
        let Some(reader) = self.reader.as_mut().filter(|reader| reader.is_ready()) else {
            return;
        };
        let Some(sentence) = self.sentences.pop_back() else {
            return;
        };
        for fact in reader.facts(&sentence).unwrap_or_default() {
            let fact = teach::sentence(fact.trim().trim_end_matches('.'));
            let key = teach::about(&fact);
            let is_new = self
                .memories
                .read(|store| store.named(Kind::Fact, &key).is_none());
            if is_new == Some(true) && is_said(&fact, &sentence) {
                let new = New::noticed(Kind::Fact, key, &fact).sure(0.7).waits();
                let _ = self.memories.save(new.lasts(KEEP_SUGGESTION));
            }
        }
    }
}

fn set_of(apps: &[String]) -> New {
    let steps: Vec<String> = apps.iter().map(|app| format!("open {app}")).collect();
    let text = steps::listed(apps);
    New::noticed(Kind::Habit, format!("with {}", plain(&text)), text).steps(steps)
}

fn task_key(day: i64, said: &str) -> String {
    format!("{day} {}", plain(said))
}

/// The day of a diary entry, see [`super::day`].
pub fn day_of(task: &Item) -> Option<i64> {
    task.key.split_once(' ')?.0.parse().ok()
}

/// "I work from home, so which chair is good for me?"
fn may_have_a_fact(text: &str) -> bool {
    const MINE: &[&str] = &["i", "i'm", "i've", "my", "we", "our"];
    let words = plain(text);
    let count = words.split_whitespace().count();
    (5..=60).contains(&count)
        && words.split_whitespace().any(|word| MINE.contains(&word))
        && guard::check(text) == guard::Check::Fine
}

/// Nothing in it was made up.
pub(crate) fn is_said(fact: &str, sentence: &str) -> bool {
    const STARTS: &[&str] = &["my", "i", "i'm", "i am", "our", "we"];
    let words = recall::words(fact);
    let said = recall::words(sentence);
    let count = fact.split_whitespace().count();
    (3..=15).contains(&count)
        && !fact.contains('?')
        && crate::intent::after_any(fact, STARTS).is_some()
        && !words.is_empty()
        && words.iter().all(|word| said.contains(word))
        && crate::intent::says_not(fact) == crate::intent::says_not(sentence)
}

// ----- What happened before -----

/// How the same request went before.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Before {
    /// How often the AI on this PC did it, and how often it could not.
    pub good: u32,
    pub bad: u32,
}

impl Before {
    /// The AI on this PC only loses time with it.
    pub fn is_too_hard(self) -> bool {
        self.good == 0 && self.bad >= 2
    }
}

pub fn before(memories: &Memories, said: &str) -> Before {
    let said = guard::outline(said);
    let mut all = Before::default();
    memories.read(|store| {
        for task in store.of(Kind::Task).filter(|task| task.text == said) {
            match task.steps.get(2).map(String::as_str) {
                Some(LOCAL) => {
                    all.good += task.good;
                    all.bad += task.bad;
                }
                Some(HANDED_OVER) => all.bad += task.uses,
                _ => {}
            }
        }
    });
    all
}

/// The user does not want this suggestion, and not once more.
pub(super) fn refuse(memories: &Memories, item: &Item) -> Result<()> {
    let names = item.steps.iter().filter_map(|step| steps::opens(step));
    let mut apps: Vec<String> = names.map(str::to_string).collect();
    apps.sort();
    memories.manage(|store| {
        store.delete(&[item.id])?;
        if item.kind == Kind::Workflow && apps.len() > 1 {
            let id = store.save(set_of(&apps), now())?.id();
            store.change(id, |set| set.bad += 1)?;
        }
        store.note("Suggestion declined", None, now())
    })
}

#[cfg(test)]
mod tests {
    use super::super::testing::empty;
    use super::*;

    const START: i64 = 1_800_000_000;

    fn event(at: i64, said: &str, ending: Ending, opened: &[&str]) -> Event {
        Event {
            at,
            day: at / DAY,
            said: said.into(),
            ending,
            why: String::new(),
            by: LOCAL,
            opened: opened.iter().map(|app| app.to_string()).collect(),
            by_flow: false,
        }
    }

    fn of(memories: &Memories, kind: Kind) -> Vec<Item> {
        let mut all = memories.all();
        all.retain(|item| item.kind == kind);
        all
    }

    #[test]
    fn the_diary_has_one_row_for_a_request_and_day() {
        let memories = empty();
        let learner = Learner::here(memories.clone());
        learner.did(event(START, "play some music", Ending::Failed, &[]));
        learner.did(event(START + 60, "play some music", Ending::Done, &[]));
        learner.did(event(START + DAY, "play some music", Ending::Done, &[]));
        let tasks = of(&memories, Kind::Task);
        assert_eq!(tasks.len(), 2);
        let first = tasks.iter().find(|task| task.uses == 2).unwrap();
        assert_eq!((first.good, first.bad), (1, 1));
        assert_eq!(first.steps[0], "done");
        assert_eq!(day_of(first), Some(START / DAY));
        assert!(first.expires.is_some());
        assert!(memories.activity(9).is_empty(), "a diary is no news");
    }

    #[test]
    fn nothing_that_was_typed_gets_into_the_diary() {
        let memories = empty();
        let learner = Learner::here(memories.clone());
        for said in [
            "write to Asha that I am late",
            "type \"meet me at 9\" in Notepad",
            "my password is tiger",
            "what can I do against my depression",
            "open https://example.com/?id=12345",
        ] {
            learner.did(event(START, said, Ending::Done, &[]));
        }
        let all: Vec<String> = of(&memories, Kind::Task)
            .into_iter()
            .map(|t| t.text)
            .collect();
        for private in ["late", "meet", "tiger", "depression", "12345"] {
            assert!(!all.iter().any(|text| text.contains(private)), "{all:?}");
        }
        assert!(!all.is_empty());
    }

    #[test]
    fn apps_that_are_opened_together_become_a_suggestion() {
        let memories = empty();
        let learner = Learner::here(memories.clone());
        let mut at = START;
        for extra in [None, Some("Paint"), None] {
            assert!(of(&memories, Kind::Workflow).is_empty());
            for app in ["Google Chrome", "Notepad"].into_iter().chain(extra) {
                learner.did(event(at, "open it", Ending::Done, &[app]));
                at += 60;
            }
            at += DAY;
            learner.rest(at);
        }
        let flows = of(&memories, Kind::Workflow);
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].steps, ["open Google Chrome", "open Notepad"]);
        assert!(!flows[0].is_active(), "the user has to say yes");
        assert_eq!(
            memories.activity(1)[0].what,
            "Waiting for your confirmation"
        );
        // It is not suggested twice, and never again after a no.
        let again = |at: i64| {
            for (after, app) in ["Notepad", "Google Chrome"].into_iter().enumerate() {
                learner.did(event(at + after as i64, "x y", Ending::Done, &[app]));
            }
            learner.rest(at + DAY);
        };
        again(at);
        assert_eq!(of(&memories, Kind::Workflow).len(), 1);
        memories.decline(flows[0].id).unwrap();
        again(at + 2 * DAY);
        assert!(of(&memories, Kind::Workflow).is_empty());
    }

    #[test]
    fn a_workflow_says_nothing_about_habits() {
        let memories = empty();
        let learner = Learner::here(memories.clone());
        for day in 0..5 {
            let mut event = event(
                START + day * DAY,
                "open my setup",
                Ending::Done,
                &["A", "B"],
            );
            event.by_flow = true;
            learner.did(event);
            learner.rest(START + day * DAY + DAY / 2);
        }
        assert!(of(&memories, Kind::Workflow).is_empty());
        let habits = of(&memories, Kind::Habit);
        assert!(habits.iter().all(|habit| habit.uses == 5) && habits.len() == 2);
    }

    #[test]
    fn what_was_too_hard_before_is_known() {
        let memories = empty();
        let learner = Learner::here(memories.clone());
        let said = "play the newest video of NASA";
        learner.did(event(START, said, Ending::Failed, &[]));
        assert!(!before(&memories, said).is_too_hard());
        let mut handed = event(START + DAY, said, Ending::Done, &[]);
        handed.by = HANDED_OVER;
        learner.did(handed);
        assert!(before(&memories, said).is_too_hard());
        assert!(!before(&memories, "play music").is_too_hard());
        learner.did(event(START + 2 * DAY, said, Ending::Done, &[]));
        assert!(!before(&memories, said).is_too_hard());
    }

    #[test]
    fn the_user_can_say_that_it_was_wrong() {
        let memories = empty();
        let learner = Learner::here(memories.clone());
        learner.did(event(START, "play music", Ending::Done, &[]));
        learner.judged("play music", false);
        let task = &of(&memories, Kind::Task)[0];
        assert_eq!((task.good, task.bad), (0, 1));
        assert_eq!(task.steps[0], "failed");
    }

    #[test]
    fn judging_a_short_task_row_does_not_panic() {
        let memories = empty();
        let short = New::noticed(
            Kind::Task,
            task_key(START / DAY, "play music"),
            "play music",
        );
        memories.save(short).unwrap();
        let learner = Learner::here(memories.clone());
        learner.judged("play music", false);
        let task = &of(&memories, Kind::Task)[0];
        assert_eq!(task.bad, 1);
        assert_eq!(task.steps[0], "failed");
        assert_eq!(task.steps[1], "You said that it was wrong.");
    }

    #[test]
    fn nothing_is_learned_while_it_is_off() {
        let memories = empty();
        memories.set(true, false);
        let learner = Learner::here(memories.clone());
        learner.did(event(START, "open Notepad", Ending::Done, &["Notepad"]));
        memories.set(false, true);
        learner.did(event(START, "open Notepad", Ending::Done, &["Notepad"]));
        assert!(memories.all().is_empty());
    }

    struct Ai(Vec<&'static str>);

    impl Reader for Ai {
        fn is_ready(&self) -> bool {
            true
        }
        fn facts(&mut self, _: &str) -> Result<Vec<String>> {
            Ok(self.0.iter().map(|fact| fact.to_string()).collect())
        }
    }

    #[test]
    fn a_fact_from_the_ai_waits_and_must_have_been_said() {
        let memories = empty();
        let ai = Ai(vec![
            "I work from home.",
            "I like chairs",
            "I do not work from home",
            "The user works",
        ]);
        let mut engine = Engine::new(memories.clone(), Some(Box::new(ai)));
        let said = "I work from home, so which chair is good";
        engine.hear(&Message::Did(event(START, said, Ending::Answered, &[])));
        engine.rest(START + 60, || false);
        assert!(memories.all().is_empty(), "the user is busy");
        engine.rest(START + 120, || true);
        let all = memories.all();
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].text, "I work from home");
        assert!(!all[0].is_active());
        for private in [
            "my salary is too low so how do I ask for more",
            "how high is the Eiffel tower in Paris",
        ] {
            assert!(!may_have_a_fact(private), "{private}");
        }
    }

    #[test]
    fn hukum_goes_on_if_the_learning_breaks() {
        struct Bad;
        impl Reader for Bad {
            fn is_ready(&self) -> bool {
                panic!("broken")
            }
            fn facts(&mut self, _: &str) -> Result<Vec<String>> {
                panic!("broken")
            }
        }
        let memories = empty();
        let engine = Engine::new(memories.clone(), Some(Box::new(Bad)));
        let learner = Learner::new(Way::Here(Box::new(Mutex::new(engine))));
        let said = "I work from home, so which chair is good";
        learner.did(event(START, said, Ending::Answered, &[]));
        let rest = catch_unwind(AssertUnwindSafe(|| learner.rest(START + 60)));
        assert!(rest.is_err());
        // The lock was held during the panic.
        learner.did(event(START, "open Notepad", Ending::Done, &["Notepad"]));
        assert_eq!(of(&memories, Kind::Habit).len(), 1);
    }

    #[test]
    fn it_works_in_a_thread_of_its_own() {
        let memories = empty();
        let learner = Learner::start(memories.clone(), None);
        learner.did(event(START, "open Notepad", Ending::Done, &["Notepad"]));
        for _ in 0..500 {
            if of(&memories, Kind::Habit).len() == 1 {
                assert!(!learner.is_broken());
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("nothing was learned");
    }
}
