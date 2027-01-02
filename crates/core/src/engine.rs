//! Runs the local AI in the background: a small server program that only this
//! computer can reach. It is started, watched and restarted here, and it
//! ends together with Hukum.

use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

use crate::adapt;
use crate::brain::net::Net;
use crate::keys::Key;
use crate::log;
use crate::models::{self, Set};
use crate::privacy::Gate;
use crate::stop;
use crate::tongue;
use crate::types::{Error, Result};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BELOW_NORMAL_PRIORITY: u32 = 0x0000_4000;
const MB: u64 = 1 << 20;
/// Free memory that starting needs besides the model itself, and below which
/// other apps come first.
const START_MEMORY: u64 = 600 * MB;
const LOW_MEMORY: u64 = 350 * MB;
/// Besides the model itself, on the graphics card. Holo is measured: 1130 MB
/// with its files of 790 MB.
const CARD_MEMORY: u64 = 800 * MB;
const CARD_MEMORY_HOLO: u64 = 400 * MB;
/// Two engines that look for room on the card at the same moment would both
/// take the same room.
static STARTING: Mutex<()> = Mutex::new(());
/// The one that thinks goes first, because everything needs it.
const AFTER_YOU: Duration = Duration::from_millis(1500);
/// Loading from a slow disk, and the first start on a graphics card.
const LOAD_LIMIT: Duration = Duration::from_secs(90);
const LOOK: Duration = Duration::from_millis(500);
/// When other apps need memory, an engine that does nothing gives back what it
/// does not need now. That is enough nearly always, and it goes on working.
const SMALLER_AGAIN: Duration = Duration::from_secs(10);
/// Only if there is still too little after this time, it ends. Speech first,
/// because Hukum understands speech without it too.
const STILL_LOW: Duration = Duration::from_secs(45);
const STILL_LOW_SIGHT: Duration = Duration::from_secs(30);
const STILL_LOW_SPEECH: Duration = Duration::from_secs(20);
/// An engine can hang without ending. So it is asked now and then.
const HEARTBEAT: Duration = Duration::from_secs(20);
const MISSED_BEATS: u32 = 3;
/// How long a question waits for a start after there was too little memory.
const WAKE_LIMIT: Duration = Duration::from_secs(2);
/// A graphics card with a model in it never sleeps, and that empties the
/// battery. So after this time without work the model leaves it.
const IDLE: Duration = Duration::from_secs(20 * 60);
/// A new file waits this long after the last question. The next one may come
/// at once, and should not have to wait for a new start.
const CALM: Duration = Duration::from_secs(3);
/// Crashes in this time before giving up.
const CRASH_TIME: Duration = Duration::from_secs(600);
const MAX_CRASHES: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Off,
    /// The model was not downloaded yet.
    Missing,
    Starting,
    Ready,
    /// On battery, and not needed for some time. It starts when it is needed.
    Resting,
    /// Not enough free memory. It starts by itself later.
    LowMemory,
    /// The model file is broken. Download it again.
    Damaged,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: State,
    /// The model that works now, or worked last.
    pub title: &'static str,
    /// It can look at pictures.
    pub sees: bool,
    pub on_graphics_card: bool,
    /// Main memory in use, in MB.
    pub memory: u64,
    /// Restarts after a crash since Hukum started.
    pub restarts: u32,
    pub pid: Option<u32>,
    /// It works with an adapter of the user.
    pub adapted: bool,
}

/// How well it can look at pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eyes {
    /// Not at all: their file is not here yet.
    None,
    /// The processor does it, which takes some seconds for each picture.
    Slow,
    Fast,
}

/// Where the running server listens, and its password for this run.
#[derive(Clone)]
pub struct Connection {
    pub base: String,
    pub key: Arc<Key>,
    pub eyes: Eyes,
    /// Everybody who asks something keeps a copy until the answer is there.
    /// So the engine knows whether it is at work.
    copies: Arc<()>,
}

impl Connection {
    pub fn new(base: String, key: Key, eyes: Eyes) -> Self {
        Self {
            base,
            key: Arc::new(key),
            eyes,
            copies: Arc::default(),
        }
    }

    fn is_in_use(&self) -> bool {
        Arc::strong_count(&self.copies) > 1
    }
}

/// The files to work with. A better model can arrive while another one works.
pub type Pick = fn() -> Option<&'static Set>;
/// The adapter for the model with this title, see adapt.rs.
type Adapter = Box<dyn Fn(&str) -> Option<PathBuf> + Send>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Files {
    set: &'static Set,
    eyes: bool,
    /// Room on the card besides the files.
    room: u64,
}

impl Files {
    fn size(&self) -> u64 {
        self.set.ai.size + if self.eyes { self.set.eyes.size } else { 0 }
    }
}

/// Where the work is done.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Place {
    card: Option<String>,
    /// The eyes had no room on the card, or there is no card.
    slow_eyes: bool,
}

/// Runs once after every start, so that the first real request is fast.
pub type WarmUp = Box<dyn Fn(&Connection) -> bool + Send>;

struct Inner {
    status: Status,
    connection: Option<Connection>,
    wanted: bool,
    /// Somebody has a question while it rests.
    needed: bool,
    last_use: Instant,
    /// Try again now, also after giving up.
    retry: bool,
    quit: bool,
    job: Option<Job>,
}

impl Inner {
    fn use_now(&mut self) {
        self.last_use = Instant::now();
        if matches!(self.status.state, State::Resting | State::LowMemory) {
            self.needed = true;
            self.retry = true;
        }
    }
}

struct Shared {
    inner: Mutex<Inner>,
    changed: Condvar,
    work: Work,
}

/// What an engine is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    /// Requests, answers and pictures.
    Think,
    /// Speech to text, always on the processor. Seen on a card with 4 GB: if
    /// both are on it, the engine stops.
    Hear,
    /// Looks at the screen and decides the next action there.
    See,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|broken| broken.into_inner())
    }

    fn set(&self, state: State) {
        let mut inner = self.lock();
        if inner.status.state != state {
            let word = match state {
                State::Off => "off",
                State::Missing => "model missing",
                State::Starting => "starting",
                State::Ready => "ready",
                State::Resting => "resting",
                State::LowMemory => "low memory",
                State::Damaged => "model damaged",
                State::Failed(_) => "failed",
            };
            match self.work {
                Work::Think => log::engine(word),
                Work::Hear => log::hearing(word),
                Work::See => log::seeing(word),
            }
            inner.status.state = state;
            self.changed.notify_all();
        }
    }

    /// Wait, but not longer than needed. False means Hukum closes.
    fn rest(&self, time: Duration) -> bool {
        let end = Instant::now() + time;
        let mut inner = self.lock();
        while !inner.quit && !inner.retry {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let result = self.changed.wait_timeout(inner, left);
            inner = result.unwrap_or_else(|broken| broken.into_inner()).0;
        }
        inner.retry = false;
        !inner.quit
    }
}

pub struct Engine {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Engine {
    /// `folder` holds the server program.
    pub fn start(folder: PathBuf, pick: Pick, warm_up: WarmUp) -> Self {
        let adapter = Box::new(adapt::active);
        Self::launch(folder, pick, warm_up, IDLE, power, (Work::Think, adapter))
    }

    /// Only to compare an adapter with the original model.
    pub(crate) fn start_to_compare(folder: PathBuf, pick: Pick, adapter: Option<PathBuf>) -> Self {
        let work = (
            Work::Think,
            Box::new(move |_: &str| adapter.clone()) as Adapter,
        );
        Self::launch(folder, pick, adapt::warm_up(), IDLE, power, work)
    }

    /// The engine for speech. `pick` gives a model that hears.
    pub fn start_hearing(folder: PathBuf, pick: Pick, warm_up: WarmUp) -> Self {
        Self::launch(
            folder,
            pick,
            warm_up,
            IDLE,
            power,
            (Work::Hear, no_adapter()),
        )
    }

    /// The engine for the screen. `pick` gives a model that sees.
    pub fn start_seeing(folder: PathBuf, pick: Pick, warm_up: WarmUp) -> Self {
        Self::launch(
            folder,
            pick,
            warm_up,
            IDLE,
            power,
            (Work::See, no_adapter()),
        )
    }

    /// Tests use another time and pretend to be on battery.
    pub fn start_with(
        folder: PathBuf,
        pick: Pick,
        warm_up: WarmUp,
        idle: Duration,
        power: fn() -> Power,
    ) -> Self {
        Self::launch(
            folder,
            pick,
            warm_up,
            idle,
            power,
            (Work::Think, no_adapter()),
        )
    }

    fn launch(
        folder: PathBuf,
        pick: Pick,
        warm_up: WarmUp,
        idle: Duration,
        power: fn() -> Power,
        (work, adapter): (Work, Adapter),
    ) -> Self {
        let shared = Arc::new(Shared {
            work,
            inner: Mutex::new(Inner {
                status: Status {
                    state: State::Off,
                    title: "",
                    sees: false,
                    on_graphics_card: false,
                    memory: 0,
                    restarts: 0,
                    pid: None,
                    adapted: false,
                },
                connection: None,
                wanted: true,
                needed: false,
                last_use: Instant::now(),
                retry: false,
                quit: false,
                job: None,
            }),
            changed: Condvar::new(),
        });
        let for_thread = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("hukum-engine".into())
            .spawn(move || {
                Supervisor {
                    shared: for_thread,
                    exe: folder.join("llama-server.exe"),
                    pick,
                    warm_up,
                    crashes: Vec::new(),
                    card_crashes: 0,
                    idle,
                    power,
                    adapter,
                    bad_adapter: false,
                }
                .run();
            })
            .ok();
        Self { shared, thread }
    }

    /// The program that comes with Hukum. A test build uses the installed one.
    pub fn folder() -> PathBuf {
        let exe = std::env::current_exe().unwrap_or_default();
        let near = exe.parent().unwrap_or(Path::new("")).join("engine");
        let installed = std::env::var_os("LOCALAPPDATA")
            .map(|base| Path::new(&base).join("Hukum").join("engine"));
        match installed {
            Some(installed) if !near.is_dir() => installed,
            _ => near,
        }
    }

    pub fn status(&self) -> Status {
        self.shared.lock().status.clone()
    }

    /// Off frees all its memory, for example to delete the model.
    pub fn set_wanted(&self, on: bool) {
        let mut inner = self.shared.lock();
        inner.wanted = on;
        inner.retry = true;
        if !on && let Some(job) = &inner.job {
            job.end();
        }
        self.shared.changed.notify_all();
        let end = Instant::now() + Duration::from_secs(5);
        while !on && inner.status.state != State::Off && Instant::now() < end {
            let result = self.shared.changed.wait_timeout(inner, LOOK);
            inner = result.unwrap_or_else(|broken| broken.into_inner()).0;
        }
    }

    /// After a download, or when the user asks for it.
    pub fn try_again(&self) {
        self.shared.lock().retry = true;
        self.shared.changed.notify_all();
    }

    /// A question will come in a moment.
    pub fn wake(&self) {
        self.shared.lock().use_now();
        self.shared.changed.notify_all();
    }

    /// It did not answer in time. End it, so that a fresh one starts.
    pub fn restart(&self) {
        if let Some(job) = &self.shared.lock().job {
            job.end();
        }
    }

    /// The connection, after waiting for a start that is going on.
    pub fn connection(&self, limit: Duration) -> Result<Connection> {
        let begin = Instant::now();
        let end = begin + limit;
        let mut inner = self.shared.lock();
        inner.use_now();
        self.shared.changed.notify_all();
        loop {
            if let Some(connection) = &inner.connection {
                return Ok(connection.clone());
            }
            // Ready without a connection: it ended just now and starts again.
            let waiting = matches!(
                inner.status.state,
                State::Starting | State::Resting | State::Off | State::Ready
            );
            // It tries again now, because somebody needs it.
            let wakes = inner.status.state == State::LowMemory && begin.elapsed() < WAKE_LIMIT;
            if !(waiting || wakes) || !inner.wanted || Instant::now() >= end {
                return Err(Error::failed(explain(&inner.status.state)));
            }
            stop::check()?;
            let short = Duration::from_millis(20);
            let result = self.shared.changed.wait_timeout(inner, short);
            inner = result.unwrap_or_else(|broken| broken.into_inner()).0;
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        {
            let mut inner = self.shared.lock();
            inner.quit = true;
            if let Some(job) = &inner.job {
                job.end();
            }
        }
        self.shared.changed.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// For the user.
pub fn explain(state: &State) -> String {
    match state {
        State::Ready => "The local AI is ready.".into(),
        State::Resting => {
            "The local AI rests to save the battery. It wakes up when you need it.".into()
        }
        State::Starting => "the local AI is still starting. Try again in a moment.".into(),
        State::Off => "the local AI is off.".into(),
        State::Missing => {
            "the AI on this PC is not here yet. Hukum downloads it by itself. Settings shows how \
             far it is, and what is wrong if it stopped."
                .into()
        }
        State::LowMemory => {
            "there is too little free memory for the local AI. Close some apps. It starts by \
             itself."
                .into()
        }
        State::Damaged => "the local AI file is damaged. Choose Repair in Settings.".into(),
        State::Failed(why) => why.clone(),
    }
}

struct Supervisor {
    shared: Arc<Shared>,
    exe: PathBuf,
    pick: Pick,
    warm_up: WarmUp,
    crashes: Vec<Instant>,
    /// How often it crashed on the graphics card. Once can be a driver that
    /// started again, twice means: use the processor.
    card_crashes: usize,
    idle: Duration,
    power: fn() -> Power,
    adapter: Adapter,
    /// The model did not start with it, so the original one works alone.
    bad_adapter: bool,
}

fn no_adapter() -> Adapter {
    Box::new(|_| None)
}

enum End {
    /// Hukum closes, or the user turned it off.
    Asked,
    /// Nobody needs it, and the battery is in use.
    Idle,
    LowMemory,
    Crashed,
}

impl Supervisor {
    fn run(&mut self) {
        if self.shared.work == Work::See && !self.shared.rest(AFTER_YOU) {
            return;
        }
        loop {
            let (wanted, quit, rests) = {
                let inner = self.shared.lock();
                let rests = inner.status.state == State::Resting && !inner.needed;
                (inner.wanted, inner.quit, rests)
            };
            if quit {
                return;
            }
            let wait = if !wanted {
                self.shared.set(State::Off);
                Duration::from_secs(3600)
            } else if !self.exe.is_file() {
                self.shared.set(State::Failed(
                    "a part of Hukum is missing. Install Hukum again. Your settings stay.".into(),
                ));
                Duration::from_secs(3600)
            } else if let Some(files) = self.files() {
                if rests && (self.power)().on_battery {
                    Duration::from_secs(5)
                } else {
                    self.start(files)
                }
            } else {
                self.shared.set(State::Missing);
                Duration::from_secs(5)
            };
            if !self.shared.rest(wait) {
                return;
            }
        }
    }

    /// Works until something ends it. Returns how long to wait then.
    fn start(&mut self, files: Files) -> Duration {
        let saving = (self.power)().saving;
        let hears = self.shared.work == Work::Hear;
        // Until it is loaded.
        let turn = (!hears).then(|| STARTING.lock().unwrap_or_else(|broken| broken.into_inner()));
        let place = if self.card_crashes >= 2 || saving || hears {
            place("", files)
        } else {
            place(&cards(&self.exe), files)
        };
        // A model on the graphics card leaves the main memory again.
        let needs = match (&place.card, hears) {
            (Some(_), _) => START_MEMORY,
            (None, true) => files.size(),
            (None, false) => files.size() + START_MEMORY,
        };
        if free_memory() < needs {
            self.shared.set(State::LowMemory);
            return Duration::from_secs(10);
        }
        match self.run_once(files, &place, saving, turn) {
            End::Asked => {
                // The user may have chosen another adapter.
                self.bad_adapter = false;
                Duration::ZERO
            }
            End::Idle => {
                self.shared.set(State::Resting);
                Duration::ZERO
            }
            End::LowMemory => {
                self.shared.set(State::LowMemory);
                // Not all engines at the same moment.
                Duration::from_secs(match self.shared.work {
                    Work::Think => 15,
                    Work::See => 25,
                    Work::Hear => 40,
                })
            }
            End::Crashed => self.after_crash(files),
        }
    }

    fn files(&self) -> Option<Files> {
        (self.pick)().map(|set| Files {
            set,
            // If Holo is here, the other model does not need eyes.
            eyes: set.eyes.is_ready()
                && (self.shared.work != Work::Think || models::seeing().is_none()),
            room: if self.shared.work == Work::See {
                CARD_MEMORY_HOLO
            } else {
                CARD_MEMORY
            },
        })
    }

    /// How long to wait before the next start.
    fn after_crash(&mut self, files: Files) -> Duration {
        let now = Instant::now();
        self.crashes.retain(|time| now - *time < CRASH_TIME);
        self.crashes.push(now);
        self.shared.lock().status.restarts += 1;
        if self.crashes.len() < MAX_CRASHES {
            self.shared.set(State::Starting);
            return Duration::from_millis(300) * 3_u32.pow(self.crashes.len() as u32 - 1);
        }
        self.crashes.clear();
        let is_intact = files.set.ai.is_intact() && (!files.eyes || files.set.eyes.is_intact());
        self.shared.set(if is_intact {
            State::Failed(
                "the local AI keeps stopping on this computer. Simple commands still work. You \
                 can try again in Settings."
                    .into(),
            )
        } else {
            State::Damaged
        });
        Duration::from_secs(3600)
    }

    fn run_once(
        &mut self,
        files: Files,
        place: &Place,
        saving: bool,
        turn: Option<MutexGuard<()>>,
    ) -> End {
        self.shared.set(State::Starting);
        self.shared.lock().needed = false;
        let adapter = (self.adapter)(files.set.ai.title).filter(|_| !self.bad_adapter);
        let started = self.launch(files, place, adapter.as_deref());
        let Some((mut child, connection)) = started else {
            return End::Crashed;
        };
        let on_card = place.card.is_some();
        {
            let mut inner = self.shared.lock();
            inner.status.title = files.set.ai.title;
            inner.status.sees = files.eyes;
            inner.status.on_graphics_card = on_card;
            inner.status.pid = Some(child.id());
            inner.status.adapted = adapter.is_some();
        }
        let loaded = self.load(&mut child, &connection);
        drop(turn);
        let end = if loaded {
            {
                let mut inner = self.shared.lock();
                inner.connection = Some(connection);
                // Loading was not a rest.
                inner.last_use = Instant::now();
            }
            self.shared.set(State::Ready);
            self.watch(&mut child, files, on_card, saving)
        } else {
            self.why(&mut child)
        };
        {
            let mut inner = self.shared.lock();
            inner.connection = None;
            inner.status.pid = None;
            inner.status.memory = 0;
            if let Some(job) = inner.job.take() {
                job.end();
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        if matches!(end, End::Crashed) && adapter.is_some() {
            log::engine("does not work with the adapter, going on without it");
            self.bad_adapter = true;
        } else if matches!(end, End::Crashed) {
            self.card_crashes += usize::from(on_card);
        }
        end
    }

    /// Is the server still there and able to talk?
    fn answers(&self) -> bool {
        let connection = self.shared.lock().connection.clone();
        let Some(to) = connection else { return true };
        let net = Net::in_background(Arc::new(Gate::default()), Duration::from_secs(5));
        let address = format!("{}health", to.base);
        net.and_then(|net| net.send(&address, None, &[], &mut || {}))
            .is_ok_and(|answer| answer.status == 200)
    }

    fn why(&self, child: &mut Child) -> End {
        let inner = self.shared.lock();
        if inner.quit || !inner.wanted {
            return End::Asked;
        }
        drop(inner);
        let _ = child.try_wait();
        End::Crashed
    }

    fn launch(
        &self,
        files: Files,
        place: &Place,
        adapter: Option<&Path>,
    ) -> Option<(Child, Connection)> {
        let secret = random_key()?;
        // Ask Windows for a free port.
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .and_then(|listener| listener.local_addr())
            .ok()?
            .port();
        let mut command = Command::new(&self.exe);
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("LLAMA_") {
                command.env_remove(name);
            }
        }
        command
            .env("LLAMA_API_KEY", &secret)
            .arg("--model")
            .arg(files.set.ai.path().ok()?)
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            // Sorting requests, pictures, and the rest. Each kind keeps its
            // own beginning in memory.
            // Translating is the fourth.
            .args(match self.shared.work {
                Work::Hear => ["--parallel", "1", "--ctx-size", "2048"],
                // A picture is about 1800, and the list of controls 1000.
                Work::See => ["--parallel", "1", "--ctx-size", "12288"],
                Work::Think if tongue::OFFERED => ["--parallel", "4", "--ctx-size", "32768"],
                Work::Think => ["--parallel", "3", "--ctx-size", "24576"],
            })
            .args(["--reasoning", "off", "--cache-ram", "0"])
            .args(["--no-ui", "--no-slots", "--offline", "--log-disable"]);
        let cores = std::thread::available_parallelism().map_or(4, usize::from);
        command.args(["--threads", &(cores / 2).clamp(2, 8).to_string()]);
        match &place.card {
            Some(card) => command.args(["--device", card, "--gpu-layers", "99"]),
            None => command.args(["--device", "none"]),
        };
        if let Some(adapter) = adapter {
            command.arg("--lora").arg(adapter);
        }
        if files.eyes {
            command.arg("--mmproj").arg(files.set.eyes.path().ok()?);
            if place.slow_eyes {
                command.arg("--no-mmproj-offload");
            } else {
                // With less, it finds places in small windows badly.
                command.args(["--image-min-tokens", "1024"]);
            }
        }
        let mut child = command
            .current_dir(self.exe.parent()?)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(match self.shared.work {
                // The user waits for it.
                Work::Hear => CREATE_NO_WINDOW,
                Work::Think | Work::See => CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY,
            })
            .spawn()
            .ok()?;
        let job = Job::with(&child);
        if job.is_none() {
            // It could stay behind after Hukum closed.
            let _ = child.kill();
        }
        self.shared.lock().job = Some(job?);
        let key = Key::new(&secret).ok()?;
        let base = format!("http://127.0.0.1:{port}/");
        let eyes = match (files.eyes, place.slow_eyes) {
            (false, _) => Eyes::None,
            (_, true) => Eyes::Slow,
            _ => Eyes::Fast,
        };
        Some((child, Connection::new(base, key, eyes)))
    }

    /// Wait until the model is loaded and has answered once.
    fn load(&self, child: &mut Child, connection: &Connection) -> bool {
        let Ok(net) = Net::in_background(Arc::new(Gate::default()), Duration::from_secs(2)) else {
            return false;
        };
        let address = format!("{}health", connection.base);
        let end = Instant::now() + LOAD_LIMIT;
        while Instant::now() < end && self.is_wanted() && matches!(child.try_wait(), Ok(None)) {
            let answer = net.send(&address, None, &[], &mut || {});
            if answer.is_ok_and(|a| a.status == 200) {
                return (self.warm_up)(connection) && self.is_wanted();
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    fn is_wanted(&self) -> bool {
        let inner = self.shared.lock();
        inner.wanted && !inner.quit
    }

    fn watch(&mut self, child: &mut Child, files: Files, on_card: bool, was_saving: bool) -> End {
        let mut low: Option<Instant> = None;
        let mut smaller = Instant::now();
        let still_low = match self.shared.work {
            Work::Think => STILL_LOW,
            Work::See => STILL_LOW_SIGHT,
            Work::Hear => STILL_LOW_SPEECH,
        };
        // Loading needs much that the work does not need.
        make_smaller(child);
        let (mut beat, mut missed) = (Instant::now(), 0);
        loop {
            if !matches!(child.try_wait(), Ok(None)) {
                return self.why(child);
            }
            if !self.is_wanted() {
                return End::Asked;
            }
            let (unused, at_work) = {
                let inner = self.shared.lock();
                let at_work = inner.connection.as_ref().is_some_and(Connection::is_in_use);
                (inner.last_use.elapsed(), at_work)
            };
            // The eyes arrived, or a better model, or the file is gone.
            if unused > CALM && !at_work && self.files() != Some(files) {
                return End::Asked;
            }
            let idle = unused > self.idle;
            let power = (self.power)();
            if on_card && idle && power.on_battery {
                return End::Idle;
            }
            // Now the graphics card may be used again.
            if idle && was_saving && !power.saving {
                return End::Asked;
            }
            // Other apps need the memory more.
            if free_memory() >= LOW_MEMORY {
                low = None;
            } else if !at_work {
                let since = *low.get_or_insert_with(Instant::now);
                if since.elapsed() > still_low {
                    return End::LowMemory;
                }
                if smaller.elapsed() > SMALLER_AGAIN {
                    smaller = Instant::now();
                    make_smaller(child);
                }
            }
            if beat.elapsed() > HEARTBEAT && !at_work {
                beat = Instant::now();
                missed = if self.answers() { 0 } else { missed + 1 };
                if missed >= MISSED_BEATS {
                    log::engine("hangs");
                    return End::Crashed;
                }
            }
            self.shared.lock().status.memory = memory_of(child) / MB;
            self.shared.rest(LOOK);
        }
    }
}

/// Everything in it ends when Hukum ends, even after a crash.
struct Job(HANDLE);

// A job handle may be used from any thread.
unsafe impl Send for Job {}

impl Job {
    fn with(child: &Child) -> Option<Self> {
        unsafe {
            let job = Self(CreateJobObjectW(None, None).ok()?);
            let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
            .ok()?;
            AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())).ok()?;
            Some(job)
        }
    }

    fn end(&self) {
        let _ = unsafe { TerminateJobObject(self.0, 1) };
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn random_key() -> Option<String> {
    let mut bytes = [0_u8; 24];
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok()
        .ok()?;
    Some(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn memory() -> Option<MEMORYSTATUSEX> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
    Some(status)
}

/// Memory that is free right now, in bytes.
pub fn free_memory() -> u64 {
    memory().map_or(u64::MAX, |status| status.ullAvailPhys)
}

/// Windows takes back the memory that the program does not use right now. What
/// it needs later comes back by itself.
fn make_smaller(child: &Child) {
    let _ = unsafe { EmptyWorkingSet(HANDLE(child.as_raw_handle())) };
}

fn memory_of(child: &Child) -> u64 {
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = size_of_val(&counters) as u32;
    let handle = HANDLE(child.as_raw_handle());
    if unsafe { GetProcessMemoryInfo(handle, &mut counters, size) }.is_ok() {
        counters.WorkingSetSize as u64
    } else {
        0
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Power {
    pub on_battery: bool,
    /// The battery saver of Windows is on.
    pub saving: bool,
}

/// On battery, or Windows saves energy. Work that can wait should wait.
pub fn saves_power() -> bool {
    let power = power();
    power.on_battery || power.saving
}

fn power() -> Power {
    let mut status = SYSTEM_POWER_STATUS::default();
    let known = unsafe { GetSystemPowerStatus(&mut status) }.is_ok();
    Power {
        on_battery: known && status.ACLineStatus == 0,
        saving: known && status.SystemStatusFlag == 1,
    }
}

/// What the server program can use to compute.
fn cards(exe: &Path) -> String {
    let output = Command::new(exe)
        .arg("--list-devices")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    output.map_or(String::new(), |output| {
        String::from_utf8_lossy(&output.stdout).into_owned()
    })
}

/// Everything on the card, or only the words, or nothing.
fn place(list: &str, files: Files) -> Place {
    let card = |size: u64| choose_card(list, (size + files.room) / MB);
    if let Some(card) = card(files.size()) {
        return Place {
            card: Some(card),
            slow_eyes: false,
        };
    }
    Place {
        card: card(files.set.ai.size),
        slow_eyes: true,
    }
}

/// Graphics inside the processor were slower than the processor itself.
fn is_card(name: &str) -> bool {
    let name = name.to_lowercase();
    name.contains("nvidia")
        || name.contains("radeon rx")
        || name.contains("radeon pro w")
        || (name.contains("arc")
            && [" a3", " a5", " a7", " b5", " b7"]
                .iter()
                .any(|m| name.contains(m)))
}

/// Lines such as `Vulkan1: NVIDIA GeForce RTX 3050 (3962 MiB, 3367 MiB free)`.
fn choose_card(list: &str, need: u64) -> Option<String> {
    list.lines()
        .filter_map(|line| {
            let (id, rest) = line.trim().split_once(": ")?;
            let (name, sizes) = rest.rsplit_once(" (")?;
            let free = sizes.split(", ").nth(1)?.split(' ').next()?;
            let free: u64 = free.parse().ok()?;
            let ok = id.starts_with("Vulkan") && is_card(name) && free >= need;
            ok.then(|| (free, id.to_string()))
        })
        .max()
        .map(|(_, id)| id)
}

/// All memory of this computer, in bytes.
pub fn total_memory() -> u64 {
    memory().map_or(0, |status| status.ullTotalPhys)
}

/// The memory of the best graphics card, in bytes. 0 without one.
pub fn card_memory() -> u64 {
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return 0;
    };
    (0..)
        .map_while(|at| unsafe { factory.EnumAdapters1(at) }.ok())
        .filter_map(|adapter| unsafe { adapter.GetDesc1() }.ok())
        .filter(|about| {
            let end = about.Description.iter().position(|c| *c == 0);
            let name = &about.Description[..end.unwrap_or(about.Description.len())];
            is_card(&String::from_utf16_lossy(name))
        })
        .map(|about| about.DedicatedVideoMemory as u64)
        .max()
        .unwrap_or(0)
}

/// Can this computer run the local AI at all? Before the download.
pub fn check_computer() -> Result<()> {
    if memory().is_some_and(|status| status.ullTotalPhys < 3500 * MB) {
        return Err(Error::failed(
            "this computer has less than 4 GB of memory. That is too little for the local AI. \
             Simple commands still work.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_real_graphics_card_with_enough_memory_is_used() {
        let list = "Available devices:\n  \
            Vulkan0: AMD Radeon 740M Graphics (8074 MiB, 7670 MiB free)\n  \
            Vulkan1: NVIDIA GeForce RTX 3050 Laptop GPU (3962 MiB, 3367 MiB free)\n";
        assert_eq!(choose_card(list, 2000).as_deref(), Some("Vulkan1"));
        assert_eq!(
            choose_card(&list.replace("3367", "900"), 2000),
            None,
            "full"
        );
        assert_eq!(
            choose_card(&list.replace("NVIDIA GeForce", "Basic"), 2000),
            None
        );
        assert_eq!(choose_card("Available devices:\n", 2000), None);
        let arc = "Vulkan0: Intel(R) Arc(TM) A770 Graphics (16000 MiB, 15000 MiB free)";
        assert_eq!(choose_card(arc, 2000).as_deref(), Some("Vulkan0"));
        let inside = "Vulkan0: Intel(R) Arc(TM) Graphics (16000 MiB, 15000 MiB free)";
        assert_eq!(choose_card(inside, 2000), None);
    }

    #[test]
    fn the_eyes_leave_the_card_first_if_it_is_too_small() {
        let files = Files {
            set: &models::NORMAL,
            eyes: true,
            room: CARD_MEMORY,
        };
        let on = |free: u64| {
            let list = format!("Vulkan1: NVIDIA GeForce GTX (4000 MiB, {free} MiB free)");
            let place = place(&list, files);
            (place.card.is_some(), place.slow_eyes)
        };
        assert_eq!(on(3300), (true, false));
        assert_eq!(on(2100), (true, true));
        assert_eq!(on(1500), (false, true));
        assert_eq!(place("", files).card, None);
    }

    #[test]
    fn a_question_keeps_the_engine_at_work_until_its_answer() {
        let key = Key::new("only-for-this-run").unwrap();
        let mine = Connection::new("http://127.0.0.1:1/".into(), key, Eyes::None);
        assert!(!mine.is_in_use());
        let question = mine.clone();
        assert!(mine.is_in_use());
        drop(question);
        assert!(!mine.is_in_use());
    }

    #[test]
    fn keys_are_long_and_different() {
        let (a, b) = (random_key().unwrap(), random_key().unwrap());
        assert!(a.len() == 48 && a != b);
    }

    #[test]
    fn a_missing_program_or_model_is_explained() {
        let nowhere = std::env::temp_dir().join("hukum-no-such-folder");
        let engine = Engine::start(nowhere, || Some(&models::NORMAL), Box::new(|_| true));
        let Err(error) = engine.connection(Duration::from_secs(3)) else {
            panic!("there is nothing to connect to");
        };
        let text = error.to_string();
        assert!(
            text.contains("Install Hukum again") || text.contains("not downloaded"),
            "{text}"
        );
        engine.set_wanted(false);
        assert_eq!(engine.status().state, State::Off);
    }
}
