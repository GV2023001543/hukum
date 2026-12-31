//! The two files of the local AI, its words and its eyes: get them, check
//! them, repair them, delete them. They come by themselves right after the
//! installation, and a lost connection is tried again, until the user says no.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hukum_core::engine;
use hukum_core::models::{self, Model};
use hukum_core::types::Result;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{Hukum, Reply, lock, said, stage};

pub struct Item {
    model: &'static Model,
    busy: AtomicBool,
    checking: AtomicBool,
    cancel: AtomicBool,
    received: AtomicU64,
    problem: Mutex<String>,
}

/// First the words, because Hukum already works with them, then the eyes.
#[derive(Clone)]
pub struct Downloads(Arc<[Item; 2]>);

/// Before a failed download is tried again.
const AGAIN: Duration = Duration::from_secs(45);

impl Default for Downloads {
    fn default() -> Self {
        let item = |model: &'static Model| Item {
            model,
            busy: AtomicBool::new(false),
            checking: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            received: AtomicU64::new(model.received()),
            problem: Mutex::default(),
        };
        let wanted = models::wanted();
        Self(Arc::new([item(&wanted.ai), item(&wanted.eyes)]))
    }
}

#[derive(Clone, Serialize)]
pub struct Shown {
    id: usize,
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
        self.0.iter().all(|item| item.model.is_ready())
    }

    fn shown(&self) -> Vec<Shown> {
        let (drive, free) = models::drive().unwrap_or_default();
        self.0
            .iter()
            .enumerate()
            .map(|(id, item)| {
                let ready = item.model.is_ready();
                let cannot = match engine::check_computer() {
                    Err(error) if !ready => said(error),
                    _ => String::new(),
                };
                let problem = lock(&item.problem).clone();
                Shown {
                    id,
                    title: item.model.title,
                    drive: drive.clone(),
                    free,
                    needs: item.model.needs(),
                    size: item.model.size,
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
                let missing = all.0.iter().position(|item| !item.model.is_ready());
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
                    if missing.is_some_and(|id| all.0[id].model.is_ready()) {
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
            item.received.store(item.model.received(), SeqCst);
            item.checking.store(false, SeqCst);
            item.busy.store(false, SeqCst);
            all.tell(&app);
            app.state::<Hukum>().engine.try_again();
            stage::tell(&app, "changed", ());
        });
        Ok(())
    }
}

fn get(item: &Item, tell: &dyn Fn()) -> Result<()> {
    engine::check_computer()?;
    let mut last = Instant::now();
    item.model.download(&item.cancel, &mut |bytes| {
        item.received.store(bytes, SeqCst);
        // At the end comes the check, which takes a few seconds.
        let checking = bytes >= item.model.size;
        if checking != item.checking.swap(checking, SeqCst)
            || last.elapsed() > Duration::from_millis(200)
        {
            last = Instant::now();
            tell();
        }
    })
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
    let engine = Arc::clone(&hukum.engine);
    hukum.downloads.work(&app, id, move |item, tell| {
        item.checking.store(true, SeqCst);
        tell();
        if item.model.is_intact() {
            return Ok(());
        }
        engine.set_wanted(false);
        let result = item.model.delete().and_then(|()| get(item, tell));
        engine.set_wanted(true);
        result
    })
}

#[tauri::command]
pub fn model_delete(app: AppHandle, hukum: State<Hukum>, id: usize) -> Reply<()> {
    let _ = hukum.change(|choices| choices.get_models = false);
    let engine = Arc::clone(&hukum.engine);
    hukum.downloads.work(&app, id, move |item, _| {
        engine.set_wanted(false);
        let result = item.model.delete();
        // Not an older one instead. The user wants the room.
        models::remove_others();
        engine.set_wanted(true);
        result
    })
}

/// The setup window was closed with its button.
#[tauri::command]
pub fn setup_seen(hukum: State<Hukum>) -> Reply<()> {
    hukum
        .change(|choices| choices.setup_seen = true)
        .map_err(said)
}
