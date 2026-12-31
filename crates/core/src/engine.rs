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
use windows::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

use crate::brain::net::Net;
use crate::keys::Key;
use crate::log;
use crate::models::Model;
use crate::privacy::Gate;
use crate::stop;
use crate::types::{Error, Result};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BELOW_NORMAL_PRIORITY: u32 = 0x0000_4000;
const MB: u64 = 1 << 20;
/// Free memory that starting needs besides the model itself, and below which
/// other apps come first.
const START_MEMORY: u64 = 600 * MB;
const LOW_MEMORY: u64 = 350 * MB;
/// Besides the model itself, in MB.
const VIDEO_MEMORY: u64 = 800;
/// Loading from a slow disk, and the first start on a graphics card.
const LOAD_LIMIT: Duration = Duration::from_secs(90);
const LOOK: Duration = Duration::from_millis(500);
/// A graphics card with a model in it never sleeps, and that empties the
/// battery. So after this time without work the model leaves it.
const IDLE: Duration = Duration::from_secs(20 * 60);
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
    pub on_graphics_card: bool,
    /// Main memory in use, in MB.
    pub memory: u64,
    /// Restarts after a crash since Hukum started.
    pub restarts: u32,
    pub pid: Option<u32>,
}

/// Where the running server listens, and its password for this run.
#[derive(Clone)]
pub struct Connection {
    pub base: String,
    pub key: Arc<Key>,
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
        if self.status.state == State::Resting {
            self.needed = true;
            self.retry = true;
        }
    }
}

struct Shared {
    inner: Mutex<Inner>,
    changed: Condvar,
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
            log::engine(match state {
                State::Off => "off",
                State::Missing => "model missing",
                State::Starting => "starting",
                State::Ready => "ready",
                State::Resting => "resting",
                State::LowMemory => "low memory",
                State::Damaged => "model damaged",
                State::Failed(_) => "failed",
            });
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
    pub fn start(folder: PathBuf, model: &'static Model, warm_up: WarmUp) -> Self {
        Self::start_with(folder, model, warm_up, IDLE, power)
    }

    /// Tests use another time and pretend to be on battery.
    pub fn start_with(
        folder: PathBuf,
        model: &'static Model,
        warm_up: WarmUp,
        idle: Duration,
        power: fn() -> Power,
    ) -> Self {
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                status: Status {
                    state: State::Off,
                    on_graphics_card: false,
                    memory: 0,
                    restarts: 0,
                    pid: None,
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
                    model,
                    warm_up,
                    crashes: Vec::new(),
                    card_crashes: 0,
                    idle,
                    power,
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
        let end = Instant::now() + limit;
        let mut inner = self.shared.lock();
        inner.use_now();
        self.shared.changed.notify_all();
        loop {
            if let Some(connection) = &inner.connection {
                return Ok(connection.clone());
            }
            let waiting = matches!(
                inner.status.state,
                State::Starting | State::Resting | State::Off
            );
            if !waiting || !inner.wanted || Instant::now() >= end {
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
    model: &'static Model,
    warm_up: WarmUp,
    crashes: Vec<Instant>,
    /// How often it crashed on the graphics card. Once can be a driver that
    /// started again, twice means: use the processor.
    card_crashes: usize,
    idle: Duration,
    power: fn() -> Power,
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
            } else if !self.model.is_ready() {
                self.shared.set(State::Missing);
                Duration::from_secs(5)
            } else if !self.exe.is_file() {
                self.shared.set(State::Failed(
                    "a part of Hukum is missing. Install Hukum again. Your settings stay.".into(),
                ));
                Duration::from_secs(3600)
            } else if rests && (self.power)().on_battery {
                Duration::from_secs(5)
            } else if free_memory() < self.model.size + START_MEMORY {
                self.shared.set(State::LowMemory);
                Duration::from_secs(10)
            } else {
                match self.run_once() {
                    End::Asked => Duration::ZERO,
                    End::Idle => {
                        self.shared.set(State::Resting);
                        Duration::ZERO
                    }
                    End::LowMemory => {
                        self.shared.set(State::LowMemory);
                        Duration::from_secs(30)
                    }
                    End::Crashed => self.after_crash(),
                }
            };
            if !self.shared.rest(wait) {
                return;
            }
        }
    }

    /// How long to wait before the next start.
    fn after_crash(&mut self) -> Duration {
        let now = Instant::now();
        self.crashes.retain(|time| now - *time < CRASH_TIME);
        self.crashes.push(now);
        self.shared.lock().status.restarts += 1;
        if self.crashes.len() < MAX_CRASHES {
            self.shared.set(State::Starting);
            return Duration::from_millis(300) * 3_u32.pow(self.crashes.len() as u32 - 1);
        }
        self.crashes.clear();
        self.shared.set(if self.model.is_intact() {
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

    fn run_once(&mut self) -> End {
        self.shared.set(State::Starting);
        self.shared.lock().needed = false;
        let saving = (self.power)().saving;
        let card = if self.card_crashes >= 2 || saving {
            None
        } else {
            find_card(&self.exe, self.model.size / MB + VIDEO_MEMORY)
        };
        let Some((mut child, connection)) = self.launch(card.as_deref()) else {
            return End::Crashed;
        };
        {
            let mut inner = self.shared.lock();
            inner.status.on_graphics_card = card.is_some();
            inner.status.pid = Some(child.id());
        }
        let end = if self.load(&mut child, &connection) {
            {
                let mut inner = self.shared.lock();
                inner.connection = Some(connection);
                // Loading was not a rest.
                inner.last_use = Instant::now();
            }
            self.shared.set(State::Ready);
            self.watch(&mut child, card.is_some(), saving)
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
        if matches!(end, End::Crashed) {
            self.card_crashes += usize::from(card.is_some());
        }
        end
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

    fn launch(&self, card: Option<&str>) -> Option<(Child, Connection)> {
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
            .arg(self.model.path().ok()?)
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            // Two conversations at most: sorting requests, and the rest.
            .args(["--parallel", "2", "--ctx-size", "16384"])
            .args(["--reasoning", "off", "--cache-ram", "0"])
            .args(["--no-ui", "--no-slots", "--offline", "--log-disable"]);
        let cores = std::thread::available_parallelism().map_or(4, usize::from);
        command.args(["--threads", &(cores / 2).clamp(2, 8).to_string()]);
        match card {
            Some(card) => command.args(["--device", card, "--gpu-layers", "99"]),
            None => command.args(["--device", "none"]),
        };
        let mut child = command
            .current_dir(self.exe.parent()?)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY)
            .spawn()
            .ok()?;
        let job = Job::with(&child);
        if job.is_none() {
            // It could stay behind after Hukum closed.
            let _ = child.kill();
        }
        self.shared.lock().job = Some(job?);
        let key = Arc::new(Key::new(&secret).ok()?);
        let base = format!("http://127.0.0.1:{port}/");
        Some((child, Connection { base, key }))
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

    fn watch(&mut self, child: &mut Child, on_card: bool, was_saving: bool) -> End {
        let mut low = 0;
        loop {
            if !matches!(child.try_wait(), Ok(None)) {
                return self.why(child);
            }
            if !self.is_wanted() {
                return End::Asked;
            }
            let idle = self.shared.lock().last_use.elapsed() > self.idle;
            let power = (self.power)();
            if on_card && idle && power.on_battery {
                return End::Idle;
            }
            // Now the graphics card may be used again.
            if idle && was_saving && !power.saving {
                return End::Asked;
            }
            // Other apps need the memory more. Twice, because it jumps.
            low = if free_memory() < LOW_MEMORY {
                low + 1
            } else {
                0
            };
            if low >= 6 {
                return End::LowMemory;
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

fn power() -> Power {
    let mut status = SYSTEM_POWER_STATUS::default();
    let known = unsafe { GetSystemPowerStatus(&mut status) }.is_ok();
    Power {
        on_battery: known && status.ACLineStatus == 0,
        saving: known && status.SystemStatusFlag == 1,
    }
}

fn find_card(exe: &Path, need: u64) -> Option<String> {
    let output = Command::new(exe)
        .arg("--list-devices")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    choose_card(&String::from_utf8_lossy(&output.stdout), need)
}

/// Lines such as `Vulkan1: NVIDIA GeForce RTX 3050 (3962 MiB, 3367 MiB free)`.
/// Graphics inside the processor were slower than the processor itself.
fn choose_card(list: &str, need: u64) -> Option<String> {
    let is_card = |name: &str| {
        let name = name.to_lowercase();
        name.contains("nvidia")
            || name.contains("radeon rx")
            || name.contains("radeon pro w")
            || (name.contains("arc")
                && [" a3", " a5", " a7", " b5", " b7"]
                    .iter()
                    .any(|m| name.contains(m)))
    };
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

/// Can this computer run the local AI at all? For the setup window.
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
    use crate::models;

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
    fn keys_are_long_and_different() {
        let (a, b) = (random_key().unwrap(), random_key().unwrap());
        assert!(a.len() == 48 && a != b);
    }

    #[test]
    fn a_missing_program_or_model_is_explained() {
        let nowhere = std::env::temp_dir().join("hukum-no-such-folder");
        let engine = Engine::start(nowhere, &models::LOCAL_AI, Box::new(|_| true));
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
