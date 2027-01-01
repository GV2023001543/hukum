//! Does each part of the local AI really work? After every start each one gets
//! a small real task: a request for the words, a recording for the ears, and a
//! picture for the eyes. A file that is there proves nothing.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hukum_core::brain::local;
use hukum_core::engine::{self, Engine, State};
use hukum_core::log;
use hukum_core::models;
use hukum_core::types::Result;
use hukum_core::voice::better;
use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::{Hukum, lock, said};

/// A part that does not answer gets a fresh engine, but not for ever.
const NEW_STARTS: u32 = 2;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Row {
    /// "ai", "ears" or "eyes", as in the downloads.
    part: &'static str,
    /// "off", "starting", "testing", "works" or "broken".
    state: &'static str,
    text: String,
    /// When it worked last, in seconds since 1970, and how long it took.
    at: u64,
    milliseconds: u64,
}

type Test = fn(&Arc<Engine>) -> Result<()>;

#[derive(Default)]
pub struct Parts {
    rows: Mutex<Vec<Row>>,
    again: [AtomicBool; 3],
}

impl Parts {
    /// The user wants to know it now.
    pub fn test_again(&self) {
        self.again
            .iter()
            .for_each(|again| again.store(true, SeqCst));
    }

    pub fn rows(&self) -> Vec<Row> {
        lock(&self.rows).clone()
    }

    fn set(&self, row: Row) {
        let mut rows = lock(&self.rows);
        match rows.iter_mut().find(|old| old.part == row.part) {
            Some(old) => *old = row,
            None => rows.push(row),
        }
    }
}

pub fn start(app: &AppHandle) {
    let hukum = app.state::<Hukum>();
    let think: &[(&str, Test)] = &[("ai", local::check_words), ("eyes", local::check_eyes)];
    let hear: &[(&str, Test)] = &[("ears", better::check)];
    watch(app, 0, Arc::clone(&hukum.engine), think);
    let look: &[(&str, Test)] = &[("eyes", local::check_sight)];
    watch(app, 1, Arc::clone(&hukum.hearing), hear);
    watch(app, 2, Arc::clone(&hukum.sight), look);
}

fn watch(
    app: &AppHandle,
    number: usize,
    engine: Arc<Engine>,
    parts: &'static [(&'static str, Test)],
) {
    let app = app.clone();
    std::thread::spawn(move || {
        let hukum = app.state::<Hukum>();
        let all = &hukum.parts;
        let (mut tested, mut starts) = (None, 0);
        loop {
            std::thread::sleep(Duration::from_millis(700));
            let status = engine.status();
            if status.state != State::Ready {
                tested = None;
                if number == 2 && status.state == State::Missing {
                    // Until Holo is here, the other model may have eyes.
                    continue;
                }
                let state = if status.state == State::Starting {
                    "starting"
                } else {
                    "off"
                };
                let text = said(hukum_core::types::Error::failed(engine::explain(
                    &status.state,
                )));
                for (part, _) in parts {
                    if number == 0 && *part == "eyes" && models::seeing().is_some() {
                        continue;
                    }
                    all.set(Row {
                        part,
                        state,
                        text: text.clone(),
                        ..Row::default()
                    });
                }
                continue;
            }
            let asked = all.again[number].load(SeqCst);
            // A task of the user comes first.
            if (tested == status.pid && !asked) || hukum.worker.busy.load(SeqCst) {
                continue;
            }
            all.again[number].store(false, SeqCst);
            tested = status.pid;
            let mut good = true;
            for (part, test) in parts {
                if *part == "eyes" && !status.sees {
                    continue;
                }
                good &= run(all, &engine, part, *test);
            }
            if good {
                starts = 0;
            } else if starts < NEW_STARTS {
                starts += 1;
                log::engine("does not answer, new start");
                engine.restart();
            }
        }
    });
}

fn run(all: &Parts, engine: &Arc<Engine>, part: &'static str, test: Test) -> bool {
    all.set(Row {
        part,
        state: "testing",
        ..Row::default()
    });
    let start = Instant::now();
    let result = test(engine);
    let took = start.elapsed();
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let works = result.is_ok();
    log::part(part, works, took);
    all.set(Row {
        part,
        state: if works { "works" } else { "broken" },
        text: result.err().map(said).unwrap_or_default(),
        at: now.map_or(0, |now| now.as_secs()),
        milliseconds: took.as_millis() as u64,
    });
    works
}
