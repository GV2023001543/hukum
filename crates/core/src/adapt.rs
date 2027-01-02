//! Model adaptation: a small extra file, a LoRA adapter, that changes how the
//! AI on this PC plans tasks. It is a thing of its own. Remembering needs
//! nothing of it, and it is off until the user turns it on.
//!
//! Hukum collects examples that the user approved, cleans them, and writes the
//! file for the training. The training itself is a program that the user
//! starts, see the folder `adaptation`. Hukum compares the result with the
//! original model, and uses it only if it is better. The original file is
//! never changed, so the way back is always there.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::brain::Brain;
use crate::brain::local::{self, Local};
use crate::brain::plan::{self, Planned};
use crate::engine::{self, Engine, State};
use crate::intent::plain;
use crate::memory::store::{Item, Kind, New, Source};
use crate::memory::{Memories, guard, steps};
use crate::models;
use crate::privacy;
use crate::types::{Error, Result};

const GB: u64 = 1 << 30;
/// With fewer examples, the model learns them by heart.
pub const LEAST_EXAMPLES: usize = 50;
const NEW: &str = "new.gguf";
const TRAIN: &str = "train.jsonl";
const LIST: &str = "versions.json";
const START_LIMIT: Duration = Duration::from_secs(180);

/// Requests that every model has to plan well. They are not in the training.
const USUAL: &[(&str, &[(&str, &str)])] = &[
    (
        "open calculator and type 12+30=",
        &[("open", "calculator"), ("type", "12+30=")],
    ),
    (
        "open notepad and type hello there",
        &[("open", "notepad"), ("type", "hello there")],
    ),
    ("open paint", &[("open", "paint")]),
    ("open my downloads folder", &[("open", "downloads")]),
    ("open bluetooth settings", &[("open", "bluetooth settings")]),
    (
        "search the web for train times to Chennai",
        &[("web_search", "train times to Chennai")],
    ),
    (
        "search youtube for piano lessons",
        &[("site_search", "youtube.com: piano lessons")],
    ),
    (
        "open notepad and press ctrl+s",
        &[("open", "notepad"), ("press", "ctrl+s")],
    ),
    ("click Save", &[("click", "Save")]),
    ("press ctrl+t", &[("press", "ctrl+t")]),
];

// ----- Can this computer do it? -----

/// What matters for the training.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Computer {
    pub cores: usize,
    pub memory: u64,
    /// Of the graphics card.
    pub card: u64,
    /// A card that the training programs can use.
    pub cuda: bool,
    pub disk: u64,
}

impl Computer {
    pub fn this() -> Self {
        let windows = std::env::var_os("SystemRoot").unwrap_or_default();
        Self {
            cores: std::thread::available_parallelism().map_or(1, usize::from),
            memory: engine::total_memory(),
            card: engine::card_memory(),
            cuda: Path::new(&windows)
                .join("System32")
                .join("nvcuda.dll")
                .is_file(),
            disk: models::drive().map_or(0, |(_, free)| free),
        }
    }

    /// Why this model cannot be trained here. `None`: it can. The makers of
    /// Unsloth need 3, 5 and 10 GB on the card for these three sizes, and
    /// Windows uses a part of it too.
    pub fn why_not(&self, title: &str) -> Option<String> {
        let card = match title {
            _ if title.contains("0.8B") => 4,
            _ if title.contains("2B") => 6,
            _ => 12,
        };
        let gb = |bytes: u64| (bytes as f64 / GB as f64).round() as u64;
        if !self.cuda || self.card == 0 {
            return Some(format!(
                "it needs a graphics card from NVIDIA with {card} GB or more, and this PC has none."
            ));
        }
        if gb(self.card) < card {
            return Some(format!(
                "the graphics card has {} GB, and {title} needs {card} GB for it.",
                gb(self.card)
            ));
        }
        if gb(self.memory) < 15 {
            return Some(format!(
                "this PC has {} GB of memory, and it needs 16 GB.",
                gb(self.memory)
            ));
        }
        if self.disk < 20 * GB {
            return Some(format!(
                "only {} GB are free on the drive, and it needs 20 GB.",
                gb(self.disk)
            ));
        }
        None
    }
}

// ----- Examples -----

/// The user said that this request was done right. `steps` in words, such as
/// "open Notepad".
pub fn keep_example(memories: &Memories, said: &str, steps: &[String]) -> Result<()> {
    if !is_clean(said, steps) {
        return Err(Error::refused("this has something private in it."));
    }
    let new = New::told(Kind::Example, plain(said), said).steps(steps.to_vec());
    memories.save(new.from(Source::Answered)).map(drop)
}

/// Nothing that was typed or that is private, and every step can be a part of
/// a plan.
fn is_clean(said: &str, steps: &[String]) -> bool {
    let words = said.split_whitespace().collect::<Vec<_>>().join(" ");
    let all = std::iter::once(said).chain(steps.iter().map(String::as_str));
    guard::outline(said) == words
        && !steps.is_empty()
        && all
            .clone()
            .all(|text| guard::check(text) == guard::Check::Fine)
        && steps.iter().all(|step| as_plan(step).is_some())
}

/// "open Notepad" as the model writes it.
fn as_plan(step: &str) -> Option<(&'static str, &str)> {
    [
        ("open ", "open"),
        ("press ", "press"),
        ("click ", "click"),
        ("search for ", "web_search"),
    ]
    .into_iter()
    .find_map(|(verb, kind)| step.strip_prefix(verb).map(|what| (kind, what)))
    .filter(|(_, what)| !what.trim().is_empty())
}

/// Examples for the training, and some that only the test sees. The same one
/// always belongs to the same side.
fn split(memories: &Memories) -> (Vec<Item>, Vec<Item>) {
    let examples = memories.active(Kind::Example).into_iter();
    examples
        .filter(|item| is_clean(&item.text, &item.steps))
        .partition(|item| !Sha256::digest(&item.key)[0].is_multiple_of(5))
}

/// How many good examples there are.
pub fn examples(memories: &Memories) -> usize {
    let (train, test) = split(memories);
    train.len() + test.len()
}

fn answer(steps: &[String]) -> String {
    let steps: Vec<(&str, &str)> = steps.iter().filter_map(|step| as_plan(step)).collect();
    plan::example(&steps)
}

/// The place for everything of the adaptation: `%LOCALAPPDATA%\Hukum\adapt`.
pub fn folder() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(Path::new(&base).join("Hukum").join("adapt"))
}

fn no_file(_: std::io::Error) -> Error {
    Error::failed("the files for the adaptation could not be written. Is the drive full?")
}

/// Write the file for the training. It has the approved requests in plain
/// text, so this only happens when the user asks for it.
pub fn prepare(memories: &Memories, folder: &Path) -> Result<PathBuf> {
    let (train, test) = split(memories);
    let count = train.len() + test.len();
    if count < LEAST_EXAMPLES {
        return Err(Error::failed(format!(
            "there are {count} approved examples, and it needs {LEAST_EXAMPLES}. After a task \
             that went well, say: that's right."
        )));
    }
    let mut text = String::new();
    for item in train {
        let line = json!({
            "prompt": plan::messages(&item.text),
            "completion": [{"role": "assistant", "content": answer(&item.steps)}],
        });
        text += &format!("{line}\n");
    }
    let path = folder.join(TRAIN);
    privacy::write_atomic(&path, text.as_bytes()).map_err(no_file)?;
    Ok(path)
}

// ----- Comparing -----

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Score {
    /// Of the examples that were not in the training.
    pub own: usize,
    pub of_own: usize,
    /// Of the usual requests.
    pub usual: usize,
    pub of_usual: usize,
}

impl Score {
    /// Clearly better with the user's requests, and worse with nothing.
    pub fn beats(&self, original: &Self) -> bool {
        let least = (self.of_own / 10).max(2);
        self.of_own == original.of_own
            && self.own >= original.own + least
            && self.usual >= original.usual
    }
}

/// A model that fails so slowly, and so often one after the other, is broken.
/// Without this, every question would take until its time limit.
const SLOW: Duration = Duration::from_secs(5);
const MOST_SILENT: usize = 3;

fn is_same_plan(a: &[Planned], b: &[Planned]) -> bool {
    let words = |steps: &[Planned]| -> Vec<String> {
        steps
            .iter()
            .map(|step| plain(&format!("{step:?}")))
            .collect()
    };
    words(a) == words(b)
}

/// How many plans are right?
pub fn measure(brain: &mut dyn Brain, own: &[Item]) -> Result<Score> {
    let mut silent = 0;
    let mut count = |request: &str, wanted: &str| -> Result<usize> {
        let wanted = plan::read(wanted).unwrap_or_default();
        let start = Instant::now();
        match brain.plan(request) {
            Ok(got) => {
                silent = 0;
                Ok(usize::from(is_same_plan(&got, &wanted)))
            }
            Err(Error::Stopped) => Err(Error::Stopped),
            // A quick "I cannot do that" is only a wrong answer.
            Err(_) if start.elapsed() < SLOW => Ok(0),
            Err(_) => {
                silent += 1;
                if silent < MOST_SILENT {
                    return Ok(0);
                }
                Err(Error::failed(
                    "the model gives no useful answers, so it is not used.",
                ))
            }
        }
    };
    let mut score = Score {
        of_own: own.len(),
        of_usual: USUAL.len(),
        ..Score::default()
    };
    for item in own {
        score.own += count(&item.text, &answer(&item.steps))?;
    }
    for (request, steps) in USUAL {
        score.usual += count(request, &plan::example(steps))?;
    }
    Ok(score)
}

/// Start a model only for the test, measure it, and end it again.
fn try_model(
    engine: &Path,
    pick: engine::Pick,
    adapter: Option<&Path>,
    own: &[Item],
) -> Result<Score> {
    let engine = Arc::new(Engine::start_to_compare(
        engine.to_path_buf(),
        pick,
        adapter.map(Path::to_path_buf),
    ));
    let end = Instant::now() + START_LIMIT;
    loop {
        let status = engine.status();
        match status.state {
            State::Ready if adapter.is_none() || status.adapted => break,
            State::Ready | State::Failed(_) | State::Damaged | State::Missing => {
                return Err(Error::failed(match adapter {
                    Some(_) => "the adapter does not work with the model on this PC.",
                    None => "the local AI does not start, so nothing can be compared.",
                }));
            }
            _ if Instant::now() > end => {
                return Err(Error::failed(match adapter {
                    // The original model did start a moment ago.
                    Some(_) => "the model gives no useful answers with this adapter.",
                    None => "the local AI did not start in time. Close some apps and try again.",
                }));
            }
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    measure(&mut Local::new(Arc::clone(&engine))?, own)
}

// ----- Versions -----

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Version {
    pub number: u32,
    /// Seconds since 1970, UTC.
    pub made: i64,
    /// The model that it belongs to.
    pub base: String,
    sha256: String,
    pub original: Score,
    pub adapted: Score,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Versions {
    /// `None`: the original model.
    pub active: Option<u32>,
    pub list: Vec<Version>,
}

fn file_of(folder: &Path, number: u32) -> PathBuf {
    folder.join(format!("adapter-{number}.gguf"))
}

fn hash(path: &Path) -> Option<String> {
    let hex = models::hash_file(path);
    (!hex.is_empty()).then_some(hex)
}

impl Versions {
    /// Without the file, or with a broken one, the original model works.
    pub fn load(folder: &Path) -> Self {
        let text = std::fs::read_to_string(folder.join(LIST)).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    fn save(&self, folder: &Path) -> Result<()> {
        let text = serde_json::to_string(self)
            .map_err(|_| Error::failed("the versions could not be saved."))?;
        privacy::write_atomic(&folder.join(LIST), text.as_bytes()).map_err(no_file)
    }

    /// The file that is used with this model now, if nobody changed it.
    fn file(&self, folder: &Path, title: &str) -> Option<PathBuf> {
        let active = self
            .list
            .iter()
            .find(|one| Some(one.number) == self.active)?;
        let path = file_of(folder, active.number);
        (active.base == title && hash(&path)? == active.sha256).then_some(path)
    }
}

/// For the engine: the adapter for this model.
pub fn active(title: &str) -> Option<PathBuf> {
    let folder = folder()?;
    Versions::load(&folder).file(&folder, title)
}

/// Go back to an earlier version, or with `None` to the original model. The
/// engine has to start again after this.
pub fn choose(folder: &Path, number: Option<u32>) -> Result<()> {
    let mut versions = Versions::load(folder);
    let is_known = |number| versions.list.iter().any(|one| one.number == number);
    if number.is_some_and(|number| !is_known(number)) {
        return Err(Error::failed("this version is not there any more."));
    }
    versions.active = number;
    versions.save(folder)
}

/// Keep a new adapter only if it is better than the original model.
fn adopt(folder: &Path, base: &str, original: Score, adapted: Score, now: i64) -> Result<u32> {
    if !adapted.beats(&original) {
        return Err(Error::failed(format!(
            "the new adapter is not clearly better, so nothing was changed. Your requests: {} of \
             {} right before, {} now. Usual requests: {} of {} before, {} now.",
            original.own,
            original.of_own,
            adapted.own,
            original.usual,
            original.of_usual,
            adapted.usual
        )));
    }
    let new = folder.join(NEW);
    let sha256 = hash(&new).ok_or_else(|| Error::failed("the adapter cannot be read."))?;
    let mut versions = Versions::load(folder);
    let number = versions
        .list
        .iter()
        .map(|one| one.number)
        .max()
        .unwrap_or(0)
        + 1;
    std::fs::rename(&new, file_of(folder, number)).map_err(no_file)?;
    versions.list.push(Version {
        number,
        made: now,
        base: base.into(),
        sha256,
        original,
        adapted,
    });
    versions.active = Some(number);
    versions.save(folder)?;
    Ok(number)
}

/// Is there a trained adapter that was not tested yet?
pub fn has_new(folder: &Path) -> bool {
    folder.join(NEW).is_file()
}

/// Compare the new adapter with the original model, and use it if it is
/// better. This takes some minutes. Hukum's own engine should rest meanwhile.
pub fn compare(
    memories: &Memories,
    folder: &Path,
    engine: &Path,
    pick: engine::Pick,
) -> Result<u32> {
    let new = folder.join(NEW);
    if !new.is_file() {
        return Err(Error::failed(format!(
            "there is no new adapter. The training writes it to {}.",
            new.display()
        )));
    }
    let base = pick().ok_or_else(|| Error::failed("the local AI is not downloaded yet."))?;
    let (_, own) = split(memories);
    if own.is_empty() {
        return Err(Error::failed(
            "there are no approved examples to compare with. After a task that went well, say: \
             that's right.",
        ));
    }
    let original = try_model(engine, pick, None, &own)?;
    let adapted = try_model(engine, pick, Some(&new), &own)?;
    adopt(
        folder,
        base.ai.title,
        original,
        adapted,
        crate::memory::now(),
    )
}

/// The user deletes everything that was learned, so this goes too.
pub fn clear(folder: &Path) -> Result<()> {
    let Ok(files) = std::fs::read_dir(folder) else {
        return Ok(());
    };
    for file in files.flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        let ours = [NEW, TRAIN, LIST].contains(&name.as_str())
            || (name.starts_with("adapter-") && name.ends_with(".gguf"));
        if ours {
            std::fs::remove_file(file.path()).map_err(|_| {
                Error::failed("a file of the adaptation is in use. Close Hukum and try again.")
            })?;
        }
    }
    Ok(())
}

/// What a request was done with, for an example.
pub fn words_of(commands: &[crate::commands::Command]) -> Vec<String> {
    commands.iter().filter_map(steps::words).collect()
}

/// For the first answer after the start.
pub(crate) fn warm_up() -> engine::WarmUp {
    Box::new(local::warm_up)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brain::View;
    use crate::memory::testing::empty;
    use crate::prompt::Status;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("hukum-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn with_examples(count: usize) -> Memories {
        let memories = empty();
        for number in 0..count {
            let steps = ["open Notepad".to_string(), "press ctrl+p".into()];
            let word = ["red", "blue", "green", "small", "large", "old", "new"][number % 7];
            let said = format!("show the {word} page {}", "again ".repeat(number / 7));
            keep_example(&memories, said.trim(), &steps).unwrap();
        }
        memories
    }

    #[test]
    fn the_hardware_decides_if_training_is_possible() {
        let good = Computer {
            cores: 8,
            memory: 32 * GB,
            card: 8 * GB,
            cuda: true,
            disk: 100 * GB,
        };
        assert_eq!(good.why_not("Qwen3.5 2B"), None);
        assert!(good.why_not("Qwen3.5 4B").unwrap().contains("needs 12 GB"));
        for (bad, why) in [
            (
                Computer {
                    card: 4 * GB,
                    ..good
                },
                "has 4 GB",
            ),
            (
                Computer {
                    cuda: false,
                    ..good
                },
                "NVIDIA",
            ),
            (
                Computer {
                    memory: 8 * GB,
                    ..good
                },
                "16 GB",
            ),
            (
                Computer {
                    disk: 5 * GB,
                    ..good
                },
                "20 GB",
            ),
        ] {
            let said = bad.why_not("Qwen3.5 2B").unwrap();
            assert!(said.contains(why), "{said}");
        }
        let this = Computer::this();
        assert!(this.cores > 0 && this.memory > GB);
    }

    #[test]
    fn nothing_private_becomes_an_example() {
        let memories = empty();
        let open = vec!["open Notepad".to_string()];
        for said in [
            "write to Asha that I am late",
            "my pin is 4821",
            "type \"x\" here",
        ] {
            assert!(keep_example(&memories, said, &open).is_err(), "{said}");
        }
        let odd = vec!["do something".to_string()];
        assert!(keep_example(&memories, "show the page", &odd).is_err());
        assert!(keep_example(&memories, "show the page", &[]).is_err());
        assert!(memories.all().is_empty());
    }

    #[test]
    fn the_test_examples_are_not_in_the_training() {
        let folder = Folder::new("adapt-prepare");
        assert!(prepare(&with_examples(10), &folder.0).is_err());
        let memories = with_examples(60);
        let text = std::fs::read_to_string(prepare(&memories, &folder.0).unwrap()).unwrap();
        let (train, test) = split(&memories);
        assert_eq!(text.lines().count(), train.len());
        assert!(!test.is_empty() && train.len() > 2 * test.len());
        for item in &test {
            assert!(
                !text.contains(&format!("\"{}\"", item.text)),
                "{}",
                item.text
            );
        }
        let first: serde_json::Value = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        let prompt = first["prompt"].as_array().unwrap();
        assert!(prompt.len() > 2 && prompt[0]["role"] == "system");
        let steps = plan::read(first["completion"][0]["content"].as_str().unwrap()).unwrap();
        assert_eq!(steps[0], Planned::Open("Notepad".into()));
    }

    /// It plans everything right that is in its list.
    struct Ai(Vec<(String, String)>);

    impl Brain for Ai {
        fn ready(&self) -> Result<()> {
            Ok(())
        }
        fn next(&mut self, _: &View, _: &mut dyn FnMut(Status)) -> Result<String> {
            Err(Error::failed("no"))
        }
        fn plan(&mut self, goal: &str) -> Result<Vec<Planned>> {
            let known = self.0.iter().find(|(request, _)| request == goal);
            known
                .and_then(|(_, steps)| plan::read(steps))
                .ok_or_else(|| Error::failed("no"))
        }
    }

    #[test]
    fn only_right_plans_count() {
        let (_, own) = split(&with_examples(60));
        let usual = USUAL.iter().map(|(r, s)| (r.to_string(), plan::example(s)));
        let mut original = Ai(usual.collect());
        let before = measure(&mut original, &own).unwrap();
        assert_eq!((before.own, before.usual), (0, USUAL.len()));
        let learned = own
            .iter()
            .map(|item| (item.text.clone(), answer(&item.steps)));
        original.0.extend(learned);
        let after = measure(&mut original, &own).unwrap();
        assert_eq!(after.own, own.len());
        assert!(after.beats(&before) && !before.beats(&before) && !before.beats(&after));
        // It learned the examples and forgot how to do the rest.
        let forgot = Score { usual: 3, ..after };
        assert!(!forgot.beats(&before));
    }

    #[test]
    fn a_worse_adapter_is_never_used_and_the_way_back_is_there() {
        let folder = Folder::new("adapt-versions");
        let place = &folder.0;
        let score = |own| Score {
            own,
            of_own: 20,
            usual: 9,
            of_usual: 10,
        };
        std::fs::write(place.join(NEW), "first").unwrap();
        assert!(adopt(place, "Qwen3.5 2B", score(10), score(11), 1).is_err());
        assert!(has_new(place) && Versions::load(place).active.is_none());
        assert_eq!(
            adopt(place, "Qwen3.5 2B", score(10), score(15), 1).unwrap(),
            1
        );
        std::fs::write(place.join(NEW), "second").unwrap();
        assert_eq!(
            adopt(place, "Qwen3.5 2B", score(10), score(18), 2).unwrap(),
            2
        );
        let file = |title| Versions::load(place).file(place, title);
        assert_eq!(file("Qwen3.5 2B"), Some(file_of(place, 2)));
        assert_eq!(file("Qwen3.5 4B"), None, "it belongs to another model");
        // Back to the first one, and to the original.
        choose(place, Some(1)).unwrap();
        assert_eq!(file("Qwen3.5 2B"), Some(file_of(place, 1)));
        choose(place, None).unwrap();
        assert_eq!(file("Qwen3.5 2B"), None);
        assert!(choose(place, Some(7)).is_err());
        // A file that somebody changed is not used.
        choose(place, Some(2)).unwrap();
        std::fs::write(file_of(place, 2), "something else").unwrap();
        assert_eq!(file("Qwen3.5 2B"), None);
        // A broken list means the original model.
        std::fs::write(place.join(LIST), "{").unwrap();
        assert_eq!(Versions::load(place), Versions::default());
        std::fs::write(place.join("notes.txt"), "mine").unwrap();
        clear(place).unwrap();
        let left = std::fs::read_dir(place).unwrap().count();
        assert_eq!(left, 1, "only what Hukum made goes");
    }

    /// HUKUM_ADAPTERS is a folder with adapters for the model of this PC. What
    /// the real model does with each of them.
    #[test]
    #[ignore = "needs the downloaded local AI and adapters"]
    fn real_adapters_are_compared() {
        let adapters = PathBuf::from(std::env::var("HUKUM_ADAPTERS").unwrap());
        let engine = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../app/src-tauri/engine");
        let (_, own) = split(&with_examples(60));
        let start = Instant::now();
        let original = try_model(&engine, models::usable, None, &own).unwrap();
        println!("  original: {original:?}, {:?}", start.elapsed());
        for file in std::fs::read_dir(adapters).unwrap().flatten() {
            let start = Instant::now();
            let result = try_model(&engine, models::usable, Some(&file.path()), &own);
            let beats = result.as_ref().map(|score| score.beats(&original));
            println!(
                "  {:?}: {result:?}, beats: {beats:?}, {:?}",
                file.file_name(),
                start.elapsed()
            );
        }
    }
}
