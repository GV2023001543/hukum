//! Sentences that are about the memory itself: what the user teaches,
//! corrects, asks for and deletes.

use super::*;
use crate::memory::steps::Part;
use crate::memory::store::Saved;
use crate::memory::teach::Forget;
use crate::prompt::{Question, Request};

/// A corrected word has to sound a little like the wrong one.
const MISHEARD: f64 = 0.55;

/// What a correction teaches, if the corrected request works.
#[derive(Debug, Clone)]
pub struct Lesson {
    before: Last,
    wrong: Option<String>,
    right: String,
    fixed: String,
    /// The user said that it was wrong, and not only what to do now.
    clear: bool,
}

/// What was saved just now.
pub struct Taught {
    pub id: i64,
    pub text: String,
    /// Names of apps that Hukum never opens.
    pub blocked: Vec<String>,
}

impl Taught {
    fn new(id: i64, text: String) -> Self {
        Self {
            id,
            text,
            blocked: Vec::new(),
        }
    }
}

impl Agent {
    /// `None`: it is an ordinary request after all.
    pub(super) fn taught(&mut self, told: Told, text: &str, apps: &[App]) -> Result<Option<Heard>> {
        match told {
            Told::Fact(fact) => self.about_memory(|agent| agent.keep_fact(&fact)),
            Told::Word(word) => self.about_memory(|agent| {
                agent.keep(New::told(Kind::Word, intent::plain(&word), &word))?;
                Ok(format!("I will listen for \u{201c}{word}\u{201d}."))
            }),
            Told::Means { said, means } => self.about_memory(|agent| {
                let taught = agent.give_meaning(&said, &means, Source::Told, apps)?;
                Ok(format!("{} {}", taught.text, left_out(&taught.blocked))
                    .trim()
                    .to_string())
            }),
            Told::Prefers { role, app } => {
                self.about_memory(|agent| agent.prefer(&role, &app, apps))
            }
            Told::Meant(right) => self.correct(None, &right, says_meant(text), apps),
            Told::Instead { right, wrong } => self.correct(Some(&wrong), &right, true, apps),
            Told::Change { flow, add, remove } => {
                self.change_flow(flow.as_deref(), add.as_deref(), remove.as_deref(), apps)
            }
            Told::Keep(name) => self.keep_steps(&name),
            Told::Forget(what) => self.forget(what),
            Told::Recall(about) => self.tell_memories(&about, text),
            Told::Workflows => self.about_memory(|agent| Ok(agent.tell_flows())),
            Told::Past(when) => self.tell_past(when),
            Told::Right => self.judge(true),
            Told::Wrong => self.judge(false),
        }
    }

    /// Save what the user said. Personal things need a click first, also if
    /// questions are turned off.
    pub(super) fn keep(&mut self, new: New) -> Result<Saved> {
        if let Some(why) = self.memories.why_off() {
            return Err(failed(why));
        }
        if memory::is_personal(&new) {
            let question = Question::Approve(Request {
                app: "Hukum".into(),
                window: "Memory & Learning".into(),
                action: format!("remember: {}", new.text),
                reason: "This is personal. It would stay on this PC, locked with your Windows \
                         account, and you can delete it in Settings.",
                always_asked: true,
            });
            self.set_state(TaskState::WaitingApproval)?;
            let allowed = self.ask(&question, self.approval_limit, || true)?;
            self.set_state(TaskState::Planning)?;
            if !allowed {
                return Err(Error::refused(
                    "you did not allow it, so I did not keep it.",
                ));
            }
        }
        let saved = self.memories.save(new)?;
        self.saved = vec![saved.id()];
        Ok(saved)
    }

    fn keep_fact(&mut self, fact: &str) -> Result<String> {
        let saved = self.keep(New::told(Kind::Fact, teach::about(fact), fact))?;
        let fact = teach::to_you(fact);
        Ok(match saved {
            Saved::New(_) => format!("I will remember: {fact}."),
            Saved::Changed(_, before) => {
                let before = teach::to_you(&before);
                format!("I will remember: {fact}. Before, it was: {before}.")
            }
            Saved::Same(_) => format!("I know that already: {fact}."),
        })
    }

    /// "My browser is Firefox."
    fn prefer(&mut self, role: &str, app: &str, apps: &[App]) -> Result<String> {
        let app = self.memories.app(app, apps)?.name.clone();
        let saved = self.keep(New::told(Kind::Name, name_key(role), &app).matters(0.9))?;
        Ok(match saved {
            Saved::New(_) => format!("Your {role} is {app}. I will remember that."),
            Saved::Same(_) => format!("I know that already: your {role} is {app}."),
            Saved::Changed(_, before) => {
                let old = format!("open {before}");
                let flows = self.memories.active(Kind::Workflow);
                let keeps = flows
                    .iter()
                    .find(|flow| flow.steps.iter().any(|step| steps::is_same(step, &old)));
                let hint = keeps.map_or(String::new(), |flow| {
                    let name = &flow.text;
                    format!(
                        " \u{201c}{name}\u{201d} still opens {before}. To change that, say: use \
                         {app} instead of {before} in my {name}."
                    )
                });
                format!("Your {role} is {app} now, and not {before} any more.{hint}")
            }
        })
    }

    /// "When I say study time, open OneNote and Chrome."
    pub(super) fn give_meaning(
        &mut self,
        said: &str,
        means: &str,
        source: Source,
        apps: &[App],
    ) -> Result<Taught> {
        if is_fixed(said) {
            return Err(Error::refused(format!(
                "\u{201c}{said}\u{201d} always means the same, so it cannot get another meaning."
            )));
        }
        let sure = if source == Source::Told { 1.0 } else { 0.8 };
        let is_set = teach::names_a_set(said, true);
        let save = |agent: &mut Self, kind, key: String, text: &str, steps: Vec<String>| {
            let new = New::told(kind, key.clone(), text).steps(steps).from(source);
            let saved = agent.keep(new.sure(sure).matters(0.9))?;
            agent.drop_others(kind, &key)?;
            Ok::<i64, Error>(saved.id())
        };
        // Another name for an app or a person.
        let verb = intent::after_any(means, intent::STARTS).is_some();
        let app = self.memories.app(means, apps).map(|app| app.name.clone());
        let is_name = !verb && !is_set && means.split_whitespace().count() <= 4;
        if let (Ok(text), true) = (&app, is_name) {
            let id = save(self, Kind::Name, name_key(said), text, Vec::new())?;
            return Ok(Taught::new(
                id,
                format!("\u{201c}{said}\u{201d} means {text} now."),
            ));
        }
        let parts = self.memories.read_steps(means, apps);
        let (mut all, mut blocked, mut unknown) = (Vec::new(), Vec::new(), Vec::new());
        for part in parts {
            match part {
                Part::Step(step) => all.push(step),
                Part::Blocked(name) => blocked.push(name),
                Part::Unknown(text) => unknown.push(text),
            }
        }
        if !unknown.is_empty() {
            let opens = intent::after_any(means, &["open", "start", "launch"]).is_some();
            let list = opens || is_set || !all.is_empty() && !verb;
            let small = |text: &String| text.split_whitespace().count() <= 4;
            if let Some(name) = unknown.iter().find(|text| list && small(text)) {
                let why = match self.memories.app(name, apps) {
                    Err(Error::Failed(why) | Error::Paused(why)) => why,
                    _ => format!("I do not know \u{201c}{name}\u{201d}."),
                };
                return Err(failed(format!(
                    "{why} So nothing was saved. Please say it again."
                )));
            }
            let (kind, key) = match is_name {
                true => (Kind::Name, name_key(said)),
                false => (Kind::Phrase, flow_key(said)),
            };
            let id = save(self, kind, key, means, Vec::new())?;
            return Ok(Taught::new(
                id,
                match kind {
                    Kind::Name => format!("\u{201c}{said}\u{201d} means {means} now."),
                    _ => format!("When you say \u{201c}{said}\u{201d}, I will {means}."),
                },
            ));
        }
        if all.is_empty() {
            return Err(Error::refused(format!(
                "there is nothing to remember. {}",
                left_out(&blocked).trim()
            )));
        }
        let text = format!(
            "When you say \u{201c}{said}\u{201d}, I will {}.",
            steps::in_words(&all)
        );
        let id = if all.len() == 1 && !is_set {
            let step = all.remove(0);
            save(self, Kind::Phrase, flow_key(said), &step, Vec::new())?
        } else {
            let name = intent::no_article(said);
            save(self, Kind::Workflow, flow_key(said), name, all)?
        };
        Ok(Taught { id, text, blocked })
    }

    /// What was said before with the same name would contradict it.
    fn drop_others(&mut self, kind: Kind, key: &str) -> Result<()> {
        let all = self.memories.all();
        let old: Vec<i64> = all
            .iter()
            .filter(|item| matches!(item.kind, Kind::Name | Kind::Phrase | Kind::Workflow))
            .filter(|item| item.kind != kind && item.key == key)
            .map(|item| item.id)
            .collect();
        if old.is_empty() {
            return Ok(());
        }
        self.memories.delete(&old)
    }

    // ----- Workflows -----

    /// "Use Edge instead of Chrome in my work setup."
    fn change_flow(
        &mut self,
        flow: Option<&str>,
        add: Option<&str>,
        remove: Option<&str>,
        apps: &[App],
    ) -> Result<Option<Heard>> {
        let old = remove.map(|name| self.memories.read_steps(name, apps));
        let old = match old.as_deref() {
            Some([Part::Step(step)]) => Some(step.clone()),
            // It may be gone from this PC.
            Some(_) => remove.map(|name| format!("open {}", name.trim())),
            None => None,
        };
        let at = |item: &Item| {
            let old = old.as_ref()?;
            let same = |step: &String| {
                steps::is_same(step, old)
                    || steps::opens(step)
                        .zip(steps::opens(old))
                        .is_some_and(|(a, b)| {
                            let (a, b) = (self.memories.app(a, apps), self.memories.app(b, apps));
                            matches!((a, b), (Ok(a), Ok(b)) if a.name == b.name)
                        })
            };
            item.steps.iter().position(same)
        };
        let found = match flow {
            Some(name) => self.flow(name),
            // Only if the last request used one with this app in it.
            None => {
                let used = self.working.last.as_ref().map(|last| last.used.clone());
                let items = used.unwrap_or_default().into_iter();
                items
                    .filter_map(|id| self.item(id))
                    .find(|item| item.kind == Kind::Workflow && at(item).is_some())
            }
        };
        let Some(mut item) = found else {
            return Ok(None);
        };
        let place = at(&item);
        if let (Some(name), None) = (remove, place) {
            return Err(failed(format!(
                "{name} is not in \u{201c}{}\u{201d}. It is: {}.",
                item.text,
                steps::in_words(&item.steps)
            )));
        }
        let mut blocked = Vec::new();
        let mut new = Vec::new();
        for part in add
            .map(|text| self.memories.read_steps(text, apps))
            .unwrap_or_default()
        {
            match part {
                Part::Step(step) => new.push(step),
                Part::Blocked(name) => blocked.push(name),
                Part::Unknown(name) => {
                    let why = self.memories.app(&name, apps).err();
                    return Err(why.unwrap_or_else(|| failed(format!("I do not know {name}."))));
                }
            }
        }
        if add.is_some() && new.is_empty() {
            return Err(Error::refused(left_out(&blocked).trim().to_string()));
        }
        // Without a name it is also about now: "not Chrome, Edge".
        let now: Vec<Command> = match flow {
            None => self.commands_of(&new, apps).commands,
            Some(_) => Vec::new(),
        };
        new.retain(|step| !item.steps.iter().any(|old| steps::is_same(step, old)));
        match place {
            Some(at) => drop(item.steps.splice(at..=at, new)),
            None => item.steps.extend(new),
        }
        if item.steps.is_empty() {
            return Err(failed(format!(
                "that is its last step. To delete all of it, say: forget my {}.",
                item.text
            )));
        }
        let text = format!(
            "Changed: \u{201c}{}\u{201d} means {} now.{}",
            item.text,
            steps::in_words(&item.steps),
            left_out(&blocked)
        );
        let change = New::told(Kind::Workflow, item.key, item.text)
            .steps(item.steps)
            .from(Source::Corrected);
        if now.is_empty() {
            return self.about_memory(|agent| agent.keep(change).map(|_| text));
        }
        self.aside(|agent| agent.keep(change))?;
        self.now.notes.push(text);
        Ok(Some(Heard::Commands(now)))
    }

    /// "Remember this as my work setup."
    fn keep_steps(&mut self, name: &str) -> Result<Option<Heard>> {
        // The suggestion under the last answer.
        let offered = self.offered.take().and_then(|id| self.item(id));
        if let Some(offered) = offered.filter(|_| !name.is_empty() && !is_fixed(name)) {
            return self.about_memory(|agent| {
                let (key, words) = (flow_key(name), steps::in_words(&offered.steps));
                agent.memories.delete(&[offered.id])?;
                let new = New::told(Kind::Workflow, key.clone(), name).steps(offered.steps);
                agent.keep(new)?;
                agent.drop_others(Kind::Workflow, &key)?;
                Ok(format!(
                    "When you say \u{201c}{name}\u{201d}, I will {words}."
                ))
            });
        }
        let said = self.working.last.as_ref().map(|last| last.said.clone());
        let commands = self.working.steps();
        // "I live in Pune." "Remember that."
        if commands.is_empty()
            && name.is_empty()
            && let Some(said) = said.filter(|said| is_statement(said))
        {
            return self.about_memory(|agent| agent.keep_fact(&teach::sentence(&said)));
        }
        let steps: Vec<String> = commands.iter().filter_map(steps::words).collect();
        let starts = commands.first().is_some_and(steps::is_independent);
        if steps.is_empty() || steps.len() < commands.len() || !starts {
            return Err(failed(
                "I can only remember simple steps, such as opening apps. Tell me like this: when \
                 I say work setup, open Notepad and Chrome.",
            ));
        }
        self.about_memory(|agent| {
            let name = match name.is_empty() {
                false => name.to_string(),
                true => agent
                    .ask_for_text("What should I call it? For example: work setup.")?
                    .filter(|name| !says_nothing(name))
                    .map(|name| intent::no_article(intent::clean(&name)).to_string())
                    .ok_or_else(|| failed("it has no name, so nothing was saved."))?,
            };
            if is_fixed(&name) {
                return Err(Error::refused(format!(
                    "\u{201c}{name}\u{201d} always means the same. Please choose another name."
                )));
            }
            let key = flow_key(&name);
            let words = steps::in_words(&steps);
            agent.keep(New::told(Kind::Workflow, key.clone(), &name).steps(steps))?;
            agent.drop_others(Kind::Workflow, &key)?;
            Ok(format!(
                "When you say \u{201c}{name}\u{201d}, I will {words}."
            ))
        })
    }

    // ----- Corrections -----

    /// "No, I meant Edge": the last request again, with the right word.
    fn correct(
        &mut self,
        wrong: Option<&str>,
        right: &str,
        clear: bool,
        apps: &[App],
    ) -> Result<Option<Heard>> {
        let right = right.trim_matches(intent::is_edge).to_string();
        let Some(last) = self.working.last.clone() else {
            // There is nothing to correct, so it is a request of its own.
            return Ok(Some(Heard::Text(right)));
        };
        if let Some(wrong) = wrong {
            if intent::plain(wrong) == intent::plain(&right) {
                return Err(failed(
                    "I hear the same word twice. Please type it in the bar, such as: I said \
                     Claude, not cloud.",
                ));
            }
            // A workflow opened it. Then the workflow changes.
            if let Some(heard) = self.change_flow(None, Some(&right), Some(wrong), apps)? {
                return Ok(Some(heard));
            }
        }
        let exists = |name: &str| self.memories.is_app(name, apps);
        let is_order = intent::sure(&right, &exists).is_some();
        let part = match wrong {
            Some(wrong) if words::replaced(&last.said, wrong, &right).is_some() => {
                Some(wrong.to_string())
            }
            Some(wrong) => self
                .name_for(&last, Some(wrong), apps)
                .or_else(|| words::nearest(&last.said, wrong, MISHEARD)),
            None if is_order => None,
            None => self
                .name_for(&last, None, apps)
                .filter(|_| {
                    self.memories.app(&right, apps).is_ok() || intent::site(&right).is_some()
                })
                .or_else(|| words::nearest(&last.said, &right, MISHEARD)),
        };
        let fixed = part
            .as_ref()
            .and_then(|part| words::replaced(&last.said, part, &right))
            .unwrap_or_else(|| right.clone());
        log::memory("the user corrected the last request");
        self.now.said.clone_from(&fixed);
        self.now.lesson = Some(Lesson {
            clear: clear || !last.worked,
            before: last,
            wrong: part,
            right,
            fixed: fixed.clone(),
        });
        Ok(Some(Heard::Text(fixed)))
    }

    /// The name in the last request that led to `wrong`, or its only name.
    fn name_for(&self, last: &Last, wrong: Option<&str>, apps: &[App]) -> Option<String> {
        let exists = |name: &str| self.memories.is_app(name, apps);
        let mut commands = intent::sure(&last.said, &exists).unwrap_or_default();
        commands.extend(last.commands.iter().cloned());
        let mut names: Vec<String> = commands
            .into_iter()
            .filter_map(|command| match command {
                Command::OpenApp(name) | Command::CloseApp(name) => Some(name),
                _ => None,
            })
            .filter(|name| words::replaced(&last.said, name, "x").is_some())
            .collect();
        names.dedup();
        if let Some(wrong) = wrong {
            let opened = self.memories.app(wrong, apps).ok()?;
            let same = |name: &String| {
                let app = self.memories.app(name, apps);
                app.is_ok_and(|app| app.name == opened.name)
            };
            return names.into_iter().find(same);
        }
        (names.len() == 1).then(|| names.remove(0))
    }

    /// "Open cloud" did not work, and right after that the user says "open
    /// Claude". That can be the same wish, but it is only a guess.
    pub(super) fn second_try(&self, said: &str) -> Option<Lesson> {
        let before = self
            .working
            .failed_just_now()
            .filter(|last| last.by_voice)?;
        words::difference(&before.said, said).filter(|_| self.by_voice)?;
        Some(Lesson {
            before: before.clone(),
            wrong: None,
            right: said.to_string(),
            fixed: said.to_string(),
            clear: false,
        })
    }

    /// The user changed the words in the bar that the speech model wrote. One
    /// that only sounds different can also be a new wish, so that is a guess.
    pub(super) fn edited(&self, heard: &str, said: &str) -> Option<Lesson> {
        let last = self.working.last.as_ref().filter(|last| last.by_voice)?;
        let heard = intent::clean(heard).to_string();
        let same = intent::plain(&heard) == intent::plain(said);
        let changed = words::difference(&heard, said);
        let clear = changed.as_ref().is_some_and(|(wrong, right)| {
            words::similar(&words::sound(wrong), &words::sound(right)) >= MISHEARD
        });
        // Another sentence is a new request.
        if changed.is_none() && !same {
            return None;
        }
        Some(Lesson {
            before: Last {
                said: heard,
                ..last.clone()
            },
            wrong: None,
            right: said.to_string(),
            fixed: said.to_string(),
            clear,
        })
    }

    /// The corrected request worked. What does it mean for the next time?
    pub(super) fn learn_from(&mut self, lesson: &Lesson) -> Option<String> {
        let last = &lesson.before;
        // What was remembered was not right here.
        if !last.used.is_empty() {
            self.memories.used(&last.used, false);
        }
        let same = intent::plain(&last.said) == intent::plain(&lesson.fixed);
        if same || !self.memories.learns() {
            return None;
        }
        let apps = self.apps().ok()?;
        let pair = match &lesson.wrong {
            Some(wrong) => Some((wrong.clone(), lesson.right.clone())),
            None => words::difference(&last.said, &lesson.fixed),
        };
        // "No, open Paint" after something that worked can also be a new wish.
        let sure = if lesson.clear { 0.8 } else { 0.4 };
        let (new, note) = match pair {
            Some((wrong, right)) => self.word_lesson(last, &wrong, &right, &apps)?,
            None => self.phrase_lesson(last, &lesson.fixed, &apps)?,
        };
        let sure = new.confidence.min(sure);
        let new = new.sure(sure);
        let text = new.text.clone();
        let saved = self.memories.save(new).ok()?;
        let item = self.item(saved.id())?;
        // A guess counts from the second time on.
        if !item.is_active() || item.text != text {
            return None;
        }
        self.saved = vec![item.id];
        Some(note)
    }

    /// One wrong word. `None`: nothing can be learned from it.
    fn word_lesson(
        &self,
        last: &Last,
        wrong: &str,
        right: &str,
        apps: &[App],
    ) -> Option<(New, String)> {
        let app = self
            .memories
            .app(right, apps)
            .ok()
            .map(|app| app.name.clone());
        let is_exact = apps
            .iter()
            .any(|app| intent::plain(&app.name) == intent::plain(wrong))
            || intent::site(wrong).is_some();
        let near = words::similar(&words::sound(wrong), &words::sound(right));
        let learns_word = app.is_some() || !words::is_common(right);
        if last.by_voice && near >= MISHEARD && learns_word {
            let usual = words::is_common(wrong);
            let place = words::place_of(&last.said, wrong).filter(|_| usual);
            let key = intent::plain(wrong);
            let mut places = self.memories.named(Kind::Word, &key);
            let mut places = places.take().map_or(Vec::new(), |item| item.steps);
            places.extend(place);
            places.dedup();
            let new = New::told(Kind::Word, key, right)
                .steps(places)
                .from(Source::Corrected)
                .sure(if is_exact { 0.4 } else { 0.8 });
            return Some((new, format!("Next time I will understand {right}.")));
        }
        // "Open Chrome" always opens Chrome. That was a slip of the tongue.
        let app = app.filter(|_| !is_exact)?;
        let new = New::told(Kind::Name, name_key(wrong), &app)
            .from(Source::Corrected)
            .sure(0.8);
        Some((
            new,
            format!("I will remember that \u{201c}{wrong}\u{201d} means {app}."),
        ))
    }

    /// The whole sentence was not understood.
    fn phrase_lesson(&self, last: &Last, fixed: &str, apps: &[App]) -> Option<(New, String)> {
        if is_fixed(&last.said) || last.said.split_whitespace().count() > 12 {
            return None;
        }
        let (mut key, mut text) = (flow_key(&last.said), fixed.to_string());
        let exists = |name: &str| self.memories.is_app(name, apps);
        for command in intent::sure(fixed, &exists).unwrap_or_default() {
            let (Command::OpenApp(name) | Command::CloseApp(name)) = command else {
                continue;
            };
            let holes = (
                words::replaced(&key, &name, HOLE),
                words::replaced(fixed, &name, HOLE),
            );
            // "Chrome open chey" is the same for every app.
            if let (Some(said), Some(means)) = holes
                && said.trim() != HOLE
            {
                (key, text) = (said, means);
                break;
            }
        }
        let note = format!(
            "I will remember that \u{201c}{}\u{201d} means: {fixed}.",
            last.said
        );
        let new = New::told(Kind::Phrase, key, text);
        Some((new.from(Source::Corrected), note))
    }

    // ----- Asking about memories and deleting them -----

    /// Everything that `about` can mean.
    fn matching(&self, about: &str) -> Vec<Item> {
        let bare = |text: &str| flow_key(text);
        let (key, name) = (bare(about), name_key(about));
        let kinds = [
            Kind::Fact,
            Kind::Name,
            Kind::Phrase,
            Kind::Word,
            Kind::Workflow,
        ];
        let all = self.memories.all().into_iter();
        let all: Vec<Item> = all.filter(|item| kinds.contains(&item.kind)).collect();
        let exact =
            |item: &&Item| bare(&item.key) == key || item.key == name || bare(&item.text) == key;
        let found: Vec<Item> = all.iter().filter(exact).cloned().collect();
        if !found.is_empty() {
            return found;
        }
        let near = |item: &&Item| {
            recall::alike(&item.key, about) >= SAME_NAME
                || recall::alike(&item.text, about) >= SAME_NAME
                || recall::names(&item.text, about)
        };
        all.iter().filter(near).cloned().collect()
    }

    fn forget(&mut self, what: Forget) -> Result<Option<Heard>> {
        match what {
            Forget::Talk => {
                self.forget_talk();
                self.about_memory(|_| Ok("What we talked about is forgotten.".into()))
            }
            Forget::Everything => self.about_memory(|agent| {
                let question = Question::Approve(Request {
                    app: "Hukum".into(),
                    window: "Memory & Learning".into(),
                    action: "delete everything that Hukum remembers about you".into(),
                    reason: "It may delete a lot, and that cannot be taken back.",
                    always_asked: true,
                });
                agent.set_state(TaskState::WaitingApproval)?;
                let allowed = agent.ask(&question, agent.approval_limit, || true)?;
                agent.set_state(TaskState::Planning)?;
                if !allowed {
                    return Err(Error::refused(
                        "you did not allow it, so nothing was deleted.",
                    ));
                }
                agent.memories.clear()?;
                agent.forget_talk();
                agent.saved.clear();
                Ok("Everything is forgotten.".into())
            }),
            Forget::Last => {
                let ids = std::mem::take(&mut self.saved);
                let items: Vec<Item> = ids.iter().filter_map(|&id| self.item(id)).collect();
                self.about_memory(|agent| match &items[..] {
                    [] => Ok(
                        "There is nothing new to forget. Say what, such as: forget my \
                              manager."
                            .into(),
                    ),
                    items => agent.delete_items(items),
                })
            }
            Forget::About(about) => {
                let found = self.matching(&about);
                self.about_memory(|agent| match &found[..] {
                    [] => Ok(format!("I remember nothing about {}.", to_you(&about))),
                    items if items.len() == 1 || same_key(items) => agent.delete_items(items),
                    items => {
                        let names: Vec<String> = items.iter().map(memory::shown).take(4).collect();
                        Err(failed(format!(
                            "I found {} things: {}. Say the whole name, or delete them in \
                             Settings, under Memory & Learning.",
                            items.len(),
                            names.join("; ")
                        )))
                    }
                })
            }
        }
    }

    fn delete_items(&mut self, items: &[Item]) -> Result<String> {
        let ids: Vec<i64> = items.iter().map(|item| item.id).collect();
        self.memories.delete(&ids)?;
        let names: Vec<String> = items.iter().map(memory::shown).collect();
        Ok(format!("Forgotten: {}.", names.join("; ")))
    }

    /// "What do you remember about my manager?"
    fn tell_memories(&mut self, about: &str, text: &str) -> Result<Option<Heard>> {
        if let Some(why) = self.memories.why_off() {
            return Err(failed(why));
        }
        const PLACE: &str = "You can see and change all of it in Settings, under Memory & \
                             Learning.";
        if about.is_empty() {
            let kinds = [Kind::Fact, Kind::Name, Kind::Workflow, Kind::Phrase];
            let mut all = self.memories.all();
            all.retain(|item| kinds.contains(&item.kind) && item.is_active());
            return self.about_memory(|_| {
                if all.is_empty() {
                    return Ok(
                        "I remember nothing about you yet. Tell me something, such as: \
                               remember that my manager is Priya."
                            .into(),
                    );
                }
                let some: Vec<String> = all.iter().take(5).map(memory::shown).collect();
                let count = match all.len() {
                    1 => "one thing".to_string(),
                    many => format!("{many} things"),
                };
                Ok(format!("I remember {count}. {}. {PLACE}", some.join(". ")))
            });
        }
        let mut found = self.matching(about);
        found.retain(Item::is_active);
        for fact in self.memories.facts(about, MOST_FACTS) {
            if !found.iter().any(|item| item.id == fact.id) {
                found.push(fact);
            }
        }
        // "Do you remember the movie with the ship" is a question for the AI.
        if found.is_empty() && intent::after(text, "do").is_some() {
            return Ok(None);
        }
        self.about_memory(|_| {
            if found.is_empty() {
                return Ok(format!("I remember nothing about {}.", to_you(about)));
            }
            let some: Vec<String> = found.iter().take(5).map(memory::shown).collect();
            Ok(format!("{}.", some.join(". ")))
        })
    }

    fn tell_flows(&self) -> String {
        let flows = self.memories.active(Kind::Workflow);
        if flows.is_empty() {
            return "I know no workflows yet. Teach me one, such as: when I say work setup, open \
                    Notepad and Chrome."
                .into();
        }
        let all: Vec<String> = flows.iter().map(memory::shown).collect();
        format!("{}.", all.join(". "))
    }
}

/// "No, I meant Edge", and not only "no, open Edge".
fn says_meant(text: &str) -> bool {
    let words = format!(" {} ", intent::plain(text));
    [" i meant ", " i mean ", " i said ", " i was saying "]
        .iter()
        .any(|says| words.contains(says))
}

/// "my manager" as Hukum says it.
fn to_you(about: &str) -> String {
    let text = teach::to_you(about);
    let mut letters = text.chars();
    match (letters.next(), about.chars().next()) {
        (Some(first), Some(old)) if old.is_lowercase() => {
            first.to_lowercase().collect::<String>() + letters.as_str()
        }
        _ => text,
    }
}

fn same_key(items: &[Item]) -> bool {
    items.windows(2).all(|pair| pair[0].key == pair[1].key)
}

/// "I live in Pune", "my exam is on Friday".
fn is_statement(text: &str) -> bool {
    const STARTS: &[&str] = &["my", "our", "i", "i'm", "i am", "i've", "we"];
    !is_question(text)
        && intent::after_any(text, STARTS).is_some()
        && text.split_whitespace().count() > 2
}
