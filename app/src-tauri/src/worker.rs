//! One thread owns the agent and does one job at a time. The interface only
//! sends jobs and shows results.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{self, Sender};

use hukum_core::brain::Brain;
use hukum_core::brain::local::{self, Local};
use hukum_core::brain::remote::{Chain, Remote};
use hukum_core::brain::services::{Checked, Id};
use hukum_core::commands::{Command, parse};
use hukum_core::engine::Engine;
use hukum_core::eyes::Eyes;
use hukum_core::history::{History, Level};
use hukum_core::memory::Memories;
use hukum_core::memory::learn::Learner;
use hukum_core::privacy::{Choices, Gate};
use hukum_core::prompt::Who;
use hukum_core::types::{Control, Snapshot, WindowId, plain};
use hukum_core::{Agent, Brains, Error, Outcome, Result, stop, window};
use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::prompt::{AppPrompt, Waiting};

pub enum Job {
    Run {
        text: String,
        target: Option<WindowId>,
        by_voice: bool,
        /// What was heard, if the user corrected it in the bar.
        heard: Option<String>,
    },
    /// A number from the last list.
    Pick { number: usize, by_voice: bool },
    /// Forget the earlier questions.
    Forget,
    /// What can this service do?
    Test(Id, Sender<Result<Checked>>),
    /// Which models does it have?
    Models(Id, Sender<Result<Vec<String>>>),
    /// Does this key of H Company work? By its number.
    TestKey(u32, Sender<Result<()>>),
}

#[derive(Clone, Serialize)]
pub struct Choice {
    number: usize,
    name: String,
    kind: String,
    enabled: bool,
}

/// What the bar shows at the end.
#[derive(Clone, Serialize)]
pub struct Shown {
    pub state: &'static str,
    pub message: String,
    pub choices: Vec<Choice>,
    /// Who did it, for a note about what a small AI can get wrong.
    level: Level,
    /// Which other AI helped, if one did.
    by: Option<Who>,
}

type List = Option<(Snapshot, Vec<Control>)>;

pub struct Worker {
    pub jobs: Sender<Job>,
    pub busy: Arc<AtomicBool>,
    /// The user spoke, so Hukum may speak too.
    pub by_voice: Arc<AtomicBool>,
    /// "Which one?" is open.
    pub has_list: Arc<AtomicBool>,
}

pub fn start(
    app: AppHandle,
    gate: Arc<Gate>,
    [engine, sight]: [Arc<Engine>; 2],
    waiting: Arc<Waiting>,
    [never_ask, may_look]: [Arc<AtomicBool>; 2],
    eyes: Eyes,
    (memories, learner): (Memories, Learner),
) -> Worker {
    let (jobs, inbox) = mpsc::channel::<Job>();
    let busy = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&busy);
    let (by_voice, has_list) = (Arc::<AtomicBool>::default(), Arc::<AtomicBool>::default());
    let (voice_flag, list_flag) = (Arc::clone(&by_voice), Arc::clone(&has_list));
    let _ = std::thread::Builder::new()
        .name("hukum-worker".into())
        .spawn(move || {
            let new_agent = || {
                let mut agent = Agent::with_prompt(Box::new(AppPrompt {
                    app: app.clone(),
                    waiting: Arc::clone(&waiting),
                }))?;
                agent.never_ask = Arc::clone(&never_ask);
                agent.may_look = Arc::clone(&may_look);
                agent.eyes = eyes.clone();
                agent.memories = memories.clone();
                agent.learner = learner.clone();
                Ok(agent)
            };
            let mut agent: Result<Agent> = new_agent();
            let mut local = Local::with_sight(engine, sight);
            let mut list: List = None;
            while let Ok(job) = inbox.recv() {
                let by_voice = matches!(
                    job,
                    Job::Run { by_voice: true, .. } | Job::Pick { by_voice: true, .. }
                );
                voice_flag.store(by_voice, SeqCst);
                match job {
                    Job::Test(id, tx) => {
                        let tested =
                            with_service(&app, id, &gate, |service| service.check(&mut |_| {}));
                        let _ = tx.send(tested);
                        flag.store(false, SeqCst);
                        continue;
                    }
                    Job::TestKey(number, tx) => {
                        let done = with_service(&app, Id::Holo, &gate, |service| {
                            service.use_key(number)?;
                            // Nothing about the user, and it costs nothing.
                            service.models(&mut |_| {}).map(drop)
                        });
                        let _ = tx.send(done);
                        flag.store(false, SeqCst);
                        continue;
                    }
                    Job::Models(id, tx) => {
                        let names =
                            with_service(&app, id, &gate, |service| service.models(&mut |_| {}));
                        let _ = tx.send(names);
                        flag.store(false, SeqCst);
                        continue;
                    }
                    Job::Forget => {
                        if let Ok(agent) = &mut agent {
                            agent.forget_talk();
                        }
                        list = None;
                        flag.store(false, SeqCst);
                        continue;
                    }
                    _ => {}
                }
                // The mark of the last answer is old now.
                crate::frame::hide(&app);
                let mut level = Level::BuiltIn;
                let mut by = None;
                let mut broken = false;
                let result = match &mut agent {
                    Ok(agent) => {
                        agent.by_voice = by_voice;
                        // One broken task must not end Hukum.
                        let done = catch_unwind(AssertUnwindSafe(|| {
                            work(
                                agent,
                                job,
                                &choices(&app),
                                &gate,
                                local.as_mut().ok(),
                                &mut list,
                            )
                        }));
                        level = agent.summary.level;
                        by = agent
                            .summary
                            .by
                            .clone()
                            .filter(|who| who.name != local::NAME);
                        if let Some(path) = History::default_path() {
                            // The task is over, so this must not change its result.
                            let _ = History::open(&path).and_then(|h| h.add(&agent.summary));
                        }
                        done.unwrap_or_else(|_| {
                            broken = true;
                            Err(Error::failed(
                                "something in Hukum broke, so the task ended. Check what was \
                                 done, then try again.",
                            ))
                        })
                    }
                    Err(error) => Err(error.clone()),
                };
                if broken || agent.is_err() {
                    agent = new_agent();
                }
                let shown = show(result, &mut list, level, by);
                list_flag.store(list.is_some(), SeqCst);
                crate::finished(&app, shown, by_voice);
                flag.store(false, SeqCst);
            }
        });
    Worker {
        jobs,
        busy,
        by_voice,
        has_list,
    }
}

fn choices(app: &AppHandle) -> Choices {
    crate::lock(&app.state::<crate::Hukum>().choices).clone()
}

/// For the buttons in Settings. Esc stops this too.
fn with_service<T>(
    app: &AppHandle,
    id: Id,
    gate: &Arc<Gate>,
    work: impl FnOnce(&mut Remote) -> Result<T>,
) -> Result<T> {
    let _task = stop::begin_task()?;
    let all = choices(app).services;
    let mut service = Remote::new(id, &all, Arc::clone(gate))?.ok_or_else(|| {
        Error::failed(if id == Id::Custom {
            "give the address of the service first."
        } else {
            "no key is saved yet."
        })
    })?;
    work(&mut service)
}

fn work(
    agent: &mut Agent,
    job: Job,
    choices: &Choices,
    gate: &Arc<Gate>,
    local: Option<&mut Local>,
    list: &mut List,
) -> Result<Outcome> {
    let _task = stop::begin_task()?;
    let (text, target) = match job {
        Job::Run {
            text,
            target,
            heard,
            ..
        } => {
            agent.heard = heard;
            (text, target)
        }
        Job::Pick { number, .. } => return pick(agent, number, list),
        Job::Test(..) | Job::Models(..) | Job::TestKey(..) | Job::Forget => {
            return Err(Error::failed("that is not a task."));
        }
    };
    if let Ok(Command::ClickNumber(number)) = parse(&text) {
        return pick(agent, number, list);
    }
    *list = None;
    // The bar had the keyboard, so go back to the user's window first.
    if let Some(target) = target {
        let _ = window::activate(target);
    }
    let mut others = Chain::new(choices, gate)?;
    let brains = Brains {
        local: local.map(|local| local as &mut dyn Brain),
        cloud: others.as_mut().map(|chain| chain as &mut dyn Brain),
        cloud_first: choices.cloud_first,
        ..Brains::default()
    };
    agent.handle(&text, target, brains)
}

/// Numbers belong to one snapshot, so a list works only once.
fn pick(agent: &mut Agent, number: usize, list: &mut List) -> Result<Outcome> {
    let (snapshot, controls) = list
        .take()
        .ok_or_else(|| Error::failed("there is no list now. Use: show numbers."))?;
    let control = number
        .checked_sub(1)
        .and_then(|i| controls.get(i))
        .ok_or_else(|| Error::failed(format!("there is no number {number} in the list.")))?;
    agent.click_listed(&snapshot, control)
}

fn show(result: Result<Outcome>, list: &mut List, level: Level, by: Option<Who>) -> Shown {
    let (state, message) = match result {
        Ok(Outcome::Done(message)) => ("Done", message),
        Ok(Outcome::Answer(message)) => ("Answer", message),
        Ok(Outcome::Unconfirmed(message)) => ("Please check", message),
        Ok(Outcome::Choices {
            message,
            controls,
            snapshot,
        }) => {
            *list = Some((*snapshot, controls));
            ("Which one?", message)
        }
        Ok(Outcome::Numbers(snapshot)) => {
            let controls = snapshot.useful().into_iter().cloned().collect();
            *list = Some((snapshot, controls));
            ("Which one?", "Pick what to click.".into())
        }
        Err(Error::TakenOver) => ("Paused", "You used the mouse or keyboard.".into()),
        Err(Error::Stopped) => ("Stopped", "Nothing more will be done.".into()),
        Err(error) => {
            let state = match error {
                Error::Failed(_) => "Failed",
                Error::Refused(_) => "Not allowed",
                _ => "Paused",
            };
            (state, crate::said(error))
        }
    };
    let choices = list.iter().flat_map(|(_, controls)| controls);
    Shown {
        state,
        message,
        level,
        by,
        choices: choices
            .enumerate()
            .map(|(i, c)| Choice {
                number: i + 1,
                name: plain(c.name.trim()),
                kind: c.kind.clone(),
                enabled: c.enabled,
            })
            .collect(),
    }
}
