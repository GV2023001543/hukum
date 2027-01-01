//! The files of the local AI, its words, its eyes and its ears: get them, check
//! them, repair them, delete them. They come by themselves right after the
//! installation, and a lost connection is tried again, until the user says no.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hukum_core::engine::{self, Engine};
use hukum_core::models::{self, HEARING, Model};
use hukum_core::types::Result;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{Hukum, Reply, lock, said, stage};

pub struct Item {
    /// The ears have two files, but that is nothing the user has to know.
    files: Vec<&'static Model>,
    busy: AtomicBool,
    checking: AtomicBool,
    cancel: AtomicBool,
    received: AtomicU64,
    problem: Mutex<String>,
}

impl Item {
    fn is_ready(&self) -> bool {
        self.files.iter().all(|file| file.is_ready())
    }

    fn size(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }

    fn here(&self) -> u64 {
        self.files.iter().map(|file| file.received()).sum()
    }
}

/// First the words, because Hukum already works with them, then the ears and
/// the eyes.
#[derive(Clone)]
pub struct Downloads(Arc<[Item]>);

/// Before a failed download is tried again.
const AGAIN: Duration = Duration::from_secs(45);

impl Default for Downloads {
    fn default() -> Self {
        let item = |files: Vec<&'static Model>| {
            let item = Item {
                files,
                busy: AtomicBool::new(false),
                checking: AtomicBool::new(false),
                cancel: AtomicBool::new(false),
                received: AtomicU64::new(0),
                problem: Mutex::default(),
            };
            item.received.store(item.here(), SeqCst);
            item
        };
        let wanted = models::wanted();
        let mut all = vec![item(vec![&wanted.ai])];
        if models::wants_hearing() {
            all.push(item(vec![&HEARING.ai, &HEARING.eyes]));
        }
        all.push(item(vec![&wanted.eyes]));
        Self(all.into())
    }
}

#[derive(Clone, Serialize)]
pub struct Shown {
    id: usize,
    /// What it is for: "ai", "ears" or "eyes".
    part: &'static str,
    /// Which model fits this computer.
    title: &'static str,
    /// Where it goes, and the free space there.
    drive: String,
    free: u64,
    /// Free space that is needed now.
    needs: u64,
    size: u64,
    received: u64,
    ready: bool,
    busy: bool,
    checking: bool,
    problem: String,
}

impl Downloads {
    pub fn is_complete(&self) -> bool {
        self.0.iter().all(|item| item.is_ready())
    }

    fn shown(&self) -> Vec<Shown> {
        let (drive, free) = models::drive().unwrap_or_default();
        self.0
            .iter()
            .enumerate()
            .map(|(id, item)| {
                let ready = item.is_ready();
                let cannot = match engine::check_computer() {
                    Err(error) if !ready => said(error),
                    _ => String::new(),
                };
                let problem = lock(&item.problem).clone();
                Shown {
                    id,
                    part: match item.files[0].name {
                        "local AI" => "ai",
                        "ears" => "ears",
                        _ => "eyes",
                    },
                    title: item.files[0].title,
                    drive: drive.clone(),
                    free,
                    needs: item.files.iter().map(|file| file.needs()).sum(),
                    size: item.size(),
                    received: item.received.load(SeqCst),
                    ready,
                    busy: item.busy.load(SeqCst),
                    checking: item.checking.load(SeqCst),
                    problem: if problem.is_empty() { cannot } else { problem },
                }
            })
            .collect()
    }

    fn tell(&self, app: &AppHandle) {
        let shown = self.shown();
        for page in ["settings", "setup"] {
            let _ = app.emit_to(page, "models", shown.clone());
        }
    }

    /// Gets what is missing, now and after every lost connection.
    pub fn start(&self, app: &AppHandle) {
        let (all, app) = (self.clone(), app.clone());
        std::thread::spawn(move || {
            loop {
                // Also files of an earlier version, once they are not needed.
                models::remove_unused();
                let wanted = lock(&app.state::<Hukum>().choices).get_models;
                if wanted && all.is_complete() {
                    return;
                }
                // One after the other, or both would be slow.
                let busy = all.0.iter().any(|item| item.busy.load(SeqCst));
                let missing = all.0.iter().position(|item| !item.is_ready());
                if let Some(id) = missing
                    && wanted
                    && !busy
                    && engine::check_computer().is_ok()
                {
                    let _ = all.work(&app, id, get);
                }
                let next = Instant::now() + AGAIN;
                while Instant::now() < next {
                    std::thread::sleep(Duration::from_secs(1));
                    // The next file does not have to wait.
                    if missing.is_some_and(|id| all.0[id].is_ready()) {
                        break;
                    }
                }
            }
        });
    }

    /// Runs on its own thread. Only one job for each file at a time.
    fn work(
        &self,
        app: &AppHandle,
        id: usize,
        job: impl FnOnce(&Item, &dyn Fn()) -> Result<()> + Send + 'static,
    ) -> Reply<()> {
        let item = self.0.get(id).ok_or("There is no such file.")?;
        if item.busy.swap(true, SeqCst) {
            return Ok(());
        }
        item.cancel.store(false, SeqCst);
        lock(&item.problem).clear();
        let (all, app) = (self.clone(), app.clone());
        std::thread::spawn(move || {
            let item = &all.0[id];
            all.tell(&app);
            let result = job(item, &|| all.tell(&app));
            // A cancelled download is not a problem.
            if let Err(error) = result
                && !item.cancel.load(SeqCst)
            {
                *lock(&item.problem) = said(error);
            }
            item.received.store(item.here(), SeqCst);
            item.checking.store(false, SeqCst);
            item.busy.store(false, SeqCst);
            all.tell(&app);
            app.state::<Hukum>().engine.try_again();
            app.state::<Hukum>().hearing.try_again();
            stage::tell(&app, "changed", ());
        });
        Ok(())
    }
}

fn get(item: &Item, tell: &dyn Fn()) -> Result<()> {
    engine::check_computer()?;
    let mut last = Instant::now();
    let mut before = 0;
    for file in &item.files {
        file.download(&item.cancel, &mut |bytes| {
            item.received.store(before + bytes, SeqCst);
            // At the end comes the check, which takes a few seconds.
            let checking = bytes >= file.size;
            if checking != item.checking.swap(checking, SeqCst)
                || last.elapsed() > Duration::from_millis(200)
            {
                last = Instant::now();
                tell();
            }
        })?;
        before += file.size;
    }
    Ok(())
}

// ----- What the pages ask for -----

#[tauri::command]
pub fn models_state(hukum: State<Hukum>) -> Vec<Shown> {
    hukum.downloads.shown()
}

#[tauri::command]
pub fn model_get(app: AppHandle, hukum: State<Hukum>, id: usize) -> Reply<()> {
    let _ = hukum.change(|choices| choices.get_models = true);
    hukum.downloads.work(&app, id, get)
}

#[tauri::command]
pub fn model_cancel(hukum: State<Hukum>, id: usize) {
    let _ = hukum.change(|choices| choices.get_models = false);
    if let Some(item) = hukum.downloads.0.get(id) {
        item.cancel.store(true, SeqCst);
    }
}

/// Check the whole file, and get it again if it is damaged.
#[tauri::command]
pub fn model_repair(app: AppHandle, hukum: State<Hukum>, id: usize) -> Reply<()> {
    let engines = [Arc::clone(&hukum.engine), Arc::clone(&hukum.hearing)];
    hukum.downloads.work(&app, id, move |item, tell| {
        item.checking.store(true, SeqCst);
        tell();
        let broken: Vec<_> = item.files.iter().filter(|f| !f.is_intact()).collect();
        if broken.is_empty() {
            return Ok(());
        }
        rest(&engines, || {
            broken.iter().try_for_each(|file| file.delete())?;
            get(item, tell)
        })
    })
}

#[tauri::command]
pub fn model_delete(app: AppHandle, hukum: State<Hukum>, id: usize) -> Reply<()> {
    let _ = hukum.change(|choices| choices.get_models = false);
    let engines = [Arc::clone(&hukum.engine), Arc::clone(&hukum.hearing)];
    hukum.downloads.work(&app, id, move |item, _| {
        rest(&engines, || {
            let result = item.files.iter().try_for_each(|file| file.delete());
            // Not an older one instead. The user wants the room.
            models::remove_others();
            result
        })
    })
}

/// While the engines are off, their files can be changed.
fn rest<T>(engines: &[Arc<Engine>], work: impl FnOnce() -> T) -> T {
    engines.iter().for_each(|engine| engine.set_wanted(false));
    let result = work();
    engines.iter().for_each(|engine| engine.set_wanted(true));
    result
}

/// The setup window was closed with its button.
#[tauri::command]
pub fn setup_seen(hukum: State<Hukum>) -> Reply<()> {
    hukum
        .change(|choices| choices.setup_seen = true)
        .map_err(said)
}
