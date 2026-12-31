//! The agent loop for tasks with several steps (PRD section 13). The model
//! suggests one action. Everything it wants goes through the same checks,
//! questions and limits as a command from the user.

use std::time::{Duration, Instant};

use super::{Agent, RESUME_LIMIT};
use crate::apps;
use crate::brain::plan::{self, Planned};
use crate::brain::{self, Brain, Step, Talk, View};
use crate::capture::{self, Shot};
use crate::commands::Command;
use crate::history::{Level, Summary};
use crate::input;
use crate::log;
use crate::prompt::{Question, Request, Status};
use crate::router;
use crate::safety::{self, Verdict};
use crate::stop;
use crate::types::{
    Control, ControlId, Error, Outcome, Result, Snapshot, TaskState, WindowId, WindowInfo, plain,
};
use crate::verify::{self, Seen};
use crate::window;
use serde_json::json;

const HISTORY: usize = 5;
/// After this many actions the cloud AI may take over from the local one.
const LOCAL_ACTIONS: u32 = 10;
/// Actions in a row that did not work.
const MAX_FAILURES: u32 = 3;
/// With fewer controls than this, a picture is sent too.
const FEW_CONTROLS: usize = 5;
const MAX_KEYBOARD_TEXT: usize = 500;

const TAKEN_OVER: &str = "you used the mouse or keyboard. The last action may already be done.";
pub(super) const NO_CLOUD: &str = "This needs another AI service, and none is ready. Choose one in \
    Settings and turn off Private Mode, or use one simple command, such as: open notepad.";

/// The models Hukum may ask, if they are set up. The local one always comes
/// first. The service that the user chose helps if that did not work, or if
/// the user asks for it. It is called `cloud`, but it can also be a program on
/// this PC.
#[derive(Default)]
pub struct Brains<'a> {
    pub local: Option<&'a mut dyn Brain>,
    pub cloud: Option<&'a mut dyn Brain>,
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
    /// Actions that were sent.
    done: u32,
    /// The model said it is done.
    finished: bool,
    /// It said so, but something the user named is not on the screen.
    unseen: bool,
    /// Only one action is wanted.
    single: bool,
}

impl Goal {
    fn note(&mut self, line: String) {
        self.history.push(line);
        if self.history.len() > HISTORY {
            self.history.remove(0);
        }
    }
}

/// What the model was shown.
struct Look {
    target: Option<WindowInfo>,
    snapshot: Option<Snapshot>,
    offered: Vec<ControlId>,
    view: View,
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
            local: None,
            cloud: Some(brain),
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
            done: 0,
            finished: false,
            unseen: false,
            single: one_step,
        };
        self.orders = Some(goal.text.clone());
        self.summary = Summary::default();
        let result = self.task(|agent| {
            if let Some(brain) = local.as_deref_mut() {
                agent.summary.level = Level::Local;
                let most = cloud.as_ref().map(|_| LOCAL_ACTIONS);
                let result = if one_step {
                    agent.work_once(&mut goal, brain)
                } else {
                    match agent.by_plan(&mut goal, brain) {
                        Ok(Some(outcome)) => Ok(outcome),
                        // Something was different from the plan. Now the
                        // model looks at the screen for each step.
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
                if give_up {
                    return result;
                }
                log::network("local AI gave up, cloud AI goes on");
                goal.correction = None;
                goal.failures = 0;
                goal.doubted = false;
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
        self.orders = None;
        if let Ok(outcome) = &result {
            self.summary.result = log::outcome(outcome);
        }
        result
    }

    /// One action, for the local model.
    fn work_once(&mut self, goal: &mut Goal, brain: &mut dyn Brain) -> Result<Outcome> {
        loop {
            let actions = goal.done;
            match self.one_step(goal, brain) {
                Ok(Some(outcome)) => {
                    goal.finished = true;
                    return Ok(outcome);
                }
                Ok(None) if goal.done > actions => {
                    let text = goal.history.last().cloned().unwrap_or_default();
                    return Ok(match &goal.last {
                        Some((_, true)) => Outcome::Done(text),
                        _ => Outcome::Unconfirmed(text),
                    });
                }
                // It did not work. One new look, then someone else's turn.
                Ok(None) if goal.failures > 0 => {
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

    /// The model plans everything at once, and Rust does it. `None`: it did
    /// not go as planned. The goal remembers what was done.
    fn by_plan(&mut self, goal: &mut Goal, brain: &mut dyn Brain) -> Result<Option<Outcome>> {
        let list = apps::list()?;
        // "Open Notepad", then "write a poem": the poem belongs there.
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
        let mut steps = plan::tidy(&goal.text, planned, &|name| {
            apps::choose(name, &list).is_ok()
        });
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
        let mut sure = true;
        let mut opened = false;
        for planned in &steps {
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
        let look = self.look(goal)?;
        let outcome = self.finish(goal, &look, "")?;
        goal.finished = outcome.is_some();
        Ok(outcome.map(|outcome| match outcome {
            Outcome::Unconfirmed(_) if sure && !goal.unseen => {
                Outcome::Done(goal.history.last().cloned().unwrap_or_default())
            }
            other => other,
        }))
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
        let look = self.look(goal)?;
        let step = match planned {
            Planned::Open(what) => json!({"action": "open", "text": what}),
            Planned::Type(text) => json!({"action": "type", "text": text}),
            Planned::Write(what) => {
                let talk = Talk {
                    question: format!(
                        "Write this for me: {what}. The whole request was: {}. Answer with \
                         nothing but the finished text, without a title or markdown.",
                        goal.text
                    ),
                    before: Vec::new(),
                    long: true,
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
                    _ => {
                        goal.note(format!("click \"{name}\": there is no such control here"));
                        return Ok(false);
                    }
                }
            }
            Planned::Search(_) | Planned::SearchOn(..) => json!(null),
            Planned::Look(question) => {
                goal.note(format!(
                    "Only this is left: read the answer from the screen, then use done with it. \
                     The question: {question}"
                ));
                return Ok(false);
            }
        };
        let step = match planned {
            Planned::Search(words) => Step::Open(Command::Search(words.clone())),
            Planned::SearchOn(site, words) => Step::Open(plan::search_on(site, words)),
            _ => match brain::check_reply(&step.to_string(), &look.view, &look.offered) {
                Ok(step) => step,
                Err(_) => return Ok(false),
            },
        };
        let failures = goal.failures;
        self.carry_out(goal, &look, step)?;
        Ok(goal.failures == failures)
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
        let look = self.look(goal)?;
        let reply = self.consult(brain, &mut |brain, tell| brain.next(&look.view, tell))?;
        if std::mem::take(&mut self.switched) {
            // A question to the user may have been in front.
            self.go_home(goal);
        }
        stop::check()?;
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
        goal.correction = None;
        let step = match step {
            Step::Type { text, into } => Step::Type {
                text: router::quoted_by_user(&goal.text, &text).unwrap_or(text),
                into,
            },
            other => other,
        };
        match step {
            Step::Done(text) => return self.finish(goal, &look, &text),
            Step::AskUser(question) => {
                self.ask_user(goal, &question)?;
                return Ok(None);
            }
            _ => {}
        }
        self.carry_out(goal, &look, step)?;
        Ok(None)
    }

    /// Do one checked step, and remember what happened.
    fn carry_out(&mut self, goal: &mut Goal, look: &Look, step: Step) -> Result<()> {
        let what = describe(&step, look.snapshot.as_ref());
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
                goal.note(format!("{what}: {text}"));
                goal.last = Some((what, confirmed));
                goal.done += 1;
                Ok(())
            }
            Err(error) => {
                if acted {
                    goal.last = Some((what.clone(), false));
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
            // A new window of the same app, opened by our action.
            let same_app = info.pid == home.info.pid
                && info.class_name == home.info.class_name
                && window::app_id(front) == home.app_id
                && !safety::is_launcher(&info);
            Ok(same_app.then_some((front, true)))
        })?;
        let Some((target, is_new)) = found else {
            return Err(Error::paused(if window::is_open(id) {
                "another window came to the front."
            } else {
                "the window I was working in closed."
            }));
        };
        let info = window::describe(target)?;
        safety::check_window(&info)?;
        if is_new {
            goal.home = usable(target);
        }
        Ok(Some(info))
    }

    fn look(&mut self, goal: &mut Goal) -> Result<Look> {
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
                ..View::default()
            },
            target,
        };
        let Some(target) = &look.target else {
            return Ok(look);
        };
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
        if useful_in_content(&snapshot) < FEW_CONTROLS {
            look.view.shot = match capture::window(target.id) {
                Ok(shot) => Some(shot),
                Err(error @ (Error::Stopped | Error::TakenOver)) => return Err(error),
                // Without a picture the model can still use the controls.
                Err(_) => None,
            };
        }
        look.snapshot = Some(snapshot);
        Ok(look)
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
            Step::Click(id) => self.click_seen(target, control(id)?),
            Step::ClickAt(x, y) => {
                let shot = look.view.shot.as_ref().ok_or_else(changed)?;
                self.click_place(target, shot, *x, *y)
            }
            Step::Type { text, into } => {
                if let Some(id) = into {
                    let control = control(id)?;
                    if !self.has_keyboard(target, control)? {
                        let result = self.click_seen(target, control)?;
                        if !matches!(result, Outcome::Done(_)) {
                            return Ok(result);
                        }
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

    /// Click a place in the picture. Whatever UI Automation knows about that
    /// place decides the risk. If it knows nothing, the user is asked.
    fn click_place(&mut self, target: &WindowInfo, shot: &Shot, x: u16, y: u16) -> Result<Outcome> {
        let (left, top) = shot.to_screen(x, y);
        let same_place = |id| window::visible_bounds(id).is_near(&shot.region, 0);
        let before = self.screen.read(target.id)?;
        if !same_place(target.id) {
            return Err(changed());
        }
        let under = at_place(&before, left, top);
        let verdict = safety::check_place(target, &under)?;
        let name = under.iter().rev().find(|c| !c.name.trim().is_empty());
        let subject = name.map(|c| c.name.clone()).unwrap_or_default();
        let action = match name {
            Some(c) => format!("click at {x}, {y} on \"{}\"", c.name.trim()),
            None => format!("click at {x}, {y} (0 to 1000) in the window"),
        };
        let ordered = self.was_ordered(&subject);
        let (cleared, asked) = self.permission(target, verdict, action, ordered)?;
        let before = if asked {
            let fresh = self.screen.read(target.id)?;
            let names = |list: &[&Control]| -> Vec<(String, crate::types::Bounds)> {
                list.iter().map(|c| (c.name.clone(), c.bounds)).collect()
            };
            if names(&at_place(&fresh, left, top)) != names(&under) {
                return Err(super::expired());
            }
            fresh
        } else {
            before.clone()
        };
        self.confirm_target(target)?;
        let way = window::way_to(target.id, left, top).filter(|_| same_place(target.id));
        let Some(_way) = way else {
            return Err(changed());
        };
        self.begin_action(cleared)?;
        input::click_at(left, top)?;
        self.mark_sent()?;
        let changed =
            self.wait_for_change(&before, |after| verify::screen_changed(&before, after))?;
        Ok(if changed {
            Outcome::Done("It was clicked and the window responded.".into())
        } else {
            Outcome::Unconfirmed("It was clicked, but I saw no change.".into())
        })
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
                };
                let _ = self.approve(Verdict::UNASKED_SITE, request, || true)?;
            }
            Command::OpenApp(name) => {
                // The model can choose again. No need to bother the user.
                if let Err(Error::Paused(why)) = apps::choose(name, &apps::list()?) {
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

    /// "done" is only a claim (PRD section 12).
    fn finish(&mut self, goal: &mut Goal, look: &Look, text: &str) -> Result<Option<Outcome>> {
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
        let last_worked = goal.last.as_ref().is_none_or(|(_, confirmed)| *confirmed);
        Ok(match verify::goal_seen(&goal.text, &screen) {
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

fn changed() -> Error {
    Error::failed("the screen changed, so nothing was done. Look again.")
}

/// A window the task may start in. Not a terminal, the desktop or Hukum.
fn usable(id: WindowId) -> Option<Home> {
    let info = window::describe(id).ok()?;
    let ok =
        safety::check_window(&info).is_ok() && !safety::is_launcher(&info) && !window::is_ours(id);
    ok.then(|| Home {
        app_id: window::app_id(id),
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

/// Visible controls at this pixel, outermost first.
fn at_place(snapshot: &Snapshot, x: i32, y: i32) -> Vec<&Control> {
    let mut found: Vec<&Control> = snapshot
        .controls
        .iter()
        .filter(|c| {
            let b = &c.bounds;
            c.visible && (b.left..b.right).contains(&x) && (b.top..b.bottom).contains(&y)
        })
        .collect();
    found.sort_by_key(|c| std::cmp::Reverse(c.bounds.area()));
    found
}

/// For the saved history: a fixed word, never what it was about.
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

fn kind(step: &Step) -> &'static str {
    match step {
        Step::Click(_) | Step::ClickAt(..) => "click",
        Step::Type { .. } => "type",
        Step::Press(_) => "press",
        Step::Scroll { .. } => "scroll",
        Step::Open(command) => command.kind(),
        Step::Wait => "wait",
        Step::AskUser(_) => "question",
        Step::Done(_) => "done",
    }
}

/// For the user, the model and noticing repeats.
fn describe(step: &Step, snapshot: Option<&Snapshot>) -> String {
    let name = |id: &ControlId| {
        snapshot
            .and_then(|s| s.controls.get(id.index))
            .map(|c| format!("\"{}\"", plain(c.name.trim())))
            .unwrap_or_default()
    };
    match step {
        Step::Click(id) => format!("click {}", name(id)),
        Step::ClickAt(x, y) => format!("click at {x}, {y}"),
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
