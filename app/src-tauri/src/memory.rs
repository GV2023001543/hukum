//! Memory & Learning in Settings: what Hukum remembers, and everything the
//! user can do with it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use hukum_core::adapt::{self, Computer, LEAST_EXAMPLES, Version, Versions};
use hukum_core::brain::local::FactReader;
use hukum_core::engine::Engine;
use hukum_core::memory::learn::Reader;
use hukum_core::memory::store::{Activity, Category, Consent, Item, Kind, Source};
use hukum_core::memory::{self as core, Usage, recall, steps};
use hukum_core::types::{Error, Result};
use hukum_core::{apps, models};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

use crate::{Hukum, Reply, lock, said};

/// For a list that nobody can read to the end.
const MOST_ROWS: usize = 300;
const MOST_NEWS: usize = 15;

/// Looks for facts with the AI that is loaded already, if there is one.
pub fn reader(engine: &Arc<Engine>) -> Option<Box<dyn Reader>> {
    let reader = FactReader::new(Arc::clone(engine)).ok()?;
    Some(Box::new(reader))
}

#[derive(Serialize)]
pub struct Memory {
    on: bool,
    learning: bool,
    /// What is going on, in a few words.
    status: String,
    /// The file cannot be used.
    broken: bool,
    usage: Usage,
    news: Vec<News>,
    adapt: Adapt,
}

#[derive(Serialize)]
struct News {
    time: i64,
    what: String,
    about: String,
}

#[derive(Serialize)]
struct Adapt {
    on: bool,
    /// Why this PC cannot do it. Empty: it can.
    why_not: String,
    examples: usize,
    needed: usize,
    folder: String,
    has_new: bool,
    active: Option<u32>,
    versions: Vec<Version>,
}

#[tauri::command(async)]
pub fn memory(hukum: State<Hukum>) -> Memory {
    let choices = lock(&hukum.choices).clone();
    let memories = &hukum.memories;
    let problem = memories.problem();
    let all = memories.all();
    let waiting = memories.suggestions().len();
    let status = match &problem {
        Some(why) => said(Error::Failed(why.clone())),
        None if !choices.memory => "Off. Nothing is saved or used.".into(),
        None if !choices.learning => "Hukum only keeps what you tell it.".into(),
        None if hukum.learner.is_broken() => {
            "The learning stopped because of a problem. Everything else works. Start Hukum again \
             to go on learning."
                .into()
        }
        None if waiting == 1 => "Waiting for your confirmation: one suggestion.".into(),
        None if waiting > 1 => format!("Waiting for your confirmation: {waiting} suggestions."),
        None => "Learning from feedback.".into(),
    };
    let news = memories.activity(MOST_NEWS).into_iter().map(|news| {
        let Activity {
            time, what, about, ..
        } = news;
        let item = about.and_then(|id| all.iter().find(|item| item.id == id));
        News {
            time,
            what,
            about: item.map(core::shown).unwrap_or_default(),
        }
    });
    Memory {
        on: choices.memory,
        learning: choices.learning,
        status,
        broken: problem.is_some(),
        usage: memories.usage(),
        news: news.collect(),
        adapt: about_adapting(&hukum, choices.adapt),
    }
}

fn about_adapting(hukum: &Hukum, on: bool) -> Adapt {
    let title = models::wanted().ai.title;
    let folder = adapt::folder().unwrap_or_default();
    let Versions { active, list } = Versions::load(&folder);
    Adapt {
        on,
        why_not: Computer::this().why_not(title).unwrap_or_default(),
        examples: adapt::examples(&hukum.memories),
        needed: LEAST_EXAMPLES,
        has_new: adapt::has_new(&folder),
        folder: folder.to_string_lossy().into_owned(),
        active,
        versions: list,
    }
}

/// One memory in the list.
#[derive(Serialize)]
pub struct Row {
    id: i64,
    group: &'static str,
    /// As a sentence for the user.
    text: String,
    /// What can be changed by hand. Empty: nothing.
    edit: String,
    /// The steps of a workflow, as the user writes them.
    steps: Option<String>,
    about: String,
    updated: i64,
    waits: bool,
}

fn group(item: &Item) -> Option<&'static str> {
    Some(match item.kind {
        _ if item.consent == Consent::Waiting => "suggestions",
        Kind::Fact => "facts",
        Kind::Name | Kind::Phrase | Kind::Word => "names",
        Kind::Workflow | Kind::Way => "workflows",
        Kind::Habit => "habits",
        Kind::Task => "tasks",
        Kind::Example => "examples",
        Kind::Now => return None,
    })
}

/// Where it comes from, and how sure Hukum is.
fn about(item: &Item) -> String {
    let from = match item.source {
        Source::Told => "You said so",
        Source::Answered => "You answered this",
        Source::Corrected => "From your correction",
        Source::Noticed => "Noticed",
    };
    let sure = match item.confidence {
        _ if item.kind.category() == Category::Episodic => "",
        sure if sure >= 0.9 => "",
        sure if sure >= 0.6 => ", quite sure",
        _ => ", not sure yet, so it is not used",
    };
    let used = match item.uses {
        0 => String::new(),
        1 => ". Used once".into(),
        many => format!(". Used {many} times"),
    };
    format!("{from}{sure}{used}")
}

fn row(item: &Item) -> Option<Row> {
    let (text, edit, steps) = match item.kind {
        Kind::Task => {
            let result = item.steps.first().map_or("", String::as_str);
            (format!("{}: {result}", item.text), String::new(), None)
        }
        Kind::Habit if item.steps.len() > 1 => {
            let text = format!("You open {} together", item.text);
            (text, String::new(), None)
        }
        Kind::Habit => (format!("You use {}", item.text), String::new(), None),
        Kind::Way | Kind::Example => {
            let list = item.steps.join(", ");
            (format!("{}: {list}", item.text), String::new(), None)
        }
        Kind::Workflow => {
            let list: Vec<String> = item.steps.iter().map(|step| steps::shown(step)).collect();
            (core::shown(item), item.text.clone(), Some(list.join(", ")))
        }
        _ => (core::shown(item), item.text.clone(), None),
    };
    Some(Row {
        id: item.id,
        group: group(item)?,
        text,
        edit,
        steps,
        about: about(item),
        updated: item.updated,
        waits: item.consent == Consent::Waiting,
    })
}

/// Everything, or what fits the words.
#[tauri::command(async)]
pub fn memories(hukum: State<Hukum>, search: String) -> Vec<Row> {
    let mut rows: Vec<Row> = hukum.memories.all().iter().filter_map(row).collect();
    let words = search.trim().to_lowercase();
    if !words.is_empty() {
        let texts: Vec<String> = rows.iter().map(|row| row.text.clone()).collect();
        let marks = recall::rank(&words, &texts);
        let mut mark = marks.into_iter();
        rows.retain(|row| {
            let near = mark.next().unwrap_or(0.0);
            near >= 0.5 || row.text.to_lowercase().contains(&words)
        });
    }
    rows.truncate(MOST_ROWS);
    rows
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Switch {
    Memory,
    Learning,
    Adapt,
}

#[tauri::command]
pub fn set_memory(hukum: State<Hukum>, what: Switch, on: bool) -> Reply<()> {
    if on
        && matches!(what, Switch::Adapt)
        && let Some(why) = Computer::this().why_not(models::wanted().ai.title)
    {
        return Err(format!("Model adaptation unavailable: {why}"));
    }
    let change = hukum.change(|choices| match what {
        Switch::Memory => choices.memory = on,
        Switch::Learning => choices.learning = on,
        Switch::Adapt => choices.adapt = on,
    });
    change.map_err(said)
}

/// `steps`: for a workflow, such as "Notepad, Chrome".
#[tauri::command(async)]
pub fn memory_edit(hukum: State<Hukum>, id: i64, text: String, steps: Option<String>) -> Reply<()> {
    let read = |steps: String| hukum.memories.steps_from(&steps, &apps::known()?);
    let steps = steps.map(read).transpose().map_err(said)?;
    hukum.memories.edit(id, &text, steps).map_err(said)
}

#[tauri::command(async)]
pub fn memory_delete(hukum: State<Hukum>, id: i64) -> Reply<()> {
    hukum.memories.delete(&[id]).map_err(said)
}

/// Yes or no to a suggestion.
#[tauri::command(async)]
pub fn memory_answer(hukum: State<Hukum>, id: i64, yes: bool) -> Reply<()> {
    let done = match yes {
        true => hukum.memories.accept(id),
        false => hukum.memories.decline(id),
    };
    done.map_err(said)
}

struct FlagGuard<'a>(&'a AtomicBool);

impl Drop for FlagGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, SeqCst);
    }
}

struct EngineOff<'a>(&'a Engine);

impl<'a> EngineOff<'a> {
    fn new(engine: &'a Engine) -> Self {
        engine.set_wanted(false);
        Self(engine)
    }
}

impl Drop for EngineOff<'_> {
    fn drop(&mut self) {
        self.0.set_wanted(true);
    }
}

/// Everything about the user goes, also what a model learned from it.
#[tauri::command(async)]
pub fn memory_clear(hukum: State<Hukum>) -> Reply<()> {
    if hukum.adapting.load(SeqCst) {
        return Err("Hukum is comparing a new version. Try again when it is done.".into());
    }
    hukum.memories.clear().map_err(said)?;
    let Some(folder) = adapt::folder().filter(|folder| folder.is_dir()) else {
        return Ok(());
    };
    // The engine keeps the file open while it uses it.
    let is_used = Versions::load(&folder).active.is_some();
    let _off = is_used.then(|| EngineOff::new(&hukum.engine));
    adapt::clear(&folder).map_err(said)
}

// ----- Model adaptation -----

fn place() -> Result<PathBuf> {
    adapt::folder().ok_or_else(|| Error::failed("Windows did not say where to save it."))
}

/// Write the file for the training. Returns where it is.
#[tauri::command(async)]
pub fn adapt_prepare(hukum: State<Hukum>) -> Reply<String> {
    if !lock(&hukum.choices).adapt {
        return Err("Turn on model adaptation first.".into());
    }
    let path = place().and_then(|folder| adapt::prepare(&hukum.memories, &folder));
    path.map(|path| path.to_string_lossy().into_owned())
        .map_err(said)
}

/// Compare a trained adapter with the original model. Hukum's own model rests
/// meanwhile, because both do not fit on one graphics card.
#[tauri::command(async)]
pub fn adapt_try(app: AppHandle, hukum: State<Hukum>) -> Reply<String> {
    if hukum.adapting.swap(true, SeqCst) {
        return Err("Hukum is already comparing a new version.".into());
    }
    let _trying = FlagGuard(&hukum.adapting);
    if hukum.worker.busy.load(SeqCst) {
        return Err("Hukum is working. Try again when it is done.".into());
    }
    let result = {
        let _off = EngineOff::new(&hukum.engine);
        place().and_then(|folder| {
            adapt::compare(&hukum.memories, &folder, &Engine::folder(), models::usable)
        })
    };
    let _ = app.emit_to("settings", "changed", ());
    result
        .map(|number| format!("Version {number} is better than the original, so it is used now."))
        .map_err(said)
}

/// Another version, or the original model again.
#[tauri::command(async)]
pub fn adapt_use(hukum: State<Hukum>, number: Option<u32>) -> Reply<()> {
    if hukum.adapting.load(SeqCst) {
        return Err("Hukum is comparing a new version. Try again when it is done.".into());
    }
    if hukum.worker.busy.load(SeqCst) {
        return Err("Hukum is working. Try again when it is done.".into());
    }
    place()
        .and_then(|folder| adapt::choose(&folder, number))
        .map_err(said)?;
    hukum.engine.set_wanted(false);
    hukum.engine.set_wanted(true);
    Ok(())
}
