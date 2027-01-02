//! Runs one built-in command: read, match, check safety, act, verify.
//! It asks before High-risk actions and pauses when the user takes over.
//! Goals with several steps are in goal.rs and use the same parts.

mod assist;
mod goal;
mod guide;
mod here;
mod learned;
mod see;
pub use goal::Brains;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

use crate::apps;
use crate::capture::Watch;
use crate::commands::{
    Command, Direction, KeyCombo, SettingsPage, Volume, WindowChange, search_url,
};
use crate::eyes::Eyes;
use crate::history::Summary;
use crate::input::{self, Moment};
use crate::intent;
use crate::limits::Budget;
use crate::log;
use crate::memory::Memories;
use crate::memory::learn::Learner;
use crate::memory::working::Working;
use crate::prompt::{APPROVAL_LIMIT, NobodyToAsk, Prompt, Question, Request};
use crate::router::{self, Match};
use crate::safety::{self, Cleared, Risk, Verdict};
use crate::screen::{BEFORE_CARET, Clicked, Screen, Scrolled};
use crate::stop;
use crate::tongue;
use crate::types::{
    Ability, Bounds, Control, Error, Focus, Outcome, Result, Snapshot, TaskState, WindowId,
    WindowInfo, plain,
};
use crate::verify;
use crate::window;
use std::sync::mpsc::Receiver;

/// Wait up to this long for the expected change.
const SETTLE_LIMIT: Duration = Duration::from_secs(3);
/// How long a typed letter may take to appear, and the very first one. An app
/// that never shows the first one is typed into without waiting.
const ECHO_LIMIT: Duration = Duration::from_secs(5);
const FIRST_ECHO_LIMIT: Duration = Duration::from_secs(1);
/// The text changed, but not in the way that was typed.
const ODD_CHANGE: Duration = Duration::from_millis(150);
/// Nothing changes, because the letter was there before the look.
const ALREADY_THERE: Duration = Duration::from_millis(250);
/// Keep looking this long for a control that is not there yet.
const LOOK_AGAIN_LIMIT: Duration = Duration::from_millis(700);
/// Starting an app is slower than clicking.
const OPEN_LIMIT: Duration = Duration::from_secs(10);
/// Three lines each, for apps that do not know where their page ends.
const MOST_WHEEL_TURNS: u32 = 40;

const BROWSERS: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "vivaldi.exe",
];
const TAKEOVER: &str = "you used the mouse or keyboard in another window.";

/// How long the last command took.
#[derive(Debug, Clone, Copy, Default)]
pub struct Timing {
    /// From the start until the action was sent.
    pub act: Duration,
    /// Checking the result afterwards.
    pub check: Duration,
}

pub struct Agent {
    screen: Screen,
    started: Instant,
    sent: Option<Instant>,
    /// An action may have reached the app. From here on nothing restarts by
    /// itself, or it could happen twice.
    acted: bool,
    pub timing: Timing,
    prompt: Box<dyn Prompt>,
    /// The user's own words during a goal. `None` for a built-in command,
    /// which names its one action itself.
    orders: Option<String>,
    /// What the user said, if the local AI had to translate it. The English
    /// request is then not in the user's own words.
    said: Option<String>,
    /// The user said no, or did not answer.
    declined: bool,
    /// What the last task did, for the history.
    pub summary: Summary,
    /// Nothing on the screen had the name in the last click command.
    name_unknown: bool,
    /// The user was asked about another AI service just now.
    switched: bool,
    /// The last question to an AI got no answer.
    unanswered: bool,
    /// The request was spoken, so words of other people can be in it.
    pub by_voice: bool,
    /// The user decided in Settings that nothing needs a question. What is
    /// blocked stays blocked.
    pub never_ask: Arc<AtomicBool>,
    /// Pictures of the screen are allowed. The controls alone are always read.
    pub may_look: Arc<AtomicBool>,
    /// They follow the window of a task, so that it decides only when the
    /// screen is calm.
    pub eyes: Eyes,
    /// This task uses pictures, because the window tells too little.
    watches: bool,
    /// The user named this, but no control has the name.
    unknown: Option<String>,
    /// The first part of this request is done already.
    before: Option<String>,
    state: TaskState,
    budget: Budget,
    /// How long an approval question stays open. Tests make it shorter.
    pub approval_limit: Duration,
    /// The last questions with their answers. Only in memory.
    talk: Vec<assist::Turn>,
    /// The window that Hukum opened last, and when.
    recent: Option<(WindowId, Instant)>,
    /// What the user watched last. Only in memory.
    watched: here::Watched,
    /// What Hukum remembers about its user. At first nothing.
    pub memories: Memories,
    /// Gets a note about each request, and learns from it in the background.
    pub learner: Learner,
    /// What the speech model wrote, if the user changed it by hand for this
    /// request.
    pub heard: Option<String>,
    /// The requests before this one. Only in memory.
    working: Working,
    /// What is special about this request.
    now: learned::Now,
    /// What was remembered last, for "forget that".
    saved: Vec<i64>,
    /// What was learned from the last request.
    made: Vec<i64>,
    /// A suggestion that the user saw with the last answer.
    offered: Option<i64>,
    last_was_answer: bool,
    #[cfg(test)]
    stand_in: Option<learned::testing::StandIn>,
}

/// A resume question may stay open longer than an approval.
const RESUME_LIMIT: Duration = Duration::from_secs(10 * 60);

impl Agent {
    /// Without anyone to ask, every High-risk action is refused.
    pub fn new() -> Result<Self> {
        Self::with_prompt(Box::new(NobodyToAsk))
    }

    pub fn with_prompt(prompt: Box<dyn Prompt>) -> Result<Self> {
        window::use_real_pixels();
        stop::set_own_window(prompt.window());
        let may_look = Arc::new(AtomicBool::new(true));
        Ok(Self {
            screen: Screen::new()?,
            started: Instant::now(),
            sent: None,
            acted: false,
            timing: Timing::default(),
            prompt,
            orders: None,
            said: None,
            declined: false,
            summary: Summary::default(),
            name_unknown: false,
            switched: false,
            unanswered: false,
            by_voice: false,
            never_ask: Arc::default(),
            eyes: Eyes::new(Arc::clone(&may_look)),
            may_look,
            watches: false,
            unknown: None,
            before: None,
            state: TaskState::Idle,
            budget: Budget::start(Instant::now()),
            approval_limit: APPROVAL_LIMIT,
            talk: Vec::new(),
            recent: None,
            watched: here::Watched::default(),
            memories: Memories::none(),
            learner: Learner::none(),
            working: Working::default(),
            now: learned::Now::default(),
            saved: Vec::new(),
            made: Vec::new(),
            heard: None,
            offered: None,
            last_was_answer: false,
            #[cfg(test)]
            stand_in: None,
        })
    }

    /// Run one command. `target` is the window to act in; `None` means the
    /// window in front. Call `stop::begin_task` first so that Esc works.
    pub fn run(&mut self, command: &Command, target: Option<WindowId>) -> Result<Outcome> {
        log::command(command.kind());
        self.summary = Summary {
            kinds: vec![command.kind()],
            ..Summary::default()
        };
        // Fix the target now. After a pause another window may be in front.
        let target = target.or_else(window::foreground);
        let result = self.task(|agent| agent.dispatch(command, target));
        if let Ok(outcome) = &result {
            self.summary.result = log::outcome(outcome);
        }
        result
    }

    pub fn state(&self) -> TaskState {
        self.state
    }

    /// Click a control the user picked from a numbered list.
    pub fn click_listed(&mut self, snapshot: &Snapshot, control: &Control) -> Result<Outcome> {
        log::command("click number");
        self.summary = Summary {
            kinds: vec!["click"],
            ..Summary::default()
        };
        self.task(|agent| {
            // The user was typing in Hukum's own window, so go back first.
            safety::check_click(&snapshot.window, control)?;
            window::activate(snapshot.window.id)?;
            if let Some(outcome) = agent.picked_video(snapshot, control)? {
                return Ok(outcome);
            }
            agent.click_control(snapshot.clone(), control.clone())
        })
    }

    pub fn list(&mut self, target: Option<WindowId>) -> Result<Snapshot> {
        log::command("list");
        self.task(|agent| {
            let target = agent.target(target)?;
            agent.screen.read(target.id)
        })
    }

    /// Run one task from start to end: limits, states, takeover and timing.
    fn task<T>(&mut self, mut work: impl FnMut(&mut Self) -> Result<T>) -> Result<T> {
        if self.state != TaskState::Idle {
            self.set_state(TaskState::Idle)?;
        }
        self.set_state(TaskState::Planning)?;
        self.started = Instant::now();
        self.budget = Budget::start(self.started);
        self.watches = false;
        stop::watch_user(true);
        let result = loop {
            self.sent = None;
            self.acted = false;
            let result = stop::check()
                .and_then(|()| work(self))
                // An Esc during the last wait still counts.
                .and_then(|value| stop::check_esc().map(|()| value));
            match result {
                // Nothing was done yet, so it is safe to start again.
                Err(Error::TakenOver) if !self.acted => {
                    if let Err(error) = self.pause() {
                        break Err(error);
                    }
                }
                Err(Error::TakenOver) => {
                    break Err(Error::paused(
                        "you used the mouse or keyboard while I was working. The action may \
                         already be done. Please check it before trying again.",
                    ));
                }
                result => break result,
            }
        };
        stop::watch_user(false);
        input::release_held();
        let end = Instant::now();
        let used = self.budget.used(end);
        let check = end - self.sent.unwrap_or(end);
        self.timing = Timing {
            act: used.saturating_sub(check),
            check,
        };
        self.set_state(match &result {
            Ok(_) => TaskState::Done,
            Err(Error::Stopped) => TaskState::Stopped,
            Err(Error::Paused(_) | Error::TakenOver) => TaskState::Paused,
            Err(_) => TaskState::Failed,
        })?;
        self.summary.result = log::word(&result);
        log::result(&result, self.timing.act, self.timing.check);
        result
    }

    fn set_state(&mut self, next: TaskState) -> Result<()> {
        if self.state == next {
            return Ok(());
        }
        if !self.state.can_become(next) {
            return Err(Error::failed(
                "Hukum lost track of the task, so it stopped. Please report this.",
            ));
        }
        log::state(self.state, next);
        self.state = next;
        Ok(())
    }

    /// The only way to start an action. It needs a permission, uses it up,
    /// and checks Esc, takeover and the limits one last time.
    fn begin_action(&mut self, cleared: Cleared) -> Result<()> {
        stop::check()?;
        self.budget.spend_action(Instant::now())?;
        self.set_state(TaskState::Acting)?;
        self.acted = true;
        log::action(cleared.risk());
        Ok(())
    }

    fn mark_sent(&mut self) -> Result<()> {
        self.sent = Some(Instant::now());
        self.set_state(TaskState::Verifying)
    }

    // ----- Asking the user -----

    /// Get permission for one action. `ordered`: the user's own words asked
    /// for it. Returns true if the user was asked;
    /// the caller must then look at the screen again.
    fn permission(
        &mut self,
        target: &WindowInfo,
        verdict: Verdict,
        action: String,
        ordered: bool,
    ) -> Result<(Cleared, bool)> {
        let cleared = verdict.clear(ordered);
        if let Some(cleared) = cleared.or_else(|| self.standing_permission(verdict)) {
            return Ok((cleared, false));
        }
        let request = Request {
            app: target.exe.clone(),
            window: plain(&target.title),
            action: plain(&action),
            reason: match verdict.risk {
                Risk::Medium => "You did not say this in your command. The AI chose it.",
                _ => verdict.reason,
            },
            always_asked: verdict.allowed_by_setting().is_none(),
        };
        let dialogs = window::owned_by(target.id).len();
        let unchanged = || {
            window::exists(target.id)
                && window::title(target.id) == target.title
                && window::owned_by(target.id).len() == dialogs
        };
        let cleared = self.approve(verdict, request, unchanged)?;
        window::activate(target.id)?;
        if !unchanged() {
            return Err(expired());
        }
        Ok((cleared, true))
    }

    fn standing_permission(&self, verdict: Verdict) -> Option<Cleared> {
        let given = self.never_ask.load(SeqCst);
        given.then(|| verdict.allowed_by_setting()).flatten()
    }

    /// Ask, and give permission only for a clear yes.
    fn approve(
        &mut self,
        verdict: Verdict,
        request: Request,
        still_valid: impl Fn() -> bool,
    ) -> Result<Cleared> {
        if let Some(cleared) = self.standing_permission(verdict) {
            return Ok(cleared);
        }
        self.set_state(TaskState::WaitingApproval)?;
        let question = Question::Approve(request);
        let allowed = self.ask(&question, self.approval_limit, still_valid);
        self.declined = matches!(allowed, Ok(false) | Err(Error::Refused(_)));
        let cleared = verdict
            .approved_by_user()
            .filter(|_| allowed == Ok(true))
            .ok_or_else(|| match allowed {
                Err(error) => error,
                Ok(_) => Error::refused("you did not allow it, so nothing was done."),
            })?;
        self.set_state(TaskState::Planning)?;
        Ok(cleared)
    }

    fn orders_text(&self) -> String {
        self.orders.clone().unwrap_or_default()
    }

    /// The user named exactly this button.
    fn said_to_click(&self, name: &str) -> bool {
        let says =
            |orders: &String| router::says_click(orders, name) || router::says_name(orders, name);
        self.really_said(name) && self.orders.as_ref().is_none_or(says)
    }

    /// A translation can be wrong, so a name in it also has to be in what the
    /// user said.
    fn really_said(&self, name: &str) -> bool {
        let said = self.said.as_ref();
        said.is_none_or(|said| tongue::says(said, name))
    }

    /// The AI wants to change or close something, and the user said nothing
    /// about it.
    fn is_unasked(&self, snapshot: &Snapshot, control: &Control) -> bool {
        let parent = control.parent.and_then(|at| snapshot.controls.get(at));
        self.orders.as_ref().is_some_and(|orders| {
            let asked = match safety::effect(&snapshot.window, control, parent) {
                Some(safety::Effect::Setting) => router::asks_to_change(orders, &control.name),
                Some(safety::Effect::Close) => router::asks_to_close(orders),
                None => true,
            };
            !asked && !self.said_to_click(&control.name)
        })
    }

    /// Did the user's own words ask for this? The AI cannot change them.
    fn was_ordered(&self, subject: &str) -> bool {
        let orders = self.orders.as_ref();
        self.really_said(subject) && orders.is_none_or(|orders| router::mentions(orders, subject))
    }

    fn ask(
        &mut self,
        question: &Question,
        limit: Duration,
        still_valid: impl Fn() -> bool,
    ) -> Result<bool> {
        let answer = self.wait_for_answer(|p| p.ask(question), limit, still_valid);
        log::answer(match &answer {
            Ok(Some(true)) => "yes",
            Ok(_) => "no",
            Err(Error::Stopped) => "stopped",
            Err(_) => "expired",
        });
        Ok(answer?.unwrap_or(false))
    }

    /// Show a question and wait. Waiting does not use up the task's time.
    /// `None` means nobody can answer.
    fn wait_for_answer<T>(
        &mut self,
        show: impl FnOnce(&mut dyn Prompt) -> Receiver<T>,
        limit: Duration,
        still_valid: impl Fn() -> bool,
    ) -> Result<Option<T>> {
        self.budget.wait_for_user(Instant::now());
        // The user is meant to click and type now.
        stop::watch_user(false);
        let own = self.prompt.window().filter(|&id| window::is_open(id));
        if let Some(own) = own {
            // If this fails the question is still visible in its window.
            let _ = window::activate(own);
        }
        let answers = show(self.prompt.as_mut());
        let end = Instant::now() + limit;
        let result = loop {
            if let Err(stopped) = stop::check_esc() {
                break Err(stopped);
            }
            if Instant::now() >= end {
                break Err(Error::refused(
                    "the question expired without an answer, so nothing was done.",
                ));
            }
            if !still_valid() {
                break Err(expired());
            }
            use std::sync::mpsc::RecvTimeoutError::{Disconnected, Timeout};
            match answers.recv_timeout(Duration::from_millis(20)) {
                Ok(answer) => break Ok(Some(answer)),
                Err(Disconnected) => break Ok(None),
                Err(Timeout) => {}
            }
        };
        self.prompt.close(result.is_err());
        self.budget.go_on(Instant::now());
        stop::watch_user(true);
        result
    }

    /// The user took over. Wait until they say go on.
    fn pause(&mut self) -> Result<()> {
        input::release_held();
        self.set_state(TaskState::Paused)?;
        if self.ask(&Question::Resume(TAKEOVER.into()), RESUME_LIMIT, || true)? {
            return self.set_state(TaskState::Planning);
        }
        Err(Error::TakenOver)
    }

    fn dispatch(&mut self, command: &Command, target: Option<WindowId>) -> Result<Outcome> {
        let closes = match command {
            Command::Window(WindowChange::Close) => self.app_of(target),
            _ => None,
        };
        let outcome = self.carry(command, target)?;
        if let Outcome::Done(_) | Outcome::Unconfirmed(_) = outcome {
            self.now.ran.push(command.clone());
            self.now.closed = closes;
        }
        if matches!(
            command,
            Command::OpenApp(_)
                | Command::OpenFolder(_)
                | Command::OpenSettings(_)
                | Command::OpenUrl(_)
        ) && matches!(outcome, Outcome::Done(_))
        {
            self.remember(window::foreground());
        }
        Ok(outcome)
    }

    fn carry(&mut self, command: &Command, target: Option<WindowId>) -> Result<Outcome> {
        #[cfg(test)]
        if self.stand_in.is_some() {
            return self.pretend(command);
        }
        match command {
            Command::OpenApp(name) => self.open_app(name),
            Command::OpenFolder(folder) => {
                self.begin_low_risk()?;
                let name = apps::launch_folder(*folder)?;
                self.mark_sent()?;
                self.await_front(&format!("{name} folder"), |w| {
                    w.class_name == "CabinetWClass" && w.title.starts_with(&name)
                })
            }
            Command::OpenSettings(page) => self.open_settings(*page),
            Command::OpenUrl(url) => {
                if let Some(outcome) = self.show_open_site(url)? {
                    return Ok(outcome);
                }
                self.begin_low_risk()?;
                apps::launch_url(url)?;
                self.mark_sent()?;
                self.await_browser(url)
            }
            Command::Search(words) => self.search(words),
            Command::Volume(change) => self.volume(*change),
            Command::ClickNumber(_) => Err(Error::failed(
                "numbers only work right after a list. Use: show numbers, then type the number.",
            )),
            Command::Click(name) => {
                let target = self.target(target)?;
                self.click_name(&target, name)
            }
            Command::Type(text) => {
                let target = self.target(target)?;
                self.type_text(&target, text)
            }
            Command::Press(combo) => {
                let target = self.target(target)?;
                self.press(&target, combo)
            }
            Command::Scroll(direction) => {
                let target = self.target(target)?;
                self.scroll(&target, *direction, None)
            }
            Command::ScrollToEnd(direction) => {
                let target = self.target(target)?;
                self.scroll_to_end(&target, *direction)
            }
            Command::Window(change) => {
                let target = self.target(target)?;
                self.change_window(&target, *change)
            }
            Command::ShowNumbers => {
                let target = self.target(target)?;
                Ok(Outcome::Numbers(self.screen.read(target.id)?))
            }
            Command::CloseApp(name) => self.close_app(name),
            Command::OpenFile { name, place } => self.open_file(name, *place),
            Command::CreateFolder { name, place } => self.create_folder(name, *place),
            Command::RunProject => self.run_project(target),
            Command::Time | Command::Date | Command::Battery | Command::Answer(_) => {
                self.tell(command)
            }
        }
    }

    /// Opening, scrolling and volume are always Low risk.
    fn begin_low_risk(&mut self) -> Result<()> {
        let cleared = Verdict::LOW.clear(true).ok_or_else(expired)?;
        self.begin_action(cleared)
    }

    fn target(&self, target: Option<WindowId>) -> Result<WindowInfo> {
        let id = target.or_else(window::foreground).ok_or_else(|| {
            Error::failed("no window is in front. Click the window you want and try again.")
        })?;
        let info = window::describe(id)?;
        safety::check_window(&info)?;
        if window::is_ours(id) {
            return Err(Error::failed(
                "click the window you want to use first, then open Hukum again.",
            ));
        }
        Ok(info)
    }

    /// The last check before acting: Esc, same window, and in front.
    fn confirm_target(&self, target: &WindowInfo) -> Result<()> {
        stop::check()?;
        if !window::exists(target.id) {
            return Err(Error::paused(
                "the target window closed. Open it and try again.",
            ));
        }
        if !window::in_front(target.id) {
            return Err(Error::paused(format!(
                "another window came to the front, so nothing more was sent to \"{}\". \
                 Go back to it and try again.",
                target.title
            )));
        }
        Ok(())
    }

    // ----- Clicking -----

    fn click_name(&mut self, target: &WindowInfo, name: &str) -> Result<Outcome> {
        let mut snapshot = self.screen.read(target.id)?;
        // The window may still be drawing. Looking again is harmless.
        let end = Instant::now() + LOOK_AGAIN_LIMIT;
        while router::match_control(name, &snapshot.controls) == Match::None && Instant::now() < end
        {
            stop::sleep(Duration::from_millis(100))?;
            snapshot = self.screen.read(target.id)?;
        }
        match router::match_control(name, &snapshot.controls) {
            // A partly read window may hide a second control with this name.
            Match::One(i) if !snapshot.complete => Ok(Outcome::Choices {
                message: format!(
                    "The window was too slow to read completely, so I cannot be sure about \
                     \"{name}\". Nothing was clicked."
                ),
                controls: vec![snapshot.controls[i].clone()],
                snapshot: Box::new(snapshot),
            }),
            Match::One(i) => {
                let control = snapshot.controls[i].clone();
                self.click_control(snapshot, control)
            }
            Match::Many(found) => Ok(Outcome::Choices {
                message: format!("\"{name}\" is not clear. Nothing was clicked."),
                controls: found
                    .into_iter()
                    .map(|i| snapshot.controls[i].clone())
                    .collect(),
                snapshot: Box::new(snapshot),
            }),
            Match::None => {
                // It may be further up or down.
                if let Some(control) = router::hidden_control(name, &snapshot.controls) {
                    self.screen.bring_into_view(&snapshot.controls[control])?;
                    stop::sleep(Duration::from_millis(300))?;
                    let snapshot = self.screen.read(target.id)?;
                    if let Match::One(i) = router::match_control(name, &snapshot.controls) {
                        let control = snapshot.controls[i].clone();
                        return self.click_control(snapshot, control);
                    }
                }
                if let Some(outcome) = self.click_drawn(target, name)? {
                    return Ok(outcome);
                }
                self.name_unknown = true;
                self.unknown = Some(name.to_string());
                Err(Error::failed(format!(
                    "I cannot see \"{name}\" in \"{}\". Use \"show numbers\" to see what is there.",
                    target.title
                )))
            }
        }
    }

    fn click_control(&mut self, mut before: Snapshot, mut control: Control) -> Result<Outcome> {
        let mut verdict = safety::check_click(&before.window, &control)?;
        if safety::is_answer(&control.name) {
            let (x, y) = control.bounds.center();
            let question = see::question_at(&before, &[], x, y);
            verdict = safety::with_question(verdict, &control.name, &question);
        }
        if self.said_to_click(&control.name) {
            verdict = verdict.named_by_user();
        }
        if self.is_unasked(&before, &control) {
            verdict = verdict.unasked();
        }
        let action = format!("click \"{}\"", control.name.trim());
        let ordered = self.was_ordered(&control.name);
        let (cleared, asked) = self.permission(&before.window.clone(), verdict, action, ordered)?;
        if asked {
            // The approval is for exactly what the user saw.
            let fresh = self.screen.read(before.window.id)?;
            let same = verify::find_again(&control, &fresh)
                .filter(|c| {
                    c.bounds.is_near(&control.bounds, 4)
                        && c.state == control.state
                        && c.enabled == control.enabled
                })
                .cloned();
            control = same.ok_or_else(expired)?;
            before = fresh;
        }
        let (before, control) = (&before, &control);
        let target = &before.window;
        let watch = self.watch(target);
        self.confirm_target(target)?;
        self.begin_action(cleared)?;
        let name = &control.name;
        let already = control.state.contains("selected");
        let how = self.screen.click(control, target)?;
        if let Clicked::NeedsMouse(x, y) = how {
            self.confirm_target(target)?;
            let Some(_way) = window::way_to(target.id, x, y) else {
                return Err(Error::failed(format!(
                    "another window covers \"{name}\". Move it away and try again."
                )));
            };
            input::click_at(x, y)?;
        }
        self.mark_sent()?;

        if how == Clicked::Focused {
            let id = target.id;
            let screen = &mut self.screen;
            let found = stop::wait_for(SETTLE_LIMIT, || {
                Ok(screen
                    .focus(id)?
                    .filter(|f| f.control.name == control.name)
                    .map(|_| ()))
            })?;
            return Ok(match found {
                Some(()) => Outcome::Done(format!("\"{name}\" is selected and ready for typing.")),
                None => unconfirmed_click(name),
            });
        }

        // These have one exact expected result.
        let exact = matches!(
            how,
            Clicked::Sent(Ability::Toggle | Ability::Expand | Ability::Select)
        );
        let watch = watch.as_ref().filter(|_| !exact);
        let watch = watch.map(|watch| (watch, control.bounds));
        let changed = self.wait_for_change(before, watch, |after| match how {
            Clicked::Sent(Ability::Toggle | Ability::Expand) => {
                verify::find_again(control, after).is_none_or(|c| c.state != control.state)
            }
            Clicked::Sent(Ability::Select) => {
                verify::find_again(control, after).is_none_or(|c| c.state.contains("selected"))
            }
            _ => verify::screen_changed(before, after),
        })?;
        Ok(if changed {
            // A file or folder in File Explorer. One click never opens it.
            let is_file = target.class_name == "CabinetWClass" && control.kind == "ListItem";
            let note = if is_file {
                "is selected, but not opened"
            } else if already && how == Clicked::Sent(Ability::Select) {
                "was already selected"
            } else {
                "was clicked and the window responded"
            };
            Outcome::Done(format!("\"{name}\" {note}."))
        } else if self
            .screen
            .focus(target.id)?
            .is_some_and(|f| f.is_text() && f.control.name == control.name)
        {
            // The cursor was in it before, so nothing looks different.
            Outcome::Done(format!("\"{name}\" is selected and ready for typing."))
        } else {
            unconfirmed_click(name)
        })
    }

    /// Take new snapshots until `test` passes. A closed window or a new
    /// dialog also counts as the change, and what `watch` can see, above all
    /// at the place next to it.
    fn wait_for_change(
        &mut self,
        before: &Snapshot,
        watch: Option<(&Watch, Bounds)>,
        test: impl Fn(&Snapshot) -> bool,
    ) -> Result<bool> {
        let id = before.window.id;
        let front = window::foreground();
        let screen = &mut self.screen;
        let found = stop::wait_for(SETTLE_LIMIT, || {
            if !window::is_open(id) {
                return Ok(Some(()));
            }
            let now = window::foreground();
            if now != front && now.is_some_and(|w| w != id && window::belongs_to(w, id)) {
                return Ok(Some(()));
            }
            if watch.is_some_and(|(watch, place)| watch.changed(Some(&place))) {
                return Ok(Some(()));
            }
            let after = screen.read(id)?;
            // A partly read window always looks different, so it proves nothing.
            Ok((after.complete == before.complete && test(&after)).then_some(()))
        })?;
        Ok(found.is_some())
    }

    // ----- Keyboard -----

    fn focused(&mut self, target: &WindowInfo) -> Result<Option<Focus>> {
        self.confirm_target(target)?;
        self.screen.focus(target.id)
    }

    /// Only digits and signs get here. They can do no more than a click on
    /// the same buttons.
    fn type_sum(&mut self, target: &WindowInfo, keys: &str) -> Result<Outcome> {
        let id = target.id;
        self.confirm_target(target)?;
        let before = self.screen.read(id)?;
        self.confirm_target(target)?;
        self.begin_low_risk()?;
        let budget = &self.budget;
        let (text, mut typed) = (keys.chars().collect::<Vec<_>>(), 0);
        input::type_text(&text, &mut typed, |_| {
            budget.check_time(Instant::now())?;
            if window::in_front(id) {
                return Ok(());
            }
            Err(Error::paused(
                "another window came to the front while typing, so I stopped. Part of the sum \
                 may be in Calculator.",
            ))
        })?;
        self.mark_sent()?;

        let wanted = intent::sum_result(keys);
        let screen = &mut self.screen;
        let mut shown = None;
        let found = stop::wait_for(SETTLE_LIMIT, || {
            let after = screen.read(id)?;
            shown = verify::calculator_shows(&after);
            Ok(match (wanted, shown) {
                (Some(wanted), Some(shown)) => verify::same_number(wanted, shown),
                _ => verify::screen_changed(&before, &after),
            }
            .then_some(()))
        })?;
        Ok(match (found, shown, wanted) {
            (Some(()), Some(shown), _) => Outcome::Done(format!("Calculator shows {shown}.")),
            (None, Some(shown), Some(wanted)) => Outcome::Unconfirmed(format!(
                "Calculator shows {shown}, but the result of {keys} is {wanted}. Please check."
            )),
            _ => Outcome::Unconfirmed(
                "The sum was sent, but I cannot read the display of Calculator.".into(),
            ),
        })
    }

    fn type_text(&mut self, target: &WindowInfo, text: &str) -> Result<Outcome> {
        if safety::is_calculator(target)
            && let Some(keys) = intent::sum_keys(text)
        {
            return self.type_sum(target, &keys);
        }
        let focus = self.focused(target)?.ok_or_else(|| {
            Error::failed("no text box is selected. Click inside the text box and try again.")
        })?;
        let verdict = safety::check_text_target(target, &focus)?;
        safety::check_text(text, focus.multiline)?;
        // "Write a poem": then the words of the AI are what the user wants.
        let ordered = self.was_ordered(text) || router::asks_to_write(&self.orders_text());
        let (cleared, _) = self.permission(
            target,
            verdict,
            format!("type \"{}\"", text.replace('\n', " [new line] ")),
            ordered,
        )?;
        let before = self.screen.focused_text(target.id)?;
        self.confirm_target(target)?;
        self.begin_action(cleared)?;

        if !self.screen.set_empty_text(target.id, text)? {
            self.type_with_keyboard(target, &focus, text)?;
        }
        self.mark_sent()?;

        let Some(before) = before else {
            return Ok(Outcome::Unconfirmed(
                "The text was sent, but this app does not let me read it back.".into(),
            ));
        };
        let id = target.id;
        let screen = &mut self.screen;
        let found = stop::wait_for(SETTLE_LIMIT, || {
            let after = screen.focused_text(id)?;
            Ok(after
                .filter(|after| verify::text_was_added(&before, after, text))
                .map(|_| ()))
        })?;
        Ok(match found {
            Some(()) => Outcome::Done("The text is there.".into()),
            None => Outcome::Unconfirmed(
                "The text was sent, but I cannot see it. Please check before typing it again."
                    .into(),
            ),
        })
    }

    /// Real key presses. If the user takes over, ask, then go on from the
    /// same character. Text is never typed twice.
    fn type_with_keyboard(&mut self, target: &WindowInfo, focus: &Focus, text: &str) -> Result<()> {
        let id = target.id;
        let text: Vec<char> = text.replace("\r\n", "\n").chars().collect();
        let mut typed = 0;
        // Chrome handles key presses in order, and shows them here much later.
        let mut echo = (focus.control.framework != "Chrome").then(Echo::default);
        loop {
            let (budget, screen) = (&self.budget, &mut self.screen);
            if let Some(echo) = &mut echo {
                echo.last = None;
            }
            let (start, mut at) = (typed, typed);
            let result = input::type_text(&text, &mut typed, |moment| {
                budget.check_time(Instant::now())?;
                at += usize::from(moment == Moment::Down);
                if let Some(echo) = &mut echo
                    && (moment == Moment::Down || echo.last.is_none())
                {
                    let sent = &text[start..at];
                    echo.wait(sent, || screen.text_before_caret(id))?;
                }
                if moment == Moment::Down {
                    return Ok(());
                }
                // Look before every character: a page can move the keyboard
                // to a password field at any moment.
                if window::in_front(id) && screen.focus(id)?.is_some_and(|f| same_place(&f, focus))
                {
                    return Ok(());
                }
                // A click elsewhere is reported by the hook a moment later.
                stop::sleep(Duration::from_millis(50))?;
                Err(Error::paused(FOCUS_LEFT))
            });
            match result {
                Err(Error::TakenOver) => {
                    self.pause().map_err(|error| match error {
                        Error::TakenOver => Error::paused(
                            "you used the mouse or keyboard, so I stopped typing. \
                             Part of the text may be there.",
                        ),
                        other => other,
                    })?;
                    window::activate(id)?;
                    // Let the user's last click take effect first.
                    stop::sleep(Duration::from_millis(150))?;
                    let now = self.focused(target)?;
                    if !now.is_some_and(|now| same_place(&now, focus)) {
                        return Err(Error::paused(
                            "a different place is selected now, so I did not type the rest. \
                             Part of the text may be there.",
                        ));
                    }
                    self.set_state(TaskState::Acting)?;
                }
                result => return result,
            }
        }
    }

    fn press(&mut self, target: &WindowInfo, combo: &KeyCombo) -> Result<Outcome> {
        let focus = self.focused(target)?;
        let verdict = safety::check_keys(target, focus.as_ref(), combo)?;
        let text = self.screen.focused_text(target.id)?;
        let action = match &focus {
            Some(f) => format!("press {} on \"{}\"", combo.label, f.control.name.trim()),
            None => format!("press {}", combo.label),
        };
        let names_file = |f: &Focus| safety::is_file_name(target, f);
        let saves = combo.label == "ctrl+s"
            || (combo.label == "enter" && focus.as_ref().is_some_and(names_file));
        let subject = if saves { "save" } else { &combo.label };
        let ordered = self.was_ordered(subject);
        let (cleared, _) = self.permission(target, verdict, action, ordered)?;
        let before = self.screen.read(target.id)?;
        // Time has passed, so make sure the keyboard is in the same place
        // and the text is still the text the user saw.
        let still = self.focused(target)?;
        let same = match (&focus, &still) {
            (Some(a), Some(b)) => same_place(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same || self.screen.focused_text(target.id)? != text {
            return Err(Error::paused(
                "the selected control or its text changed, so nothing was pressed. Try again.",
            ));
        }
        let watch = self.watch(target);
        self.confirm_target(target)?;
        self.begin_action(cleared)?;
        input::press(&combo.keys)?;
        self.mark_sent()?;

        let id = target.id;
        let label = &combo.label;
        let screen = &mut self.screen;
        let front = window::foreground();
        let changed = stop::wait_for(SETTLE_LIMIT, || {
            if window::foreground() != front || screen.focused_text(id)? != text {
                return Ok(Some(()));
            }
            if watch.as_ref().is_some_and(|watch| watch.changed(None)) {
                return Ok(Some(()));
            }
            Ok(verify::screen_changed(&before, &screen.read(id)?).then_some(()))
        })?;
        Ok(match changed {
            Some(()) => Outcome::Done(format!("{label} was pressed and the window responded.")),
            None => Outcome::Unconfirmed(format!(
                "{label} was pressed, but I saw no change. That can be normal, for example \
                 after copying."
            )),
        })
    }

    // ----- Scrolling and windows -----

    fn scroll(
        &mut self,
        target: &WindowInfo,
        direction: Direction,
        over: Option<&Control>,
    ) -> Result<Outcome> {
        let word = if direction == Direction::Up {
            "up"
        } else {
            "down"
        };
        let before = self.screen.read(target.id)?;
        let watch = self.watch(target);
        self.confirm_target(target)?;
        self.begin_low_risk()?;
        match self.screen.scroll(&before, direction, over)? {
            Scrolled::Moved => {
                self.mark_sent()?;
                return Ok(Outcome::Done(format!("Scrolled {word}.")));
            }
            Scrolled::AtEnd => {
                self.mark_sent()?;
                let end = if direction == Direction::Up {
                    "top"
                } else {
                    "bottom"
                };
                return Ok(Outcome::Done(format!("Already at the {end}.")));
            }
            Scrolled::Sent => {}
            Scrolled::NeedsWheel => {
                let (x, y) = window::bounds(target.id).center();
                self.confirm_target(target)?;
                let Some(_way) = window::way_to(target.id, x, y) else {
                    return Err(Error::failed(
                        "another window covers the middle of this one.",
                    ));
                };
                input::wheel_at(x, y, direction)?;
            }
        }
        self.mark_sent()?;
        let watch = watch.as_ref().map(|watch| (watch, Bounds::default()));
        let moved = self.wait_for_change(&before, watch, |after| {
            verify::screen_changed(&before, after)
        })?;
        Ok(if moved {
            Outcome::Done(format!("Scrolled {word}."))
        } else {
            Outcome::Unconfirmed(format!(
                "I tried to scroll {word} but saw no change. It may already be at the end."
            ))
        })
    }

    /// At once if the app can do that, and with the wheel if not.
    fn scroll_to_end(&mut self, target: &WindowInfo, direction: Direction) -> Result<Outcome> {
        let end = match direction {
            Direction::Up => "top",
            Direction::Down => "bottom",
        };
        let before = self.screen.read(target.id)?;
        self.confirm_target(target)?;
        self.begin_low_risk()?;
        let result = self.screen.scroll_to_end(&before, direction)?;
        self.mark_sent()?;
        match result {
            Scrolled::Moved => return Ok(Outcome::Done(format!("Scrolled to the {end}."))),
            Scrolled::AtEnd => return Ok(Outcome::Done(format!("Already at the {end}."))),
            Scrolled::Sent | Scrolled::NeedsWheel => {}
        }
        let (x, y) = window::bounds(target.id).center();
        for _ in 0..MOST_WHEEL_TURNS {
            self.confirm_target(target)?;
            let Some(_way) = window::way_to(target.id, x, y) else {
                return Err(Error::failed(
                    "another window covers the middle of this one.",
                ));
            };
            input::wheel_at(x, y, direction)?;
            std::thread::sleep(Duration::from_millis(40));
        }
        Ok(Outcome::Unconfirmed(format!(
            "I scrolled far towards the {end}, but this app does not say where the end is."
        )))
    }

    fn change_window(&mut self, target: &WindowInfo, change: WindowChange) -> Result<Outcome> {
        // The desktop and taskbar are windows too. Closing the desktop would
        // open the Windows shut-down box.
        if matches!(
            target.class_name.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return Err(Error::refused(
                "that is the desktop or taskbar. Click the window you want first.",
            ));
        }
        let id = target.id;
        let dialogs = window::owned_by(id).len();
        self.confirm_target(target)?;
        let cleared = Verdict::MEDIUM.clear(true).ok_or_else(expired)?;
        self.begin_action(cleared)?;
        window::request(id, change)?;
        self.mark_sent()?;
        let mut asked = false;
        let done = stop::wait_for(SETTLE_LIMIT, || {
            let done = match change {
                WindowChange::Minimize => window::is_minimized(id),
                WindowChange::Maximize => window::is_maximized(id),
                WindowChange::Close => !window::is_open(id),
            };
            asked = change == WindowChange::Close && window::owned_by(id).len() > dialogs;
            Ok((done || asked).then_some(()))
        })?;
        let word = match change {
            WindowChange::Minimize => "minimized",
            WindowChange::Maximize => "maximized",
            WindowChange::Close => "closed",
        };
        match (done, change) {
            (Some(()), _) if !asked => {
                Ok(Outcome::Done(format!("\"{}\" is {word}.", target.title)))
            }
            (_, WindowChange::Close) => Err(Error::paused(format!(
                "\"{}\" is still open. It may be asking about unsaved work. \
                 Please answer it yourself.",
                target.title
            ))),
            _ => Err(Error::failed(format!(
                "the window could not be {word}. Try it yourself."
            ))),
        }
    }

    // ----- Opening -----

    fn open_app(&mut self, name: &str) -> Result<Outcome> {
        let app = self.find_app(name)?;
        if let Some(open) = window::main_window(|id| app.owns(id)) {
            self.begin_low_risk()?;
            window::activate(open)?;
            self.mark_sent()?;
            return Ok(Outcome::Done(format!(
                "{} was already open. It is in front now.",
                app.name
            )));
        }
        self.begin_low_risk()?;
        apps::launch_app(&app)?;
        self.mark_sent()?;
        let found = stop::wait_for(OPEN_LIMIT, || Ok(window::main_window(|id| app.owns(id))))?;
        let Some(id) = found else {
            return Ok(Outcome::Unconfirmed(format!(
                "I asked Windows to open {}, but I cannot see its window yet.",
                app.name
            )));
        };
        window::activate(id)?;
        Ok(Outcome::Done(format!("{} is open.", app.name)))
    }

    fn open_settings(&mut self, page: SettingsPage) -> Result<Outcome> {
        // If Settings is in front already, only another page shows that it
        // worked.
        let front = window::foreground().and_then(|id| window::describe(id).ok());
        let before = match front.filter(is_settings) {
            Some(front) => Some(self.screen.read(front.id)?),
            None => None,
        };
        self.begin_low_risk()?;
        apps::launch_settings(page)?;
        self.mark_sent()?;
        let label = page.label();
        if let Some(before) = before
            && !self.wait_for_change(&before, None, |after| {
                verify::screen_changed(&before, after)
            })?
        {
            return Ok(Outcome::Unconfirmed(format!(
                "I asked Windows for the {label} settings, but the window looks the same. \
                 Perhaps they were open already."
            )));
        }
        self.await_front(&format!("{label} settings"), is_settings)
    }

    fn search(&mut self, words: &str) -> Result<Outcome> {
        self.begin_low_risk()?;
        apps::launch_url(&search_url(words))?;
        self.mark_sent()?;
        self.await_front(&format!("the search for \"{}\"", words.trim()), |w| {
            is_results_page(&w.title, words)
        })
    }

    /// Wait for the right window to be in front.
    fn await_front(&mut self, what: &str, test: impl Fn(&WindowInfo) -> bool) -> Result<Outcome> {
        let found = stop::wait_for(OPEN_LIMIT, || {
            let front = window::foreground().and_then(|id| window::describe(id).ok());
            if front.is_some_and(|w| test(&w)) {
                return Ok(Some(()));
            }
            // It may have opened behind another window.
            let behind = window::list()
                .into_iter()
                .find(|&id| window::describe(id).is_ok_and(|w| test(&w)));
            Ok(behind.and_then(|id| window::activate(id).ok()))
        })?;
        Ok(match found {
            Some(()) => Outcome::Done(format!("{what} is open.")),
            None => Outcome::Unconfirmed(format!(
                "I asked Windows to open {what}, but I cannot see it yet."
            )),
        })
    }

    /// The new page is seen as a browser with a new title. Windows may leave it
    /// behind the other windows, then it is brought to the front.
    fn await_browser(&mut self, url: &str) -> Result<Outcome> {
        let old: Vec<(WindowId, String)> = window::list()
            .into_iter()
            .map(|id| (id, window::title(id)))
            .collect();
        let is_new = |id: WindowId| {
            window::describe(id).is_ok_and(|w| {
                BROWSERS.contains(&w.exe.as_str()) && !old.contains(&(w.id, w.title))
            })
        };
        let opened = stop::wait_for(OPEN_LIMIT, || {
            if window::foreground().is_some_and(is_new) {
                return Ok(Some(()));
            }
            let behind = window::list().into_iter().find(|&id| is_new(id));
            Ok(behind.and_then(|id| window::activate(id).ok()))
        })?;
        Ok(match opened {
            Some(()) => Outcome::Done("Your browser opened a page.".into()),
            None => Outcome::Unconfirmed(format!("I asked your browser to open {url}.")),
        })
    }

    fn volume(&mut self, change: Volume) -> Result<Outcome> {
        let before = input::read_volume();
        if change == Volume::Unmute && before.is_some_and(|now| !now.muted) {
            return Ok(Outcome::Done("The sound is already on.".into()));
        }
        self.begin_low_risk()?;
        input::press_volume(change)?;
        self.mark_sent()?;
        let Some(before) = before else {
            return Ok(Outcome::Unconfirmed("The volume key was pressed.".into()));
        };
        let after = stop::wait_for(Duration::from_secs(1), || {
            Ok(input::read_volume().filter(|now| *now != before))
        })?;
        let percent = |level: f32| (level * 100.0).round();
        Ok(match after {
            Some(now) if now.muted => Outcome::Done("Sound is muted.".into()),
            Some(now) => Outcome::Done(format!("Volume is {}%.", percent(now.level))),
            None if matches!(change, Volume::To(_)) => {
                Outcome::Done(format!("Volume is {}%.", percent(before.level)))
            }
            None if change == Volume::Up && before.level >= 0.999 => {
                Outcome::Done("Volume is already at 100%.".into())
            }
            None if change == Volume::Down && before.level <= 0.001 => {
                Outcome::Done("Volume is already at 0%.".into())
            }
            None => Outcome::Unconfirmed(
                "The volume key was pressed, but the volume did not change.".into(),
            ),
        })
    }
}

/// Google titles its results "weather - Google Search". Checking for both
/// parts keeps a folder or note called "weather" from counting.
fn is_results_page(title: &str, words: &str) -> bool {
    let title = router::normalize(title);
    title
        .strip_prefix(&router::normalize(words))
        .is_some_and(|rest| rest.starts_with(" - google"))
}

fn expired() -> Error {
    Error::paused("the window changed, so the approval no longer counts. Try again.")
}

/// Waits until the app shows the last letter. An app that has fallen behind
/// (seen in Notepad) loses or mixes up letters that are sent too early.
#[derive(Default)]
struct Echo {
    /// The text before the typing mark when the last letter was sent.
    last: Option<String>,
    /// This app has shown a letter before, so the next ones must appear too.
    works: bool,
    off: bool,
}

impl Echo {
    /// Call it once before typing, then after every letter. `sent` ends with
    /// that letter, and `read` gives the text before the mark.
    fn wait(
        &mut self,
        sent: &[char],
        mut read: impl FnMut() -> Result<Option<String>>,
    ) -> Result<()> {
        if self.off {
            return Ok(());
        }
        let limit = if self.works {
            ECHO_LIMIT
        } else {
            FIRST_ECHO_LIMIT
        };
        let start = Instant::now();
        let end = start + limit;
        // Some apps correct the text or make a new line in their own way.
        let line = |c: char| if c == '\n' { '\r' } else { c };
        let tail: String = sent[sent.len().saturating_sub(12)..]
            .iter()
            .map(|&c| line(c))
            .collect();
        loop {
            stop::check()?;
            let now = read()?;
            let shown = now.as_ref().is_some_and(|now| {
                let now: String = now.chars().map(line).collect();
                now.ends_with(&tail)
            });
            let Some(last) = &self.last else {
                self.off = now.is_none() && !self.works;
                self.last = now;
                return Ok(());
            };
            // A long row of the same letter looks the same after one more.
            let same_letter = || {
                last.chars().count() >= BEFORE_CARET as usize
                    && last.chars().all(|c| last.starts_with(c))
            };
            // Seen in Notepad: a look while the text moves finds another text,
            // but not the letter yet. And a letter can be there already.
            let time = start.elapsed();
            let changed = now.as_ref() != Some(last);
            let arrived = if changed {
                shown || time > ODD_CHANGE
            } else {
                shown && time > ALREADY_THERE
            };
            if arrived || same_letter() {
                self.works |= now.is_some() && !same_letter();
                self.last = now;
                return Ok(());
            }
            if Instant::now() >= end {
                if self.works {
                    return Err(Error::paused(
                        "the app stopped showing what I type, so I stopped typing. \
                         Part of the text may be there.",
                    ));
                }
                self.off = true;
                return Ok(());
            }
            stop::sleep(Duration::from_millis(2))?;
        }
    }
}

/// Is the keyboard still in the same control?
/// The keyboard went elsewhere, and it was not the user.
fn is_settings(window: &WindowInfo) -> bool {
    window.class_name == "ApplicationFrameWindow"
        && window::app_id(window.id)
            .is_some_and(|id| id.to_lowercase().contains("immersivecontrolpanel"))
}

const FOCUS_LEFT: &str = "another window or text box was selected while typing, so I stopped. \
                          Part of the text may be there.";

fn same_place(a: &Focus, b: &Focus) -> bool {
    // File Explorer's rename box and Chrome's address bar change their size
    // while text goes in. That is fine if it is certainly the same control.
    let same_element = !a.element.is_empty() && a.element == b.element;
    let (a, b) = (&a.control, &b.control);
    // File Explorer names its rename box after the text in it.
    let named_by_text = same_element && a.class_name == "UIRenameTextElement";
    (a.name == b.name || named_by_text)
        && a.kind == b.kind
        && a.automation_id == b.automation_id
        && a.class_name == b.class_name
        && a.is_password == b.is_password
        && (same_element
            // Otherwise it may only grow up or down.
            || (a.bounds.left - b.bounds.left).abs() <= 4
                && (a.bounds.right - b.bounds.right).abs() <= 4
                && a.bounds.top < b.bounds.bottom
                && b.bounds.top < a.bounds.bottom)
}

fn unconfirmed_click(name: &str) -> Outcome {
    Outcome::Unconfirmed(format!(
        "\"{name}\" was clicked, but I saw no change. Please check."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_waits_until_the_app_shows_each_letter() {
        let answers = |list: &[Option<&str>]| {
            let mut list: Vec<_> = list.iter().map(|t| t.map(String::from)).collect();
            list.reverse();
            move || Ok(list.pop().expect("asked too often"))
        };
        // A slow app: "H" appears at the third look.
        let mut echo = Echo::default();
        echo.wait(&[], answers(&[Some("")])).unwrap();
        echo.wait(&['H'], answers(&[Some(""), Some(""), Some("H")]))
            .unwrap();
        assert!(echo.works);
        assert_eq!(echo.last.as_deref(), Some("H"));

        // A long row of one letter always looks the same.
        let row = "-".repeat(BEFORE_CARET as usize);
        let mut echo = Echo::default();
        echo.wait(&[], answers(&[Some(&row)])).unwrap();
        echo.wait(&['-'], answers(&[Some(&row)])).unwrap();

        // An app that cannot say is not asked again.
        let mut echo = Echo::default();
        echo.wait(&[], answers(&[None])).unwrap();
        echo.wait(&['H'], answers(&[])).unwrap();

        // An app that never shows the first letter is not waited for.
        let mut echo = Echo::default();
        echo.wait(&[], || Ok(Some(String::new()))).unwrap();
        echo.wait(&['H'], || Ok(Some(String::new()))).unwrap();
        assert!(echo.off);

        // Another part of the text is no sign of the letter.
        let mut echo = Echo::default();
        echo.wait(&[], answers(&[Some("new. x")])).unwrap();
        echo.wait(&['H'], answers(&[Some("w. x"), Some("w. xH")]))
            .unwrap();
        assert_eq!(echo.last.as_deref(), Some("w. xH"));
        // It was there before the first look.
        echo.wait(&['H'], || Ok(Some("w. xH".into()))).unwrap();
    }

    #[test]
    fn a_text_box_may_change_size_only_if_it_is_the_same_one() {
        let before = Focus {
            control: crate::types::testing::control(0, "Edit", "Name"),
            element: vec![42, 7],
            ancestors: Vec::new(),
            read_only: false,
            multiline: false,
        };
        let mut after = before.clone();
        after.control.bounds.right += 60;
        assert!(same_place(&before, &after));
        after.element = vec![42, 8];
        assert!(!same_place(&before, &after), "another control");
        let mut renamed = before.clone();
        renamed.control.name = "N".into();
        assert!(!same_place(&before, &renamed), "a new label");
        let mut rename_box = before.clone();
        rename_box.control.class_name = "UIRenameTextElement".into();
        renamed.control.class_name = "UIRenameTextElement".into();
        assert!(same_place(&rename_box, &renamed));
        let mut password = before.clone();
        password.control.is_password = true;
        assert!(!same_place(&before, &password));
        let (mut a, mut b) = (before.clone(), after);
        (a.element, b.element) = (Vec::new(), Vec::new());
        assert!(!same_place(&a, &b), "no numbers, so be strict");
    }

    #[test]
    fn only_the_right_results_page_counts() {
        assert!(is_results_page(
            "weather - Google Search - Google Chrome",
            "Weather "
        ));
        assert!(!is_results_page("weather", "weather"));
        assert!(!is_results_page("weather - Notepad", "weather"));
        assert!(!is_results_page("weather today - Google Search", "weather"));
        assert!(!is_results_page("New Tab - Google Chrome", "weather"));
    }
}
