//! What Hukum does with its memory during a request. It looks up what the
//! words mean for this user, answers from what it knows, and keeps what the
//! user teaches. Nothing here acts on the screen by itself: a remembered step
//! goes through the same rules and checks as a spoken one.

mod past;
mod taught;
pub(super) mod ways;

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::goal::LOOK_FIRST;
use super::{Agent, RESUME_LIMIT};
use crate::apps::{self, App};
use crate::commands::Command;
use crate::history::Summary;
use crate::intent;
use crate::log;
use crate::memory::guard;
use crate::memory::steps;
use crate::memory::store::{Item, Kind, New, Source};
use crate::memory::teach::{self, Known, Told};
use crate::memory::words::{self, Term};
use crate::memory::working::{self, Last, Left, Meaning};
use crate::memory::{self, flow_key, name_key, recall};
use crate::stop;
use crate::types::{Error, Outcome, Result, TaskState, WindowId};
use crate::window;
use taught::Lesson;

/// "Do that again" can lead to a name that has a meaning too.
const ROUNDS: usize = 4;
/// Two names of workflows that mean the same.
const SAME_NAME: f64 = 0.85;
/// For the local AI, with a question.
const MOST_FACTS: usize = 5;
/// An unfinished task is offered this long after a restart.
const PENDING: i64 = 12 * 60 * 60;

/// What the memory makes of a request.
pub(super) enum Heard {
    /// It was about the memory itself, and this is the answer.
    Over(Outcome),
    /// The same request in other words.
    Text(String),
    Commands(Vec<Command>),
    /// Steps that the user taught.
    Flow(Item),
    /// What is left of an earlier task.
    Rest(Left),
}

/// About the request that is handled now.
#[derive(Default)]
pub(super) struct Now {
    /// What counts as the request. "Do that again" is the last one.
    pub said: String,
    /// The user's own words, if a memory put others in their place. An AI
    /// service never gets what was remembered.
    pub own: Option<String>,
    /// The commands that worked.
    pub ran: Vec<Command>,
    /// The memories that helped.
    pub used: Vec<i64>,
    /// What could not be done, for "continue".
    pub rest: Option<Left>,
    /// The app whose window was closed.
    pub closed: Option<String>,
    /// It was about the memory, so there is nothing to repeat or to correct.
    aside: bool,
    lesson: Option<Lesson>,
    /// Said at the end, after the result.
    notes: Vec<String>,
    /// A step that does not work does not stop the others.
    pub patient: bool,
    /// The local AI got facts about the user, so no service goes on.
    pub private: bool,
    /// A workflow of the user does it.
    by_flow: bool,
    /// The local AI could not do it, and a service went on.
    pub handed_over: bool,
    /// What was learned from this request, until the user says it was wrong.
    made: Vec<i64>,
}

/// "open Chrome", and why it is not possible now.
struct Steps {
    commands: Vec<Command>,
    missing: Vec<String>,
}

fn failed(text: impl Into<String>) -> Error {
    Error::Failed(text.into())
}

/// "Stop" has to work always.
fn is_fixed(words: &str) -> bool {
    const HELD: &[&str] = &[
        "help", "undo", "hukum", "ok", "okay", "please", "it", "that",
    ];
    intent::is_stop(words)
        || intent::yes_or_no(words).is_some()
        || intent::chosen_number(words).is_some()
        || HELD.contains(&intent::plain(words).as_str())
}

/// "I do not want that", as an answer.
fn says_nothing(answer: &str) -> bool {
    let words = intent::plain(answer);
    let none = [
        "nothing",
        "none",
        "no apps",
        "forget it",
        "never mind",
        "not now",
        "skip",
    ];
    intent::is_stop(answer)
        || intent::yes_or_no(answer) == Some(false)
        || none.contains(&words.as_str())
}

fn is_question(text: &str) -> bool {
    const WORDS: &[&str] = &[
        "who", "who's", "what", "what's", "when", "where", "why", "how", "which", "whose", "is",
        "are", "was", "were", "do", "does", "did", "can", "could", "should", "will", "would",
    ];
    intent::after_any(text, WORDS).is_some()
}

/// The part of a request that is not a text for somebody else.
fn without_literal(text: &str) -> &str {
    const MARKS: &[&str] = &[
        "\"",
        "\u{201c}",
        " saying ",
        " that says ",
        " says ",
        " with the text ",
        " called ",
        " named ",
        "type ",
        "dictate ",
        "write down ",
    ];
    let lower = text.to_ascii_lowercase();
    let end = MARKS.iter().filter_map(|mark| lower.find(mark)).min();
    &text[..end.unwrap_or(text.len())]
}

impl Agent {
    /// Do what the user said or wrote (PRD section 7).
    pub fn handle(
        &mut self,
        text: &str,
        target: Option<WindowId>,
        brains: super::Brains,
    ) -> Result<Outcome> {
        let target = target.or_else(window::foreground);
        self.summary = Summary::default();
        self.said = None;
        self.working.tidy();
        self.now = Now {
            said: intent::clean(text).to_string(),
            ..Now::default()
        };
        let result = self.understand(text, target, brains);
        self.end(result)
    }

    /// The request is over. Keep what the next one can need, and learn from a
    /// correction that worked.
    fn end(&mut self, result: Result<Outcome>) -> Result<Outcome> {
        let heard = self.heard.take();
        let mut now = std::mem::take(&mut self.now);
        let mut notes = std::mem::take(&mut now.notes);
        if !now.aside {
            let worked = match &result {
                Ok(Outcome::Done(_) | Outcome::Answer(_) | Outcome::Unconfirmed(_)) => Some(true),
                Err(Error::Failed(_) | Error::Refused(_)) => Some(false),
                // The user chooses now, or stopped it.
                _ => None,
            };
            if let (Some(worked), false) = (worked, now.used.is_empty()) {
                self.memories.used(&now.used, worked);
            }
            self.learner.did(self.event(&now, &result));
            let again = || {
                let edited = heard.as_deref().map(|heard| self.edited(heard, &now.said));
                edited.unwrap_or_else(|| self.second_try(&now.said))
            };
            let lesson = now.lesson.clone().or_else(again);
            if let (Some(lesson), Some(true)) = (&lesson, worked) {
                notes.extend(self.learn_from(lesson));
            }
            self.offered = None;
            if matches!(result, Ok(Outcome::Done(_))) && notes.is_empty() {
                notes.extend(self.offer(&now));
            }
            self.made = now.made;
            self.last_was_answer = matches!(result, Ok(Outcome::Answer(_)));
            self.working.did(Last {
                said: now.said,
                commands: now.ran,
                used: now.used,
                by_voice: self.by_voice,
                worked: worked == Some(true),
            });
            if let Some(app) = now.closed {
                self.working.closed(app);
            }
            // A question in between does not end a task that waits.
            let asked = matches!(result, Ok(Outcome::Answer(_)));
            if now.rest.is_some() || !asked {
                self.working.left = now.rest;
                self.keep_pending();
            }
        }
        let note = notes.join(" ");
        if note.is_empty() {
            return result;
        }
        let more = |text: String| format!("{text} {note}").trim().to_string();
        result.map(|outcome| match outcome {
            Outcome::Done(text) => Outcome::Done(more(text)),
            Outcome::Unconfirmed(text) => Outcome::Unconfirmed(more(text)),
            Outcome::Answer(text) => Outcome::Answer(more(text)),
            other => other,
        })
    }

    // ----- Apps -----

    /// The Start menu.
    pub(super) fn apps(&self) -> Result<Arc<Vec<App>>> {
        #[cfg(test)]
        if let Some(stand_in) = &self.stand_in {
            return Ok(Arc::clone(&stand_in.apps));
        }
        apps::known()
    }

    /// The name of the app that this window belongs to.
    pub(super) fn app_of(&self, target: Option<WindowId>) -> Option<String> {
        let id = target.or_else(window::foreground)?;
        let list = self.apps().ok()?;
        let app = list.iter().find(|app| app.owns(id))?;
        Some(app.name.clone())
    }

    // ----- What a request means for this user -----

    /// Look at the request with everything that is remembered. `None`: the
    /// usual rules read it as it is.
    pub(super) fn look_back(&mut self, text: &str, apps: &[App]) -> Result<Option<Heard>> {
        let mut text = text.to_string();
        let mut changed = false;
        if self.by_voice
            && let Some(fixed) = self.repaired(&text, apps)
        {
            log::memory("a word was repaired");
            self.now.used.extend(fixed.used);
            self.now.said.clone_from(&fixed.text);
            (text, changed) = (fixed.text, true);
        }
        for _ in 0..ROUNDS {
            match self.look_up(&text, apps)? {
                Some(Heard::Text(new)) if new != text => (text, changed) = (new, true),
                Some(Heard::Text(_)) | None => break,
                found => return Ok(found),
            }
        }
        Ok(changed.then_some(Heard::Text(text)))
    }

    fn look_up(&mut self, text: &str, apps: &[App]) -> Result<Option<Heard>> {
        if let Some(told) = self.told(text, apps)
            && let Some(heard) = self.taught(told, text, apps)?
        {
            return Ok(Some(heard));
        }
        if let Some(heard) = self.refers(text) {
            return Ok(Some(heard));
        }
        if let Some(heard) = self.own_words(text, apps) {
            return Ok(Some(heard));
        }
        if let Some(heard) = self.ask_what_is_meant(text, apps)? {
            return Ok(Some(heard));
        }
        Ok(self.with_names(text, apps).map(Heard::Text))
    }

    /// Words that the speech model does not know.
    fn repaired(&self, text: &str, apps: &[App]) -> Option<words::Repaired> {
        let terms = self.terms();
        if terms.is_empty() {
            return None;
        }
        words::repair(text, &terms, &|name| self.memories.is_app(name, apps))
    }

    /// The user's own words: taught, corrected, and the rare names in what is
    /// remembered.
    pub(super) fn terms(&self) -> Vec<Term> {
        let learned = self
            .memories
            .active(Kind::Word)
            .into_iter()
            .map(|item| Term {
                id: item.id,
                heard: item.key,
                right: item.text,
                places: item.steps,
            });
        let mut all: Vec<Term> = learned.collect();
        for kind in [Kind::Fact, Kind::Name, Kind::Workflow] {
            for item in self.memories.active(kind) {
                for name in words::rare_names(&item.text) {
                    if !all.iter().any(|term| term.right == name) {
                        all.push(Term {
                            id: item.id,
                            heard: intent::plain(&name),
                            right: name,
                            places: Vec::new(),
                        });
                    }
                }
            }
        }
        all
    }

    fn told(&self, text: &str, apps: &[App]) -> Option<Told> {
        let app = |name: &str| self.memories.is_app(name, apps);
        let flow = |name: &str| self.flow(name).is_some();
        let fact = |about: &str| self.memories.named(Kind::Fact, about).is_some();
        let known = Known {
            app: &app,
            flow: &flow,
            fact: &fact,
        };
        teach::told(text, &known)
    }

    /// "Do that again", "continue", "open it".
    fn refers(&mut self, text: &str) -> Option<Heard> {
        let meaning = self.working.understand(text);
        let meaning = meaning.or_else(|| self.pending(text).map(Meaning::GoOn))?;
        log::memory("it is about the last request");
        Some(match meaning {
            Meaning::Again(last) => {
                self.now.said.clone_from(&last.said);
                self.now.used.clone_from(&last.used);
                if last.commands.is_empty() {
                    Heard::Text(last.said)
                } else {
                    Heard::Commands(last.commands)
                }
            }
            Meaning::GoOn(left) => {
                self.now.said.clone_from(&left.said);
                Heard::Rest(left)
            }
            Meaning::Open(command) => Heard::Commands(vec![command]),
            Meaning::Text(new) => {
                self.keep_own(text);
                Heard::Text(new)
            }
        })
    }

    fn keep_own(&mut self, text: &str) {
        self.now.own.get_or_insert_with(|| text.to_string());
    }

    /// The workflow with this name.
    fn flow(&self, name: &str) -> Option<Item> {
        self.memories.named(Kind::Workflow, &flow_key(name))
    }

    /// The user taught what exactly these words mean. They can be in any
    /// language.
    pub(super) fn own_words(&mut self, text: &str, apps: &[App]) -> Option<Heard> {
        if !self.memories.is_on() {
            return None;
        }
        let whole = intent::plain(text).replace(',', "");
        let found = [&whole, &flow_key(text)].into_iter().find_map(|key| {
            let phrase = self.memories.named(Kind::Phrase, key);
            phrase.or_else(|| self.memories.named(Kind::Workflow, key))
        });
        let found = found.or_else(|| {
            let (name, _) = teach::to_open(text)?;
            let usual = self.memories.is_app(&name, apps)
                || intent::site(&name).is_some()
                || opens_a_place(&name);
            if usual {
                return None;
            }
            self.flow(&name)
                .or_else(|| self.memories.named(Kind::Phrase, &name))
                .or_else(|| self.nearly(&name))
        });
        if let Some(item) = found {
            self.keep_own(text);
            self.now.used.push(item.id);
            log::memory("the user taught this");
            return Some(match item.kind {
                Kind::Workflow => Heard::Flow(item),
                _ => Heard::Text(item.text),
            });
        }
        let (id, meant) = self.by_pattern(&whole, apps)?;
        self.keep_own(text);
        self.now.used.push(id);
        Some(Heard::Text(meant))
    }

    /// "My dev setup" is the workflow "development setup".
    fn nearly(&self, name: &str) -> Option<Item> {
        let mut found: Vec<(f64, Item)> = self
            .memories
            .active(Kind::Workflow)
            .into_iter()
            .map(|flow| (recall::alike(name, &flow.key), flow))
            .filter(|(near, _)| *near >= SAME_NAME)
            .collect();
        found.sort_by(|(a, _), (b, _)| b.total_cmp(a));
        let same = found.len() > 1 && found[0].0 - found[1].0 < 0.05;
        (!same)
            .then(|| found.into_iter().next().map(|(_, flow)| flow))
            .flatten()
    }

    /// "{} open chey" was corrected to "open {}", so it works for every app.
    fn by_pattern(&self, words: &str, apps: &[App]) -> Option<(i64, String)> {
        self.memories.active(Kind::Phrase).iter().find_map(|item| {
            let (start, end) = item.key.split_once(HOLE)?;
            let name = words.strip_prefix(start)?.strip_suffix(end)?.trim();
            let known = self.memories.is_app(name, apps)
                || intent::site(name).is_some()
                || opens_a_place(name);
            (!name.is_empty() && known).then(|| (item.id, item.text.replace(HOLE, name)))
        })
    }

    /// "Write a mail to the boss" is a mail to Priya.
    fn with_names(&mut self, text: &str, apps: &[App]) -> Option<String> {
        if is_question(text) {
            return None;
        }
        let head = without_literal(text);
        let mut new = head.to_string();
        let mut used = Vec::new();
        for item in self.memories.active(Kind::Name) {
            // Opening an app finds it by itself, and says its full name.
            if teach::role(&item.key).is_some() || self.memories.is_app(&item.text, apps) {
                continue;
            }
            let forms = ["the ", "my ", "our ", ""].map(|article| article.to_string() + &item.key);
            let found = forms
                .iter()
                .find_map(|form| words::replaced(&new, form, &item.text));
            if let Some(found) = found {
                new = found;
                used.push(item.id);
            }
        }
        if used.is_empty() {
            return None;
        }
        self.keep_own(text);
        self.now.used.extend(used);
        Some(new + &text[head.len()..])
    }

    // ----- Asking what is meant -----

    /// "Open my development environment", and Hukum does not know it yet.
    fn ask_what_is_meant(&mut self, text: &str, apps: &[App]) -> Result<Option<Heard>> {
        if !self.memories.is_on() {
            return Ok(None);
        }
        let Some((name, own)) = teach::to_open(text) else {
            return Ok(None);
        };
        let known = self.memories.app(&name, apps).is_ok()
            || intent::site(&name).is_some()
            || opens_a_place(&name);
        if known {
            return Ok(None);
        }
        let is_role = teach::role(&name).is_some() && teach::says_app(&name);
        if !is_role && !teach::names_a_set(&name, own) {
            return Ok(None);
        }
        let question = if is_role {
            format!("Which app is your {name}?")
        } else {
            format!(
                "I do not know your {name} yet. Which apps belong to it? For example: Notepad \
                 and Chrome."
            )
        };
        let Some(answer) = self.aside(|agent| agent.ask_for_text(&question))? else {
            return Err(failed(if is_role {
                format!("I do not know your {name} yet. Tell me, such as: my {name} is Notepad.")
            } else {
                format!(
                    "I do not know your {name} yet. Tell me like this: when I say {name}, open \
                     Notepad and Chrome."
                )
            }));
        };
        if says_nothing(&answer) {
            self.now.aside = true;
            let text = "All right. Nothing was opened or saved.".to_string();
            return Ok(Some(Heard::Over(Outcome::Answer(text))));
        }
        let answer = self.answer_in_words(&answer, apps);
        if is_role {
            let app = self.app_in(&answer, apps)?;
            let key = name_key(&name);
            let new = New::told(Kind::Name, key, &app).from(Source::Answered);
            let saved = self.aside(|agent| agent.keep(new.sure(0.9)))?;
            self.now.used.push(saved.id());
            self.now
                .notes
                .push(format!("I will remember that this is your {name}."));
            return Ok(Some(Heard::Commands(vec![Command::OpenApp(app)])));
        }
        let (item, blocked) = self.aside(|agent| {
            let taught = agent.give_meaning(&name, &answer, Source::Answered, apps)?;
            let item = agent
                .item(taught.id)
                .ok_or_else(|| failed("it was not saved."))?;
            Ok((item, taught.blocked))
        })?;
        self.now.used.push(item.id);
        self.now.notes.push(format!(
            "{}Next time just say: open my {name}.",
            left_out(&blocked)
        ));
        Ok(Some(Heard::Flow(item)))
    }

    /// The answer can be a whole sentence: "my work setup is Chrome and Edge".
    fn answer_in_words(&mut self, answer: &str, apps: &[App]) -> String {
        let mut answer = intent::clean(&intent::app_names(answer)).to_string();
        if self.by_voice
            && let Some(fixed) = self.repaired(&answer, apps)
        {
            answer = fixed.text;
        }
        match self.told(&answer, apps) {
            Some(Told::Means { means, .. }) => means,
            Some(Told::Prefers { app, .. }) => app,
            _ => answer,
        }
    }

    /// The one app in an answer: "it's VS Code".
    fn app_in(&self, answer: &str, apps: &[App]) -> Result<String> {
        let first = teach::parts(answer).into_iter().next().unwrap_or_default();
        Ok(self.memories.app(&first, apps)?.name.clone())
    }

    /// `None`: nobody can answer, or the answer is empty.
    fn ask_for_text(&mut self, question: &str) -> Result<Option<String>> {
        self.set_state(TaskState::Paused)?;
        let answer = self.wait_for_answer(|p| p.ask_text(question), RESUME_LIMIT, || true)?;
        self.set_state(TaskState::Planning)?;
        Ok(answer
            .map(|answer| answer.trim().to_string())
            .filter(|answer| !answer.is_empty()))
    }

    // ----- Work with the memory itself -----

    /// Work that has nothing to do with the screen.
    fn aside<T>(&mut self, work: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        log::command("memory");
        self.summary = Summary {
            kinds: vec!["memory"],
            ..Summary::default()
        };
        self.set_state(TaskState::Idle)?;
        self.set_state(TaskState::Planning)?;
        self.started = Instant::now();
        let result = work(self);
        // A question to the user turns this on.
        stop::watch_user(false);
        self.set_state(match &result {
            Ok(_) => TaskState::Done,
            Err(Error::Stopped) => TaskState::Stopped,
            Err(_) => TaskState::Failed,
        })?;
        self.summary.result = log::word(&result);
        log::result(&result, self.started.elapsed(), Duration::ZERO);
        result
    }

    /// The answer to something about the memory.
    fn about_memory(
        &mut self,
        work: impl FnOnce(&mut Self) -> Result<String>,
    ) -> Result<Option<Heard>> {
        self.now.aside = true;
        let text = self.aside(work)?;
        Ok(Some(Heard::Over(Outcome::Answer(text))))
    }

    /// Also if it waits for the user.
    fn item(&self, id: i64) -> Option<Item> {
        self.memories.read(|store| store.get(id).cloned()).flatten()
    }

    // ----- Workflows -----

    /// Every step is read again by the rules of today.
    fn commands_of(&self, steps: &[String], apps: &[App]) -> Steps {
        let exists = |name: &str| self.memories.is_app(name, apps);
        let (mut commands, mut missing) = (Vec::new(), Vec::new());
        for step in steps {
            let list = intent::sure(step, &exists).unwrap_or_default();
            match &list[..] {
                [Command::OpenApp(name)] => match self.memories.app(name, apps) {
                    Ok(app) => commands.push(Command::OpenApp(app.name.clone())),
                    Err(_) => missing.push(name.clone()),
                },
                [command] => commands.push(command.clone()),
                _ => missing.push(step.clone()),
            }
        }
        Steps { commands, missing }
    }

    /// Do the steps that the user taught. What is open already only comes to
    /// the front, and every step is checked as usual.
    pub(super) fn run_flow(
        &mut self,
        flow: &Item,
        target: Option<WindowId>,
        apps: &[App],
    ) -> Result<Outcome> {
        let steps = self.commands_of(&flow.steps, apps);
        let name = &flow.text;
        let gone = steps::listed(&steps.missing);
        if steps.commands.is_empty() {
            return Err(failed(format!(
                "nothing of \u{201c}{name}\u{201d} is on this PC any more: {gone}."
            )));
        }
        if !steps.missing.is_empty() {
            self.now.notes.insert(
                0,
                format!(
                    "I did not find {gone}. To change that, say: remove {} from my {name}.",
                    steps.missing[0]
                ),
            );
        }
        self.now.by_flow = true;
        self.now.patient = steps.commands.iter().all(steps::is_independent);
        let result = self.run_list(&steps.commands, target, None);
        self.now.patient = false;
        result
    }

    // ----- What is known -----

    /// The answer, if the user told it once.
    pub(super) fn known_answer(&mut self, text: &str) -> Option<String> {
        if !is_question(text) {
            return None;
        }
        let item = self.memories.answer(text)?;
        self.now.used.push(item.id);
        Some(format!("{}.", teach::to_you(&item.text)))
    }

    /// What the local AI should know for this. No service ever gets it.
    pub(super) fn facts_for(&mut self, text: &str) -> Vec<String> {
        let facts = self.memories.facts(text, MOST_FACTS);
        self.now.private |= !facts.is_empty();
        for fact in &facts {
            if !self.now.used.contains(&fact.id) {
                self.now.used.push(fact.id);
            }
        }
        facts.into_iter().map(|item| item.text).collect()
    }

    // ----- A task that stopped -----

    /// Go on with it, because the user said so.
    pub(super) fn go_on(
        &mut self,
        left: Left,
        target: Option<WindowId>,
        brains: super::Brains,
    ) -> Result<Outcome> {
        if !left.commands.is_empty() {
            return self.run_list(&left.commands, target, None);
        }
        let apps = self.apps()?;
        let named = self.with_names(&left.said, &apps);
        self.now.private = left.private;
        self.before = Some(match left.done.is_empty() {
            true => LOOK_FIRST.into(),
            false => left.done.join(" "),
        });
        let text = named.unwrap_or(left.said);
        self.with_brains(&text, target, brains, false)
    }

    /// So that "continue" also works after a restart. Only commands without
    /// any text that was typed.
    pub(super) fn keep_pending(&mut self) {
        const KEY: &str = "now";
        let steps = self.working.left.as_ref().and_then(|left| {
            let steps: Option<Vec<String>> = left.commands.iter().map(steps::words).collect();
            let steps = steps.filter(|steps| !steps.is_empty())?;
            Some((guard::outline(&left.said), steps))
        });
        match steps {
            Some((said, steps)) => {
                let new = New::told(Kind::Now, KEY, said).steps(steps).lasts(PENDING);
                let _ = self.memories.save(new.from(Source::Noticed));
            }
            None => {
                if let Some(old) = self.memories.named(Kind::Now, KEY) {
                    let _ = self.memories.write(|store| store.delete(&[old.id]));
                }
            }
        }
    }

    /// The task that had stopped before Hukum was closed.
    fn pending(&self, text: &str) -> Option<Left> {
        if !working::goes_on(text) {
            return None;
        }
        let item = self.memories.named(Kind::Now, "now")?;
        let apps = self.apps().ok()?;
        let commands = self.commands_of(&item.steps, &apps).commands;
        (!commands.is_empty()).then_some(Left {
            said: item.text,
            commands,
            done: Vec::new(),
            private: false,
        })
    }
}

/// Where a name goes in a pattern.
const HOLE: &str = "{}";

fn left_out(blocked: &[String]) -> String {
    match blocked {
        [] => String::new(),
        [one] => {
            format!("{one} is left out, because Hukum never opens terminals and script tools. ")
        }
        many => format!(
            "{} are left out, because Hukum never opens terminals and script tools. ",
            steps::listed(many)
        ),
    }
}

/// A folder, or a page of Windows Settings.
fn opens_a_place(name: &str) -> bool {
    let list = intent::sure(&format!("open {name}"), &|_| false).unwrap_or_default();
    matches!(
        list[..],
        [Command::OpenFolder(_) | Command::OpenSettings(_) | Command::OpenUrl(_)]
    )
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    type Act = Box<dyn FnMut(&Command) -> Result<Outcome>>;

    /// In tests: these apps, and nothing happens on the screen.
    pub struct StandIn {
        pub apps: Arc<Vec<App>>,
        pub act: Act,
    }

    impl Agent {
        /// As `carry`, up to the point where something would happen.
        pub(crate) fn pretend(&mut self, command: &Command) -> Result<Outcome> {
            let command = match command {
                Command::OpenApp(name) => Command::OpenApp(self.find_app(name)?.name),
                Command::CloseApp(name) => Command::CloseApp(self.find_app(name)?.name),
                other => other.clone(),
            };
            let stand_in = self.stand_in.as_mut().ok_or(Error::Stopped)?;
            (stand_in.act)(&command)
        }
    }
}
