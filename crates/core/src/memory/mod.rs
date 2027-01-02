//! What Hukum remembers about its user: facts, preferences, names, words,
//! earlier tasks, and how things are done. Everything stays on this computer.
//!
//! Only the user's own words and commands get in here, never a text from the
//! screen or from a model. One thing is different: the steps of a task that
//! worked can have the names of buttons, see agent/learned/ways.rs. Without a
//! file that works, Hukum goes on as if it had no memory.

pub mod guard;
pub mod learn;
pub mod recall;
pub mod seal;
pub mod spelling;
pub mod steps;
pub mod store;
pub mod teach;
pub mod words;
pub mod working;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::apps::{self, App};
use crate::intent::{no_article, plain};
use crate::types::{Error, Result};
use guard::Check;
use seal::Seal;
use steps::{Found, Part};
use store::{Activity, Consent, Item, Kind, New, Saved, Source, Store};

const OFF: &str = "the memory is off. You can turn it on in Settings, under Memory & Learning.";

/// Every part of Hukum has a copy of this handle. It can be used from any
/// thread.
#[derive(Clone)]
pub struct Memories(Arc<Inner>);

struct Inner {
    /// Or why it cannot be used.
    store: Mutex<std::result::Result<Store, String>>,
    path: Option<PathBuf>,
    /// The user wants a memory.
    on: AtomicBool,
    /// Hukum may also notice things by itself.
    learns: AtomicBool,
    /// The user wants to train a model with approved examples.
    examples: AtomicBool,
}

/// For Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Usage {
    pub memories: usize,
    pub bytes: u64,
}

/// Seconds since 1970, UTC.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64)
}

/// The number of this day on the clock of the user. 1 January 1970 is 0.
pub fn day() -> i64 {
    let time = unsafe { GetLocalTime() };
    day_number(time.wYear.into(), time.wMonth.into(), time.wDay.into())
}

/// The usual way to count days. The year begins in March here, so that the
/// day that comes only every four years is the last one.
fn day_number(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// The same name for "the browser", "my web browser" and "Browser".
pub fn name_key(text: &str) -> String {
    let name = no_article(text);
    teach::role(name).map_or_else(|| plain(name).replace(',', ""), str::to_string)
}

fn open(path: &Path) -> std::result::Result<Store, String> {
    let store = Seal::of_this_account().and_then(|seal| Store::open(path, seal));
    store.map_err(|error| match error {
        Error::Failed(why) | Error::Refused(why) | Error::Paused(why) => why,
        other => other.to_string(),
    })
}

impl Memories {
    fn new(store: std::result::Result<Store, String>, path: Option<PathBuf>, on: bool) -> Self {
        Self(Arc::new(Inner {
            store: Mutex::new(store),
            path,
            on: AtomicBool::new(on),
            learns: AtomicBool::new(on),
            examples: AtomicBool::new(false),
        }))
    }

    /// Nothing is remembered.
    pub fn none() -> Self {
        Self::new(Err(OFF.into()), None, false)
    }

    /// This never fails: see [`Memories::problem`].
    pub fn open(path: &Path) -> Self {
        Self::new(open(path), Some(path.to_path_buf()), true)
    }

    /// With a store that is open already.
    pub fn with(store: Store) -> Self {
        Self::new(Ok(store), None, true)
    }

    /// What the user chose in Settings.
    pub fn set(&self, on: bool, learns: bool) {
        self.0.on.store(on, SeqCst);
        self.0.learns.store(learns, SeqCst);
    }

    /// See adapt.rs. Off until the user turns it on.
    pub fn keep_examples(&self, on: bool) {
        self.0.examples.store(on, SeqCst);
    }

    pub fn keeps_examples(&self) -> bool {
        self.0.examples.load(SeqCst) && self.is_on()
    }

    pub fn is_on(&self) -> bool {
        self.why_off().is_none()
    }

    /// Why nothing can be saved or used now.
    pub fn why_off(&self) -> Option<String> {
        if self.0.on.load(SeqCst) {
            self.problem()
        } else {
            Some(OFF.into())
        }
    }

    /// May Hukum notice things by itself?
    pub fn learns(&self) -> bool {
        self.0.learns.load(SeqCst) && self.is_on()
    }

    /// Why the file cannot be used. Hukum works without it.
    pub fn problem(&self) -> Option<String> {
        self.store().as_ref().err().cloned()
    }

    fn store(&self) -> MutexGuard<'_, std::result::Result<Store, String>> {
        // A panic in another thread must not take the memory away.
        self.0.store.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Look something up. `None` if there is no memory now.
    pub fn read<T>(&self, work: impl FnOnce(&Store) -> T) -> Option<T> {
        if !self.0.on.load(SeqCst) {
            return None;
        }
        self.store().as_ref().ok().map(work)
    }

    /// Change something.
    pub fn write<T>(&self, work: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        if !self.0.on.load(SeqCst) {
            return Err(Error::failed(OFF));
        }
        self.manage(work)
    }

    /// The user may also look and delete while the memory is off.
    fn manage<T>(&self, work: impl FnOnce(&mut Store) -> Result<T>) -> Result<T> {
        match self.store().as_mut() {
            Ok(store) => work(store),
            Err(why) => Err(Error::Failed(why.clone())),
        }
    }

    // ----- Saving -----

    /// Save something, or bring it up to date. Secrets never get in, whoever
    /// wants it.
    pub fn save(&self, new: New) -> Result<Saved> {
        self.save_at(new, now())
    }

    fn save_at(&self, new: New, time: i64) -> Result<Saved> {
        match new.source {
            Source::Noticed => may_be_noticed(&new)?,
            _ => check(&new.key, &new.text, &new.steps)?,
        }
        self.write(|store| {
            let (kind, source) = (new.kind, new.source);
            let waits = new.consent == Consent::Waiting;
            let saved = store.save(new, time)?;
            if let Some(news) = news(kind, source, waits, &saved) {
                let _ = store.note(news, Some(saved.id()), time);
            }
            Ok(saved)
        })
    }

    /// One more line for the list of what was learned.
    pub fn note(&self, what: &'static str, about: i64) {
        let _ = self.write(|store| store.note(what, Some(about), now()));
    }

    /// A memory was used for a request. Did it help?
    pub fn used(&self, ids: &[i64], helped: bool) {
        let _ = self.write(|store| {
            for &id in ids {
                let _ = store.change(id, |item| {
                    item.used = Some(now());
                    item.uses += 1;
                    if helped {
                        item.good += 1;
                        item.surer();
                    } else {
                        item.bad += 1;
                        item.less_sure();
                    }
                });
            }
            Ok(())
        });
    }

    // ----- Finding -----

    pub fn named(&self, kind: Kind, key: &str) -> Option<Item> {
        self.read(|store| store.named(kind, key).filter(|i| i.is_active()).cloned())
            .flatten()
    }

    /// Everything of one kind that may be used.
    pub fn active(&self, kind: Kind) -> Vec<Item> {
        self.read(|store| {
            let active = store.of(kind).filter(|item| item.is_active());
            active.cloned().collect()
        })
        .unwrap_or_default()
    }

    /// The user's own name for something: "the browser" is Firefox.
    pub fn meaning(&self, name: &str) -> Option<Item> {
        self.named(Kind::Name, &name_key(name))
    }

    /// The words that the user taught for apps and workflows, as they are said.
    pub fn own_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for kind in [Kind::Name, Kind::Workflow] {
            names.extend(self.active(kind).into_iter().map(|item| item.key));
        }
        names
    }

    /// The app for a name. What the user taught comes first, then the usual
    /// rules, then the apps that Windows starts for a link or a mail.
    pub fn app<'a>(&self, name: &str, list: &'a [App]) -> Result<&'a App> {
        if let Some(own) = self.meaning(name)
            && let Ok(app) = apps::choose(&own.text, list)
        {
            return Ok(app);
        }
        apps::choose(name, list).or_else(|error| match error {
            Error::Failed(_) => teach::role(name)
                .and_then(|role| apps::default_for(role, list))
                .ok_or(error),
            // "Chrome" can be two apps. Mostly it is the one in use.
            Error::Paused(_) => self.favourite(&apps::near(name, list)).ok_or(error),
            other => Err(other),
        })
    }

    /// Is this the name of an app, wherever it is in a sentence?
    pub fn is_app(&self, name: &str, list: &[App]) -> bool {
        let clear = teach::role(name).is_none() || teach::says_app(name);
        apps::choose(name, list).is_ok() || (clear && self.app(name, list).is_ok())
    }

    /// "VS Code, Chrome and PowerShell" as steps.
    pub fn read_steps(&self, text: &str, apps: &[App]) -> Vec<Part> {
        let exists = |name: &str| self.is_app(name, apps);
        let find = |name: &str| {
            let app = self.app(name, apps);
            // "My browser" stays, so that another browser changes the steps too.
            let role = teach::role(name).filter(|_| teach::says_app(name));
            match (app, role) {
                (Ok(_), Some(role)) => Found::App(role.to_string()),
                (Ok(app), None) => Found::App(app.name.clone()),
                (Err(Error::Refused(_)), _) => Found::Blocked,
                (Err(_), _) => Found::Unknown,
            }
        };
        steps::read(text, &exists, &find)
    }

    /// The steps that the user wrote in Settings. All of them have to work.
    pub fn steps_from(&self, text: &str, apps: &[App]) -> Result<Vec<String>> {
        let mut all = Vec::new();
        for part in self.read_steps(text, apps) {
            match part {
                Part::Step(step) => all.push(step),
                Part::Blocked(name) => {
                    return Err(Error::refused(format!(
                        "Hukum never opens {name}. Leave it out and save again."
                    )));
                }
                Part::Unknown(name) => {
                    return Err(Error::failed(format!(
                        "there is no app or command called \u{201c}{name}\u{201d} here. Write the \
                         names with commas, such as: Notepad, Chrome."
                    )));
                }
            }
        }
        if all.is_empty() {
            return Err(Error::failed("write at least one step, such as: Notepad."));
        }
        Ok(all)
    }

    /// The one that the user opens much more often than the others.
    fn favourite<'a>(&self, apps: &[&'a App]) -> Option<&'a App> {
        const OFTEN: u32 = 3;
        let uses = |app: &&App| {
            self.named_any(Kind::Habit, &plain(&app.name))
                .map_or(0, |habit| habit.uses)
        };
        let best = apps.iter().copied().max_by_key(uses)?;
        let most = uses(&best);
        let others = apps.iter().filter(|app| app.name != best.name).map(uses);
        (most >= OFTEN && others.max().unwrap_or(0) * OFTEN <= most).then_some(best)
    }

    /// Also if Hukum is not sure of it.
    fn named_any(&self, kind: Kind, key: &str) -> Option<Item> {
        self.read(|store| store.named(kind, key).cloned()).flatten()
    }

    /// What the user told Hukum and what fits this question, the best first.
    pub fn facts(&self, question: &str, most: usize) -> Vec<Item> {
        let facts = self.active(Kind::Fact);
        let texts: Vec<String> = facts.iter().map(|item| item.text.clone()).collect();
        let marks = recall::rank(question, &texts);
        let enough = recall::enough(question);
        let mut found: Vec<(f64, Item)> = marks
            .into_iter()
            .zip(facts)
            .filter(|(mark, _)| *mark >= enough)
            .collect();
        found.sort_by(|(a, _), (b, _)| b.total_cmp(a));
        found.into_iter().take(most).map(|(_, item)| item).collect()
    }

    /// The fact that is the answer: "who is my manager" and "My manager is
    /// Priya". Only if there is no doubt.
    pub fn answer(&self, question: &str) -> Option<Item> {
        let mut found = self.facts(question, 2).into_iter();
        let best = found.next()?;
        let asks_for = |item: &Item| recall::asks_for(question, &item.key, &item.text);
        (asks_for(&best) && !found.next().is_some_and(|next| asks_for(&next))).then_some(best)
    }

    // ----- For Settings -----

    /// Everything, the newest first. Also while the memory is off.
    pub fn all(&self) -> Vec<Item> {
        let store = self.store();
        let mut all = store.as_ref().map_or(Vec::new(), |s| s.items().to_vec());
        all.sort_by_key(|item| std::cmp::Reverse((item.updated, item.id)));
        all
    }

    /// The user corrects a memory by hand, so it is right now.
    pub fn edit(&self, id: i64, text: &str, steps: Option<Vec<String>>) -> Result<()> {
        let text = text.trim();
        if text.is_empty() {
            return Err(Error::failed("write something, or use Delete."));
        }
        check("", text, steps.as_deref().unwrap_or_default())?;
        self.manage(|store| {
            store.change(id, |item| {
                if item.kind == Kind::Fact {
                    item.key = teach::about(text);
                }
                // It is called by this name.
                if item.kind == Kind::Workflow {
                    item.key = flow_key(text);
                }
                if item.kind == Kind::Word {
                    item.key = plain(text);
                }
                item.text = text.to_string();
                if let Some(steps) = steps {
                    item.steps = steps;
                }
                (item.confidence, item.updated) = (1.0, now());
                (item.source, item.consent) = (Source::Told, Consent::Given);
                item.expires = None;
            })?;
            store.note(CHANGED, Some(id), now())
        })
    }

    /// The user says yes to a suggestion.
    pub fn accept(&self, id: i64) -> Result<()> {
        self.manage(|store| {
            store.change(id, |item| {
                item.consent = Consent::Given;
                item.confidence = item.confidence.max(0.9);
                (item.updated, item.expires) = (now(), None);
            })?;
            store.note("Suggestion accepted", Some(id), now())
        })
    }

    /// The user says no to a suggestion. It does not come again.
    pub fn decline(&self, id: i64) -> Result<()> {
        let item = self.manage(|store| Ok(store.get(id).cloned()))?;
        item.map_or(Ok(()), |item| learn::refuse(self, &item))
    }

    /// What waits for a yes or a no.
    pub fn suggestions(&self) -> Vec<Item> {
        let mut all = self.all();
        all.retain(|item| item.consent == Consent::Waiting && !item.is_over());
        all
    }

    pub fn delete(&self, ids: &[i64]) -> Result<()> {
        self.manage(|store| {
            store.delete(ids)?;
            store.note("Memory deleted", None, now())
        })
    }

    /// Everything goes. A file that cannot be used is replaced by a new one.
    pub fn clear(&self) -> Result<()> {
        let mut store = self.store();
        if let Ok(open) = store.as_mut() {
            return open.clear();
        }
        let Some(path) = &self.0.path else {
            return Ok(());
        };
        let _ = std::fs::remove_file(path);
        *store = open(path);
        match store.as_ref() {
            Ok(_) => Ok(()),
            Err(why) => Err(Error::Failed(why.clone())),
        }
    }

    pub fn usage(&self) -> Usage {
        let store = self.store();
        store.as_ref().map_or(
            Usage {
                memories: 0,
                bytes: 0,
            },
            |store| Usage {
                memories: store.items().len(),
                bytes: store.bytes(),
            },
        )
    }

    /// What was learned lately, the newest first.
    pub fn activity(&self, most: usize) -> Vec<Activity> {
        let store = self.store();
        let list = store.as_ref().ok().and_then(|s| s.activity(most).ok());
        list.unwrap_or_default()
    }
}

const CHANGED: &str = "Memory updated";

/// Secrets never get into the file. "My PIN" and "type 4821" are only a secret
/// together.
fn check(key: &str, text: &str, steps: &[String]) -> Result<()> {
    let together = [key, text, &steps.join(" ")].join(" ");
    let all = [key, text, &together].into_iter();
    for text in all.chain(steps.iter().map(String::as_str)) {
        if let Check::Secret(what) = guard::check(text) {
            return Err(Error::refused(format!(
                "this looks like {what}. Hukum never remembers passwords, codes, keys and card \
                 numbers. A password manager is the right place for them."
            )));
        }
    }
    Ok(())
}

/// Nobody said yes to it, so nothing personal is kept.
fn may_be_noticed(new: &New) -> Result<()> {
    check(&new.key, &new.text, &new.steps)?;
    if is_personal(new) {
        return Err(Error::refused("this is personal, and nobody asked for it."));
    }
    Ok(())
}

/// The same key for "my work setup" and "the work setup".
pub fn flow_key(name: &str) -> String {
    plain(no_article(name)).replace(',', "")
}

/// Is it about health, money, beliefs or something like that?
pub fn is_personal(new: &New) -> bool {
    let mut all = [&new.key, &new.text].into_iter().chain(&new.steps);
    all.any(|text| matches!(guard::check(text), Check::Personal(_)))
}

/// What the list of news says. Counting and keeping a diary are no news.
fn news(kind: Kind, source: Source, waits: bool, saved: &Saved) -> Option<&'static str> {
    // One time is not enough for a way, so that is told later.
    let silent = matches!(kind, Kind::Now | Kind::Habit | Kind::Task | Kind::Way);
    if silent || matches!(saved, Saved::Same(_)) {
        return None;
    }
    Some(match (kind, source, saved) {
        _ if waits => "Waiting for your confirmation",
        (Kind::Workflow, _, Saved::New(_)) => "Workflow learned",
        (Kind::Workflow, ..) => "Workflow updated",
        (_, Source::Corrected, _) => "Learned from your correction",
        (_, Source::Noticed, _) => "Noticed",
        (_, _, Saved::New(_)) => "Remembered",
        _ => CHANGED,
    })
}

/// A memory in words for its user.
pub fn shown(item: &Item) -> String {
    let steps = || steps::in_words(&item.steps);
    match item.kind {
        Kind::Fact => teach::to_you(&item.text),
        Kind::Name if teach::role(&item.key).is_some() => {
            format!("Your {} is {}", item.key, item.text)
        }
        Kind::Name => format!("\u{201c}{}\u{201d} means {}", item.key, item.text),
        Kind::Phrase => format!("\u{201c}{}\u{201d} means: {}", item.key, item.text),
        Kind::Word => format!("The word {}", item.text),
        Kind::Workflow => format!("\u{201c}{}\u{201d}: {}", item.text, steps()),
        Kind::Way if !item.steps.is_empty() => format!("{}: {}", item.text, steps()),
        _ => item.text.clone(),
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// An empty memory that is not on the disk.
    pub fn empty() -> Memories {
        Memories::with(Store::in_memory(Seal::of(b"test")).unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(memories: &Memories, text: &str) -> Saved {
        let new = New::told(Kind::Fact, teach::about(text), text);
        memories.save(new).unwrap()
    }

    #[test]
    fn a_question_gets_the_fact_that_answers_it() {
        let memories = testing::empty();
        for fact in [
            "My manager is Priya",
            "My daughter's birthday is 5 May",
            "I live in Pune",
            "I like tea without sugar",
        ] {
            told(&memories, fact);
        }
        for (question, answer) in [
            ("who is my manager?", Some("My manager is Priya")),
            (
                "when is my daughter's birthday",
                Some("My daughter's birthday is 5 May"),
            ),
            ("where do I live", Some("I live in Pune")),
            ("who is the manager of Apple", None),
            ("what is the capital of France", None),
            // A model has to think about this one.
            ("which food goes well with what I like to drink", None),
        ] {
            let found = memories.answer(question).map(|item| item.text);
            assert_eq!(found.as_deref(), answer, "{question}");
        }
    }

    #[test]
    fn a_secret_is_never_saved_and_the_reason_is_told() {
        let memories = testing::empty();
        let new = New::told(Kind::Fact, "my pin", "My PIN is 4821");
        let Err(Error::Refused(why)) = memories.save(new) else {
            panic!("it was saved");
        };
        assert!(why.contains("a PIN or a code") && !why.contains("4821"));
        let flow = New::told(Kind::Workflow, "login", "login");
        let steps = vec!["open https://example.com/?t=ghp_0123456789abcdefghij".into()];
        assert!(memories.save(flow.steps(steps)).is_err());
        let phrase = New::told(Kind::Phrase, "my pin", "type 4821");
        assert!(
            memories.save(phrase).is_err(),
            "only together it is a secret"
        );
        let id = told(&memories, "I like tea").id();
        assert!(memories.edit(id, "my password is tiger", None).is_err());
        assert_eq!(memories.all()[0].text, "I like tea");
    }

    #[test]
    fn nothing_personal_is_kept_without_a_yes() {
        let memories = testing::empty();
        let text = "I am allergic to dust";
        assert!(memories.save(New::noticed(Kind::Fact, "", text)).is_err());
        assert!(memories.save(New::told(Kind::Fact, "", text)).is_ok());
    }

    #[test]
    fn days_are_counted_as_on_a_calendar() {
        assert_eq!(day_number(1970, 1, 1), 0);
        assert_eq!(day_number(2000, 3, 1), 11_017);
        assert_eq!(day_number(2024, 3, 1) - day_number(2024, 2, 28), 2);
        assert_eq!(day_number(2027, 1, 1) - day_number(2026, 12, 31), 1);
        // The clock here is at most a day away from UTC.
        assert!((day() - now() / 86_400).abs() <= 1);
    }

    #[test]
    fn a_memory_is_shown_in_words() {
        let memories = testing::empty();
        let show = |new: New| {
            let id = memories.save(new).unwrap().id();
            let all = memories.all();
            shown(all.iter().find(|item| item.id == id).unwrap())
        };
        let steps = vec!["open Notepad".to_string(), "open Paint".into()];
        for (new, text) in [
            (
                New::told(Kind::Fact, "my manager", "My manager is Priya"),
                "Your manager is Priya",
            ),
            (
                New::told(Kind::Name, "browser", "Firefox"),
                "Your browser is Firefox",
            ),
            (
                New::told(Kind::Name, "boss", "Priya"),
                "\u{201c}boss\u{201d} means Priya",
            ),
            (
                New::told(Kind::Workflow, "drawing", "drawing").steps(steps),
                "\u{201c}drawing\u{201d}: open Notepad and Paint",
            ),
        ] {
            assert_eq!(show(new), text);
        }
    }

    #[test]
    fn off_means_that_nothing_is_saved_or_used() {
        let memories = testing::empty();
        told(&memories, "My manager is Priya");
        memories.set(false, true);
        assert!(!memories.is_on() && !memories.learns());
        assert!(memories.facts("who is my manager", 3).is_empty());
        let new = New::told(Kind::Fact, "i like tea", "I like tea");
        assert!(matches!(memories.save(new), Err(Error::Failed(_))));
        // It can still be seen and deleted.
        let all = memories.all();
        assert_eq!(all.len(), 1);
        memories.delete(&[all[0].id]).unwrap();
        assert!(memories.all().is_empty());
    }

    #[test]
    fn hukum_works_without_a_memory() {
        let memories = Memories::none();
        assert!(memories.problem().is_some() && !memories.is_on());
        assert!(memories.facts("who is my manager", 3).is_empty());
        memories.used(&[1, 2], true);
        assert!(memories.clear().is_ok());
    }

    #[test]
    fn a_damaged_file_can_be_replaced() {
        let folder = std::env::temp_dir().join(format!("hukum-clear-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("memory.db");
        std::fs::write(&path, "no database at all. ".repeat(99)).unwrap();
        let memories = Memories::open(&path);
        assert!(memories.problem().unwrap().contains("damaged"));
        assert!(!memories.is_on());
        memories.clear().unwrap();
        assert!(memories.is_on());
        told(&memories, "I like tea");
        drop(memories);
        assert_eq!(Memories::open(&path).all().len(), 1);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    fn app(name: &str) -> App {
        App {
            name: name.into(),
            id: name.into(),
            target: None,
        }
    }

    #[test]
    fn the_users_own_names_come_first() {
        let memories = testing::empty();
        let list = [
            app("Firefox"),
            app("Google Chrome"),
            app("Chrome Remote Desktop"),
        ];
        let find = |name: &str| memories.app(name, &list).ok().map(|app| app.name.as_str());
        let browser = New::told(Kind::Name, name_key("my web browser"), "Firefox");
        memories.save(browser).unwrap();
        for name in ["browser", "the browser", "my web browser", "internet"] {
            assert_eq!(find(name), Some("Firefox"), "{name}");
        }
        let browser = New::told(Kind::Name, name_key("browser"), "Google Chrome");
        memories.save(browser).unwrap();
        assert_eq!(find("my browser"), Some("Google Chrome"));
        assert_eq!(memories.all().len(), 1, "the old one is gone");
        // "Search the internet" is not about Firefox.
        assert!(memories.is_app("my browser", &list) && !memories.is_app("internet", &list));
        // A name for an app that is not there any more does not help.
        let gone = New::told(Kind::Name, "music app", "Spotify");
        memories.save(gone).unwrap();
        assert_eq!(find("music app"), None);
    }

    #[test]
    fn what_helped_gets_surer_and_what_did_not_is_dropped() {
        let memories = testing::empty();
        let new = New::noticed(Kind::Name, "claude", "Claude").sure(0.7);
        let id = memories.save(new).unwrap().id();
        memories.used(&[id], true);
        let item = &memories.all()[0];
        assert_eq!((item.uses, item.good, item.bad), (1, 1, 0));
        assert!(item.confidence > 0.8 && item.used.is_some());
        for _ in 0..2 {
            memories.used(&[id], false);
        }
        assert!(memories.named(Kind::Name, "claude").is_none());
    }

    #[test]
    fn a_suggestion_waits_for_the_user() {
        let memories = testing::empty();
        let steps = vec!["open Notepad".to_string(), "open Paint".into()];
        let new = New::noticed(Kind::Workflow, "drawing", "drawing").sure(0.9);
        let id = memories.save(new.steps(steps).waits()).unwrap().id();
        assert!(memories.named(Kind::Workflow, "drawing").is_none());
        assert_eq!(
            memories.activity(1)[0].what,
            "Waiting for your confirmation"
        );
        memories.accept(id).unwrap();
        assert!(memories.named(Kind::Workflow, "drawing").is_some());
    }

    #[test]
    fn steps_written_by_hand_have_to_work() {
        let memories = testing::empty();
        let list = [
            app("Notepad"),
            app("Google Chrome"),
            app("Windows PowerShell"),
        ];
        let read = |text: &str| memories.steps_from(text, &list);
        assert_eq!(
            read("Notepad, Chrome, scroll down").unwrap(),
            ["open Notepad", "open Google Chrome", "scroll down"]
        );
        assert!(matches!(
            read("Notepad, PowerShell"),
            Err(Error::Refused(_))
        ));
        assert!(matches!(read("Notepad, Zorbex"), Err(Error::Failed(_))));
        assert!(read(" , ").is_err());
    }

    #[test]
    fn edits_by_hand_count_as_told() {
        let memories = testing::empty();
        let id = told(&memories, "My manager is Priya").id();
        memories.edit(id, "  My manager is Ravi ", None).unwrap();
        let item = memories.answer("who is my manager").unwrap();
        assert_eq!(item.text, "My manager is Ravi");
        assert!(memories.edit(id, "  ", None).is_err());
        assert_eq!(memories.activity(1)[0].what, CHANGED);
        assert_eq!(memories.usage().memories, 1);
    }
}
