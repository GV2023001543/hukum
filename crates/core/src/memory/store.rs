//! The file with everything Hukum remembers: `%LOCALAPPDATA%\Hukum\memory.db`.
//! Times, counts and the kind are readable in it. The words are locked with
//! the user's Windows account, see seal.rs.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::seal::Seal;
use crate::types::{Error, Result};

const VERSION: i64 = 1;
const KEEP_ACTIVITY: i64 = 200;
const OPENED_BY: &str = "owner";
const DAY: i64 = 24 * 60 * 60;
/// What Hukum only noticed, and never used again.
const STALE: i64 = 180 * DAY;
/// Older days of the diary are put together.
const OLD_TASK: i64 = 14 * DAY;

/// The four parts of a memory, as in the request of 1 January 2027.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    /// What is going on now.
    Working,
    /// Facts, preferences, names and words.
    Semantic,
    /// What was done before, and how it went.
    Episodic,
    /// How something is done.
    Procedural,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The task that was not finished when Hukum ended.
    Now,
    /// "My manager is Priya."
    Fact,
    /// Another name for something: "the browser" is Firefox.
    Name,
    /// A sentence that stands for one command.
    Phrase,
    /// What the speech model writes, and what the user really says.
    Word,
    /// How often an app or a place is used.
    Habit,
    /// An earlier task and its result.
    Task,
    /// Several steps with a name.
    Workflow,
    /// The steps that worked for one request.
    Way,
    /// A request with its right answer, approved by the user for training.
    Example,
}

impl Kind {
    pub const ALL: [Self; 10] = [
        Self::Now,
        Self::Fact,
        Self::Name,
        Self::Phrase,
        Self::Word,
        Self::Habit,
        Self::Task,
        Self::Workflow,
        Self::Way,
        Self::Example,
    ];

    pub fn category(self) -> Category {
        match self {
            Self::Now => Category::Working,
            Self::Fact | Self::Name | Self::Phrase | Self::Word | Self::Habit => Category::Semantic,
            Self::Task => Category::Episodic,
            Self::Workflow | Self::Way | Self::Example => Category::Procedural,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Now => "now",
            Self::Fact => "fact",
            Self::Name => "name",
            Self::Phrase => "phrase",
            Self::Word => "word",
            Self::Habit => "habit",
            Self::Task => "task",
            Self::Workflow => "workflow",
            Self::Way => "way",
            Self::Example => "example",
        }
    }

    /// So many of them are kept.
    fn most(self) -> usize {
        match self {
            Self::Now => 1,
            Self::Fact => 1000,
            Self::Name | Self::Phrase | Self::Word | Self::Task => 500,
            Self::Habit => 300,
            Self::Workflow => 100,
            Self::Way => 200,
            Self::Example => 2000,
        }
    }
}

/// Where a memory comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// Hukum saw it happen.
    Noticed,
    /// The user corrected Hukum.
    Corrected,
    /// The user answered a question of Hukum.
    Answered,
    /// The user said it, or wrote it in Settings.
    Told,
}

impl Source {
    const ALL: [Self; 4] = [Self::Noticed, Self::Corrected, Self::Answered, Self::Told];

    fn word(self) -> &'static str {
        match self {
            Self::Noticed => "noticed",
            Self::Corrected => "corrected",
            Self::Answered => "answered",
            Self::Told => "told",
        }
    }
}

/// May it be used?
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Consent {
    /// The user asked for exactly this.
    Given,
    /// The user lets Hukum learn by itself.
    Learning,
    /// It is only a suggestion until the user says yes.
    Waiting,
}

impl Consent {
    const ALL: [Self; 3] = [Self::Given, Self::Learning, Self::Waiting];

    fn word(self) -> &'static str {
        match self {
            Self::Given => "given",
            Self::Learning => "learning",
            Self::Waiting => "waiting",
        }
    }
}

/// One thing that Hukum remembers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Item {
    pub id: i64,
    pub kind: Kind,
    /// What it is about. A newer memory about the same thing replaces it.
    pub key: String,
    pub text: String,
    /// Commands in words. Never a place on the screen.
    pub steps: Vec<String>,
    /// Seconds since 1970, UTC.
    pub created: i64,
    pub updated: i64,
    pub used: Option<i64>,
    pub uses: u32,
    /// How often it helped, and how often not.
    pub good: u32,
    pub bad: u32,
    /// From 0 to 1: how sure Hukum is, and how much it matters.
    pub confidence: f64,
    pub importance: f64,
    pub source: Source,
    pub consent: Consent,
    /// It is removed after this time.
    pub expires: Option<i64>,
}

/// From here on Hukum is sure enough to use something by itself.
pub const SURE: f64 = 0.6;

impl Item {
    /// Sure enough, and the user did not have to be asked first.
    pub fn is_active(&self) -> bool {
        self.confidence >= SURE && self.consent != Consent::Waiting && !self.is_over()
    }

    /// Its time is over. It is removed soon.
    pub fn is_over(&self) -> bool {
        self.expires.is_some_and(|end| end <= super::now())
    }

    /// It was right once more.
    pub fn surer(&mut self) {
        self.confidence += (1.0 - self.confidence) * 0.4;
    }

    pub fn less_sure(&mut self) {
        self.confidence *= 0.6;
    }

    /// When it was last of any use.
    pub fn touched(&self) -> i64 {
        self.used.unwrap_or(0).max(self.updated)
    }
}

/// Something to remember.
#[derive(Debug, Clone, PartialEq)]
pub struct New {
    pub kind: Kind,
    pub key: String,
    pub text: String,
    pub steps: Vec<String>,
    pub confidence: f64,
    pub importance: f64,
    pub source: Source,
    pub consent: Consent,
    /// Seconds from now.
    pub lasts: Option<i64>,
}

impl New {
    /// The user said so.
    pub fn told(kind: Kind, key: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind,
            key: key.into(),
            text: text.into(),
            steps: Vec::new(),
            confidence: 1.0,
            importance: 0.8,
            source: Source::Told,
            consent: Consent::Given,
            lasts: None,
        }
    }

    /// Hukum noticed it by itself.
    pub fn noticed(kind: Kind, key: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            confidence: 0.4,
            importance: 0.3,
            source: Source::Noticed,
            consent: Consent::Learning,
            ..Self::told(kind, key, text)
        }
    }

    pub fn steps(mut self, steps: Vec<String>) -> Self {
        self.steps = steps;
        self
    }

    pub fn from(mut self, source: Source) -> Self {
        self.source = source;
        self
    }

    pub fn sure(mut self, confidence: f64) -> Self {
        self.confidence = confidence;
        self
    }

    pub fn matters(mut self, importance: f64) -> Self {
        self.importance = importance;
        self
    }

    pub fn lasts(mut self, seconds: i64) -> Self {
        self.lasts = Some(seconds);
        self
    }

    pub fn waits(mut self) -> Self {
        self.consent = Consent::Waiting;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    New(i64),
    /// It replaced this text.
    Changed(i64, String),
    /// It was known already.
    Same(i64),
}

impl Saved {
    pub fn id(&self) -> i64 {
        match self {
            Self::New(id) | Self::Changed(id, _) | Self::Same(id) => *id,
        }
    }
}

/// What the learning did, for the list in Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Activity {
    pub id: i64,
    pub time: i64,
    /// One of a few fixed sentences.
    pub what: String,
    /// The memory that it is about. It may be deleted.
    pub about: Option<i64>,
}

/// The locked part of a row.
#[derive(Serialize, Deserialize)]
struct Body {
    key: String,
    text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    steps: Vec<String>,
}

pub struct Store {
    db: Connection,
    seal: Seal,
    /// The same as in the file. Reading it must never make a task wait.
    items: Vec<Item>,
}

fn failed(_: rusqlite::Error) -> Error {
    Error::failed("the memory file could not be used.")
}

fn named<T: Copy>(all: &[T], word: fn(T) -> &'static str, name: &str) -> Option<T> {
    all.iter().copied().find(|one| word(*one) == name)
}

impl Store {
    /// `%LOCALAPPDATA%\Hukum\memory.db`
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA")?;
        Some(Path::new(&base).join("Hukum").join("memory.db"))
    }

    pub fn open(path: &Path, seal: Seal) -> Result<Self> {
        if let Some(folder) = path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        Self::prepare(Connection::open(path).map_err(failed)?, seal)
    }

    /// Only in memory, for tests.
    pub fn in_memory(seal: Seal) -> Result<Self> {
        Self::prepare(Connection::open_in_memory().map_err(failed)?, seal)
    }

    fn prepare(db: Connection, seal: Seal) -> Result<Self> {
        db.busy_timeout(std::time::Duration::from_secs(2))
            .map_err(failed)?;
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|_| {
                Error::failed(
                    "the memory file is damaged. Hukum works without it. To begin again, delete \
                     all memories in Settings.",
                )
            })?;
        if version > VERSION {
            return Err(Error::failed(
                "a newer version of Hukum made the memory file. Please install that version.",
            ));
        }
        db.execute_batch(
            // Deleted rows are overwritten, not just marked as free.
            "PRAGMA secure_delete = ON;
             CREATE TABLE IF NOT EXISTS about (
                 name TEXT PRIMARY KEY,
                 value BLOB NOT NULL
             );
             CREATE TABLE IF NOT EXISTS memories (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 category TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 mark BLOB NOT NULL UNIQUE,
                 body BLOB NOT NULL,
                 created INTEGER NOT NULL,
                 updated INTEGER NOT NULL,
                 used INTEGER,
                 uses INTEGER NOT NULL DEFAULT 0,
                 good INTEGER NOT NULL DEFAULT 0,
                 bad INTEGER NOT NULL DEFAULT 0,
                 confidence REAL NOT NULL,
                 importance REAL NOT NULL,
                 source TEXT NOT NULL,
                 consent TEXT NOT NULL,
                 expires INTEGER
             );
             CREATE TABLE IF NOT EXISTS activity (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 time INTEGER NOT NULL,
                 what TEXT NOT NULL,
                 about INTEGER
             );",
        )
        .map_err(failed)?;
        db.pragma_update(None, "user_version", VERSION)
            .map_err(failed)?;
        let mut store = Self {
            db,
            seal,
            items: Vec::new(),
        };
        store.check_owner()?;
        store.items = store.read()?;
        Ok(store)
    }

    /// The first user of the file is its owner. Nobody else gets anything
    /// from it.
    fn check_owner(&self) -> Result<()> {
        let known: Option<Vec<u8>> = self
            .db
            .query_row(
                "SELECT value FROM about WHERE name = ?1",
                [OPENED_BY],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?;
        match known {
            Some(locked) if self.seal.open(&locked).is_some() => Ok(()),
            Some(_) => Err(Error::failed(
                "these memories belong to another Windows account, or its password was reset by \
                 somebody else, so Hukum cannot open them. To begin again, delete all memories in \
                 Settings.",
            )),
            None => {
                let locked = self.seal.lock(OPENED_BY.as_bytes())?;
                self.db
                    .execute(
                        "INSERT INTO about (name, value) VALUES (?1, ?2)",
                        params![OPENED_BY, locked],
                    )
                    .map_err(failed)?;
                Ok(())
            }
        }
    }

    fn read(&self) -> Result<Vec<Item>> {
        let mut query = self
            .db
            .prepare(
                "SELECT id, kind, body, created, updated, used, uses, good, bad, confidence,
                        importance, source, consent, expires
                 FROM memories ORDER BY id",
            )
            .map_err(failed)?;
        let rows = query
            .query_map([], |row| {
                let (kind, locked): (String, Vec<u8>) = (row.get(1)?, row.get(2)?);
                let (source, consent): (String, String) = (row.get(11)?, row.get(12)?);
                let open = || -> Option<(Kind, Body, Source, Consent)> {
                    Some((
                        named(&Kind::ALL, Kind::word, &kind)?,
                        serde_json::from_slice(&self.seal.open(&locked)?).ok()?,
                        named(&Source::ALL, Source::word, &source)?,
                        named(&Consent::ALL, Consent::word, &consent)?,
                    ))
                };
                // A damaged row is left out. The others still help.
                let Some((kind, body, source, consent)) = open() else {
                    return Ok(None);
                };
                Ok(Some(Item {
                    id: row.get(0)?,
                    kind,
                    key: body.key,
                    text: body.text,
                    steps: body.steps,
                    created: row.get(3)?,
                    updated: row.get(4)?,
                    used: row.get(5)?,
                    uses: row.get(6)?,
                    good: row.get(7)?,
                    bad: row.get(8)?,
                    confidence: row.get(9)?,
                    importance: row.get(10)?,
                    source,
                    consent,
                    expires: row.get(13)?,
                }))
            })
            .map_err(failed)?;
        let all: Vec<Option<Item>> = rows.collect::<rusqlite::Result<_>>().map_err(failed)?;
        Ok(all.into_iter().flatten().collect())
    }

    /// Oldest first.
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn of(&self, kind: Kind) -> impl DoubleEndedIterator<Item = &Item> {
        self.items.iter().filter(move |item| item.kind == kind)
    }

    pub fn get(&self, id: i64) -> Option<&Item> {
        self.items.iter().find(|item| item.id == id)
    }

    pub fn named(&self, kind: Kind, key: &str) -> Option<&Item> {
        self.of(kind).find(|item| item.key == key)
    }

    /// Save it, or bring the memory about the same thing up to date. So there
    /// are never two that say something different.
    pub fn save(&mut self, new: New, now: i64) -> Result<Saved> {
        let expires = new.lasts.map(|seconds| now + seconds);
        if let Some(old) = self.named(new.kind, &new.key) {
            let mut item = old.clone();
            let same = old.text == new.text && old.steps == new.steps;
            let noticed = new.source == Source::Noticed;
            let guess = noticed || new.confidence < SURE;
            // What the user said counts more than what Hukum thinks it saw.
            let old_counts = old.source != Source::Noticed && (noticed || old.is_active());
            if !same && guess && old_counts {
                return Ok(Saved::Same(item.id));
            }
            let before = item.text.clone();
            if same {
                item.surer();
                item.confidence = item.confidence.max(new.confidence);
            } else {
                (item.text, item.steps) = (new.text, new.steps);
                item.confidence = new.confidence;
                (item.good, item.bad) = (0, 0);
            }
            if !noticed {
                (item.source, item.consent) = (new.source, new.consent);
            }
            item.importance = item.importance.max(new.importance);
            item.expires = expires;
            item.updated = now;
            let id = item.id;
            self.replace(item)?;
            return Ok(if same {
                Saved::Same(id)
            } else {
                Saved::Changed(id, before)
            });
        }
        self.make_room(new.kind)?;
        let mut item = Item {
            id: 0,
            kind: new.kind,
            key: new.key,
            text: new.text,
            steps: new.steps,
            created: now,
            updated: now,
            used: None,
            uses: 0,
            good: 0,
            bad: 0,
            confidence: new.confidence,
            importance: new.importance,
            source: new.source,
            consent: new.consent,
            expires,
        };
        let (mark, body) = self.locked(&item)?;
        self.db
            .execute(
                "INSERT OR REPLACE INTO memories (category, kind, mark, body, created, updated,
                     confidence, importance, source, consent, expires)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    category_word(item.kind.category()),
                    item.kind.word(),
                    mark,
                    body,
                    now,
                    item.confidence,
                    item.importance,
                    item.source.word(),
                    item.consent.word(),
                    item.expires,
                ],
            )
            .map_err(failed)?;
        item.id = self.db.last_insert_rowid();
        let id = item.id;
        self.items.push(item);
        Ok(Saved::New(id))
    }

    /// Change one memory, for example after it was used.
    pub fn change(&mut self, id: i64, change: impl FnOnce(&mut Item)) -> Result<()> {
        let Some(old) = self.get(id) else {
            return Err(Error::failed("this memory is not there any more."));
        };
        let mut item = old.clone();
        change(&mut item);
        // Another memory may have this name already.
        let taken = self
            .named(item.kind, &item.key)
            .is_some_and(|other| other.id != id);
        if taken {
            return Err(Error::failed(
                "there is already a memory with this name. Change that one, or delete it first.",
            ));
        }
        self.replace(item)
    }

    fn replace(&mut self, item: Item) -> Result<()> {
        let (mark, body) = self.locked(&item)?;
        self.db
            .execute(
                "UPDATE memories SET mark = ?2, body = ?3, updated = ?4, used = ?5, uses = ?6,
                     good = ?7, bad = ?8, confidence = ?9, importance = ?10, source = ?11,
                     consent = ?12, expires = ?13
                 WHERE id = ?1",
                params![
                    item.id,
                    mark,
                    body,
                    item.updated,
                    item.used,
                    item.uses,
                    item.good,
                    item.bad,
                    item.confidence,
                    item.importance,
                    item.source.word(),
                    item.consent.word(),
                    item.expires,
                ],
            )
            .map_err(failed)?;
        if let Some(place) = self.items.iter_mut().find(|old| old.id == item.id) {
            *place = item;
        }
        Ok(())
    }

    fn locked(&self, item: &Item) -> Result<(Vec<u8>, Vec<u8>)> {
        let body = serde_json::to_vec(&Body {
            key: item.key.clone(),
            text: item.text.clone(),
            steps: item.steps.clone(),
        })
        .map_err(|_| Error::failed("this memory could not be saved."))?;
        let mark = self
            .seal
            .mark(&format!("{} {}", item.kind.word(), item.key));
        Ok((mark, self.seal.lock(&body)?))
    }

    /// If there are too many, the weakest guess goes. What the user said stays.
    fn make_room(&mut self, kind: Kind) -> Result<()> {
        if self.of(kind).count() < kind.most() {
            return Ok(());
        }
        let worth = |item: &Item| item.confidence * item.importance;
        let weakest = self
            .of(kind)
            .filter(|item| item.consent != Consent::Given || kind == Kind::Now)
            .min_by(|a, b| {
                worth(a)
                    .total_cmp(&worth(b))
                    .then(a.touched().cmp(&b.touched()))
            })
            .map(|item| item.id);
        match weakest {
            Some(id) => self.delete(&[id]),
            None => Err(Error::failed(
                "there is no room for more of these memories. Delete some in Settings, under \
                 Memory & Learning.",
            )),
        }
    }

    /// Remove what is over or was of no use for a long time, and put old days
    /// of the diary together. What the user said stays. Returns how many went.
    pub fn tidy(&mut self, now: i64) -> Result<usize> {
        let is_gone = |item: &Item| {
            item.expires.is_some_and(|end| end <= now)
                || (item.source == Source::Noticed
                    && item.consent != Consent::Given
                    && now - item.touched() > STALE)
        };
        let gone: Vec<i64> = self
            .items
            .iter()
            .filter(|i| is_gone(i))
            .map(|i| i.id)
            .collect();
        self.delete(&gone)?;
        let mut old: Vec<Item> = self
            .of(Kind::Task)
            .filter(|task| now - task.updated > OLD_TASK)
            .cloned()
            .collect();
        old.sort_by_key(|task| std::cmp::Reverse((task.updated, task.id)));
        let mut kept: Vec<Item> = Vec::new();
        let mut same = Vec::new();
        for task in old {
            match kept
                .iter_mut()
                .find(|new| new.text == task.text && new.steps == task.steps)
            {
                Some(new) => {
                    new.uses += task.uses;
                    new.good += task.good;
                    new.bad += task.bad;
                    new.created = new.created.min(task.created);
                    same.push((task.id, new.id));
                }
                None => kept.push(task),
            }
        }
        for task in kept {
            if same.iter().any(|(_, new)| *new == task.id) {
                self.replace(task)?;
            }
        }
        let merged: Vec<i64> = same.into_iter().map(|(old, _)| old).collect();
        self.delete(&merged)?;
        Ok(gone.len() + merged.len())
    }

    pub fn delete(&mut self, ids: &[i64]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let work = self.db.transaction().map_err(failed)?;
        for id in ids {
            work.execute("DELETE FROM memories WHERE id = ?1", [id])
                .map_err(failed)?;
        }
        work.commit().map_err(failed)?;
        self.items.retain(|item| !ids.contains(&item.id));
        Ok(())
    }

    /// Everything, also the list of what was learned.
    pub fn clear(&mut self) -> Result<()> {
        self.db
            .execute_batch("DELETE FROM memories; DELETE FROM activity; VACUUM")
            .map_err(failed)?;
        self.items.clear();
        Ok(())
    }

    pub fn note(&self, what: &'static str, about: Option<i64>, now: i64) -> Result<()> {
        self.db
            .execute(
                "INSERT INTO activity (time, what, about) VALUES (?1, ?2, ?3)",
                params![now, what, about],
            )
            .map_err(failed)?;
        self.db
            .execute(
                "DELETE FROM activity WHERE id <= (SELECT MAX(id) FROM activity) - ?1",
                [KEEP_ACTIVITY],
            )
            .map_err(failed)?;
        Ok(())
    }

    /// Newest first.
    pub fn activity(&self, most: usize) -> Result<Vec<Activity>> {
        let mut query = self
            .db
            .prepare("SELECT id, time, what, about FROM activity ORDER BY id DESC LIMIT ?1")
            .map_err(failed)?;
        let rows = query
            .query_map([most as i64], |row| {
                Ok(Activity {
                    id: row.get(0)?,
                    time: row.get(1)?,
                    what: row.get(2)?,
                    about: row.get(3)?,
                })
            })
            .map_err(failed)?;
        rows.collect::<rusqlite::Result<_>>().map_err(failed)
    }

    /// How large the file is.
    pub fn bytes(&self) -> u64 {
        let number = |name: &str| -> u64 {
            self.db
                .query_row(&format!("PRAGMA {name}"), [], |row| row.get::<_, i64>(0))
                .map_or(0, |n| n.max(0) as u64)
        };
        number("page_count") * number("page_size")
    }
}

fn category_word(category: Category) -> &'static str {
    match category {
        Category::Working => "working",
        Category::Semantic => "semantic",
        Category::Episodic => "episodic",
        Category::Procedural => "procedural",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::in_memory(Seal::of(b"me")).unwrap()
    }

    fn fact(key: &str, text: &str) -> New {
        New::told(Kind::Fact, key, text)
    }

    #[test]
    fn a_memory_has_everything_that_belongs_to_it() {
        let mut store = store();
        let new = fact("my manager", "My manager is Priya").lasts(60);
        let Saved::New(id) = store.save(new, 1000).unwrap() else {
            panic!("it is new");
        };
        let item = store.get(id).unwrap();
        assert_eq!(item.kind.category(), Category::Semantic);
        assert_eq!((item.created, item.updated), (1000, 1000));
        assert_eq!((item.confidence, item.importance), (1.0, 0.8));
        assert_eq!((item.source, item.consent), (Source::Told, Consent::Given));
        assert_eq!(item.expires, Some(1060));
    }

    #[test]
    fn a_newer_memory_replaces_the_one_about_the_same() {
        let mut store = store();
        let first = store
            .save(fact("my manager", "My manager is Priya"), 1000)
            .unwrap();
        let second = store
            .save(fact("my manager", "My manager is Ravi"), 2000)
            .unwrap();
        assert_eq!(
            second,
            Saved::Changed(first.id(), "My manager is Priya".into())
        );
        assert_eq!(store.items().len(), 1);
        let item = &store.items()[0];
        assert_eq!(item.text, "My manager is Ravi");
        assert_eq!((item.created, item.updated), (1000, 2000));
        let again = store.save(fact("my manager", "My manager is Ravi"), 3000);
        assert_eq!(again.unwrap(), Saved::Same(first.id()));
    }

    #[test]
    fn a_guess_never_replaces_what_the_user_said() {
        let mut store = store();
        store
            .save(New::told(Kind::Name, "browser", "Firefox"), 1)
            .unwrap();
        store
            .save(New::noticed(Kind::Name, "browser", "Edge"), 2)
            .unwrap();
        let item = store.named(Kind::Name, "browser").unwrap();
        assert_eq!((item.text.as_str(), item.source), ("Firefox", Source::Told));
    }

    #[test]
    fn a_guess_becomes_surer_each_time() {
        let mut store = store();
        let guess = || New::noticed(Kind::Word, "cloud code", "Claude Code");
        let id = store.save(guess(), 1).unwrap().id();
        assert!(!store.get(id).unwrap().is_active());
        store.save(guess(), 2).unwrap();
        assert!(store.get(id).unwrap().is_active());
        store.change(id, Item::less_sure).unwrap();
        assert!(!store.get(id).unwrap().is_active());
        // A suggestion is not used, however sure it is.
        let waiting = New::told(Kind::Workflow, "work", "work").waits();
        let id = store.save(waiting, 3).unwrap().id();
        assert!(!store.get(id).unwrap().is_active());
    }

    /// A folder that is removed again.
    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("hukum-memory-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }
        fn file(&self) -> PathBuf {
            self.0.join("memory.db")
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn memories_are_still_there_after_a_restart() {
        let folder = Folder::new("restart");
        let steps = vec!["open Visual Studio Code".to_string(), "open Chrome".into()];
        let id = {
            let mut store = Store::open(&folder.file(), Seal::of(b"me")).unwrap();
            store
                .save(fact("my manager", "My manager is Priya"), 1)
                .unwrap();
            let flow = New::told(Kind::Workflow, "development", "development");
            let id = store.save(flow.steps(steps.clone()), 2).unwrap().id();
            store
                .change(id, |item| {
                    (item.uses, item.good, item.used) = (3, 2, Some(9))
                })
                .unwrap();
            store.note("Workflow learned", Some(id), 2).unwrap();
            id
        };
        let store = Store::open(&folder.file(), Seal::of(b"me")).unwrap();
        assert_eq!(store.items().len(), 2);
        let flow = store.get(id).unwrap();
        assert_eq!(flow.steps, steps);
        assert_eq!((flow.uses, flow.good, flow.used), (3, 2, Some(9)));
        assert_eq!(store.activity(10).unwrap()[0].about, Some(id));
    }

    #[test]
    fn another_user_gets_nothing_and_changes_nothing() {
        let folder = Folder::new("users");
        {
            let mut mine = Store::open(&folder.file(), Seal::of(b"me")).unwrap();
            mine.save(fact("my manager", "My manager is Priya"), 1)
                .unwrap();
        }
        let Err(Error::Failed(why)) = Store::open(&folder.file(), Seal::of(b"other")) else {
            panic!("it was opened");
        };
        assert!(why.contains("another Windows account"));
        assert!(!why.contains("Priya"));
        let mine = Store::open(&folder.file(), Seal::of(b"me")).unwrap();
        assert_eq!(mine.items()[0].text, "My manager is Priya");
    }

    #[test]
    fn two_users_never_see_each_other() {
        let (a, b) = (Folder::new("user-a"), Folder::new("user-b"));
        let mut first = Store::open(&a.file(), Seal::of(b"a")).unwrap();
        let mut second = Store::open(&b.file(), Seal::of(b"b")).unwrap();
        first
            .save(New::told(Kind::Name, "browser", "Firefox"), 1)
            .unwrap();
        second
            .save(New::told(Kind::Name, "browser", "Edge"), 1)
            .unwrap();
        assert_eq!(first.named(Kind::Name, "browser").unwrap().text, "Firefox");
        assert_eq!(second.named(Kind::Name, "browser").unwrap().text, "Edge");
    }

    #[test]
    fn the_file_shows_no_words_and_keeps_nothing_deleted() {
        let folder = Folder::new("words");
        let mut store = Store::open(&folder.file(), Seal::of(b"me")).unwrap();
        let has = |word: &str| {
            let bytes = std::fs::read(folder.file()).unwrap();
            bytes
                .windows(word.len())
                .any(|part| part.eq_ignore_ascii_case(word.as_bytes()))
        };
        let id = store
            .save(fact("my manager", "My manager is Priya"), 1)
            .unwrap()
            .id();
        assert!(has("semantic") && !has("Priya") && !has("manager"));
        store.delete(&[id]).unwrap();
        assert!(store.items().is_empty() && !has("semantic"));
        store.save(fact("my dog", "My dog is Bruno"), 1).unwrap();
        store.note("Remembered", None, 1).unwrap();
        store.clear().unwrap();
        assert!(store.items().is_empty() && store.activity(10).unwrap().is_empty());
        assert!(!has("semantic") && !has("Remembered"));
    }

    #[test]
    fn a_damaged_file_says_what_to_do() {
        let folder = Folder::new("damaged");
        std::fs::create_dir_all(&folder.0).unwrap();
        std::fs::write(
            folder.file(),
            "this is no database, only some text".repeat(40),
        )
        .unwrap();
        let Err(Error::Failed(why)) = Store::open(&folder.file(), Seal::of(b"me")) else {
            panic!("it was opened");
        };
        assert!(why.contains("Hukum works without it"), "{why}");
    }

    #[test]
    fn old_guesses_make_room_but_not_what_was_said() {
        let mut store = store();
        store
            .save(New::told(Kind::Workflow, "mine", "mine").sure(0.1), 1)
            .unwrap();
        for at in 0..Kind::Workflow.most() as i64 {
            let name = format!("guess {at}");
            store
                .save(New::noticed(Kind::Workflow, &name, &name), 2 + at)
                .unwrap();
        }
        assert_eq!(store.of(Kind::Workflow).count(), Kind::Workflow.most());
        assert!(store.named(Kind::Workflow, "mine").is_some());
        // The one that was touched longest ago went.
        assert!(store.named(Kind::Workflow, "guess 0").is_none());
        assert!(store.named(Kind::Workflow, "guess 1").is_some());
    }

    #[test]
    fn old_things_go_and_what_the_user_said_stays() {
        let mut store = store();
        let end = 400 * DAY;
        store
            .save(fact("my manager", "My manager is Priya"), 0)
            .unwrap();
        store
            .save(fact("my exam", "My exam is in May").lasts(DAY), 0)
            .unwrap();
        store
            .save(New::noticed(Kind::Habit, "paint", "Paint"), 0)
            .unwrap();
        store
            .save(New::noticed(Kind::Habit, "notepad", "Notepad"), end - DAY)
            .unwrap();
        let task = |day: i64, result: &str| {
            let new = New::noticed(Kind::Task, format!("{day} music"), "music");
            new.steps(vec![result.into()])
        };
        for (day, result) in [(300, "done"), (310, "done"), (320, "failed"), (399, "done")] {
            let id = store.save(task(day, result), day * DAY).unwrap().id();
            store
                .change(id, |item| (item.uses, item.good) = (1, 1))
                .unwrap();
        }
        assert_eq!(store.tidy(end).unwrap(), 3);
        let keys: Vec<&str> = store.items().iter().map(|item| item.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "my manager",
                "notepad",
                "310 music",
                "320 music",
                "399 music"
            ]
        );
        assert_eq!(store.named(Kind::Task, "310 music").unwrap().uses, 2);
        assert_eq!(store.tidy(end).unwrap(), 0);
    }

    #[test]
    fn two_memories_cannot_get_the_same_name() {
        let mut store = store();
        store.save(fact("my dog", "My dog is Bruno"), 1).unwrap();
        let cat = store.save(fact("my cat", "My cat is Mia"), 1).unwrap().id();
        let result = store.change(cat, |item| item.key = "my dog".into());
        assert!(matches!(result, Err(Error::Failed(_))));
        assert_eq!(store.get(cat).unwrap().key, "my cat");
    }

    #[test]
    fn deleting_many_removes_all_requested_rows() {
        let mut store = store();
        let a = store.save(fact("a", "A"), 1).unwrap().id();
        let b = store.save(fact("b", "B"), 2).unwrap().id();
        let c = store.save(fact("c", "C"), 3).unwrap().id();
        store.delete(&[]).unwrap();
        assert_eq!(store.items().len(), 3);
        store.delete(&[a, c]).unwrap();
        assert_eq!(store.items().len(), 1);
        assert_eq!(store.items()[0].id, b);
    }

    #[test]
    fn the_list_of_what_was_learned_stays_short() {
        let store = store();
        for at in 0..KEEP_ACTIVITY + 20 {
            store.note("Remembered", None, at).unwrap();
        }
        let list = store.activity(1000).unwrap();
        assert_eq!(list.len() as i64, KEEP_ACTIVITY);
        assert_eq!(list[0].time, KEEP_ACTIVITY + 19);
    }
}
