//! The agent loop for tasks with several steps (PRD section 13). The model
//! suggests one action. Everything it wants goes through the same checks,
//! questions and limits as a command from the user.

use std::time::{Duration, Instant};

use std::collections::HashSet;
use std::sync::atomic::Ordering::SeqCst;

use super::assist::is_unsure;
use super::learned::ways::Way;
use super::see::{Spot, changed};
use super::{Agent, RESUME_LIMIT};
use crate::apps;
use crate::brain::plan::{self, Planned};
use crate::brain::{self, Brain, Step, Talk, View};
use crate::capture::Shot;
use crate::commands::{Command, parse_keys};
use crate::history::{Level, Summary};
use crate::input;
use crate::intent::{self, Scope};
use crate::log;
use crate::memory::working::Left;
use crate::memory::{learn, steps};
use crate::ocr::{self, Line};
use crate::prompt::{Question, Request, Status};
use crate::router;
use crate::safety::{self, Verdict};
use crate::stop;
use crate::types::{
    Bounds, Control, ControlId, Error, Outcome, Result, Snapshot, TaskState, WindowId, WindowInfo,
    plain,
};
use crate::verify::{self, Seen};
use crate::window;
use serde_json::{Value, json};

const HISTORY: usize = 5;
/// After this many actions the cloud AI may take over from the local one.
const LOCAL_ACTIONS: u32 = 10;
/// Actions in a row that did not work.
const MAX_FAILURES: u32 = 3;
/// So often the local AI may try one action in another way. It knows what did
/// not work, and that is quicker than another service.
const LOCAL_TRIES: u32 = 2;
/// With fewer controls than this, the window is read in a picture too.
const FEW_CONTROLS: usize = 5;
/// For one step, if the screen changes while a model on this PC thinks.
const MOST_LOOKS_AGAIN: u32 = 2;
/// Going back to the window of the task without asking, in a row.
const MOST_RETURNS: u32 = 2;
/// A dialog that is closing stays in front for a moment, without its controls.
const CLOSING: Duration = Duration::from_millis(2000);
/// A page may need this long before Hukum says that it cannot see the result.
const LOADING: Duration = Duration::from_secs(8);
/// So many actions may come before the words are typed, such as a click in the
/// text box.
const BEFORE_TYPING: u32 = 4;
const MAX_KEYBOARD_TEXT: usize = 500;

/// For a model that goes on with a task.
pub(super) const LOOK_FIRST: &str =
    "A part of this may be done already. Look at the window before the next action.";
const TAKEN_OVER: &str = "you used the mouse or keyboard. The last action may already be done.";
pub(super) const NO_CLOUD: &str = "This needs another AI service, and none is ready. Set one up in \
    Settings under AI services, or use one simple command, such as: open notepad.";

/// The models Hukum may ask, if they are set up. The local one comes first.
/// The service that the user chose helps if that did not work, or if the user
/// asks for it. It is called `cloud`, but it can also be a program on this PC.
#[derive(Default)]
pub struct Brains<'a> {
    pub local: Option<&'a mut dyn Brain>,
    pub cloud: Option<&'a mut dyn Brain>,
    /// The user wants it the other way round: the service does the work, and
    /// the local one goes on if the service does not answer.
    pub cloud_first: bool,
    /// The local one decides every step from the screen, without a plan.
    pub by_sight: bool,
}

impl Brains<'_> {
    pub(super) fn any_ready(&self) -> bool {
        self.local.as_ref().is_some_and(|b| b.ready().is_ok())
            || self.cloud.as_ref().is_some_and(|b| b.ready().is_ok())
    }
}

struct Home {
    info: WindowInfo,
    app_id: Option<String>,
    /// What was open already. That can be other work of the user.
    others: Vec<WindowId>,
}

struct Goal {
    text: String,
    answers: Vec<String>,
    history: Vec<String>,
    /// The main window of the task. Its dialogs belong to it.
    home: Option<Home>,
    /// The last action, and whether it was seen to work.
    last: Option<(String, bool)>,
    failures: u32,
    correction: Option<String>,
    /// "done" was already questioned once.
    doubted: bool,
    /// It was already told that the last action worked.
    warned: bool,
    /// It was already told that the user did not ask for this change.
    unasked: Option<String>,
    /// Actions that were sent.
    done: u32,
    /// The names of what was clicked, typed and opened, and all shortcuts.
    did: Vec<String>,
    /// Why the last action did not work.
    trouble: Option<String>,
    /// Hukum never does that, so nobody else has to try it.
    blocked: bool,
    /// It was already told that a part of the request is not done.
    reminded: bool,
    /// The model said it is done.
    finished: bool,
    /// It said so, but something the user named is not on the screen.
    unseen: bool,
    /// Only one action is wanted.
    single: bool,
    /// The controls were not enough, so the next step gets a picture.
    look: bool,
    /// A model on this PC decides from a fresh picture for every step.
    acts: bool,
    /// What the user wants to click, if nothing here has that name.
    unknown: Option<String>,
    /// The last picture with the words in it, so that only what is different
    /// has to be read again.
    seen: Option<(Shot, Vec<Line>)>,
    /// How often the screen changed while the model thought about this step.
    again: u32,
    /// How often in a row an action came too late, because its control had
    /// moved. Nothing was done then.
    late: u32,
    /// How often in a row Hukum went back to its window by itself.
    returned: u32,
    /// The steps that worked, for the next time. `None`: they cannot be
    /// repeated, because of a text that was typed, for example.
    way: Option<Vec<Planned>>,
}

impl Goal {
    fn note(&mut self, line: String) {
        self.history.push(line);
        if self.history.len() > HISTORY {
            self.history.remove(0);
        }
    }

    /// Another model goes on. It knows what was done, but the mistakes were
    /// not its own.
    fn hand_over(&mut self) {
        self.correction = None;
        self.failures = 0;
        self.doubted = false;
        self.reminded = false;
        self.warned = false;
        // Its pictures can show more than the window.
        self.acts = false;
        self.seen = None;
    }
}

/// What the model was shown.
struct Look {
    target: Option<WindowInfo>,
    snapshot: Option<Snapshot>,
    offered: Vec<ControlId>,
    view: View,
    /// The picture, also if the model only got the words in it.
    shot: Option<Shot>,
    /// Everything that was read in it.
    lines: Vec<Line>,
    /// Which of them the model got, in the order of `view.words`.
    words: Vec<usize>,
}

impl Look {
    fn line(&self, word: usize) -> Option<&Line> {
        self.lines.get(*self.words.get(word)?)
    }
}

impl Agent {
    /// Work on a goal with one model until it is done, refused, stopped or
    /// out of limits.
    pub fn run_goal(
        &mut self,
        text: &str,
        target: Option<WindowId>,
        brain: &mut dyn Brain,
    ) -> Result<Outcome> {
        let brains = Brains {
            cloud: Some(brain),
            ..Brains::default()
        };
        self.with_brains(text, target, brains, false)
    }

    /// The same with a model on this PC that decides every step from a fresh
    /// picture of the screen.
    pub fn run_by_sight(
        &mut self,
        text: &str,
        target: Option<WindowId>,
        brain: &mut dyn Brain,
    ) -> Result<Outcome> {
        let brains = Brains {
            local: Some(brain),
            by_sight: true,
            ..Brains::default()
        };
        self.with_brains(text, target, brains, false)
    }

    pub(super) fn with_brains(
        &mut self,
        text: &str,
        target: Option<WindowId>,
        brains: Brains,
        one_step: bool,
    ) -> Result<Outcome> {
        let mut problem = None;
        let mut local = brains
            .local
            .filter(|b| b.ready().map_err(|error| problem = Some(error)).is_ok());
        let mut cloud = brains.cloud;
        let cloud_ready = match &cloud {
            Some(brain) => brain.ready(),
            None => Err(Error::failed(NO_CLOUD)),
        };
        if local.is_none()
            && let Err(error) = &cloud_ready
        {
            return Err(match problem {
                Some(Error::Failed(help)) => {
                    Error::Failed(format!("this needs AI to understand. {help}\n{NO_CLOUD}"))
                }
                _ => error.clone(),
            });
        }
        if cloud_ready.is_err() {
            cloud = None;
        }
        // What is remembered stays on this computer. If only a service can do
        // it, it gets the user's own words.
        let mut text = text;
        let own_words = self.now.own.clone();
        let hidden = own_words.is_some() || self.now.private;
        if hidden && local.is_some() {
            cloud = None;
        } else if hidden {
            text = own_words.as_deref().unwrap_or(text);
            self.unknown = None;
            self.before = self.before.take().map(|_| LOOK_FIRST.into());
        }
        log::command("goal");
        let own = self.prompt.window();
        let home = target
            .or_else(window::foreground)
            .filter(|id| Some(*id) != own)
            .and_then(usable);
        let mut goal = Goal {
            text: text.trim().to_string(),
            answers: Vec::new(),
            history: Vec::new(),
            home,
            last: None,
            failures: 0,
            correction: None,
            doubted: false,
            warned: false,
            unasked: None,
            done: 0,
            did: Vec::new(),
            trouble: None,
            blocked: false,
            reminded: false,
            finished: false,
            unseen: false,
            single: one_step,
            look: false,
            acts: false,
            unknown: self.unknown.take(),
            seen: None,
            again: 0,
            late: 0,
            returned: 0,
            way: Some(Vec::new()),
        };
        if let Some(home) = &goal.home
            && self.may_look.load(SeqCst)
        {
            self.eyes.open(home.info.id);
        }
        goal.look = goal.unknown.is_some();
        if let Some(before) = self.before.take() {
            goal.did.push(before.clone());
            goal.history.push(before);
            goal.done = 1;
            goal.way = None;
        }
        let app = goal.home.as_ref().map(|home| home.info.exe.clone());
        let may_repeat = goal.way.is_some() && goal.unknown.is_none() && !one_step;
        let known = may_repeat
            .then(|| self.known_way(&goal.text, app.as_deref()))
            .flatten();
        // It could not do this the last times, so the user does not wait for
        // it again.
        let is_hard = cloud.is_some()
            && !brains.cloud_first
            && learn::before(&self.memories, &self.now.said).is_too_hard();
        if is_hard {
            log::memory("the local AI could not do this before, so a service begins");
        }
        let cloud_first = brains.cloud_first || is_hard;
        self.orders = Some(goal.text.clone());
        self.summary = Summary::default();
        let result = self.task(|agent| {
            if let Some(way) = known.as_ref().filter(|_| goal.done == 0) {
                let brain = match (local.as_deref_mut(), cloud.as_deref_mut()) {
                    (Some(brain), _) | (None, Some(brain)) => brain,
                    (None, None) => return Err(Error::failed(NO_CLOUD)),
                };
                if let Some(outcome) = agent.by_way(&mut goal, brain, way)? {
                    return Ok(outcome);
                }
            }
            if cloud_first && let Some(brain) = cloud.as_deref_mut() {
                agent.summary.level = Level::Cloud;
                let result = agent.work_on(&mut goal, brain, None);
                let no_answer = agent.unanswered && matches!(result, Err(Error::Failed(_)));
                if !no_answer || local.is_none() {
                    return result;
                }
                log::network("no answer, local AI goes on");
                cloud = None;
                goal.hand_over();
            }
            if let Some(brain) = local.as_deref_mut() {
                agent.summary.level = Level::Local;
                goal.acts = agent.may_look.load(SeqCst) && brain.acts();
                let most = cloud.as_ref().map(|_| LOCAL_ACTIONS);
                let result = if goal.done > 0 || brains.by_sight {
                    // A plan would begin from the start.
                    agent.work_on(&mut goal, brain, most)
                } else if one_step {
                    agent.work_once(&mut goal, brain)
                } else {
                    match agent.by_plan(&mut goal, brain) {
                        Ok(Some(outcome)) => Ok(outcome),
                        // Something was different from the plan. Now the
                        // model looks at the screen for each step.
                        Ok(None) if goal.single => agent.work_once(&mut goal, brain),
                        Ok(None) => agent.work_on(&mut goal, brain, most),
                        Err(error) => Err(error),
                    }
                };
                let Some(brain) = cloud.as_deref_mut() else {
                    return result;
                };
                // Not blindly again: the goal remembers what was done, and
                // the cloud model gets a new look at the screen.
                let give_up = match &result {
                    Ok(Outcome::Unconfirmed(_)) => goal.finished && !goal.unseen,
                    Err(Error::Failed(_)) => agent.declined,
                    Err(Error::Refused(_)) => agent.declined,
                    _ => true,
                };
                // Something that was remembered is in the text on the screen.
                if give_up || agent.now.private {
                    return result;
                }
                log::network("local AI gave up, cloud AI goes on");
                agent.now.handed_over = true;
                goal.hand_over();
                goal.single = false;
                agent.summary.level = Level::Cloud;
                return agent.work_on(&mut goal, brain, None);
            }
            match cloud.as_deref_mut() {
                Some(brain) => {
                    agent.summary.level = Level::Cloud;
                    agent.work_on(&mut goal, brain, None)
                }
                None => Err(Error::failed(NO_CLOUD)),
            }
        });
        self.eyes.close();
        self.orders = None;
        let proven = match result {
            Ok(Outcome::Done(_)) => Some(true),
            Ok(Outcome::Unconfirmed(_)) => Some(false),
            _ => None,
        };
        if let (Some(proven), Some(steps)) = (proven, goal.way.take()) {
            self.keep_way(&goal.text, app.as_deref(), &steps, proven);
        }
        match &result {
            Ok(outcome) => self.summary.result = log::outcome(outcome),
            // For "continue".
            Err(_) if goal.done > 0 => {
                self.now.rest = Some(Left {
                    said: self.now.said.clone(),
                    commands: Vec::new(),
                    done: goal.history,
                    private: hidden || self.now.private,
                });
            }
            Err(_) => {}
        }
        result
    }

    /// One action, for the local model.
    fn work_once(&mut self, goal: &mut Goal, brain: &mut dyn Brain) -> Result<Outcome> {
        let first = goal.done;
        if goal.acts && intent::wants_typing(&goal.text) && self.is_in_document(goal)? {
            // Without this, Holo looks for a new document in the File menu.
            goal.note("The document was clicked. The cursor is in it, so type now.".into());
        }
        loop {
            let actions = goal.done;
            match self.one_step(goal, brain) {
                Ok(Some(outcome)) => {
                    goal.finished = true;
                    return Ok(outcome);
                }
                Ok(None) if goal.done > actions => {
                    let text = goal.history.last().cloned().unwrap_or_default();
                    let left = self.left_out(goal);
                    // The cursor is in the text box now, and the text is next.
                    // Or a menu is open, and that alone is not what was asked.
                    let typed = (goal.last.as_ref()).is_some_and(|(w, _)| w.starts_with("type "));
                    if intent::wants_typing(&goal.text)
                        && goal.acts
                        && !typed
                        && (text.contains("ready for typing") || left.is_some())
                    {
                        if goal.done < first + BEFORE_TYPING {
                            continue;
                        }
                        return Err(Error::failed("I did not find the place for the text."));
                    }
                    // A cookie box was in the way. What the user wants is
                    // behind it.
                    let clicked = goal.did.last().map(String::as_str).unwrap_or_default();
                    if goal.acts
                        && left.is_some()
                        && closes_a_box(clicked)
                        && goal.done < first + BEFORE_TYPING
                    {
                        continue;
                    }
                    if text.contains("but not opened") && !goal.text.contains("select") {
                        return Ok(Outcome::Unconfirmed(format!("{text} {NOT_OPENED}")));
                    }
                    return Ok(match &goal.last {
                        Some((_, true)) if left.is_none() => Outcome::Done(text),
                        // It may be another word for the same thing, so no
                        // other service has to try.
                        Some((_, true)) => {
                            goal.finished = true;
                            Outcome::Unconfirmed(format!(
                                "{text} I am not sure that this is what you meant."
                            ))
                        }
                        _ => Outcome::Unconfirmed(text),
                    });
                }
                // It did not work. A new look and another try, then someone
                // else's turn.
                Ok(None) if goal.failures > LOCAL_TRIES => {
                    return Err(Error::failed(
                        goal.history.last().cloned().unwrap_or_default(),
                    ));
                }
                Ok(None) => {}
                Err(Error::TakenOver) => self.pause_goal(goal, TAKEN_OVER.into())?,
                Err(Error::Paused(why)) => self.pause_goal(goal, why)?,
                Err(error) => return Err(error),
            }
        }
    }

    /// Can the text go right where the cursor is? Only in an editor, where there
    /// is one big place for text.
    fn is_in_document(&mut self, goal: &Goal) -> Result<bool> {
        let Some(home) = &goal.home else {
            return Ok(false);
        };
        let focus = self.screen.focus(home.info.id)?;
        Ok(focus.is_some_and(|focus| {
            let is_page = focus.control.framework == "Chrome";
            focus.is_text() && focus.multiline && focus.control.kind == "Document" && !is_page
        }))
    }

    /// The model plans everything at once, and Rust does it. `None`: it did
    /// not go as planned. The goal remembers what was done.
    fn by_plan(&mut self, goal: &mut Goal, brain: &mut dyn Brain) -> Result<Option<Outcome>> {
        let list = self.apps()?;
        let memories = self.memories.clone();
        if let Some(steps) = intent::steps_here(&goal.text) {
            let whole = goal.text.clone();
            let result = self.step_by_step(goal, brain, &steps);
            goal.text = whole;
            goal.single = false;
            return result;
        }
        // "Open Notepad", then "write a poem": the poem belongs there.
        // The title of any other window is not given: the small model tried to
        // open it, and 12 of 24 plans got worse.
        let front = goal.home.as_ref().map(|home| home.info.id);
        let place = self
            .just_opened(front)
            .map(|id| plain(window::app_name(&window::title(id))))
            .filter(|_| !list.iter().any(|a| router::mentions(&goal.text, &a.name)));
        let request = match place {
            Some(app) => format!("{app}: {}", goal.text),
            None => goal.text.clone(),
        };
        let planned = match brain.plan(&request) {
            Ok(planned) => planned,
            Err(Error::Failed(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut steps = plan::tidy(&goal.text, planned, &|name| memories.is_app(name, &list));
        // The model does not know what is open. It likes to start Word for a
        // form that is right there.
        let names = plan::doubtful_start(&goal.text, &steps);
        if !names.is_empty() && goal.home.is_some() {
            let look = self.look(goal)?;
            let controls = look.snapshot.iter().flat_map(|s| &s.controls);
            let here: Vec<&str> = controls
                .filter(|c| c.visible)
                .map(|c| c.name.as_str())
                .collect();
            if plan::is_here(&names, &here) {
                log::seeing("this is in the open window, so no other app is opened");
                steps = plan::without_start(steps);
            }
        }
        if steps.is_empty() {
            return Ok(None);
        }
        // If nothing has exactly that name, still only one click is wanted.
        goal.single =
            matches!(steps[..], [Planned::Click(_)]) && !router::wants_repeats(&goal.text);
        let path = |folder| {
            Some(
                apps::folder_path(folder)
                    .ok()?
                    .to_string_lossy()
                    .into_owned(),
            )
        };
        if let (Some(path), Some(orders)) = (
            plan::save_place(&goal.text, &mut steps, &path),
            &mut self.orders,
        ) {
            // The user named the file and the folder, and Rust made the path.
            *orders += &format!("\n{path}");
        }
        self.carry_plan(goal, brain, &steps)
    }

    /// The steps that worked the last time. Every name is looked up again in
    /// the window as it is now. `None`: something is different, and a model
    /// goes on.
    fn by_way(
        &mut self,
        goal: &mut Goal,
        brain: &mut dyn Brain,
        way: &Way,
    ) -> Result<Option<Outcome>> {
        let outcome = self.carry_plan(goal, brain, &way.steps)?;
        if outcome.is_none() {
            self.way_is_old(way);
            goal.single = false;
        }
        Ok(outcome)
    }

    fn carry_plan(
        &mut self,
        goal: &mut Goal,
        brain: &mut dyn Brain,
        steps: &[Planned],
    ) -> Result<Option<Outcome>> {
        let mut sure = true;
        let mut opened = false;
        for planned in steps {
            if let Planned::Look(question) = planned {
                return self.read_answer(goal, brain, question);
            }
            let writes = matches!(planned, Planned::Type(_) | Planned::Write(_));
            loop {
                match self.do_planned(goal, brain, planned, opened && writes) {
                    Ok(true) => break,
                    Ok(false) => return Ok(None),
                    Err(Error::TakenOver) => self.pause_goal(goal, TAKEN_OVER.into())?,
                    Err(Error::Paused(why)) => self.pause_goal(goal, why)?,
                    Err(Error::Failed(_)) if !self.declined => return Ok(None),
                    Err(error) => return Err(error),
                }
            }
            sure &= goal.last.as_ref().is_none_or(|(_, confirmed)| *confirmed);
            opened = matches!(planned, Planned::Open(_));
        }
        // Seen in a test: "go into System and look at the Storage page" got a
        // plan that ended with System.
        if let Some(part) = self.left_out(goal)
            && let Some(name) = intent::part_of_app(&part)
            && !self.do_planned(goal, brain, &Planned::Click(name.into()), false)?
        {
            return Ok(None);
        }
        let mut look = self.look(goal)?;
        let outcome = self.finish(goal, &mut look, "", false)?;
        goal.finished = outcome.is_some();
        Ok(outcome.map(|outcome| match outcome {
            Outcome::Unconfirmed(_) if sure && !goal.unseen => {
                Outcome::Done(goal.history.last().cloned().unwrap_or_default())
            }
            other => other,
        }))
    }

    /// Several steps in the open window, one after the other. A small model is
    /// good at one step, and not at several.
    fn step_by_step(
        &mut self,
        goal: &mut Goal,
        brain: &mut dyn Brain,
        steps: &[String],
    ) -> Result<Option<Outcome>> {
        let (mut done, mut sure) = (Vec::new(), true);
        // The user said every step, so there is nothing to learn.
        goal.way = None;
        for step in steps {
            self.plan_again()?;
            goal.text.clone_from(step);
            goal.single = true;
            (goal.failures, goal.warned, goal.last) = (0, false, None);
            (goal.look, goal.unknown) = (false, None);
            let (list, memories) = (self.apps()?, self.memories.clone());
            let exists = |name: &str| memories.is_app(name, &list);
            let here = goal.home.as_ref().map(|home| home.info.id);
            let exact = intent::sure(step, &exists).filter(|list| {
                let simple = |c: &Command| {
                    matches!(
                        c,
                        Command::Click(_)
                            | Command::Type(_)
                            | Command::Press(_)
                            | Command::Scroll(_)
                            | Command::ScrollToEnd(_)
                    )
                };
                list.len() == 1 && simple(&list[0])
            });
            let mut result = Err(Error::failed(""));
            if let Some(command) = exact {
                self.prompt.tell(&Status::Step(step.clone()));
                self.declined = false;
                result = self.dispatch(&command[0], here);
                if result.is_ok() {
                    goal.done += 1;
                    goal.did.push(step.clone());
                }
            }
            if matches!(result, Err(Error::Failed(_))) && !self.declined {
                goal.unknown = self.unknown.take();
                goal.look = goal.unknown.is_some();
                self.plan_again()?;
                result = self.work_once(goal, brain);
            }
            match result {
                Ok(Outcome::Done(text)) => done.push(text),
                Ok(Outcome::Unconfirmed(text)) => {
                    sure = false;
                    done.push(text);
                }
                Ok(other) => return Ok(Some(other)),
                Err(Error::Failed(why)) if !self.declined => {
                    goal.note(format!("{step}: did not work: {why}"));
                    return Ok(None);
                }
                Err(error) => return Err(error),
            }
        }
        goal.finished = true;
        let text = done.join(" ");
        Ok(Some(if sure {
            Outcome::Done(text)
        } else {
            Outcome::Unconfirmed(text)
        }))
    }

    /// Everything is done, and now the user wants to know something from the
    /// screen. Reading is easier for the model than choosing an action.
    fn read_answer(
        &mut self,
        goal: &mut Goal,
        brain: &mut dyn Brain,
        question: &str,
    ) -> Result<Option<Outcome>> {
        // The answer is not in the steps.
        goal.way = None;
        let window = goal.home.as_ref().map(|home| home.info.id);
        // Settings draws its values a moment after the page, so look twice.
        for _ in 0..2 {
            let Some(id) = window.filter(|_| self.may_look.load(SeqCst)) else {
                break;
            };
            self.eyes.open(id);
            self.eyes.wait_until_calm()?;
            // If the question names one box, Windows knows the answer exactly.
            let set = self.set_to(id)?;
            let mut asked = set
                .iter()
                .filter(|(name, _)| verify::is_alike(question, name));
            if let (Some((name, value)), None) = (asked.next(), asked.next()) {
                goal.finished = true;
                return Ok(Some(Outcome::Done(format!(
                    "{}: {}",
                    plain(name),
                    plain(value)
                ))));
            }
            let (mut sight, _) = self.sight(question, Scope::Window, window)?;
            if let (Some(shot), None) = (&sight.shot, &sight.page) {
                let rows = ocr::rows(&ocr::read(shot));
                if !rows.is_empty() {
                    sight.text += &format!("\n\nNext to each other:\n{}", rows.join("\n"));
                }
            }
            if !brain.who().cloud && sight.page.is_none() {
                let set: Vec<String> = set.iter().map(|(n, v)| format!("{n}: {v}")).collect();
                if !set.is_empty() {
                    sight.text += &format!("\n\nSet to:\n{}", set.join("\n"));
                }
            }
            let given = [
                sight.text.as_str(),
                sight.page.as_deref().unwrap_or_default(),
                sight.hidden.as_str(),
            ]
            .join("\n");
            match brain.see(&sight, &mut |_| {}) {
                Ok(answer)
                    if !is_unsure(&answer)
                        && !is_unseen(&answer)
                        && !has_new_number(question, &answer, &given) =>
                {
                    goal.finished = true;
                    return Ok(Some(Outcome::Done(answer)));
                }
                Ok(_) | Err(Error::Failed(_)) => {}
                Err(error) => return Err(error),
            }
        }
        goal.note(format!(
            "Only this is left: read the answer from the screen, then use done with it. The \
             question: {question}"
        ));
        Ok(None)
    }

    /// What Windows itself says about the boxes here, such as "Scale" and
    /// "125%".
    fn set_to(&mut self, id: WindowId) -> Result<Vec<(String, String)>> {
        const MOST: usize = 30;
        let snapshot = self.screen.read(id)?;
        let boxes: Vec<&Control> = snapshot
            .controls
            .iter()
            .filter(|c| c.visible && !c.is_password && !c.name.trim().is_empty())
            .filter(|c| matches!(c.kind.as_str(), "ComboBox" | "Edit" | "Slider"))
            .take(MOST)
            .collect();
        let values = self.screen.values(boxes.iter().map(|c| c.id).collect())?;
        Ok(boxes
            .iter()
            .filter_map(|c| {
                let value = values.get(&c.id)?.trim();
                let short = !value.is_empty() && value.chars().count() <= 100;
                short.then(|| (c.name.trim().to_string(), value.to_string()))
            })
            .collect())
    }

    /// One step of the plan. False: the model has to look at the screen.
    fn do_planned(
        &mut self,
        goal: &mut Goal,
        brain: &mut dyn Brain,
        planned: &Planned,
        just_opened: bool,
    ) -> Result<bool> {
        stop::check()?;
        self.budget.check_time(Instant::now())?;
        self.plan_again()?;
        if just_opened && let Some(home) = &goal.home {
            self.make_room(Some(home.info.id))?;
        }
        let mut look = self.look(goal)?;
        // "Open Personalization" in Settings is no app.
        let here = match planned {
            Planned::Open(what) if self.memories.app(what, &self.apps()?).is_err() => {
                let names: Vec<&str> = look.view.controls.iter().map(|c| c.name.as_str()).collect();
                matches!(router::match_name(what, &names), router::Match::One(_))
                    .then(|| Planned::Click(what.clone()))
            }
            _ => None,
        };
        let planned = here.as_ref().unwrap_or(planned);
        let step = match planned {
            Planned::Open(what) => json!({"action": "open", "text": what}),
            Planned::Type(text) => json!({"action": "type", "text": text}),
            Planned::Write(what) => {
                let facts = match brain.who().cloud {
                    true => Vec::new(),
                    false => self.facts_for(&goal.text),
                };
                let talk = Talk {
                    question: format!(
                        "Write this for me: {what}. The whole request was: {}. Answer with \
                         nothing but the finished text, without a title or markdown.",
                        goal.text
                    ),
                    before: self.meant_before(&goal.text),
                    long: true,
                    known: facts,
                };
                json!({"action": "type", "text": brain.answer(&talk, &mut |_| {})?})
            }
            Planned::Press(keys) => json!({"action": "press", "keys": keys}),
            Planned::Click(name) => {
                let names: Vec<&str> = look.view.controls.iter().map(|c| c.name.as_str()).collect();
                match router::match_name(name, &names) {
                    router::Match::One(at) => {
                        json!({"action": "click", "control_id": look.view.controls[at].id})
                    }
                    router::Match::None => {
                        if look.shot.is_none() {
                            self.add_picture(goal, &mut look)?;
                        }
                        let words: Vec<&str> = look.view.words.iter().map(String::as_str).collect();
                        let router::Match::One(at) = router::match_name(name, &words) else {
                            goal.look = true;
                            goal.note(format!("click \"{name}\": I cannot read that here"));
                            return Ok(false);
                        };
                        json!({"action": "click", "control_id": brain::word_id(at)})
                    }
                    router::Match::Many(found) => {
                        // Its menu is open, and only one of them is in a menu.
                        let controls = &look.view.controls;
                        let mut items = found.iter().filter(|&&at| controls[at].kind == "MenuItem");
                        if let (Some(&at), None) = (items.next(), items.next()) {
                            let click = json!({"action": "click", "control_id": controls[at].id});
                            return self.do_checked(goal, &look, &click);
                        }
                        goal.note(format!("click \"{name}\": there are several here"));
                        return Ok(false);
                    }
                }
            }
            Planned::Search(_) | Planned::SearchOn(..) => json!(null),
            // `by_plan` does this.
            Planned::Look(_) => return Ok(false),
        };
        let step = match planned {
            Planned::Search(words) => Step::Open(Command::Search(words.clone())),
            Planned::SearchOn(site, words) => Step::Open(plan::search_on(site, words)),
            _ => {
                let mut step = step;
                let types = matches!(planned, Planned::Type(_) | Planned::Write(_));
                if types && let Some(id) = self.only_text_area(&look)? {
                    step["control_id"] = json!(id);
                }
                return self.do_checked(goal, &look, &step);
            }
        };
        let before = (goal.failures, goal.late);
        self.carry_out(goal, &look, step)?;
        Ok(goal.failures == before.0 && goal.late <= before.1)
    }

    /// The cursor is in no text, such as on a tab of Notepad, but the window has
    /// one big place for text. Then the text belongs there.
    fn only_text_area(&mut self, look: &Look) -> Result<Option<String>> {
        let (Some(target), Some(snapshot)) = (&look.target, &look.snapshot) else {
            return Ok(None);
        };
        if self.screen.focus(target.id)?.is_some_and(|f| f.is_text()) {
            return Ok(None);
        }
        let pairs = look.view.controls.iter().zip(&look.offered);
        let mut areas = pairs.filter(|(seen, id)| {
            let control = snapshot.controls.get(id.index);
            seen.kind == "Document" && control.is_some_and(|c| c.framework != "Chrome")
        });
        let first = areas.next().map(|(seen, _)| seen.id.clone());
        Ok(first.filter(|_| areas.next().is_none()))
    }

    fn do_checked(&mut self, goal: &mut Goal, look: &Look, step: &Value) -> Result<bool> {
        let Ok(step) = brain::check_reply(&step.to_string(), &look.view, &look.offered) else {
            return Ok(false);
        };
        let before = (goal.failures, goal.late);
        self.carry_out(goal, look, step)?;
        Ok(goal.failures == before.0 && goal.late <= before.1)
    }

    /// Until it is done, or for `most` actions.
    fn work_on(
        &mut self,
        goal: &mut Goal,
        brain: &mut dyn Brain,
        most: Option<u32>,
    ) -> Result<Outcome> {
        loop {
            if most.is_some_and(|most| goal.done >= most) {
                return Err(Error::failed("this needs too many steps for the local AI."));
            }
            let why = match self.one_step(goal, brain) {
                Ok(Some(outcome)) => return Ok(outcome),
                Ok(None) => continue,
                Err(Error::TakenOver) => TAKEN_OVER.into(),
                Err(Error::Paused(why)) => why,
                Err(error) => return Err(error),
            };
            goal.note(format!("Paused, then the user said go on. {why}"));
            self.pause_goal(goal, why)?;
        }
    }

    fn pause_goal(&mut self, goal: &mut Goal, why: String) -> Result<()> {
        input::release_held();
        self.set_state(TaskState::Paused)?;
        let question = Question::Resume(why.clone());
        if !self.ask(&question, RESUME_LIMIT, || true)? {
            return Err(Error::Paused(why));
        }
        self.set_state(TaskState::Planning)?;
        self.go_home(goal);
        Ok(())
    }

    /// Back to the task's window after the user used Hukum's own window.
    fn go_home(&self, goal: &mut Goal) {
        if goal
            .home
            .as_ref()
            .is_some_and(|h| !window::is_open(h.info.id))
        {
            goal.home = None;
        }
        if let Some(home) = &goal.home {
            let _ = window::activate(home.info.id);
        }
    }

    /// Look, ask the model, check, act, check again.
    fn one_step(&mut self, goal: &mut Goal, brain: &mut dyn Brain) -> Result<Option<Outcome>> {
        stop::check()?;
        self.budget.check_time(Instant::now())?;
        self.plan_again()?;
        let mut look = self.look(goal)?;
        let may_look = self.may_look.load(SeqCst) && look.target.is_some();
        if may_look && !goal.look && !goal.acts && brain.sees() {
            // Words are read much quicker than a picture. If they are not
            // enough, the model says so.
            if !look.view.words.is_empty() {
                look.view.shot = None;
            }
            look.view.may_look = look.view.shot.is_none();
        }
        if let Some(said) = self.said.as_ref().filter(|_| brain.who().cloud) {
            // So that it can write in the language of the user.
            look.view.goal = format!("{said} (in English: {})", goal.text);
        }
        let reply = self.consult(brain, &mut |brain, tell| brain.next(&look.view, tell))?;
        if std::mem::take(&mut self.switched) {
            // A question to the user may have been in front.
            self.go_home(goal);
        }
        stop::check()?;
        // It decided about a screen that is not there any more, such as a page
        // that was still loading. Another look costs a local model little.
        // The same for a dialog that closed: the task goes on in its window.
        let closed = look.target.as_ref().is_some_and(|t| is_gone(goal, t.id));
        if goal.again < MOST_LOOKS_AGAIN
            && look.target.is_some()
            && (closed || (!brain.who().cloud && self.eyes.is_another_screen()))
        {
            goal.again += 1;
            log::seeing("the screen changed meanwhile, looking again");
            brain.take_back();
            return Ok(None);
        }
        goal.again = 0;
        let checked = brain::check_reply(&reply, &look.view, &look.offered)
            .and_then(|step| check_place(step, look.snapshot.as_ref()));
        let step = match checked {
            Ok(step) => step,
            Err(_) if goal.correction.is_some() => {
                return Err(Error::failed(
                    "the AI gave two answers in a row that I cannot use, so I stopped. \
                     Try again, or say it in a different way.",
                ));
            }
            Err(error) => {
                goal.correction = Some(match error {
                    Error::Failed(why) | Error::Refused(why) => why,
                    _ => "it was not usable.".into(),
                });
                return Ok(None);
            }
        };
        if let Step::Type { text, .. } = &step
            && router::is_same_words(&goal.text, text)
        {
            if goal.correction.is_some() {
                return Err(Error::failed(
                    "the AI only repeated your request, so I stopped.",
                ));
            }
            goal.correction = Some(
                "that is the whole request. Type only the words that belong into the text box, or \
                 do the first part of the goal."
                    .into(),
            );
            return Ok(None);
        }
        goal.correction = None;
        let step = match step {
            Step::Type {
                text,
                into,
                replace,
            } => Step::Type {
                text: router::quoted_by_user(&goal.text, &text).unwrap_or(text),
                into,
                replace,
            },
            other => other,
        };
        match step {
            Step::Done(text) => {
                // Seen with Holo: the folder that it should open was in the
                // picture, so it said that it is open.
                if goal.acts && goal.done == 0 && !goal.doubted {
                    goal.doubted = true;
                    goal.note(
                        "answer: not accepted, because nothing was done yet. Do the first step, \
                         or use answer again if the task was really complete before."
                            .into(),
                    );
                    return Ok(None);
                }
                let last = goal.history.last().cloned().unwrap_or_default();
                if goal.acts && last.contains("but not opened") {
                    goal.finished = true;
                    return Ok(Some(Outcome::Unconfirmed(format!("{last} {NOT_OPENED}"))));
                }
                return self.finish(goal, &mut look, &text, true);
            }
            Step::Look => {
                goal.look = true;
                return Ok(None);
            }
            Step::AskUser(question) => {
                self.ask_user(goal, &question)?;
                return Ok(None);
            }
            _ => {}
        }
        // Small models do not notice that they are finished.
        let what = describe(&step, &look);
        let at_the_end = || {
            let last = goal.history.last();
            last.is_some_and(|last| last.contains("Already at the"))
        };
        let once = match step {
            Step::Click(_) | Step::ClickWord(_) | Step::ClickAt(..) | Step::Type { .. } => true,
            Step::Wait => true,
            Step::Scroll { .. } => at_the_end(),
            _ => false,
        };
        if once && goal.last == Some((what.clone(), true)) && !router::wants_repeats(&goal.text) {
            if goal.warned {
                let end = self.finish(goal, &mut look, "", true)?;
                goal.finished = end.is_some();
                return Ok(end);
            }
            goal.warned = true;
            goal.note(format!(
                "{what}: not done again, because it worked the first time. Use done if the goal \
                 is complete, or choose something else."
            ));
            return Ok(None);
        }
        let late = goal.late;
        self.carry_out(goal, &look, step)?;
        if goal.late > late {
            // Seen with Holo: told that the click did not work, it said that
            // it is done. It never has to know, a new look is enough.
            brain.take_back();
        }
        Ok(None)
    }

    /// Do one checked step, and remember what happened.
    fn carry_out(&mut self, goal: &mut Goal, look: &Look, step: Step) -> Result<()> {
        let what = describe(&step, look);
        let may_repeat = matches!(step, Step::Wait | Step::Scroll { .. } | Step::Open(_));
        if !may_repeat && goal.last == Some((what.clone(), false)) {
            goal.note(format!(
                "{what}: not done again, because the first time may have worked. \
                 Look at the screen, then choose something else."
            ));
            goal.failures += 1;
            if goal.failures >= MAX_FAILURES {
                return Err(Error::failed(
                    "the AI kept repeating the same action, so I stopped. Please check the \
                     window.",
                ));
            }
            return Ok(());
        }

        self.prompt.tell(&Status::Step(what.clone()));
        self.declined = false;
        let actions = self.budget.actions();
        let result = self.perform(goal, &step, look);
        let acted = self.budget.actions() > actions;
        if acted {
            self.summary.kinds.push(kind(&step));
        }
        match result {
            Ok(outcome) => {
                let (confirmed, text) = match outcome {
                    Outcome::Done(text) => (true, text),
                    Outcome::Unconfirmed(text) => (false, text),
                    _ => (false, "It was not clear, so nothing was done.".into()),
                };
                if confirmed {
                    goal.failures = 0;
                }
                if step != Step::Wait
                    && let Some(way) = &mut goal.way
                {
                    match repeatable(&step, look).filter(|_| confirmed) {
                        Some(step) => way.push(step),
                        None => goal.way = None,
                    }
                }
                let mut did = name_of(&what, &text, &look.view.title);
                if let (Step::Type { into: Some(id), .. }, Some(snapshot)) = (&step, &look.snapshot)
                    && let Some(field) = snapshot.controls.get(id.index)
                {
                    did += &format!(" {}", field.name);
                }
                goal.did.push(did);
                goal.trouble = None;
                goal.blocked = false;
                goal.late = 0;
                goal.returned = 0;
                goal.note(format!("{what}: {text}"));
                goal.last = Some((what, confirmed));
                goal.done += 1;
                goal.look = false;
                goal.warned = false;
                Ok(())
            }
            Err(error) => {
                if acted {
                    goal.last = Some((what.clone(), false));
                    goal.way = None;
                }
                // The window closed before or because of this step.
                let gone = |t: &WindowInfo| !window::is_open(t.id);
                if matches!(error, Error::Paused(_)) && look.target.as_ref().is_some_and(gone) {
                    log::seeing("the window closed during a step, going on");
                    goal.done += u32::from(acted);
                    goal.note(if acted {
                        format!("{what}: done, and the window closed.")
                    } else {
                        format!("{what}: not done, because its window had closed already.")
                    });
                    return Ok(());
                }
                let covered = |t: &WindowInfo| !window::in_front(t.id);
                if !acted
                    && matches!(error, Error::Paused(_))
                    && look.target.as_ref().is_some_and(covered)
                {
                    // The next look goes back to the window, or asks.
                    goal.note(format!(
                        "{what}: not done, because another window came to the front."
                    ));
                    return Ok(());
                }
                if !acted && goal.late < MOST_LOOKS_AGAIN && is_too_late(&error) {
                    goal.late += 1;
                    log::seeing("the control moved before the click, looking again");
                    return Ok(());
                }
                let (Error::Failed(why) | Error::Refused(why)) = &error else {
                    return Err(error);
                };
                goal.failures += 1;
                if self.declined
                    || goal.failures >= MAX_FAILURES
                    || self.budget.is_used_up(Instant::now())
                {
                    return Err(error);
                }
                goal.trouble = Some(why.clone());
                goal.blocked = matches!(error, Error::Refused(_));
                goal.note(format!("{what}: did not work: {why}"));
                Ok(())
            }
        }
    }

    /// From any finished action back to planning.
    pub(super) fn plan_again(&mut self) -> Result<()> {
        if self.state == TaskState::Acting {
            self.set_state(TaskState::Verifying)?;
        }
        self.set_state(TaskState::Planning)
    }

    // ----- Looking -----

    /// Which window to work in now (PRD section 10, target window changes).
    /// `None`: there is none, so the next step has to open something.
    fn follow(&mut self, goal: &mut Goal) -> Result<Option<WindowInfo>> {
        let Some(home) = &goal.home else {
            return Ok(None);
        };
        let id = home.info.id;
        let found = stop::wait_for(Duration::from_millis(1500), || {
            let Some(front) = window::foreground() else {
                return Ok(None);
            };
            if front == id {
                return Ok(Some((front, false)));
            }
            let Ok(info) = window::describe(front) else {
                return Ok(None);
            };
            if window::belongs_to(front, id) {
                // Menus are read with their window. Dialogs, such as Save
                // As, have their own rules.
                let dialog = info.class_name == "#32770";
                return Ok(Some((if dialog { front } else { id }, false)));
            }
            // A new window of the same app, opened by our action. If the old
            // one closed, such as a start picture, it can look different. But
            // another document that was open before is not part of the task.
            let alike = info.pid == home.info.pid && info.class_name == home.info.class_name;
            let same_app = (alike || (!window::is_open(id) && !home.others.contains(&front)))
                && window::app_id(front) == home.app_id
                && !safety::is_launcher(&info);
            Ok(same_app.then_some((front, true)))
        })?;
        let Some((target, is_new)) = found else {
            return self.find_back(goal, id);
        };
        let info = window::describe(target)?;
        safety::check_window(&info)?;
        if is_new {
            goal.home = usable(target);
        }
        Ok(Some(info))
    }

    /// The window `id` of the task is not in front any more. That is mostly
    /// what the last step did, so it is no reason to ask the user. If the user
    /// did it, the mouse or the keyboard was used, and that stops the task.
    fn find_back(&mut self, goal: &mut Goal, id: WindowId) -> Result<Option<WindowInfo>> {
        stop::check()?;
        if !window::is_open(id) || window::is_minimized(id) {
            goal.home = None;
            goal.note(WINDOW_GONE.into());
            log::seeing("the window of the task is gone, going on without it");
            return Ok(None);
        }
        let is_harmless = |front| {
            window::is_ours(front)
                || window::describe(front).is_ok_and(|info| safety::check_window(&info).is_ok())
        };
        if goal.returned < MOST_RETURNS
            && window::foreground().is_none_or(is_harmless)
            && window::activate(id).is_ok()
        {
            goal.returned += 1;
            log::seeing("another window came to the front, going back");
            let info = window::describe(id)?;
            safety::check_window(&info)?;
            return Ok(Some(info));
        }
        Err(Error::paused("another window came to the front."))
    }

    /// A dialog that closes right now is no place to work in. Its window is.
    fn look(&mut self, goal: &mut Goal) -> Result<Look> {
        let end = Instant::now() + CLOSING;
        loop {
            let front = window::foreground();
            let look = self.look_once(goal);
            let closes = match &look {
                Ok(look) => look.target.as_ref().is_some_and(|t| {
                    let is_empty = || {
                        let controls = look.snapshot.iter().flat_map(|s| &s.controls);
                        !controls.into_iter().any(Control::is_useful)
                    };
                    is_gone(goal, t.id) || (is_dialog_of(goal, t.id) && is_empty())
                }),
                Err(Error::Failed(_)) => front.is_some_and(|id| is_gone(goal, id)),
                Err(_) => false,
            };
            if !closes || Instant::now() >= end {
                return look;
            }
            stop::sleep(Duration::from_millis(100))?;
        }
    }

    fn look_once(&mut self, goal: &mut Goal) -> Result<Look> {
        let target = self.follow(goal)?;
        let mut look = Look {
            snapshot: None,
            offered: Vec::new(),
            view: View {
                goal: goal.text.clone(),
                answers: goal.answers.clone(),
                history: goal.history.clone(),
                correction: goal.correction.clone(),
                single: goal.single,
                unknown: goal.unknown.clone(),
                ..View::default()
            },
            target,
            shot: None,
            lines: Vec::new(),
            words: Vec::new(),
        };
        let Some(target) = &look.target else {
            return Ok(look);
        };
        if self.may_look.load(SeqCst) {
            self.eyes.open(target.id);
            self.eyes.wait_until_calm()?;
            self.eyes.mark();
        }
        let snapshot = self.screen.read(target.id)?;
        let chosen = brain::choose(&snapshot.controls, &goal.text);
        look.offered = chosen.iter().map(|c| c.id).collect();
        let with_value: Vec<ControlId> = chosen
            .iter()
            .filter(|c| matches!(c.kind.as_str(), "Edit" | "ComboBox"))
            .map(|c| c.id)
            .collect();
        let values = self.screen.values(with_value)?;
        look.view.controls = chosen
            .iter()
            .map(|c| brain::seen(c, values.get(&c.id).map(String::as_str)))
            .collect();
        look.view.app = target.exe.clone();
        look.view.title = plain(&target.title);
        look.view.keyboard = self.keyboard(target.id)?;
        let few = useful_in_content(&snapshot) < FEW_CONTROLS;
        look.snapshot = Some(snapshot);
        if few || goal.look || goal.acts {
            self.add_picture(goal, &mut look)?;
        }
        Ok(look)
    }

    /// For what UI Automation does not know: a picture of the window, and the
    /// words in it.
    fn add_picture(&mut self, goal: &mut Goal, look: &mut Look) -> Result<()> {
        let Some(target) = &look.target else {
            return Ok(());
        };
        let Some(shot) = self.take_picture(target.id, goal.acts)? else {
            return Ok(());
        };
        let last = goal.seen.take();
        let last = last.and_then(|(old, lines)| Some((old.change(&shot)?, old, lines)));
        let (shot, lines) = match last {
            // The model already read this picture, so it answers quicker.
            Some((change, old, lines)) if change.is_nothing() => (old, lines),
            Some((change, _, lines)) => {
                let lines = ocr::again(&lines, &change, &shot);
                (shot, lines)
            }
            None => {
                let lines = ocr::read(&shot);
                (shot, lines)
            }
        };
        let names = look.view.controls.iter();
        let names: HashSet<String> = names.map(|c| router::normalize(&c.name)).collect();
        let new: Vec<usize> = (0..lines.len())
            .filter(|&at| !names.contains(&router::normalize(&lines[at].text)))
            .collect();
        let texts: Vec<String> = new.iter().map(|&at| lines[at].text.clone()).collect();
        let words = brain::choose_words(&texts, &goal.text);
        look.words = words.into_iter().map(|at| new[at]).collect();
        let text = |&at: &usize| lines[at].text.clone();
        look.view.words = look.words.iter().map(text).collect();
        if let Some(snapshot) = &look.snapshot {
            for (seen, id) in look.view.controls.iter_mut().zip(&look.offered) {
                let control = snapshot.controls.get(id.index);
                seen.place = control.map(|control| place_in(&shot.region, &control.bounds));
            }
        }
        look.view.shot = Some(shot.clone());
        look.shot = Some(shot.clone());
        look.lines = lines.clone();
        goal.seen = Some((shot, lines));
        Ok(())
    }

    fn keyboard(&mut self, id: WindowId) -> Result<Option<String>> {
        let Some(focus) = self.screen.focus(id)? else {
            return Ok(None);
        };
        if focus.control.is_password {
            return Ok(Some("a password field, where you cannot type".into()));
        }
        let place = format!("{} \"{}\"", focus.control.kind, plain(&focus.control.name));
        let text = if focus.is_text() {
            self.screen.focused_text(id)?
        } else {
            None
        };
        Ok(Some(match text {
            Some(text) => {
                let start: String = text.chars().take(MAX_KEYBOARD_TEXT).collect();
                format!("{place} with the text: {start}")
            }
            None => place,
        }))
    }

    // ----- Acting -----

    fn perform(&mut self, goal: &mut Goal, step: &Step, look: &Look) -> Result<Outcome> {
        match step {
            Step::Open(command) => return self.open_for(goal, command),
            Step::Wait => {
                self.begin_low_risk()?;
                self.mark_sent()?;
                stop::sleep(Duration::from_secs(1))?;
                return Ok(Outcome::Done("Waited one second.".into()));
            }
            _ => {}
        }
        let (Some(target), Some(snapshot)) = (&look.target, &look.snapshot) else {
            return Err(Error::failed(
                "no window is selected yet. Use open with an app name first.",
            ));
        };
        self.confirm_target(target)?;
        let control = |id: &ControlId| -> Result<&Control> {
            snapshot
                .controls
                .get(id.index)
                .filter(|c| c.id == *id)
                .ok_or_else(changed)
        };
        match step {
            Step::Click(id) => {
                let control = control(id)?;
                // A small model often finds the right way then. If it still
                // wants to, the user decides.
                let told = goal.unasked.as_ref() == Some(&control.name);
                if !told && self.is_unasked(snapshot, control) {
                    goal.unasked = Some(control.name.clone());
                    return Err(Error::failed(
                        "the user did not ask to change or close this, so nothing was clicked. \
                         Do only what the task says.",
                    ));
                }
                self.click_seen(target, control)
            }
            Step::ClickWord(word) => {
                let shot = look.shot.as_ref().ok_or_else(changed)?;
                let line = look.line(*word).ok_or_else(changed)?;
                self.click_point(target, shot, &look.lines, Spot::On(line))
            }
            Step::ClickAt(x, y) => {
                let shot = look.shot.as_ref().ok_or_else(changed)?;
                let (x, y) = shot.to_screen(*x, *y);
                self.click_point(target, shot, &look.lines, Spot::At(x, y))
            }
            Step::Type {
                text,
                into,
                replace,
            } => {
                if let Some(id) = into {
                    let control = control(id)?;
                    if !self.has_keyboard(target, control)? {
                        let result = self.click_seen(target, control)?;
                        if !matches!(result, Outcome::Done(_)) {
                            return Ok(result);
                        }
                        self.plan_again()?;
                    }
                    if *replace
                        && self
                            .screen
                            .focused_text(target.id)?
                            .is_some_and(|t| !t.is_empty())
                    {
                        self.press(target, &parse_keys("ctrl+a")?)?;
                        self.plan_again()?;
                    }
                }
                self.type_text(target, text)
            }
            Step::Press(keys) => self.press(target, keys),
            Step::Scroll { direction, over } => {
                let over = over.as_ref().map(control).transpose()?;
                self.scroll(target, *direction, over)
            }
            _ => Err(changed()),
        }
    }

    /// The model needed time to answer, so find the control again first.
    fn click_seen(&mut self, target: &WindowInfo, seen: &Control) -> Result<Outcome> {
        let fresh = self.screen.read(target.id)?;
        let control = verify::find_again(seen, &fresh)
            .filter(|c| c.bounds.is_near(&seen.bounds, 4) && c.state == seen.state)
            .cloned()
            .ok_or_else(changed)?;
        self.click_control(fresh, control)
    }

    fn has_keyboard(&mut self, target: &WindowInfo, control: &Control) -> Result<bool> {
        Ok(self.screen.focus(target.id)?.is_some_and(|f| {
            f.control.kind == control.kind
                && f.control.automation_id == control.automation_id
                && f.control.name == control.name
                && f.control.bounds.is_near(&control.bounds, 4)
        }))
    }

    fn open_for(&mut self, goal: &mut Goal, command: &Command) -> Result<Outcome> {
        match command {
            Command::OpenUrl(url)
                if !router::names_site(&self.orders_text(), url)
                    && !plan::is_named_search(&self.orders_text(), url) =>
            {
                // A web page could talk the model into sending data away.
                let request = Request {
                    app: "your web browser".into(),
                    window: "a web page".into(),
                    action: format!("open {}", plain(url)),
                    reason: Verdict::UNASKED_SITE.reason,
                    always_asked: false,
                };
                let _ = self.approve(Verdict::UNASKED_SITE, request, || true)?;
            }
            Command::OpenApp(name) => {
                // The model can choose again. No need to bother the user.
                if let Err(Error::Paused(why)) = self.memories.app(name, &self.apps()?) {
                    return Err(Error::Failed(why));
                }
            }
            _ => {}
        }
        let result = self.dispatch(command, None);
        if let Some(home) = window::foreground()
            .filter(|id| Some(*id) != self.prompt.window())
            .and_then(usable)
        {
            goal.home = Some(home);
        }
        result
    }

    // ----- Talking to the user -----

    fn ask_user(&mut self, goal: &mut Goal, question: &str) -> Result<()> {
        self.budget.spend_action(Instant::now())?;
        self.set_state(TaskState::Paused)?;
        let answer = self
            .wait_for_answer(|p| p.ask_text(question), RESUME_LIMIT, || true)?
            .map(|a| plain(a.trim()))
            .filter(|a| !a.is_empty())
            .ok_or_else(|| Error::failed("the question got no answer, so I stopped."))?;
        self.set_state(TaskState::Planning)?;
        goal.note(format!(
            "ask_user \"{question}\": the user answered \"{answer}\""
        ));
        if let Some(orders) = &mut self.orders {
            *orders += &format!("\n{answer}");
        }
        goal.answers.push(answer);
        self.go_home(goal);
        Ok(())
    }

    /// A part of the request with a name in it that nobody clicked, typed or
    /// opened so far.
    fn left_out(&self, goal: &Goal) -> Option<String> {
        let home = goal.home.as_ref().map(|home| window::title(home.info.id));
        verify::left_out(&goal.text, &goal.did, &home.unwrap_or_default())
    }

    /// The mark for changes stays in the title for a moment after saving.
    fn is_unsaved(&self, goal: &Goal) -> Result<bool> {
        let Some(home) = &goal.home else {
            return Ok(false);
        };
        let saved = stop::wait_for(Duration::from_millis(1200), || {
            let title = window::title(home.info.id);
            Ok((!verify::is_unsaved(&goal.text, &title)).then_some(()))
        })?;
        Ok(saved.is_none())
    }

    /// "done" is only a claim (PRD section 12). `claimed`: a model says it. A
    /// plan that was carried out step by step does not need that check.
    fn finish(
        &mut self,
        goal: &mut Goal,
        look: &mut Look,
        text: &str,
        claimed: bool,
    ) -> Result<Option<Outcome>> {
        // Seen with Holo: it closed a cookie box, and said that the page it
        // was sent for is open.
        let browser = look.target.as_ref().is_some_and(|t| is_browser(&t.exe));
        if let Some(home) = goal.home.as_ref().filter(|_| browser) {
            let id = home.info.id;
            let is_loading = || verify::is_loading(&window::title(id));
            if is_loading() {
                stop::wait_for(LOADING, || Ok((!is_loading()).then_some(())))?;
                if is_loading() {
                    goal.finished = true;
                    return Ok(Some(Outcome::Unconfirmed(
                        "The page is still loading, so I cannot see the result yet.".into(),
                    )));
                }
                *look = self.look(goal)?;
            }
        }
        let left = if self.is_unsaved(goal)? {
            Some("save the file, because it has changes that are not saved".to_string())
        } else {
            self.left_out(goal).filter(|_| claimed)
        };
        if let Some(part) = left {
            if !goal.reminded {
                goal.reminded = true;
                goal.note(format!(
                    "answer: not accepted, because this part was not done yet: {part}. Do it now, \
                     or use answer again if it is impossible."
                ));
                return Ok(None);
            }
            goal.unseen = !goal.blocked;
            goal.finished = goal.blocked;
            return Ok(Some(Outcome::Unconfirmed(match &goal.trouble {
                Some(why) => format!("I could not finish this part: {part}. {why}"),
                None => format!("I did not see that this part was done: {part}. Please check."),
            })));
        }
        if claimed && let Some(why) = &goal.trouble {
            return Ok(Some(Outcome::Unconfirmed(format!(
                "Please check, the last step did not work: {why}"
            ))));
        }
        let says = if text.is_empty() {
            String::new()
        } else {
            format!(" The AI says: {text}")
        };
        let mut screen = vec![look.view.title.clone()];
        screen.extend(look.view.keyboard.clone());
        for control in look.snapshot.iter().flat_map(|s| &s.controls) {
            if control.visible {
                screen.push(control.name.clone());
            }
        }
        screen.extend(look.view.controls.iter().filter_map(|c| c.value.clone()));
        if let (Some(target), true) = (&look.target, look.view.keyboard.is_some()) {
            screen.extend(self.screen.focused_text(target.id)?);
        }
        let read = |look: &Look| -> Vec<String> {
            look.lines.iter().map(|line| line.text.clone()).collect()
        };
        screen.extend(read(look));
        let mut seen = verify::goal_seen(&goal.text, &screen);
        if matches!(seen, Seen::Missing(_)) && look.shot.is_none() {
            // It may be where only a picture shows it.
            self.add_picture(goal, look)?;
            screen.extend(read(look));
            seen = verify::goal_seen(&goal.text, &screen);
        }
        let last_worked = goal.last.as_ref().is_none_or(|(_, confirmed)| *confirmed);
        // Every part that has a name was done, and the last step was seen to
        // work. Then no service has to look at it once more.
        if claimed && last_worked && goal.done > 0 {
            goal.finished = true;
        }
        Ok(match seen {
            Seen::All if last_worked => Some(Outcome::Done(format!(
                "Finished, and I can see the result.{says}"
            ))),
            Seen::Missing(word) if !goal.doubted => {
                goal.doubted = true;
                goal.note(format!(
                    "done: not accepted, because \"{word}\" is not on the screen. Go on, or use \
                     done again if the goal is really complete."
                ));
                None
            }
            Seen::Missing(word) => {
                goal.unseen = true;
                Some(Outcome::Unconfirmed(format!(
                    "The AI says it is finished, but I cannot see \"{word}\". Please check.{says}"
                )))
            }
            _ => Some(Outcome::Unconfirmed(format!(
                "Finished, please check.{says}"
            ))),
        })
    }
}

/// For the model, if the window of the task is not there any more.
const WINDOW_GONE: &str = "The window closed or was minimized. If the goal is complete, say so. \
                           Otherwise open what is needed.";

const NOT_OPENED: &str = "Hukum does not open files with a click, because that can start a \
                          program. Press Enter to open it.";

/// A dialog or another window of the task, not the main one.
fn is_dialog_of(goal: &Goal, id: WindowId) -> bool {
    goal.home.as_ref().is_some_and(|home| home.info.id != id)
}

/// This dialog closed, and the window of the task is still there.
fn is_gone(goal: &Goal, id: WindowId) -> bool {
    is_dialog_of(goal, id)
        && !window::is_open(id)
        && goal
            .home
            .as_ref()
            .is_some_and(|home| window::is_open(home.info.id))
}

/// The control was not where it was seen, so nothing was sent.
fn is_too_late(error: &Error) -> bool {
    matches!((error, changed()), (Error::Failed(why), Error::Failed(late)) if *why == late)
}

/// A button that only makes a message go away, such as one about cookies.
fn closes_a_box(name: &str) -> bool {
    const NAMES: [&str; 20] = [
        "accept",
        "accept all",
        "accept all cookies",
        "agree",
        "i agree",
        "allow all",
        "close",
        "continue without accepting",
        "decline",
        "dismiss",
        "essential only",
        "got it",
        "maybe later",
        "necessary only",
        "no thanks",
        "not now",
        "ok",
        "only necessary",
        "reject all",
        "skip",
    ];
    let name = router::normalize(name.trim_matches('"'));
    NAMES.contains(&name.as_str())
}

fn is_browser(exe: &str) -> bool {
    ["chrome.exe", "msedge.exe", "firefox.exe", "brave.exe"].contains(&exe.to_lowercase().as_str())
}

/// It looked, but the answer was not there.
fn is_unseen(answer: &str) -> bool {
    let answer = answer.to_lowercase();
    ["not visible", "not shown", "cannot see", "can't see"]
        .iter()
        .any(|part| answer.contains(part))
}

/// A number that is nowhere on the screen is made up, unless the user wants
/// something counted.
fn has_new_number(question: &str, answer: &str, given: &str) -> bool {
    let numbers = |text: &str| -> HashSet<String> {
        text.split(|c: char| !c.is_ascii_digit())
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .collect()
    };
    let counts = ["how many", "count", "number of", "total", "sum"]
        .iter()
        .any(|words| router::mentions(question, words));
    !counts && !numbers(answer).is_subset(&numbers(given))
}

/// What an action was about, without the word for the action. To compare it
/// with the request.
fn name_of(what: &str, text: &str, title: &str) -> String {
    let (action, name) = what.split_once(' ').unwrap_or((what, ""));
    let keys = match name {
        "ctrl+t" | "ctrl+n" => "new tab window",
        "ctrl+shift+n" => "new folder",
        "ctrl+s" | "ctrl+shift+s" => "save",
        "ctrl+f" => "find search",
        "ctrl+a" => "select all everything",
        "ctrl+c" => "copy",
        "ctrl+x" => "cut",
        "ctrl+v" => "paste",
        "ctrl+z" => "undo",
        "ctrl+y" => "redo",
        "ctrl+b" => "bold",
        "ctrl+i" => "italic",
        "ctrl+u" => "underline",
        "ctrl+p" => "print",
        "f5" | "ctrl+r" => "reload refresh",
        "f11" => "full screen",
        "alt+left" => "back",
        "alt+right" => "forward",
        _ => name,
    };
    if action == "press" {
        return keys.into();
    }
    if !(name.is_empty() || name.starts_with("at ")) {
        return name.into();
    }
    // What was clicked is only in the result.
    let quoted = text.split('"').nth(1).unwrap_or_default();
    let is_page = !quoted.is_empty() && title.starts_with(quoted);
    if action == "click" && is_page {
        verify::DRAWN.into()
    } else {
        quoted.into()
    }
}

/// From 0 to 1000 in the picture.
pub(super) fn place_in(region: &Bounds, bounds: &Bounds) -> (i32, i32, i32, i32) {
    let part = |at: i32, start: i32, end: i32| (at - start) * 1000 / (end - start).max(1);
    let x = |at| part(at, region.left, region.right);
    let y = |at| part(at, region.top, region.bottom);
    (
        x(bounds.left),
        y(bounds.top),
        x(bounds.right),
        y(bounds.bottom),
    )
}

/// A window the task may start in. Not a terminal, the desktop or Hukum.
fn usable(id: WindowId) -> Option<Home> {
    let info = window::describe(id).ok()?;
    let ok =
        safety::check_window(&info).is_ok() && !safety::is_launcher(&info) && !window::is_ours(id);
    ok.then(|| Home {
        app_id: window::app_id(id),
        others: window::list(),
        info,
    })
}

/// In a browser only the page counts. Its toolbar always has many buttons.
fn useful_in_content(snapshot: &Snapshot) -> usize {
    let controls = &snapshot.controls;
    let is_page = |c: &Control| c.kind == "Document" && c.framework == "Chrome";
    let in_page = |c: &Control| {
        let mut above = c.parent;
        while let Some(i) = above {
            if is_page(&controls[i]) {
                return true;
            }
            above = controls[i].parent;
        }
        false
    };
    let browser = controls.iter().any(|c| c.visible && is_page(c));
    controls
        .iter()
        .filter(|c| c.is_useful() && (!browser || in_page(c)))
        .count()
}

/// Seen with the cloud AI: it wrote a file name into a tab of Notepad.
fn check_place(step: Step, snapshot: Option<&Snapshot>) -> Result<Step> {
    const NO_TEXT: [&str; 8] = [
        "Button",
        "CheckBox",
        "Hyperlink",
        "Image",
        "ListItem",
        "MenuItem",
        "RadioButton",
        "TabItem",
    ];
    if let (Step::Type { into: Some(id), .. }, Some(snapshot)) = (&step, snapshot)
        && let Some(control) = snapshot.controls.get(id.index).filter(|c| c.id == *id)
        && NO_TEXT.contains(&control.kind.as_str())
    {
        return Err(Error::failed(format!(
            "that control_id is a {}, and text cannot be typed there. Use the control_id of a \
             text box, or null to type where the keyboard already is.",
            control.kind
        )));
    }
    Ok(step)
}

/// For the saved history: a fixed word, never what it was about.
fn kind(step: &Step) -> &'static str {
    match step {
        Step::Click(_) | Step::ClickWord(_) | Step::ClickAt(..) => "click",
        Step::Look => "look",
        Step::Type { .. } => "type",
        Step::Press(_) => "press",
        Step::Scroll { .. } => "scroll",
        Step::Open(command) => command.kind(),
        Step::Wait => "wait",
        Step::AskUser(_) => "question",
        Step::Done(_) => "done",
    }
}

/// The step by name, if it can be done again in another window.
fn repeatable(step: &Step, look: &Look) -> Option<Planned> {
    let name = match step {
        Step::Click(id) => {
            let controls = &look.snapshot.as_ref()?.controls;
            plain(controls.get(id.index)?.name.trim())
        }
        Step::ClickWord(word) => plain(look.line(*word)?.text.trim()),
        Step::Press(keys) => return Some(Planned::Press(keys.label.clone())),
        Step::Open(Command::Search(words)) => return Some(Planned::Search(words.clone())),
        Step::Open(command) => {
            let words = steps::words(command)?;
            return Some(Planned::Open(steps::opens(&words)?.to_string()));
        }
        _ => return None,
    };
    (!name.is_empty()).then_some(Planned::Click(name))
}

/// For the user, the model and noticing repeats.
fn describe(step: &Step, look: &Look) -> String {
    let name = |id: &ControlId| {
        let snapshot = look.snapshot.as_ref();
        snapshot
            .and_then(|s| s.controls.get(id.index))
            .map(|c| format!("\"{}\"", plain(c.name.trim())))
            .unwrap_or_default()
    };
    match step {
        Step::Click(id) => format!("click {}", name(id)),
        Step::ClickWord(word) => {
            let text = look.line(*word).map(|line| plain(&line.text));
            format!("click \"{}\"", text.unwrap_or_default())
        }
        Step::ClickAt(x, y) => format!("click at {x}, {y} in the picture"),
        Step::Look => "look".into(),
        Step::Type { text, .. } => format!("type \"{}\"", plain(text)),
        Step::Press(keys) => format!("press {}", keys.label),
        Step::Scroll { direction, .. } => format!("scroll {direction:?}").to_lowercase(),
        Step::Open(command) => match command {
            Command::OpenApp(name) => format!("open {}", plain(name)),
            Command::OpenUrl(url) => format!("open {}", plain(url)),
            Command::OpenFolder(folder) => format!("open {folder:?}").to_lowercase(),
            Command::OpenSettings(page) => format!("open {} settings", page.label()),
            _ => "open".into(),
        },
        Step::Wait => "wait".into(),
        Step::AskUser(_) => "ask_user".into(),
        Step::Done(_) => "done".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_action_is_remembered_by_its_name() {
        let clicked = "\"Gift wrap\" was clicked and the window responded.";
        let name = |what: &str, text: &str| name_of(what, text, "Gift form - Google Chrome");
        assert_eq!(name("click \"Gift wrap\"", clicked), "\"Gift wrap\"");
        assert_eq!(name("click at 5, 6 in the picture", clicked), "Gift wrap");
        let page = "\"Gift form\" was clicked and the window responded.";
        assert_eq!(name("click at 5, 6 in the picture", page), verify::DRAWN);
        assert_eq!(name("type \"Asha\"", "The text is there."), "\"Asha\"");
        assert_eq!(name("press ctrl+s", "ctrl+s was pressed."), "save");
        assert_eq!(name("press enter", "enter was pressed."), "enter");
        let search = "the search for \"opening hours\" is open.";
        assert_eq!(name("open", search), "opening hours");
        assert_eq!(name("open Bluetooth settings", ""), "Bluetooth settings");
    }

    #[test]
    fn a_moved_control_and_a_cookie_box_are_no_end() {
        assert!(is_too_late(&changed()));
        assert!(!is_too_late(&Error::failed("no text box is selected.")));
        assert!(!is_too_late(&Error::Refused("blocked".into())));
        assert!(closes_a_box("\"Only necessary\"") && closes_a_box("OK"));
        assert!(!closes_a_box("Delete all") && !closes_a_box(""));
    }

    #[test]
    fn an_answer_that_saw_nothing_is_no_answer() {
        assert!(is_unseen("The current scale is not visible on the screen."));
        assert!(!is_unseen("The scale is 125%."));
        // Seen with Qwen: it said 100 %, and the screen showed 125 %.
        let screen = "Scale | 125% (Recommended)\n1920 x 1080";
        let scale = "What is the current scale?";
        assert!(has_new_number(scale, "The current scale is 100%.", screen));
        assert!(!has_new_number(scale, "It is 125%.", screen));
        assert!(!has_new_number(
            "how many files are here",
            "3 files",
            "a b c"
        ));
    }
}
