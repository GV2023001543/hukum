//! Listening. One thread has the microphone and finds "Hukum" and the end of
//! a request. A second one turns the sound into text, so that no sound is
//! lost meanwhile. Nobody has to press anything.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hukum_core::intent::Sounded;
use hukum_core::voice::better::{self, Reading};
use hukum_core::voice::chime::{self, Chime};
use hukum_core::voice::{self, Ear, Event, Listener, Mic, Mouth, Said, Start};
use hukum_core::{apps, log, window};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{Hukum, Reply, lock, said, stage};

/// Before trying a microphone again that did not work.
const PAUSE: Duration = Duration::from_secs(3);
/// The picture of the voice does not need more.
const FRAME: Duration = Duration::from_millis(50);
/// For the better text of a request. Then the quick one has to do.
const BETTER: Duration = Duration::from_millis(2500);

pub enum Order {
    /// Listen for the name.
    ByName(bool),
    /// The microphone button: listen now, without the name.
    Listen,
    /// The button again: that was all.
    Finish,
    Forget,
    Text(Text),
}

/// The first text of a request, while the user may still be talking.
pub struct Text {
    request: u64,
    /// How the request had begun when this was heard.
    start: Start,
    /// It was the name.
    named: bool,
    /// It may still turn out to be the name.
    unclear: bool,
    /// There is a whole request behind it.
    whole: bool,
}

/// Sound to recognize.
struct Sound {
    /// The same number for all pieces of one request.
    request: u64,
    sound: Vec<f32>,
    start: Start,
    /// Not a last piece: only get the text ready.
    early: bool,
}

pub struct Ears {
    orders: Sender<Order>,
    inbox: Mutex<Option<Receiver<Order>>>,
    /// Requests before this one were cancelled.
    valid_from: Arc<AtomicU64>,
    /// Counts how often the user really called Hukum.
    heard: Arc<AtomicU64>,
}

impl Ears {
    /// Orders wait until `start`.
    pub fn new() -> Self {
        let (orders, inbox) = mpsc::channel();
        Self {
            orders,
            inbox: Mutex::new(Some(inbox)),
            valid_from: Arc::default(),
            heard: Arc::default(),
        }
    }

    pub fn start(&self, app: &AppHandle, mouth: Arc<Mouth>, by_name: bool) {
        let Some(inbox) = lock(&self.inbox).take() else {
            return;
        };
        let (sounds, sounds_in) = mpsc::channel();
        let valid = Arc::clone(&self.valid_from);
        let (for_text, for_mic) = (app.clone(), app.clone());
        let orders = self.orders.clone();
        let _ = std::thread::Builder::new()
            .name("hukum-text".into())
            .spawn(move || recognize(&for_text, &sounds_in, &valid, &orders));
        let valid = Arc::clone(&self.valid_from);
        let heard = Arc::clone(&self.heard);
        let _ = std::thread::Builder::new()
            .name("hukum-ears".into())
            .spawn(move || {
                let mut service = Service {
                    app: for_mic,
                    mouth,
                    sounds,
                    valid,
                    heard,
                    request: 0,
                    start: Start::Button,
                    by_name,
                    shown: Instant::now(),
                    cue: false,
                    sure: false,
                };
                service.run(&inbox);
            });
    }

    /// Changes with every new request.
    pub fn request(&self) -> u64 {
        self.heard.load(SeqCst)
    }

    pub fn order(&self, order: Order) {
        if matches!(order, Order::Forget) {
            self.valid_from.fetch_add(1, SeqCst);
        }
        let _ = self.orders.send(order);
    }
}

struct Service {
    app: AppHandle,
    mouth: Arc<Mouth>,
    sounds: Sender<Sound>,
    valid: Arc<AtomicU64>,
    heard: Arc<AtomicU64>,
    request: u64,
    start: Start,
    by_name: bool,
    shown: Instant,
    /// The tone "go on, I am listening" was not played yet.
    cue: bool,
    /// It was really the name, so the user may see that Hukum listens.
    sure: bool,
}

impl Service {
    fn run(&mut self, orders: &Receiver<Order>) {
        let mut listener = match Listener::new(&voice::folder()) {
            Ok(listener) => listener,
            Err(error) => {
                log::voice("voice files missing");
                self.problem(&said(error));
                return;
            }
        };
        listener.set_by_name(self.by_name);
        let mut mic: Option<Mic> = None;
        let mut try_after = Instant::now();
        loop {
            let needed = listener.is_hearing() || self.by_name;
            // Off means off: Windows shows that no app uses the microphone.
            if !needed {
                mic = None;
                self.problem("");
                match orders.recv() {
                    Ok(order) => self.obey(order, &mut listener),
                    Err(_) => return,
                }
                continue;
            }
            loop {
                match orders.try_recv() {
                    Ok(order) => self.obey(order, &mut listener),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            let Some(open) = &mut mic else {
                if Instant::now() < try_after {
                    std::thread::sleep(FRAME);
                    continue;
                }
                match Mic::open() {
                    Ok(new) => {
                        log::voice("microphone on");
                        self.problem("");
                        mic = Some(new);
                    }
                    Err(error) => {
                        try_after = Instant::now() + PAUSE;
                        let why = said(error);
                        self.problem(&why);
                        if listener.is_hearing() {
                            let _ = listener.finish(false);
                            crate::calm(&self.app, &why);
                        }
                    }
                }
                continue;
            };
            let Ok(sound) = open.read() else {
                log::voice("microphone lost");
                mic = None;
                continue;
            };
            for event in listener.feed(&sound) {
                self.react(event);
            }
            if self.sure && listener.is_hearing() {
                if self.cue && listener.waits_for_request() {
                    self.cue = false;
                    chime::play(Chime::Awake);
                }
                if self.shown.elapsed() >= FRAME {
                    self.shown = Instant::now();
                    stage::tell(&self.app, "level", listener.level);
                }
            }
        }
    }

    fn problem(&self, why: &str) {
        let hukum = self.app.state::<Hukum>();
        let mut problem = lock(&hukum.mic_problem);
        if *problem != why {
            *problem = why.into();
            stage::tell(&self.app, "changed", ());
        }
    }

    fn obey(&mut self, order: Order, listener: &mut Listener) {
        match order {
            Order::ByName(on) => {
                self.by_name = on;
                listener.set_by_name(on);
            }
            Order::Listen => {
                self.mouth.stop();
                self.request = self.valid.fetch_add(1, SeqCst) + 1;
                self.start = Start::Button;
                self.cue = false;
                self.sure = true;
                self.heard.fetch_add(1, SeqCst);
                self.app.state::<Hukum>().engine.wake();
                listener.start();
                crate::phase(&self.app, "listening", "");
            }
            Order::Finish => {
                if let Some(event) = listener.finish(true) {
                    self.react(event);
                }
            }
            Order::Text(text) => {
                if text.request != self.request || !listener.is_hearing() {
                    return;
                }
                if self.start.is_open() {
                    // Meanwhile it can have sounded more like the name.
                    if !text.named && text.start != self.start {
                        return;
                    }
                    if !text.named && text.unclear && !window::is_locked() {
                        // The user is still talking. The next look shows more.
                        return;
                    }
                    if !text.named || window::is_locked() {
                        // Somebody said something similar, or the PC is locked.
                        log::voice("not the name");
                        let _ = listener.finish(false);
                        if self.sure {
                            crate::calm(&self.app, "");
                        }
                        return;
                    }
                    self.start = Start::Confirmed;
                    listener.confirm();
                    self.be_sure();
                }
                if text.whole {
                    listener.has_words();
                }
            }
            Order::Forget => {
                if listener.finish(false).is_some() {
                    crate::calm(&self.app, "");
                }
            }
        }
    }

    fn be_sure(&mut self) {
        if !self.sure {
            self.sure = true;
            self.heard.fetch_add(1, SeqCst);
            log::voice("name heard");
            self.mouth.stop();
            stage::appear(&self.app);
            stage::watch(&self.app);
            crate::phase(&self.app, "listening", "");
        }
    }

    fn react(&mut self, event: Event) {
        let (sound, early) = match event {
            Event::Woke => {
                self.request = self.valid.fetch_add(1, SeqCst) + 1;
                self.start = Start::Name(Sounded::Perhaps);
                self.cue = true;
                self.sure = false;
                self.app.state::<Hukum>().engine.wake();
                // The names of the apps help to understand the request.
                std::thread::spawn(apps::known);
                return;
            }
            Event::Name(Sounded::Surely) if window::is_locked() => return,
            Event::Name(sounded) => {
                self.start = Start::Name(sounded);
                if sounded == Sounded::Surely {
                    self.be_sure();
                }
                return;
            }
            Event::Quiet => {
                if self.sure {
                    crate::calm(&self.app, "");
                }
                return;
            }
            Event::Maybe(sound) => (sound, true),
            Event::Heard(sound) => {
                if self.sure {
                    crate::phase(&self.app, "recognizing", "");
                }
                (sound, false)
            }
        };
        let _ = self.sounds.send(Sound {
            request: self.request,
            sound,
            start: self.start,
            early,
        });
    }
}

fn recognize(app: &AppHandle, sounds: &Receiver<Sound>, valid: &AtomicU64, orders: &Sender<Order>) {
    let spoken = || lock(&app.state::<Hukum>().choices).tongues();
    let mut tongues = spoken();
    let mut ear = Ear::new(&voice::folder(), &tongues);
    // The text of an early piece, and how long that piece was.
    let mut ready: Option<(u64, usize, Said)> = None;
    // The better text of a piece that may be the last one.
    let mut coming: Option<(u64, usize, Reading)> = None;
    while let Ok(next) = sounds.recv() {
        if next.request < valid.load(SeqCst) {
            continue;
        }
        let length = next.sound.len();
        let apps = apps::known().unwrap_or_default();
        // The user's own names count as much as the names of the apps.
        let own = app.state::<Hukum>().memories.own_names();
        let names = apps.iter().map(|app| app.name.as_str());
        let names: Vec<&str> = names.chain(own.iter().map(String::as_str)).collect();
        // The user said nothing more since then.
        let same = |ready: &(u64, usize, Said)| ready.0 == next.request && ready.1 == length;
        let text = match ready.take_if(|ready| same(ready)) {
            Some((_, _, text)) if !next.early => Ok(text),
            _ => {
                let now = spoken();
                // An antivirus may have held the file.
                if ear.is_err() || now != tongues {
                    ear = Ear::new(&voice::folder(), &now);
                    tongues = now;
                }
                match &ear {
                    Ok(ear) => ear.recognize(&next.sound, next.start, &names),
                    Err(error) => Err(error.clone()),
                }
            }
        };
        if next.request < valid.load(SeqCst) {
            continue;
        }
        let hearing = &app.state::<Hukum>().hearing;
        let better = |said: &Said, rest: &str| {
            (
                next.request,
                length,
                better::read(hearing, &next.sound, said, rest),
            )
        };
        match text {
            Ok(said) if next.early => {
                let rest = next.start.rest(&said.text);
                let _ = orders.send(Order::Text(Text {
                    request: next.request,
                    start: next.start,
                    named: rest.is_some(),
                    unclear: next.start.may_clear_up(&said.text),
                    whole: rest.is_some_and(|rest| voice::is_whole(rest, &names)),
                }));
                // The user may have finished, so this saves time.
                coming = rest
                    .filter(|rest| !voice::is_done(rest, &names))
                    .map(|rest| better(&said, rest));
                ready = Some((next.request, length, said));
            }
            Ok(said) => {
                let text = next.start.request(&said.text, &names, |rest| {
                    let (.., reading) = coming
                        .take()
                        .filter(|(request, size, _)| *request == next.request && *size == length)
                        .unwrap_or_else(|| better(&said, rest));
                    reading.text(BETTER)
                });
                if next.request < valid.load(SeqCst) {
                    continue;
                }
                crate::heard(app, text.as_deref());
            }
            Err(_) if next.early || next.start.is_open() => {
                if !next.early {
                    crate::calm(app, "");
                }
            }
            Err(error) => crate::calm(app, &said(error)),
        }
    }
}

// ----- What the pages ask for -----

/// The microphone button.
#[tauri::command]
pub fn listen(app: AppHandle, hukum: State<Hukum>, on: bool) {
    if on {
        stage::watch(&app);
    }
    hukum
        .ears
        .order(if on { Order::Listen } else { Order::Finish });
}

/// Escape while Hukum listens.
#[tauri::command]
pub fn stop_listening(hukum: State<Hukum>) {
    hukum.ears.order(Order::Forget);
    hukum.mouth.stop();
}

#[tauri::command]
pub fn set_wake(app: AppHandle, hukum: State<Hukum>, on: bool) -> Reply<()> {
    hukum.change(|choices| choices.wake = on).map_err(said)?;
    hukum.ears.order(Order::ByName(on));
    stage::tell(&app, "changed", ());
    let _ = app.emit_to("settings", "changed", ());
    Ok(())
}

#[tauri::command]
pub fn set_speak(hukum: State<Hukum>, on: bool) -> Reply<()> {
    if !on {
        hukum.mouth.stop();
    }
    hukum.change(|choices| choices.speak = on).map_err(said)
}

/// Windows Settings, Privacy, Microphone.
#[tauri::command]
pub fn open_mic_settings() -> Reply<()> {
    hukum_core::apps::launch_microphone_settings().map_err(said)
}
