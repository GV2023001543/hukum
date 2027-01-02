//! What is going on now: the last request, what "it" is, and a task that was
//! not finished. Only in memory. A short form of an unfinished task is kept in
//! the file for some hours, so that "continue" also works after a restart.

use std::time::{Duration, Instant};

use super::steps;
use crate::commands::Command;
use crate::intent::{after, after_any, is_edge, no_article, plain};

/// After this long without a request, "it" means nothing any more.
const KEEP: Duration = Duration::from_secs(15 * 60);
/// A task that stopped waits longer.
const KEEP_LEFT: Duration = Duration::from_secs(2 * 60 * 60);
/// A second try comes soon after the first one.
const SOON: Duration = Duration::from_secs(90);
/// "These apps" were opened in this time.
const LATELY: Duration = Duration::from_secs(10 * 60);

/// The last request that did something.
#[derive(Debug, Clone, PartialEq)]
pub struct Last {
    pub said: String,
    /// What was done, if it was a list of commands.
    pub commands: Vec<Command>,
    /// The memories that helped, such as a workflow.
    pub used: Vec<i64>,
    /// The speech model wrote the words, so they can be wrong.
    pub by_voice: bool,
    pub worked: bool,
}

/// What is left of a task that stopped.
#[derive(Debug, Clone, PartialEq)]
pub struct Left {
    pub said: String,
    /// The commands that are not done yet. Empty: a model has to look again.
    pub commands: Vec<Command>,
    /// What is done already, in words.
    pub done: Vec<String>,
    /// Something that was remembered is in it, so no AI service may see it.
    pub private: bool,
}

#[derive(Debug, Default)]
pub struct Working {
    pub last: Option<Last>,
    pub left: Option<Left>,
    /// The command that opens what was closed, made or talked about.
    thing: Option<Command>,
    /// The command that opened the last app, for "open it again".
    opened: Option<Command>,
    /// What the last question or search was about.
    topic: Option<String>,
    /// What was opened lately, one request after the other.
    lately: Vec<(Instant, Command)>,
    at: Option<Instant>,
}

/// What a short sentence means now.
#[derive(Debug, Clone, PartialEq)]
pub enum Meaning {
    /// Do the last request once more.
    Again(Last),
    /// Go on with the task that stopped.
    GoOn(Left),
    Open(Command),
    /// The same sentence, with a name instead of "it".
    Text(String),
}

const AGAIN: &[&str] = &[
    "again",
    "do it again",
    "do that again",
    "do this again",
    "repeat",
    "repeat that",
    "repeat it",
    "once more",
    "one more time",
    "do it once more",
    "do that once more",
    "do it one more time",
    "do that one more time",
    "same again",
    "do the same",
    "do the same again",
    "do the same thing",
    "do the same thing again",
    "try again",
    "try it again",
    "try that again",
];
const GO_ON: &[&str] = &[
    "continue",
    "go on",
    "carry on",
    "keep going",
    "go ahead",
    "continue with it",
    "continue with that",
    "continue the task",
    "continue with the task",
    "continue my task",
    "continue where you stopped",
    "finish it",
    "finish that",
    "finish the task",
    "finish the rest",
    "do the rest",
    "and the rest",
    "resume the task",
];
const IT: &[&str] = &["it", "that", "this", "him", "her", "them"];

/// "Continue", and nothing else.
pub fn goes_on(text: &str) -> bool {
    GO_ON.contains(&plain(text).as_str())
}

impl Working {
    /// Too long ago?
    fn is_over(&self) -> bool {
        self.at.is_none_or(|at| at.elapsed() > KEEP)
    }

    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// Temporary things go by themselves.
    pub fn tidy(&mut self) {
        let waits = self.at.is_some_and(|at| at.elapsed() < KEEP_LEFT);
        if self.is_over() {
            let left = self.left.take().filter(|_| waits);
            self.forget();
            self.left = left;
        }
        self.lately.retain(|(at, _)| at.elapsed() < LATELY);
    }

    /// The steps that "these apps" or "this" can mean: the last request, or
    /// everything that was opened lately.
    pub fn steps(&self) -> Vec<Command> {
        let last = self.last.as_ref().filter(|last| last.worked);
        let last = last.map_or(&[][..], |last| &last.commands);
        if last.len() > 1 {
            return last.to_vec();
        }
        self.lately.iter().map(|(_, c)| c.clone()).collect()
    }

    /// Remember what a request did.
    pub fn did(&mut self, last: Last) {
        self.at = Some(Instant::now());
        for command in &last.commands {
            if steps::is_independent(command) && !matches!(command, Command::Volume(_)) {
                self.lately.retain(|(_, old)| old != command);
                self.lately.push((Instant::now(), command.clone()));
            }
            match command {
                Command::CloseApp(name) => {
                    self.thing = Some(Command::OpenApp(name.clone()));
                    self.lately
                        .retain(|(_, old)| *old != Command::OpenApp(name.clone()));
                }
                Command::OpenApp(_)
                | Command::OpenFolder(_)
                | Command::OpenFile { .. }
                | Command::OpenUrl(_)
                | Command::OpenSettings(_) => {
                    self.opened = Some(command.clone());
                    self.thing = None;
                }
                Command::CreateFolder { name, place } => {
                    self.thing = Some(Command::OpenFile {
                        name: name.clone(),
                        place: Some(*place),
                    });
                }
                Command::Search(words) => self.topic = Some(words.clone()),
                _ => {}
            }
        }
        if let Some(topic) = topic_of(&last.said) {
            self.topic = Some(topic);
        }
        self.last = Some(last);
    }

    /// The last request did not work, and that was a moment ago.
    pub fn failed_just_now(&self) -> Option<&Last> {
        let is_soon = self.at.is_some_and(|at| at.elapsed() < SOON);
        self.last.as_ref().filter(|last| is_soon && !last.worked)
    }

    /// "Close this window": only the caller knows which app it was.
    pub fn closed(&mut self, app: String) {
        self.at = Some(Instant::now());
        self.thing = Some(Command::OpenApp(app));
    }

    /// The place that is meant with "there".
    fn folder(&self) -> Option<&Command> {
        self.opened
            .as_ref()
            .filter(|command| matches!(command, Command::OpenFolder(_)))
    }

    pub fn understand(&self, text: &str) -> Option<Meaning> {
        let words = plain(text);
        // A task that stopped can wait longer than a word such as "it".
        if goes_on(text) {
            return self.left.clone().map(Meaning::GoOn);
        }
        if self.is_over() {
            return None;
        }
        if AGAIN.contains(&words.as_str()) {
            return self.last.clone().map(Meaning::Again);
        }
        if let Some(rest) = after_any(&words, &["open up", "open", "start", "launch", "bring"]) {
            let (what, again) = match ["again", "back up", "back", "up"]
                .iter()
                .find_map(|end| rest.trim().strip_suffix(end))
            {
                Some(what) => (what.trim(), true),
                None => (rest.trim(), false),
            };
            let same = [
                "the same one",
                "the same app",
                "the last app",
                "the last one",
            ];
            if same.contains(&what) || (again && IT.contains(&what)) {
                return self
                    .thing
                    .clone()
                    .or(self.opened.clone())
                    .map(Meaning::Open);
            }
            // What is open already cannot be meant. Then it is something on
            // the screen.
            return (what == "it")
                .then(|| self.thing.clone().map(Meaning::Open))
                .flatten();
        }
        self.searched(text).or_else(|| self.there(text))
    }

    /// "Search for her on YouTube", "google it".
    fn searched(&self, text: &str) -> Option<Meaning> {
        let topic = self.topic.as_deref()?;
        let (verb, rest) = ["search for", "search", "google", "look up", "look"]
            .iter()
            .find_map(|verb| Some((*verb, after(text, verb)?)))?;
        let rest = rest.trim_start();
        let pronoun = IT.iter().find(|word| after(rest, word).is_some())?;
        let more = after(rest, pronoun)?.trim_matches(is_edge);
        let more = match (verb, after(more, "up")) {
            ("look", None) => return None,
            (_, Some(more)) => more.trim_matches(is_edge),
            (_, None) => more,
        };
        let fits = more.is_empty() || after_any(more, &["on", "in", "online", "with"]).is_some();
        fits.then(|| Meaning::Text(format!("search for {topic} {more}").trim().to_string()))
    }

    /// "Create a folder named Test there."
    fn there(&self, text: &str) -> Option<Meaning> {
        after_any(text, &["create", "make", "add"])?;
        let Command::OpenFolder(folder) = self.folder()? else {
            return None;
        };
        let lower = text.to_ascii_lowercase();
        let place = [
            " in there",
            " in it",
            " inside it",
            " in that folder",
            " there",
        ]
        .iter()
        .find(|place| lower.ends_with(**place))?;
        let rest = &text[..text.len() - place.len()];
        Some(Meaning::Text(format!("{rest} in {folder:?}")))
    }
}

/// "Who is Ada Lovelace" is about Ada Lovelace.
fn topic_of(text: &str) -> Option<String> {
    let rest = after_any(
        text,
        &[
            "who is",
            "who was",
            "who's",
            "what is",
            "what was",
            "what's",
            "what are",
            "tell me about",
            "explain",
            "where is",
        ],
    )?;
    let rest = no_article(rest);
    let count = rest.split_whitespace().count();
    let known = after_any(rest, IT).is_none() && after_any(rest, &["my", "your"]).is_none();
    ((1..=5).contains(&count) && known).then(|| rest.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Folder;

    fn after_doing(said: &str, commands: Vec<Command>) -> Working {
        let mut working = Working::default();
        working.did(Last {
            said: said.into(),
            commands,
            used: Vec::new(),
            by_voice: false,
            worked: true,
        });
        working
    }

    fn open(name: &str) -> Command {
        Command::OpenApp(name.into())
    }

    #[test]
    fn again_means_the_last_request() {
        let working = after_doing("open Notepad", vec![open("Notepad")]);
        for text in ["do that again", "again", "One more time!", "repeat that"] {
            let Some(Meaning::Again(last)) = working.understand(text) else {
                panic!("{text}");
            };
            assert_eq!(last.commands, [open("Notepad")]);
        }
        assert_eq!(working.understand("scroll down again"), None);
        assert_eq!(Working::default().understand("again"), None);
    }

    #[test]
    fn it_is_what_was_closed_or_made() {
        let working = after_doing("close Spotify", vec![Command::CloseApp("Spotify".into())]);
        for text in ["open it", "open it again", "Open it again."] {
            assert_eq!(
                working.understand(text),
                Some(Meaning::Open(open("Spotify"))),
                "{text}"
            );
        }
        let made = Command::CreateFolder {
            name: "Trip".into(),
            place: Folder::Desktop,
        };
        let working = after_doing("create a folder named Trip", vec![made]);
        let want = Command::OpenFile {
            name: "Trip".into(),
            place: Some(Folder::Desktop),
        };
        assert_eq!(working.understand("open it"), Some(Meaning::Open(want)));
    }

    #[test]
    fn an_app_that_is_open_is_not_what_it_means() {
        let working = after_doing("open Chrome", vec![open("Chrome")]);
        // Something on the page is meant.
        assert_eq!(working.understand("open it"), None);
        assert_eq!(
            working.understand("open it again"),
            Some(Meaning::Open(open("Chrome")))
        );
        assert_eq!(working.understand("open this"), None);
    }

    #[test]
    fn a_search_can_be_about_the_last_topic() {
        let working = after_doing("who is Ada Lovelace?", Vec::new());
        for (text, want) in [
            (
                "search for her on YouTube",
                "search for Ada Lovelace on YouTube",
            ),
            ("google it", "search for Ada Lovelace"),
            ("look it up", "search for Ada Lovelace"),
            ("look that up online", "search for Ada Lovelace online"),
        ] {
            assert_eq!(
                working.understand(text),
                Some(Meaning::Text(want.into())),
                "{text}"
            );
        }
        assert_eq!(working.understand("search for itineraries"), None);
        assert_eq!(working.understand("look at this"), None);
        assert_eq!(working.understand("search for that red car"), None);
    }

    #[test]
    fn there_is_the_folder_that_was_opened() {
        let working = after_doing(
            "open downloads",
            vec![Command::OpenFolder(Folder::Downloads)],
        );
        assert_eq!(
            working.understand("create a folder named Test there"),
            Some(Meaning::Text(
                "create a folder named Test in Downloads".into()
            ))
        );
        assert_eq!(working.understand("create a folder named Test"), None);
    }

    #[test]
    fn continue_needs_something_that_stopped() {
        let mut working = after_doing("open Notepad", vec![open("Notepad")]);
        assert_eq!(working.understand("continue"), None);
        let left = Left {
            said: "open Notepad and Chrome".into(),
            commands: vec![open("Chrome")],
            done: vec!["Notepad is open.".into()],
            private: false,
        };
        working.left = Some(left.clone());
        assert_eq!(working.understand("continue"), Some(Meaning::GoOn(left)));
        assert_eq!(working.understand("continue playing"), None);
    }

    #[test]
    fn what_is_old_is_forgotten() {
        let mut working = after_doing("open Notepad", vec![open("Notepad")]);
        working.at = Instant::now().checked_sub(KEEP + Duration::from_secs(1));
        if working.at.is_some() {
            assert_eq!(working.understand("again"), None);
            working.tidy();
            assert_eq!(working.last, None);
        }
    }

    #[test]
    fn a_task_that_stopped_waits_longer() {
        let mut working = after_doing("open Notepad", vec![open("Notepad")]);
        working.left = Some(Left {
            said: "open Chrome".into(),
            commands: vec![open("Chrome")],
            done: Vec::new(),
            private: false,
        });
        working.at = Instant::now().checked_sub(KEEP + Duration::from_secs(1));
        working.tidy();
        assert!(working.last.is_none() && working.left.is_some());
        working.at = None;
        working.tidy();
        assert!(working.left.is_none());
    }

    #[test]
    fn these_apps_were_opened_one_after_the_other() {
        let mut working = after_doing("open Notepad", vec![open("Notepad")]);
        for (said, command) in [
            ("open Paint", open("Paint")),
            ("what time is it", Command::Time),
            ("open Chrome", open("Chrome")),
            ("close Paint", Command::CloseApp("Paint".into())),
        ] {
            working.did(Last {
                said: said.into(),
                commands: vec![command],
                used: Vec::new(),
                by_voice: false,
                worked: true,
            });
        }
        assert_eq!(working.steps(), [open("Notepad"), open("Chrome")]);
        // One request with several steps is enough.
        let several = vec![open("Edge"), Command::Volume(crate::commands::Volume::Mute)];
        let working = after_doing("open Edge and mute", several.clone());
        assert_eq!(working.steps(), several);
    }
}
