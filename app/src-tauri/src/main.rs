//! Hukum desktop app: windows, voice, hotkey and tray. All decisions about
//! what is safe are made in hukum-core.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod downloads;
mod ears;
mod frame;
mod glass;
mod memory;
mod pages;
mod parts;
mod prompt;
mod services;
mod stage;
mod worker;

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use hukum_core::brain::local;
use hukum_core::engine::Engine;
use hukum_core::eyes::Eyes;
use hukum_core::memory::Memories;
use hukum_core::memory::learn::Learner;
use hukum_core::memory::store::Store;
use hukum_core::privacy::{Choices, Gate};
use hukum_core::types::{Error, Result};
use hukum_core::voice::{Mouth, better};
use hukum_core::{intent, log, models, stop, tongue, window};
use tauri::menu::{CheckMenuItem, Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, DeviceEventFilter, Emitter, Manager, WebviewWindowBuilder, WindowEvent, Wry,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use downloads::Downloads;
use ears::{Ears, Order};
use pages::check_hotkey;
use parts::Parts;
use prompt::Waiting;
use worker::{Job, Worker};

/// Errors go to the interface as plain sentences.
type Reply<T> = std::result::Result<T, String>;

struct Hukum {
    gate: Arc<Gate>,
    choices: Mutex<Choices>,
    /// The same as in `choices`, for the task that runs now.
    never_ask: Arc<AtomicBool>,
    may_look: Arc<AtomicBool>,
    /// Open from the call until the end of the task.
    eyes: Eyes,
    engine: Arc<Engine>,
    /// For the words after the name.
    hearing: Arc<Engine>,
    /// Looks at the screen and decides what to do there.
    sight: Arc<Engine>,
    /// Whether the local AI really works, not only whether it is here.
    parts: Parts,
    /// What it remembers about the user.
    memories: Memories,
    learner: Learner,
    /// Whether an adapter comparison is running now.
    adapting: AtomicBool,
    waiting: Arc<Waiting>,
    worker: Worker,
    ears: Ears,
    mouth: Arc<Mouth>,
    downloads: Downloads,
    /// Why Hukum cannot hear, for the user. Empty means all is well.
    mic_problem: Mutex<String>,
    /// Something Settings has to tell the user when it opens.
    note: Mutex<String>,
    private_item: CheckMenuItem<Wry>,
    /// In the tray and on the drop.
    menu: Menu<Wry>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// The reason as a sentence.
fn said(error: Error) -> String {
    match error {
        Error::Failed(why) | Error::Refused(why) | Error::Paused(why) => {
            let mut letters = why.chars();
            letters.next().map_or(String::new(), |first| {
                first.to_uppercase().chain(letters).collect()
            })
        }
        other => other.to_string(),
    }
}

impl Hukum {
    /// What thinks, what hears and what sees.
    fn engines(&self) -> [Arc<Engine>; 3] {
        [&self.engine, &self.hearing, &self.sight].map(Arc::clone)
    }

    /// A file arrived, or the user wants it.
    fn try_again(&self) {
        self.engines().iter().for_each(|engine| engine.try_again());
    }

    fn change(&self, change: impl FnOnce(&mut Choices)) -> Result<()> {
        let path = Choices::default_path()
            .ok_or_else(|| Error::failed("Windows did not say where to save settings."))?;
        let mut choices = lock(&self.choices);
        let mut new = choices.clone();
        change(&mut new);
        // Turning Private Mode on must work even if the disk is full.
        if new.private_mode {
            self.gate.set_private_mode(true);
        }
        new.save(&path)?;
        self.gate.set_agreed(new.services.agreed_origins());
        self.gate.set_private_mode(new.private_mode);
        self.never_ask.store(new.never_ask, SeqCst);
        self.may_look.store(new.look, SeqCst);
        self.memories.set(new.memory, new.learning);
        self.memories.keep_examples(new.adapt);
        *choices = new;
        Ok(())
    }

    fn start(&self, job: Job) -> Reply<()> {
        if self.worker.busy.swap(true, SeqCst) {
            return Err("Hukum is still working. Press Esc to stop it first.".into());
        }
        if self.adapting.load(SeqCst) {
            self.worker.busy.store(false, SeqCst);
            return Err("Hukum is comparing a new version. Try again when it is done.".into());
        }
        self.worker.jobs.send(job).map_err(|_| {
            self.worker.busy.store(false, SeqCst);
            "Hukum stopped working. Close it from the tray and start it again.".into()
        })
    }
}

/// What the windows show now: idle, listening, recognizing, working or
/// speaking.
fn phase(app: &AppHandle, kind: &'static str, text: &str) {
    stage::tell(
        app,
        "phase",
        serde_json::json!({"kind": kind, "text": text}),
    );
}

/// Nobody is talking to Hukum now. Show what else it does.
fn calm(app: &AppHandle, text: &str) {
    let hukum = app.state::<Hukum>();
    let kind = if hukum.worker.busy.load(SeqCst) {
        "working"
    } else if hukum.mouth.is_talking() {
        "speaking"
    } else {
        hukum.eyes.close();
        "idle"
    };
    phase(app, kind, text);
}

// ----- Spoken requests -----

/// The user said this after the name, or after pressing the button.
fn heard(app: &AppHandle, rest: Option<&str>) {
    let hukum = app.state::<Hukum>();
    let Some(text) = rest.map(str::trim).filter(|text| !text.is_empty()) else {
        // Only a word that sounds like the name, or nothing after it.
        calm(app, "");
        return;
    };
    if window::is_locked() {
        log::voice("ignored, the PC is locked");
        return calm(app, "");
    }
    log::voice("request heard");
    frame::hide(app);
    stage::appear(app);
    stage::watch(app);
    // The few words that are no request, in any language.
    let word = tongue::english(text, &[]);
    let word = word.as_deref().unwrap_or(text);
    if intent::is_stop(word) {
        stop::stop_now();
        hukum.mouth.stop();
        phase(
            app,
            "idle",
            if hukum.worker.busy.load(SeqCst) {
                ""
            } else {
                "Stopped."
            },
        );
        return;
    }
    stage::tell(app, "said", text);
    if let Some(open) = hukum.waiting.shown() {
        match open.kind {
            "text" => hukum.waiting.answer_text(open.id, text.into()),
            "resume" if let Some(yes) = intent::yes_or_no(word) => {
                hukum.waiting.answer(open.id, yes);
            }
            // Something risky needs a click, not a voice in the room.
            _ => return phase(app, "working", "Please answer on the screen."),
        }
        return phase(app, "working", "");
    }
    let picked = intent::chosen_number(word).filter(|_| hukum.worker.has_list.load(SeqCst));
    let job = match picked {
        Some(number) => Job::Pick {
            number,
            by_voice: true,
        },
        None => Job::Run {
            text: text.into(),
            target: stage::target(),
            by_voice: true,
            heard: None,
        },
    };
    // A new request ends the old one.
    if hukum.worker.busy.load(SeqCst) {
        stop::stop_now();
        let end = Instant::now() + Duration::from_secs(5);
        while hukum.worker.busy.load(SeqCst) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    match hukum.start(job) {
        Ok(()) => phase(app, "working", ""),
        Err(why) => phase(app, "idle", &why),
    }
}

/// Say it, and listen for the answer if there was a question.
fn speak(app: &AppHandle, text: &str, then_listen: bool, after: &'static str) {
    let hukum = app.state::<Hukum>();
    if !lock(&hukum.choices).speak {
        if then_listen {
            hukum.ears.order(Order::Listen);
        }
        return;
    }
    hukum.mouth.say(text);
    if after == "idle" {
        phase(app, "speaking", "");
    }
    let (app, mouth) = (app.clone(), Arc::clone(&hukum.mouth));
    let number = hukum.ears.request();
    std::thread::spawn(move || {
        while mouth.is_talking() {
            std::thread::sleep(Duration::from_millis(50));
        }
        let hukum = app.state::<Hukum>();
        // The user said something new meanwhile.
        if hukum.ears.request() != number {
            return;
        }
        if then_listen {
            hukum.ears.order(Order::Listen);
        } else if after == "idle" && !hukum.worker.busy.load(SeqCst) {
            phase(&app, "idle", "");
        }
    });
}

/// The worker asks the user something, in the window for questions.
fn asked(app: &AppHandle, question: &prompt::Shown) {
    if app.state::<Hukum>().worker.by_voice.load(SeqCst) {
        match question.kind {
            "text" => speak(app, &question.why, true, "working"),
            "approve" | "switch" => {
                speak(app, "I need your answer on the screen.", false, "working")
            }
            _ => speak(app, "I paused. Shall I continue?", true, "working"),
        }
    }
}

/// Called by the worker at the end of a task.
fn finished(app: &AppHandle, shown: worker::Shown, by_voice: bool) {
    frame::finish(app);
    app.state::<Hukum>().eyes.close();
    stage::appear(app);
    phase(app, "idle", "");
    let (message, state) = (shown.message.clone(), shown.state);
    let has_choices = !shown.choices.is_empty();
    let _ = app.emit_to("bar", "result", shown);
    if by_voice && state != "Stopped" {
        let text = match state {
            "Which one?" => format!("Which one? {message}"),
            _ => message,
        };
        speak(app, &text, has_choices, "idle");
    }
}

// ----- Start -----

fn show_settings(app: &AppHandle, note: &str) {
    *lock(&app.state::<Hukum>().note) = note.into();
    // Nothing should lie on top of it.
    stage::tell(app, "away", ());
    stage::open_page(app, "settings");
}

fn build_tray(app: &AppHandle, private: &CheckMenuItem<Wry>) -> tauri::Result<Menu<Wry>> {
    let open = MenuItem::with_id(app, "open", "Open", true, None::<&str>)?;
    let hide = MenuItem::with_id(app, "hide", "Hide", true, None::<&str>)?;
    let forget = MenuItem::with_id(
        app,
        "forget",
        "Forget what we talked about",
        true,
        None::<&str>,
    )?;
    let settings = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &hide, private, &forget, &settings, &quit])?;
    let mut tray = TrayIconBuilder::with_id("hukum")
        .tooltip("Hukum")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => stage::open(app),
            "hide" => stage::hide(app),
            "forget" => {
                // While it works, it needs what was said.
                let _ = app.state::<Hukum>().start(Job::Forget);
            }
            "settings" => show_settings(app, ""),
            "private" => {
                let hukum = app.state::<Hukum>();
                let on = !hukum.gate.private_mode();
                match pages::set_private(app.clone(), app.state(), on) {
                    Ok(None) => {}
                    Ok(Some(_)) => {
                        pages::private_changed(app, &hukum);
                        show_settings(app, "consent");
                    }
                    Err(why) => {
                        pages::private_changed(app, &hukum);
                        show_settings(app, &why);
                    }
                }
            }
            "quit" => pages::quit(app.clone()),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                stage::open(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(menu)
}

fn set_up(app: &AppHandle) -> tauri::Result<()> {
    let choices = Choices::default_path()
        .map(|path| Choices::load(&path))
        .unwrap_or_default();
    let gate = Arc::new(choices.gate());
    let waiting = Arc::new(Waiting::default());
    let mouth = Arc::new(Mouth::new());
    let private_item = CheckMenuItem::with_id(
        app,
        "private",
        "Private Mode",
        true,
        choices.private_mode,
        None::<&str>,
    )?;
    let menu = build_tray(app, &private_item)?;
    // It starts in the background and starts again by itself after a crash.
    let engine = Arc::new(Engine::start(
        Engine::folder(),
        models::usable,
        Box::new(local::warm_up),
    ));
    let hearing = Arc::new(Engine::start_hearing(
        Engine::folder(),
        models::hearing,
        Box::new(better::warm_up),
    ));
    let sight = Arc::new(Engine::start_seeing(
        Engine::folder(),
        models::seeing,
        Box::new(local::warm_up_sight),
    ));
    let downloads = Downloads::default();
    let (hotkey, wake) = (choices.hotkey.clone(), choices.wake);
    let never_ask = Arc::new(AtomicBool::new(choices.never_ask));
    let may_look = Arc::new(AtomicBool::new(choices.look));
    let eyes = Eyes::new(Arc::clone(&may_look));
    // Hukum works without it too, and Settings says why.
    let memories = Store::default_path().map_or_else(Memories::none, |path| Memories::open(&path));
    memories.set(choices.memory, choices.learning);
    memories.keep_examples(choices.adapt);
    let reader = memory::reader(&engine);
    let learner = Learner::start(memories.clone(), reader);
    app.manage(Hukum {
        worker: worker::start(
            app.clone(),
            Arc::clone(&gate),
            [Arc::clone(&engine), Arc::clone(&sight)],
            Arc::clone(&waiting),
            [Arc::clone(&never_ask), Arc::clone(&may_look)],
            eyes.clone(),
            (memories.clone(), learner.clone()),
        ),
        ears: Ears::new(),
        gate,
        choices: Mutex::new(choices),
        never_ask,
        may_look,
        eyes,
        engine,
        hearing,
        sight,
        parts: Parts::default(),
        memories,
        learner,
        adapting: AtomicBool::new(false),
        waiting,
        mouth,
        downloads,
        mic_problem: Mutex::default(),
        note: Mutex::default(),
        private_item,
        menu,
    });
    stage::start();
    parts::start(app);
    // Only now: a page asks for its state as soon as it loads.
    for config in &app.config().app.windows {
        if config.label == "settings" {
            continue;
        }
        // Just after an update or a restart, WebView2 can still be busy closing.
        let mut tries = 20;
        while let Err(error) = WebviewWindowBuilder::from_config(app, config)?.build() {
            tries -= 1;
            if tries == 0 {
                return Err(error);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    let hukum = app.state::<Hukum>();
    hukum.ears.start(app, Arc::clone(&hukum.mouth), wake);
    stage::appear(app);
    hukum.downloads.start(app);

    let registered =
        check_hotkey(&hotkey).is_ok_and(|key| app.global_shortcut().register(key).is_ok());
    if !registered {
        show_settings(
            app,
            &format!("Another app already uses {hotkey}. Choose a different hotkey below."),
        );
    }
    Ok(())
}

fn main() {
    log::start();
    let hotkeys = tauri_plugin_global_shortcut::Builder::new()
        .with_handler(|app, _, event| {
            if event.state() == ShortcutState::Pressed {
                stage::open(app);
            }
        })
        .build();
    let result = tauri::Builder::default()
        // Otherwise Windows skips our Esc hook while a Hukum window has the
        // keyboard, because the window library reads raw keyboard input.
        .device_event_filter(DeviceEventFilter::Always)
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            stage::open(app);
        }))
        .plugin(hotkeys)
        .invoke_handler(tauri::generate_handler![
            pages::bar_state,
            pages::run,
            pages::pick,
            pages::stop,
            pages::has_glass,
            pages::set_private,
            services::give_consent,
            pages::question,
            pages::answer,
            pages::answer_text,
            pages::set_never_ask,
            pages::set_look,
            pages::set_cloud_first,
            pages::settings,
            pages::local_status,
            pages::local_retry,
            pages::local_parts,
            pages::test_parts,
            pages::set_hotkey,
            services::services,
            services::set_service,
            services::save_key,
            services::open_key_page,
            services::add_key,
            services::remove_key,
            services::test_key,
            services::remove_service,
            services::test_service,
            services::list_models,
            services::choose_services,
            pages::history,
            pages::history_delete,
            pages::history_clear,
            memory::memory,
            memory::memories,
            memory::set_memory,
            memory::memory_edit,
            memory::memory_delete,
            memory::memory_answer,
            memory::memory_clear,
            memory::adapt_prepare,
            memory::adapt_try,
            memory::adapt_use,
            stage::shape,
            stage::behind,
            stage::pull,
            stage::menu,
            stage::bar_done,
            ears::listen,
            ears::stop_listening,
            ears::set_wake,
            ears::set_speak,
            ears::open_mic_settings,
            downloads::models_state,
            downloads::model_get,
            downloads::model_cancel,
            downloads::model_repair,
            downloads::model_delete,
            pages::first_note,
            pages::first_note_done,
            pages::open_keys,
        ])
        .setup(|app| Ok(set_up(app.handle())?))
        .on_window_event(|window, event| match (event, window.label()) {
            // Alt+F4. Settings really closes, which frees memory.
            (WindowEvent::CloseRequested { api, .. }, "bar" | "ask") => {
                api.prevent_close();
                if window.label() == "ask" {
                    window.state::<Hukum>().waiting.dismiss();
                    stage::show(window.app_handle(), "ask", false);
                } else {
                    stage::hide(window.app_handle());
                }
            }
            (WindowEvent::ScaleFactorChanged { .. }, "bar" | "ask") => {
                // The page then measures itself again.
                let _ = window.emit_to(window.label(), "measure", ());
            }
            _ => {}
        })
        .run(tauri::generate_context!());
    if result.is_err() {
        std::process::exit(1);
    }
}
