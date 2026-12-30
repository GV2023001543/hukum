//! Voice commands for the interface. Recognized text only goes into the
//! input. The user reads it and presses Enter.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};

use hukum_core::types::{Error, Result};
use hukum_core::voice::{self, Ear};
use tauri::{AppHandle, Emitter, State};

use crate::{Hukum, Reply, lock, said};

#[derive(Default)]
pub struct Voice {
    ear: Arc<Mutex<Option<Ear>>>,
    /// Recording or downloading. Only one at a time.
    busy: Arc<AtomicBool>,
    finish: Arc<AtomicBool>,
}

impl Voice {
    /// Runs `job` on its own thread, because it takes a while.
    fn alone<T: Send + 'static>(
        &self,
        job: impl FnOnce(&AtomicBool, &Mutex<Option<Ear>>) -> Result<T> + Send + 'static,
    ) -> Reply<T> {
        if self.busy.swap(true, SeqCst) {
            return Err("Voice is already in use. Wait a moment.".into());
        }
        self.finish.store(false, SeqCst);
        let (finish, ear) = (Arc::clone(&self.finish), Arc::clone(&self.ear));
        let result = std::thread::spawn(move || job(&finish, &ear))
            .join()
            .unwrap_or_else(|_| Err(Error::failed("voice stopped working. Restart Hukum.")));
        self.busy.store(false, SeqCst);
        result.map_err(said)
    }

    pub fn finish(&self) {
        self.finish.store(true, SeqCst);
    }
}

#[tauri::command]
pub fn voice_ready() -> bool {
    voice::is_ready()
}

/// The page shows what is downloaded and from where before this is called.
#[tauri::command(async)]
pub fn voice_download(app: AppHandle, hukum: State<Hukum>) -> Reply<()> {
    hukum.voice.alone(move |cancel, _| {
        let mut last = 0;
        voice::download(cancel, &mut |percent| {
            if percent != last {
                last = percent;
                let _ = app.emit_to("settings", "download", percent);
            }
        })
    })
}

#[tauri::command(async)]
pub fn voice_delete(hukum: State<Hukum>) -> Reply<()> {
    hukum.voice.alone(|_, ear| {
        lock(ear).take();
        voice::delete_model()
    })
}

/// Records until the user stops talking, then returns the text.
#[tauri::command(async)]
pub fn listen(app: AppHandle, hukum: State<Hukum>) -> Reply<String> {
    if hukum.worker.busy.load(SeqCst) {
        return Err("Hukum is still working. Press Esc to stop it first.".into());
    }
    hukum.voice.alone(move |finish, ear| {
        let mut ear = lock(ear);
        if ear.is_none() {
            *ear = Some(Ear::new()?);
        }
        let _ = app.emit_to("bar", "listening", true);
        let sound = voice::listen(finish);
        let _ = app.emit_to("bar", "listening", false);
        match ear.as_ref() {
            Some(ear) => ear.recognize(&sound?),
            None => Err(Error::failed("voice stopped working. Restart Hukum.")),
        }
    })
}

/// Ends a recording early, or cancels the download.
#[tauri::command]
pub fn voice_finish(hukum: State<Hukum>) {
    hukum.voice.finish();
}
