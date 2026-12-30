//! One thread owns the agent and does one job at a time. The interface only
//! sends jobs and shows results.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{self, Sender};

use hukum_core::brain::{Brain, holo::Holo, qwen::Qwen};
use hukum_core::commands::{Command, parse};
use hukum_core::history::History;
use hukum_core::privacy::Gate;
use hukum_core::types::{Control, Snapshot, WindowId, plain};
use hukum_core::{Agent, Brains, Error, Outcome, Result, keys, stop, window};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::prompt::{AppPrompt, Waiting};

pub enum Job {
    Run {
        text: String,
        target: Option<WindowId>,
    },
    /// A number from the last list.
    Pick(usize),
    TestKey(Sender<Result<()>>),
}

#[derive(Clone, Serialize)]
struct Choice {
    number: usize,
    name: String,
    kind: String,
    enabled: bool,
}

/// What the bar shows at the end.
#[derive(Clone, Serialize)]
pub struct Shown {
    state: &'static str,
    message: String,
    choices: Vec<Choice>,
}

type List = Option<(Snapshot, Vec<Control>)>;

pub struct Worker {
    pub jobs: Sender<Job>,
    pub busy: Arc<AtomicBool>,
}

pub fn start(app: AppHandle, gate: Arc<Gate>, waiting: Arc<Waiting>) -> Worker {
    let (jobs, inbox) = mpsc::channel::<Job>();
    let busy = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&busy);
    std::thread::spawn(move || {
        let prompt = AppPrompt {
            app: app.clone(),
            waiting,
        };
        let mut agent = Agent::with_prompt(Box::new(prompt));
        let mut qwen = Qwen::new(Arc::clone(&gate));
        let mut list: List = None;
        while let Ok(job) = inbox.recv() {
            if let Job::TestKey(tx) = job {
                let _ = tx.send(test_key(&gate));
                flag.store(false, SeqCst);
                continue;
            }
            let result = match &mut agent {
                Ok(agent) => {
                    let result = work(agent, job, &gate, qwen.as_mut().ok(), &mut list);
                    if let Some(path) = History::default_path() {
                        // The task is over, so this must not change its result.
                        let _ = History::open(&path).and_then(|h| h.add(&agent.summary));
                    }
                    result
                }
                Err(error) => Err(error.clone()),
            };
            flag.store(false, SeqCst);
            let shown = show(result, &mut list);
            crate::finished(&app, !shown.choices.is_empty());
            let _ = app.emit_to("bar", "result", shown);
        }
    });
    Worker { jobs, busy }
}

fn test_key(gate: &Arc<Gate>) -> Result<()> {
    let key = keys::load()?.ok_or_else(|| Error::failed("no key is saved yet."))?;
    let _task = stop::begin_task()?;
    Holo::new(Arc::clone(gate), key)?.test_key(&mut |_| {})
}

fn work(
    agent: &mut Agent,
    job: Job,
    gate: &Arc<Gate>,
    qwen: Option<&mut Qwen>,
    list: &mut List,
) -> Result<Outcome> {
    let _task = stop::begin_task()?;
    let (text, target) = match job {
        Job::Run { text, target } => (text, target),
        Job::Pick(number) => return pick(agent, number, list),
        Job::TestKey(_) => return Err(Error::failed("that is not a task.")),
    };
    if let Ok(Command::ClickNumber(number)) = parse(&text) {
        return pick(agent, number, list);
    }
    *list = None;
    // The bar had the keyboard, so go back to the user's window first.
    if let Some(target) = target {
        let _ = window::activate(target);
    }
    let mut holo = match keys::load()? {
        Some(key) => Some(Holo::new(Arc::clone(gate), key)?),
        None => None,
    };
    let brains = Brains {
        local: qwen.map(|q| q as &mut dyn Brain),
        cloud: holo.as_mut().map(|h| h as &mut dyn Brain),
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

fn show(result: Result<Outcome>, list: &mut List) -> Shown {
    let (state, message) = match result {
        Ok(Outcome::Done(message)) => ("Done", message),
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
