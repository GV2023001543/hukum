//! From what the user said to the simplest way of doing it: built-in
//! commands, the AI on this computer, or the cloud AI. Also the newer
//! built-in commands, which work with apps, files and VS Code.

use std::time::{Duration, Instant};

use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::SystemInformation::GetLocalTime;

use super::goal::{Brains, NO_CLOUD};
use super::here::Here;
use super::learned::Heard;
use super::{Agent, OPEN_LIMIT, SETTLE_LIMIT};
use crate::apps::{self, App};
use crate::brain::{Brain, Talk};
use crate::commands::{Command, Folder, KeyCombo, KeyRule, parse_keys};
use crate::context::{self, Wish};
use crate::files;
use crate::history::{Level, Summary};
use crate::input;
use crate::intent::{self, Plan};
use crate::log;
use crate::memory::working::Left;
use crate::prompt::{Question, Status};
use crate::router;
use crate::safety::{self, Verdict};
use crate::stop;
use crate::tongue::{self, Tongue};
use crate::types::{Error, Outcome, Result, TaskState, WindowId};
use crate::verify;
use crate::window;

/// Questions that are remembered for the next one.
const MEMORY: usize = 3;
const VS_CODE: &str = "Visual Studio Code";

/// One earlier question. What one AI said never goes to another company.
pub(super) struct Turn {
    question: String,
    answer: String,
    by: String,
}

/// Asks one service. It may be called again with another one.
pub(super) type Consult<'a, T> =
    dyn FnMut(&mut dyn Brain, &mut dyn FnMut(Status)) -> Result<T> + 'a;

impl Agent {
    /// From the words to what is done. `handle` is around it.
    pub(super) fn understand(
        &mut self,
        text: &str,
        target: Option<WindowId>,
        mut brains: Brains,
    ) -> Result<Outcome> {
        let (list, memories) = (self.apps()?, self.memories.clone());
        let exists = |name: &str| memories.is_app(name, &list);
        let mut text = intent::clean(text).to_string();
        // What the user taught can be in any language.
        let mut heard = self.own_words(&text, &list);
        let taught = heard.is_some();
        if let Some(Heard::Text(new)) = &heard {
            text = intent::clean(new).to_string();
            heard = None;
        }
        if !taught && !tongue::OFFERED && Tongue::of_most(&text).is_some() {
            return Err(Error::failed(
                "Hukum understands only English for now. Please say it in English.",
            ));
        }
        if let Some(language) = Tongue::of(&text).filter(|_| tongue::OFFERED && !taught) {
            match self.in_english(&text, language, &mut brains)? {
                Some(english) => text = intent::clean(&english).to_string(),
                None => {
                    // An AI service understands the user's own words.
                    brains.local = None;
                    return if tongue::asks(&text) {
                        self.answer(&text, brains, true)
                    } else {
                        self.with_brains(&text, target, brains, false)
                    };
                }
            }
        }
        // "Ask the cloud AI why the sky is blue": the user wants it. Then
        // nothing that is remembered gets into it.
        let named =
            intent::for_cloud(&text).map(|(id, rest)| (id, intent::clean(rest).to_string()));
        let for_service = named.is_some() && !taught;
        if let Some((named, rest)) = named.filter(|_| for_service) {
            let ready = brains.cloud.as_mut().map(|brain| match named {
                Some(id) => brain.use_only(id).and_then(|()| brain.ready()),
                None => brain.ready(),
            });
            match ready {
                Some(Ok(())) => brains.local = None,
                Some(Err(error)) => return Err(error),
                None => return Err(Error::failed(NO_CLOUD)),
            }
            text = rest;
        }
        if text.is_empty() {
            return Err(Error::failed("tell me what to do, such as: open notepad."));
        }
        if heard.is_none()
            && let Some(command) = target.and_then(|id| Self::said_to_app(&text, id))
        {
            return self.run(&command, target);
        }
        if self.by_voice && !taught {
            let words = intent::app_names(&text);
            text = intent::clean(intent::without_others(&words, &exists)).to_string();
        }
        if heard.is_none() && !for_service {
            heard = self.look_back(&text, &list)?;
        }
        match heard {
            None => {}
            Some(Heard::Text(new)) => text = intent::clean(&new).to_string(),
            Some(Heard::Over(outcome)) => return Ok(outcome),
            Some(Heard::Flow(flow)) => return self.run_flow(&flow, target, &list),
            Some(Heard::Rest(left)) => return self.go_on(left, target, brains),
            Some(Heard::Commands(commands)) => {
                return match &commands[..] {
                    [one] => self.run(one, target),
                    all => self.run_list(all, target, None),
                };
            }
        }
        let text = text.as_str();
        // What the rules refuse never reaches a model.
        let exact = router::route(text);
        if let Err(Error::Refused(why)) = &exact
            && intent::sure(text, &exists).is_none()
            && intent::steps_here(text).is_none()
        {
            return Err(Error::Refused(why.clone()));
        }
        // The user told the answer once.
        if !for_service && let Some(answer) = self.known_answer(text) {
            return self.reply(text, |_| Ok(answer));
        }
        // "Where is the Save button?" The user wants to see it, not a click.
        if let Some(outcome) = self.guide(text, target, &mut brains)? {
            return Ok(outcome);
        }
        if brains.any_ready()
            && let Some((first, _)) = context::search_first(text, &exists)
            && let Here::Finished(outcome) = self.do_wish(&first, text, target)?
        {
            let (Outcome::Done(done) | Outcome::Unconfirmed(done)) = outcome else {
                return Ok(outcome);
            };
            // The rest is on the screen now.
            self.before = Some(done);
            let here = window::foreground().filter(|&id| !window::is_ours(id));
            return self.with_brains(text, here.or(target), brains, false);
        }
        // Something for the page or the app that is open now?
        if let Some(wish) = context::wish(text, &exists) {
            match self.do_wish(&wish, text, target)? {
                Here::Finished(outcome) => return Ok(outcome),
                Here::Look(id) if brains.any_ready() => {
                    return self.with_brains(text, Some(id), brains, false);
                }
                // Without a model that can look, say what is missing here.
                Here::Look(_) if matches!(wish, Wish::Play(_) | Wish::Another | Wish::Pick(_)) => {
                    return Err(Error::failed(
                        "I see no videos for that here. Please try other words.",
                    ));
                }
                // Not on YouTube, but the page in front may have a button for it.
                Here::Usual
                    if matches!(wish, Wish::Resume | Wish::Pause)
                        && brains.any_ready()
                        && target.is_some_and(Self::is_browser) =>
                {
                    return self.with_brains(text, target, brains, true);
                }
                Here::Look(_) | Here::Usual => {}
            }
        }
        let mut helped = false;
        let plan = intent::plan(text, &exists, &mut |part| {
            let sorted = brains.local.as_deref_mut()?.sort(part).ok();
            helped |= sorted.is_some();
            sorted
        });
        stop::check_esc()?;
        let plan = match plan {
            // Not an answer in the bar: the user opened an app for writing.
            Plan::Explain | Plan::Chat
                if router::asks_to_write(text) && self.can_write_in(target) =>
            {
                Plan::Task
            }
            plan => plan,
        };
        match plan {
            Plan::Commands { list, sure: true } if list.len() == 1 => {
                self.name_unknown = false;
                let result = self.run(&list[0], target);
                // Not installed, but its website does the same.
                if self.name_unknown
                    && let Command::OpenApp(name) = &list[0]
                    && let Some((site, url)) = intent::site(name)
                {
                    let done = self.run(&Command::OpenUrl(url.into()), target)?;
                    return Ok(match done {
                        Outcome::Done(text) if text.contains("already open") => Outcome::Done(text),
                        Outcome::Done(_) => Outcome::Done(format!(
                            "{site} is not in the Start menu, so I opened its website."
                        )),
                        other => other,
                    });
                }
                // Nothing has this name, so nothing was done. A model may
                // still know what the user means.
                if !self.name_unknown || !brains.any_ready() {
                    return result;
                }
                self.with_brains(text, target, brains, true)
            }
            Plan::Commands { list, sure } => {
                self.name_unknown = false;
                let orders = (!sure).then(|| text.to_string());
                let result = self.run_list(&list, target, orders);
                // Nothing was done yet, because the first name is not there. A
                // model can look for it.
                let nothing = self.budget.actions() == 0;
                if !(self.name_unknown && nothing && result.is_err() && brains.any_ready()) {
                    return result;
                }
                self.unknown = None;
                self.with_brains(text, target, brains, false)
            }
            Plan::Look(scope) => self.see(text, scope, target, brains),
            // One word that nothing understands.
            _ if !helped && !text.contains(char::is_whitespace) => Err(exact
                .err()
                .unwrap_or_else(|| Error::failed("I did not understand that."))),
            // "Press alpha and then beta" is more than one step.
            Plan::OnScreen => {
                let one = intent::steps_here(text).is_none();
                self.with_brains(text, target, brains, one)
            }
            Plan::Task => self.with_brains(text, target, brains, false),
            Plan::Chat => self.answer(text, brains, false),
            Plan::Explain => self.answer(text, brains, true),
        }
    }

    /// Sentences that are clear only because this app is open.
    fn said_to_app(text: &str, id: WindowId) -> Option<Command> {
        let app = window::describe(id).ok()?;
        if safety::is_calculator(&app) {
            return intent::calculator_keys(text).map(Command::Type);
        }
        super::is_settings(&app)
            .then(|| intent::settings_page(text).map(Command::OpenSettings))
            .flatten()
    }

    /// A request in another language, in English. Fixed rules know the usual
    /// ones, and the local AI translates the others. `None`: only an AI
    /// service can understand it now.
    fn in_english(
        &mut self,
        text: &str,
        language: Tongue,
        brains: &mut Brains,
    ) -> Result<Option<String>> {
        let list = self.apps()?;
        let names: Vec<&str> = list.iter().map(|app| app.name.as_str()).collect();
        if let Some(english) = tongue::english(text, &names) {
            return Ok(Some(english));
        }
        let translated = match brains.local.as_deref_mut() {
            Some(brain) => brain.translate(tongue::without_name(text).unwrap_or(text)),
            None => Err(Error::failed("The local AI is not ready.")),
        };
        let why = match translated {
            Ok(english) if tongue::says_not(text) && !intent::says_not(&english) => {
                log::command("unsure translation");
                return Err(Error::failed(
                    "I am not sure what you want, so nothing was done. Please say it in other \
                     words, or in English.",
                ));
            }
            Ok(english) => {
                self.prompt.tell(&Status::Meant(english.clone()));
                self.said = Some(text.to_string());
                return Ok(Some(english));
            }
            Err(Error::Failed(why)) => why,
            Err(error) => return Err(error),
        };
        if brains.cloud.as_ref().is_some_and(|b| b.ready().is_ok()) {
            return Ok(None);
        }
        Err(Error::failed(format!(
            "I know only the usual commands in {} without the local AI. {why}",
            language.name()
        )))
    }

    /// Several built-in commands, one after the other. It stops at the first
    /// one that does not work. `orders` are the user's words if a model chose
    /// the commands.
    pub fn run_list(
        &mut self,
        commands: &[Command],
        target: Option<WindowId>,
        orders: Option<String>,
    ) -> Result<Outcome> {
        let kinds = commands.iter().map(Command::kind).collect();
        for command in commands {
            log::command(command.kind());
        }
        let level = if orders.is_some() {
            Level::Local
        } else {
            Level::BuiltIn
        };
        self.summary = Summary {
            level,
            kinds,
            ..Summary::default()
        };
        self.orders = orders;
        let result = self.task(|agent| agent.each(commands, target));
        self.orders = None;
        if let Ok(outcome) = &result {
            self.summary.result = log::outcome(outcome);
        }
        result
    }

    fn each(&mut self, commands: &[Command], target: Option<WindowId>) -> Result<Outcome> {
        let mut target = target;
        let mut done: Vec<String> = Vec::new();
        let mut unsure = false;
        // For "continue".
        let mut missed: Vec<Command> = Vec::new();
        self.now.rest = None;
        for (at, command) in commands.iter().enumerate() {
            if at > 0 {
                self.plan_again()?;
                if let (Command::OpenApp(_), Command::Type(_)) = (&commands[at - 1], command) {
                    self.make_room(target)?;
                }
            }
            if commands.len() > 1 {
                self.prompt.tell(&Status::Step(spoken(command)));
            }
            let outcome = match self.dispatch(command, target) {
                Ok(outcome) => outcome,
                // The apps of a workflow do not need each other.
                Err(Error::Failed(why) | Error::Refused(why))
                    if self.now.patient && commands.len() > 1 =>
                {
                    done.push(format!("I could not {}: {why}", spoken(command)));
                    missed.push(command.clone());
                    unsure = true;
                    continue;
                }
                Err(error) => {
                    if commands.len() > 1 {
                        self.keep_rest(&commands[at..], &done);
                    }
                    if done.is_empty() {
                        return Err(error);
                    }
                    // Say what is already done, so that nobody does it again.
                    let so_far = format!("{} Then it stopped: ", done.join(" "));
                    return Err(match error {
                        Error::Failed(why) => Error::Failed(so_far + &why),
                        Error::Refused(why) => Error::Refused(so_far + &why),
                        Error::Paused(why) => Error::Paused(so_far + &why),
                        other => other,
                    });
                }
            };
            match outcome {
                Outcome::Done(text) | Outcome::Answer(text) if commands.len() > 1 => {
                    done.push(text);
                }
                Outcome::Unconfirmed(text) if commands.len() > 1 => {
                    unsure = true;
                    done.push(text);
                }
                // Choices need the user now.
                other => return Ok(other),
            }
            if matches!(
                command,
                Command::OpenApp(_)
                    | Command::OpenFolder(_)
                    | Command::OpenSettings(_)
                    | Command::OpenUrl(_)
                    | Command::OpenFile { .. }
                    | Command::Search(_)
            ) {
                target = window::foreground().filter(|&id| !window::is_ours(id));
            }
        }
        let text = done.join(" ");
        if !missed.is_empty() {
            self.keep_rest(&missed, &[]);
            if missed.len() == commands.len() {
                return Err(Error::Failed(text));
            }
        }
        Ok(if unsure {
            Outcome::Unconfirmed(text)
        } else {
            Outcome::Done(text)
        })
    }

    fn keep_rest(&mut self, commands: &[Command], done: &[String]) {
        self.now.rest = Some(Left {
            said: self.now.said.clone(),
            commands: commands.to_vec(),
            done: done.to_vec(),
            private: false,
        });
    }

    /// After opening an app to type in it: wait for its text box, and do not
    /// write into an old note that Notepad brought back.
    pub(super) fn make_room(&mut self, target: Option<WindowId>) -> Result<()> {
        let target = self.target(target)?;
        let id = target.id;
        let screen = &mut self.screen;
        let ready = stop::wait_for(Duration::from_secs(5), || {
            Ok(screen.focus(id)?.filter(|focus| focus.is_text()))
        })?;
        let has_text = self
            .screen
            .focused_text(id)?
            .is_some_and(|text| !text.is_empty());
        if ready.is_some() && has_text && target.exe == "notepad.exe" {
            let _ = self.press(&target, &parse_keys("ctrl+n")?)?;
            self.plan_again()?;
        }
        Ok(())
    }

    // ----- Questions -----

    fn answer(&mut self, text: &str, brains: Brains, long: bool) -> Result<Outcome> {
        self.reply(text, |agent| agent.ask_brains(text, brains, long))
    }

    /// Answer a question in words. `work` finds the answer.
    pub(super) fn reply(
        &mut self,
        text: &str,
        work: impl FnOnce(&mut Self) -> Result<String>,
    ) -> Result<Outcome> {
        log::command("question");
        self.summary = Summary {
            kinds: vec!["question"],
            ..Summary::default()
        };
        self.set_state(TaskState::Idle)?;
        self.set_state(TaskState::Planning)?;
        self.started = Instant::now();
        let result = work(self);
        self.set_state(match &result {
            Ok(_) => TaskState::Done,
            Err(Error::Stopped) => TaskState::Stopped,
            Err(_) => TaskState::Failed,
        })?;
        log::result(&result, self.started.elapsed(), Duration::ZERO);
        self.summary.result = log::word(&result);
        let answer = result?;
        self.summary.result = "answered";
        self.talk.push(Turn {
            question: text.to_string(),
            answer: answer.clone(),
            by: self.summary.by.clone().unwrap_or_default().name,
        });
        if self.talk.len() > MEMORY {
            self.talk.remove(0);
        }
        Ok(Outcome::Answer(answer))
    }

    /// Questions stay on this computer. The cloud AI only helps if the local
    /// one does not know or does not work, or if the user wants it first.
    fn ask_brains(&mut self, text: &str, brains: Brains, long: bool) -> Result<String> {
        let mut cloud = brains.cloud.filter(|brain| brain.ready().is_ok());
        let mut local = brains.local;
        // A service only learns what the user said now, and not what was
        // remembered for it.
        let said = self.said.clone().or_else(|| self.now.own.clone());
        let facts = match &local {
            Some(brain) if brain.ready().is_ok() && !brain.who().cloud => self.facts_for(text),
            _ => Vec::new(),
        };
        let mut problem = None;
        // Only the AI on this computer knows these facts.
        for level in order(brains.cloud_first && facts.is_empty()) {
            let brain = match level {
                Level::Cloud => cloud.as_deref_mut(),
                _ => local.as_deref_mut(),
            };
            let Some(brain) = brain else { continue };
            let of_cloud = level == Level::Cloud;
            let before: Vec<(String, String, String)> = self
                .talk
                .iter()
                .map(|turn| (turn.by.clone(), turn.question.clone(), turn.answer.clone()))
                .collect();
            let answer = self.consult(brain, &mut |brain, tell| {
                // Another service only learns what it was asked itself.
                let name = brain.who().name;
                let known = before.iter().filter(|(by, ..)| !of_cloud || *by == name);
                // A service answers in the language of the user.
                let own = said.as_ref().filter(|_| of_cloud);
                let talk = Talk {
                    question: own.map_or(text, String::as_str).to_string(),
                    before: known.map(|(_, q, a)| (q.clone(), a.clone())).collect(),
                    long,
                    known: if of_cloud { Vec::new() } else { facts.clone() },
                };
                brain.answer(&talk, tell)
            });
            match answer {
                // The better model may know more.
                Ok(answer)
                    if !of_cloud
                        && !brains.cloud_first
                        && cloud.is_some()
                        && is_unsure(&answer) =>
                {
                    problem = Some(Ok(answer));
                }
                Ok(answer) => return Ok(answer),
                Err(error @ (Error::Stopped | Error::TakenOver)) => return Err(error),
                Err(error) => {
                    problem.get_or_insert(Err(error));
                }
            }
        }
        problem.unwrap_or_else(|| Err(Error::failed(NO_CLOUD)))
    }

    /// Ask a model. If its service does not work, another one goes on: the one
    /// that the user chose for that, or one that the user allows now.
    pub(super) fn consult<T>(&mut self, brain: &mut dyn Brain, job: &mut Consult<T>) -> Result<T> {
        self.unanswered = true;
        loop {
            let prompt = &mut self.prompt;
            let error = match job(brain, &mut |status| prompt.tell(&status)) {
                Ok(answer) => {
                    let who = brain.who();
                    self.summary.level = if who.cloud {
                        Level::Cloud
                    } else {
                        Level::Local
                    };
                    self.summary.by = Some(who);
                    self.unanswered = false;
                    return Ok(answer);
                }
                Err(Error::Failed(why)) => why,
                Err(error) => return Err(error),
            };
            let Some((next, allowed)) = brain.other() else {
                return Err(Error::Failed(error));
            };
            if !allowed {
                let why = error.clone();
                let question = Question::Switch { why, next };
                self.switched = true;
                match self.ask(&question, self.approval_limit, || true) {
                    Ok(true) => {}
                    Ok(false) | Err(Error::Refused(_)) => return Err(Error::Failed(error)),
                    Err(stopped) => return Err(stopped),
                }
            }
            log::network("another service goes on");
            brain.switch();
        }
    }

    /// Forget earlier questions, for example when Private Mode changes.
    pub fn forget_talk(&mut self) {
        self.talk.clear();
        self.watched = Default::default();
        self.recent = None;
        self.working.forget();
        self.saved.clear();
        self.made.clear();
        self.offered = None;
        self.keep_pending();
    }

    /// "Write that down": the last question and its answer. Only for the AI on
    /// this computer.
    pub(super) fn meant_before(&self, text: &str) -> Vec<(String, String)> {
        const IT: &[&str] = &["it", "that", "this", "them", "answer"];
        let means = |word: &str| IT.contains(&intent::plain(word).as_str());
        let last = self.talk.last().filter(|_| text.split(' ').any(means));
        let last = last.map(|turn| (turn.question.clone(), turn.answer.clone()));
        last.into_iter().collect()
    }

    // ----- Apps and windows -----

    pub(super) fn find_app(&mut self, name: &str) -> Result<App> {
        let list = self.apps()?;
        let found = self.memories.app(name, &list).cloned();
        if let (Ok(app), Some(own)) = (&found, self.memories.meaning(name))
            && apps::choose(&own.text, &list).is_ok_and(|own| own.name == app.name)
        {
            self.now.used.push(own.id);
        }
        found.inspect_err(|error| {
            // A model may know which app the user means.
            self.name_unknown = matches!(error, Error::Failed(_));
        })
    }

    pub(super) fn close_app(&mut self, name: &str) -> Result<Outcome> {
        let app = self.find_app(name)?;
        let open = window::main_window(|id| app.owns(id) && !window::is_ours(id));
        let Some(id) = open else {
            return Ok(Outcome::Done(format!("{} is not open.", app.name)));
        };
        safety::check_window(&window::describe(id)?)?;
        window::activate(id)?;
        let target = self.target(Some(id))?;
        self.change_window(&target, crate::commands::WindowChange::Close)
    }

    // ----- Files -----

    pub(super) fn create_folder(&mut self, name: &str, place: Folder) -> Result<Outcome> {
        let path = files::check_new_folder(name, place)?;
        // The user named it, or its translation. Nothing can be overwritten.
        let cleared = Verdict::MEDIUM
            .clear(self.said.is_some() || self.was_ordered(name))
            .ok_or_else(super::expired)?;
        self.begin_action(cleared)?;
        files::create_folder(&path)?;
        self.mark_sent()?;
        let place = format!("{place:?}");
        Ok(if path.is_dir() {
            Outcome::Done(format!("The folder \"{name}\" is in {place} now."))
        } else {
            Outcome::Unconfirmed(format!("I asked Windows to make \"{name}\" in {place}."))
        })
    }

    pub(super) fn open_file(&mut self, name: &str, place: Option<Folder>) -> Result<Outcome> {
        let path = files::find(name, place)?;
        self.begin_low_risk()?;
        apps::launch_document(&path)?;
        self.mark_sent()?;
        let part = |part: Option<&std::ffi::OsStr>| {
            part.map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let (file, stem) = (part(path.file_name()), part(path.file_stem()));
        let stem = stem.to_lowercase();
        let found = stop::wait_for(OPEN_LIMIT, || {
            Ok(window::foreground().filter(|&id| window::title(id).to_lowercase().contains(&stem)))
        })?;
        Ok(match found {
            Some(_) => Outcome::Done(format!("{file} is open.")),
            None => Outcome::Unconfirmed(format!(
                "I asked Windows to open {file}, but I cannot see it yet."
            )),
        })
    }

    // ----- VS Code -----

    /// "Run Without Debugging" for the open project. VS Code itself asks
    /// first if the folder is not trusted. No terminal gets a command.
    pub(super) fn run_project(&mut self, target: Option<WindowId>) -> Result<Outcome> {
        let is_code = |id: WindowId| {
            window::describe(id).is_ok_and(|w| w.exe == "code.exe" && !w.title.is_empty())
        };
        let id = target
            .filter(|&id| is_code(id))
            .or_else(|| window::list().into_iter().find(|&id| is_code(id)))
            .ok_or_else(|| {
                Error::failed("VS Code is not open. Say: open VS Code and run my project.")
            })?;
        window::activate(id)?;
        // It may still be starting.
        let open = stop::wait_for(Duration::from_secs(12), || {
            Ok(project_of(&window::title(id)))
        })?;
        let Some(project) = open else {
            return Err(Error::failed(
                "no project is open in VS Code. Open your project folder there first.",
            ));
        };
        stop::sleep(Duration::from_millis(400))?;
        let target = self.target(Some(id))?;
        let keys = KeyCombo {
            label: "Ctrl+F5".into(),
            keys: vec![0x11, 0x74],
            rule: KeyRule::Anywhere,
        };
        let action = format!("run the project \"{project}\" in VS Code");
        // Clearly part of the command: "run my project". If a model chose
        // this, the user is asked.
        let named = self.was_ordered("run") || self.was_ordered("start");
        let cleared = if named {
            Verdict::MEDIUM.clear(true).ok_or_else(super::expired)?
        } else {
            self.permission(&target, Verdict::MEDIUM, action, false)?.0
        };
        let before = self.screen.read(id)?;
        self.confirm_target(&target)?;
        self.begin_action(cleared)?;
        input::press(&keys.keys)?;
        self.mark_sent()?;
        let screen = &mut self.screen;
        let changed = stop::wait_for(SETTLE_LIMIT * 2, || {
            if window::foreground() != Some(id) {
                return Ok(Some(()));
            }
            Ok(verify::screen_changed(&before, &screen.read(id)?).then_some(()))
        })?;
        let asks = self.screen.focus(id)?.is_some_and(|focus| {
            focus.control.kind == "Edit" && focus.control.class_name.contains("input")
        });
        Ok(match changed {
            Some(()) if asks => Outcome::Unconfirmed(format!(
                "VS Code asks how to run \"{project}\". Choose it there once."
            )),
            Some(()) => Outcome::Done(format!("\"{project}\" is running in VS Code.")),
            None => Outcome::Unconfirmed(format!(
                "I told VS Code to run \"{project}\", but I saw no change. Please check."
            )),
        })
    }

    // ----- Small facts about now -----

    pub(super) fn tell(&mut self, command: &Command) -> Result<Outcome> {
        let now = unsafe { GetLocalTime() };
        Ok(Outcome::Answer(match command {
            Command::Time => clock(now.wHour, now.wMinute),
            Command::Date => calendar(now.wDayOfWeek, now.wDay, now.wMonth, now.wYear),
            Command::Battery => {
                let mut power = SYSTEM_POWER_STATUS::default();
                let known = unsafe { GetSystemPowerStatus(&mut power) }.is_ok();
                match power.BatteryLifePercent {
                    percent @ 0..=100 if known => {
                        let charging = if power.ACLineStatus == 1 {
                            " The charger is connected."
                        } else {
                            ""
                        };
                        format!("The battery is at {percent} percent.{charging}")
                    }
                    _ => "This computer has no battery.".into(),
                }
            }
            Command::Answer(text) => text.clone(),
            _ => return Err(super::expired()),
        }))
    }
}

fn clock(hour: u16, minute: u16) -> String {
    let half = if hour < 12 { "AM" } else { "PM" };
    let shown = match hour % 12 {
        0 => 12,
        other => other,
    };
    format!("It is {shown}:{minute:02} {half}.")
}

fn calendar(weekday: u16, day: u16, month: u16, year: u16) -> String {
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let weekday = DAYS.get(usize::from(weekday)).unwrap_or(&"");
    let month = MONTHS
        .get(usize::from(month).wrapping_sub(1))
        .unwrap_or(&"");
    format!("Today is {weekday}, {day} {month} {year}.")
}

/// Who is asked first.
pub(super) fn order(cloud_first: bool) -> [Level; 2] {
    if cloud_first {
        [Level::Cloud, Level::Local]
    } else {
        [Level::Local, Level::Cloud]
    }
}

pub(super) fn is_unsure(answer: &str) -> bool {
    let answer = answer.to_lowercase();
    ["not sure", "don't know", "do not know", "cannot answer"]
        .iter()
        .any(|part| answer.contains(part))
}

/// "main.py - shop - Visual Studio Code" is the project "shop".
fn project_of(title: &str) -> Option<String> {
    let rest = title.split(VS_CODE).next()?.trim_end_matches([' ', '-']);
    let project = rest.rsplit(" - ").next()?.trim();
    let project = project.trim_start_matches(['\u{25cf}', ' ']);
    let none = ["", "Welcome", "Get Started", "Settings"].contains(&project)
        || !title.contains(VS_CODE)
        || project.starts_with("Untitled");
    (!none).then(|| project.to_string())
}

/// For the progress line.
fn spoken(command: &Command) -> String {
    match command {
        Command::OpenApp(name) => format!("open {name}"),
        Command::CloseApp(name) => format!("close {name}"),
        Command::OpenFile { name, .. } => format!("open {name}"),
        Command::CreateFolder { name, .. } => format!("make the folder {name}"),
        other => other.kind().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Receiver, channel};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::brain::View;
    use crate::prompt::{Prompt, Who};

    /// Several services. The first ones do not work.
    struct Several {
        names: Vec<(&'static str, bool)>,
        broken: usize,
        now: usize,
        error: Error,
        /// What each one was told about earlier questions.
        told: Vec<(&'static str, usize)>,
    }

    impl Several {
        fn new(names: &[(&'static str, bool)], broken: usize) -> Self {
            Self {
                names: names.to_vec(),
                broken,
                now: 0,
                error: Error::failed("no answer."),
                told: Vec::new(),
            }
        }
        fn at(&self, at: usize) -> Who {
            Who {
                name: self.names[at].0.into(),
                model: "m".into(),
                cloud: true,
            }
        }
    }

    impl Brain for Several {
        fn ready(&self) -> Result<()> {
            Ok(())
        }
        fn next(&mut self, _: &View, _: &mut dyn FnMut(Status)) -> Result<String> {
            Err(Error::failed("not used here."))
        }
        fn answer(&mut self, talk: &Talk, _: &mut dyn FnMut(Status)) -> Result<String> {
            self.told.push((self.names[self.now].0, talk.before.len()));
            if self.now < self.broken {
                return Err(self.error.clone());
            }
            Ok(format!("from {}", self.names[self.now].0))
        }
        fn who(&self) -> Who {
            self.at(self.now)
        }
        fn other(&self) -> Option<(Who, bool)> {
            let next = self.now + 1;
            (next < self.names.len()).then(|| (self.at(next), self.names[next].1))
        }
        fn switch(&mut self) {
            self.now += 1;
        }
    }

    #[derive(Clone, Default)]
    struct User {
        says_yes: bool,
        asked: Arc<Mutex<Vec<String>>>,
    }

    impl Prompt for User {
        fn ask(&mut self, question: &Question) -> Receiver<bool> {
            let (tx, rx) = channel();
            if let Question::Switch { next, .. } = question {
                self.asked.lock().unwrap().push(next.name.clone());
            }
            tx.send(self.says_yes).unwrap();
            rx
        }
    }

    fn question(user: &User, brain: &mut Several, times: usize) -> Vec<Result<Outcome>> {
        let mut agent = Agent::with_prompt(Box::new(user.clone())).unwrap();
        (0..times)
            .map(|_| {
                let brains = Brains {
                    cloud: Some(brain),
                    ..Brains::default()
                };
                agent.answer("why is the sky blue", brains, false)
            })
            .collect()
    }

    #[test]
    fn another_service_goes_on_as_the_user_decided() {
        // The fallback from Settings needs no question.
        let user = User::default();
        let mut brain = Several::new(&[("A", true), ("B", true)], 1);
        let said = question(&user, &mut brain, 1);
        assert_eq!(said, [Ok(Outcome::Answer("from B".into()))]);
        assert!(user.asked.lock().unwrap().is_empty());

        // One that was not chosen needs a yes.
        let names = [("A", true), ("C", false)];
        let user = User {
            says_yes: true,
            ..User::default()
        };
        let said = question(&user, &mut Several::new(&names, 1), 1);
        assert_eq!(said, [Ok(Outcome::Answer("from C".into()))]);
        assert_eq!(*user.asked.lock().unwrap(), ["C"]);

        // No means no, and the user learns what the problem was.
        let user = User::default();
        let mut brain = Several::new(&names, 1);
        let said = question(&user, &mut brain, 1);
        assert_eq!(said, [Err(Error::failed("no answer."))]);
        assert_eq!(brain.told, [("A", 0)]);
    }

    #[test]
    fn a_wrong_translation_does_nothing() {
        struct Translator(&'static str);
        impl Brain for Translator {
            fn ready(&self) -> Result<()> {
                Ok(())
            }
            fn next(&mut self, _: &View, _: &mut dyn FnMut(Status)) -> Result<String> {
                Err(Error::failed("not used here."))
            }
            fn translate(&mut self, _: &str) -> Result<String> {
                Ok(self.0.into())
            }
        }
        let mut agent = Agent::new().unwrap();
        let mut ask = |text: &str, english| {
            let mut translator = Translator(english);
            let mut brains = Brains {
                local: Some(&mut translator),
                ..Brains::default()
            };
            agent.said = None;
            let language = Tongue::of(text).unwrap();
            let done = agent.in_english(text, language, &mut brains);
            (done, agent.said.clone(), agent.was_ordered("Login"))
        };
        // The rules know it, so nothing is translated and all of it counts.
        let (done, said, ordered) = ask("క్రోమ్ ఓపెన్ చెయ్యి", "wrong");
        assert_eq!(done.unwrap().unwrap(), "open chrome");
        assert!(said.is_none() && ordered);
        // A name counts if the user really said it.
        let (done, said, ordered) = ask("ఈ పేజీలో లాగిన్ బటన్ నొక్కు", "click the login button");
        assert_eq!(done.unwrap().unwrap(), "click the login button");
        assert!(said.is_some() && ordered);
        let (_, _, ordered) = ask("ఈ పేజీలో ఎర్ర బటన్ నొక్కు", "click the login button");
        assert!(!ordered);
        // "Do not" got lost.
        let (done, said, _) = ask("ఈ ఫైల్‌ని డిలీట్ చెయ్యకు", "delete this file");
        assert!(done.is_err() && said.is_none());
        let (done, ..) = ask("ఈ ఫైల్‌ని డిలీట్ చెయ్యకు", "don't delete this file");
        assert!(done.is_ok());
    }

    #[test]
    fn the_user_decides_who_comes_first() {
        let ask = |cloud_first, broken| {
            let (mut local, mut cloud) = (
                Several::new(&[("this PC", true)], 0),
                Several::new(&[("a service", true)], broken),
            );
            let mut agent = Agent::with_prompt(Box::new(User::default())).unwrap();
            let brains = Brains {
                local: Some(&mut local),
                cloud: Some(&mut cloud),
                cloud_first,
                ..Brains::default()
            };
            let answer = agent.answer("why is the sky blue", brains, false);
            let Ok(Outcome::Answer(text)) = answer else {
                panic!("{answer:?}")
            };
            (text, cloud.told.len())
        };
        assert_eq!(ask(false, 0), ("from this PC".into(), 0));
        assert_eq!(ask(true, 0), ("from a service".into(), 1));
        // Without an answer from there, such as without internet.
        assert_eq!(ask(true, 1), ("from this PC".into(), 1));
    }

    #[test]
    fn a_block_or_a_stop_never_leads_to_another_service() {
        for error in [Error::refused("Private Mode is on."), Error::Stopped] {
            let user = User::default();
            let mut brain = Several::new(&[("A", true), ("B", true)], 1);
            brain.error = error.clone();
            let _ = question(&user, &mut brain, 1);
            assert_eq!(brain.told, [("A", 0)], "{error}");
        }
    }

    #[test]
    fn a_company_only_gets_what_it_was_asked_itself() {
        let user = User::default();
        let mut brain = Several::new(&[("A", true), ("B", true)], 0);
        let mut agent = Agent::with_prompt(Box::new(user)).unwrap();
        for broken in [0, 0, 1, 1] {
            brain.broken = broken;
            let brains = Brains {
                cloud: Some(&mut brain),
                ..Brains::default()
            };
            agent.answer("and then", brains, false).unwrap();
        }
        // B gets the third question without A's two answers.
        assert_eq!(
            brain.told,
            [("A", 0), ("A", 1), ("A", 2), ("B", 0), ("B", 1)]
        );
    }

    #[test]
    fn time_and_date_sound_natural() {
        assert_eq!(clock(0, 5), "It is 12:05 AM.");
        assert_eq!(clock(12, 0), "It is 12:00 PM.");
        assert_eq!(clock(15, 45), "It is 3:45 PM.");
        assert_eq!(
            calendar(3, 30, 12, 2026),
            "Today is Wednesday, 30 December 2026."
        );
    }

    #[test]
    fn the_project_comes_from_the_window_title() {
        for (title, project) in [
            ("main.py - shop - Visual Studio Code", Some("shop")),
            ("\u{25cf} main.py - shop - Visual Studio Code", Some("shop")),
            ("shop - Visual Studio Code", Some("shop")),
            ("Welcome - Visual Studio Code", None),
            ("Visual Studio Code", None),
            ("\u{25cf} Untitled-1 - Visual Studio Code", None),
            ("shop - Notepad", None),
        ] {
            assert_eq!(project_of(title).as_deref(), project, "{title}");
        }
    }
}
