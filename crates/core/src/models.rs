//! The files Hukum gets once, during setup: the local AI and its eyes. Which
//! ones depends on this computer. A download can be cancelled and goes on
//! later from the same place. A file only gets its real name after its
//! checksum was right.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

use sha2::{Digest, Sha256};
use url::Url;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::core::HSTRING;

use crate::engine;
use crate::privacy;
use crate::types::{Error, Result};

/// One file, from one address, with one known content.
#[derive(Debug, PartialEq, Eq)]
pub struct Model {
    /// How the user knows it.
    pub name: &'static str,
    /// The name that its maker gave it.
    pub title: &'static str,
    file: &'static str,
    url: &'static str,
    pub size: u64,
    sha256: &'static str,
}

/// The local AI. All of them are Qwen models under the Apache License 2.0.
#[derive(Debug, PartialEq, Eq)]
pub struct Set {
    /// Understands requests and answers questions.
    pub ai: Model,
    /// Turns a picture into something the AI understands. Without this file
    /// the AI works too, but it cannot look at the screen.
    pub eyes: Model,
}

/// For a graphics card with 6 GB or more.
pub static LARGE: Set = Set {
    ai: Model {
        name: "local AI",
        title: "Qwen3.5 4B",
        file: "Qwen3.5-4B-Q4_K_M.gguf",
        url: "https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/resolve/e87f176479d0855a907a41277aca2f8ee7a09523/Qwen3.5-4B-Q4_K_M.gguf",
        size: 2_740_937_888,
        sha256: "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4",
    },
    eyes: Model {
        name: "eyes of the local AI",
        title: "Qwen3.5 4B",
        file: "mmproj-Qwen3.5-4B-Q8_0.gguf",
        url: "https://huggingface.co/ggml-org/Qwen3.5-4B-GGUF/resolve/8d43d974efc48399cb58957ad49c8b26bf5a109c/mmproj-Qwen3.5-4B-Q8_0.gguf",
        size: 366_894_560,
        sha256: "5a5ba634d46f9888599963bfc52194eadf099e1efdbee46d71957d911cf62654",
    },
};

/// Measured: 42 of 45 easy facts were right. The small one had about 38.
pub static NORMAL: Set = Set {
    ai: Model {
        name: "local AI",
        title: "Qwen3.5 2B",
        file: "Qwen3.5-2B-Q4_K_M.gguf",
        url: "https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/resolve/f6d5376be1edb4d416d56da11e5397a961aca8ae/Qwen3.5-2B-Q4_K_M.gguf",
        size: 1_280_835_840,
        sha256: "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223",
    },
    eyes: Model {
        name: "eyes of the local AI",
        title: "Qwen3.5 2B",
        file: "Qwen3.5-2B.mmproj-Q8_0.gguf",
        url: "https://huggingface.co/mradermacher/Qwen3.5-2B-GGUF/resolve/064259e76b8b1f0ab1b0f5d948f58cf911507933/Qwen3.5-2B.mmproj-Q8_0.gguf",
        size: 364_664_384,
        sha256: "526dbf85f350baf3a5107b1f14e629e94571c7cbab4277476fbdaaa8c4a31a64",
    },
};

/// For computers with less memory.
pub static SMALL: Set = Set {
    ai: Model {
        name: "local AI",
        title: "Qwen3.5 0.8B",
        file: "Qwen3.5-0.8B-Q4_K_M.gguf",
        url: "https://huggingface.co/unsloth/Qwen3.5-0.8B-GGUF/resolve/6ab461498e2023f6e3c1baea90a8f0fe38ab64d0/Qwen3.5-0.8B-Q4_K_M.gguf",
        size: 532_517_120,
        sha256: "bd258782e35f7f458f8aced1adc053e6e92e89bc735ba3be89d38a06121dc517",
    },
    eyes: Model {
        name: "eyes of the local AI",
        title: "Qwen3.5 0.8B",
        file: "mmproj-Qwen3.5-0.8B-Q8_0.gguf",
        url: "https://huggingface.co/ggml-org/Qwen3.5-0.8B-GGUF/resolve/1c0b5292de5ccd62235595d1557c0d70d46c3d9d/mmproj-Qwen3.5-0.8B-Q8_0.gguf",
        size: 115_923_616,
        sha256: "6c956be1be0cedf25f0c0452c0ec3d084608a5207ffca064f28ced88ace4d84d",
    },
};

/// Hears more words right than the speech model inside the installer. Measured
/// with 300 real requests: 52 % without any mistake instead of 39 %. The name
/// "Hukum" is the work of the other one.
pub static HEARING: Set = Set {
    ai: Model {
        name: "ears",
        title: "Qwen3-ASR 0.6B",
        file: "Qwen3-ASR-0.6B-Q4_K_M.gguf",
        url: "https://huggingface.co/mradermacher/Qwen3-ASR-0.6B-GGUF/resolve/39c0af5b4099296b922e9b61db2fce4317fe2d35/Qwen3-ASR-0.6B.Q4_K_M.gguf",
        size: 484_216_288,
        sha256: "40d27969c614b4492f330baa41fcc8d00e25264aebbe3f16eaf5e4bd5af35cd5",
    },
    eyes: Model {
        name: "ears",
        title: "Qwen3-ASR 0.6B",
        file: "Qwen3-ASR-0.6B-sound-Q8_0.gguf",
        url: "https://huggingface.co/mradermacher/Qwen3-ASR-0.6B-GGUF/resolve/39c0af5b4099296b922e9b61db2fce4317fe2d35/Qwen3-ASR-0.6B.mmproj-Q8_0.gguf",
        size: 214_392_608,
        sha256: "0138afe958883431cffc177cbb24b2ec2f2f56c2766d2cf7f02157d707b684ad",
    },
};

/// Looks at the screen and decides what to do there. H Company trained it for
/// that, from the smallest Qwen3.5, and gives it away under the Apache License
/// 2.0. There is no small file from them, so this is a copy by someone else.
/// Measured with 60 screens of apps and websites: 90 % of the places were
/// right, and 83 % with the eyes of the 2B model, which need more time.
pub static SEEING: Set = Set {
    ai: Model {
        name: "eyes of the local AI",
        title: "Holo3.1 0.8B",
        file: "Holo-3.1-0.8B.Q4_K_M.gguf",
        url: "https://huggingface.co/mradermacher/Holo-3.1-0.8B-GGUF/resolve/a78bdf3064781ab564fcc7e189bd49765809820b/Holo-3.1-0.8B.Q4_K_M.gguf",
        size: 672_330_784,
        sha256: "b591d94d48d425170057668d35531db1f5556384f41b172009656b58b110df15",
    },
    eyes: Model {
        name: "eyes of the local AI",
        title: "Holo3.1 0.8B",
        file: "Holo-3.1-0.8B.mmproj-Q8_0.gguf",
        url: "https://huggingface.co/mradermacher/Holo-3.1-0.8B-GGUF/resolve/a78bdf3064781ab564fcc7e189bd49765809820b/Holo-3.1-0.8B.mmproj-Q8_0.gguf",
        size: 115_924_352,
        sha256: "edef9f77b4432a046c6585dcaec76c8ac48f56f0d975e5e4f02bb9b38090c62e",
    },
};

/// It runs next to the other one and needs about 1 GB. Smaller computers use
/// the eyes of the model they already have.
pub fn wants_seeing() -> bool {
    engine::total_memory() >= 7_000_000_000
}

/// For the engine that sees: both files or nothing.
pub fn seeing() -> Option<&'static Set> {
    let ready = SEEING.ai.is_ready() && SEEING.eyes.is_ready();
    (ready && wants_seeing()).then_some(&SEEING)
}

/// It needs about 1 GB besides everything else.
pub fn wants_hearing() -> bool {
    engine::total_memory() >= 7_000_000_000
}

/// For the engine that hears: both files or nothing.
pub fn hearing() -> Option<&'static Set> {
    let ready = HEARING.ai.is_ready() && HEARING.eyes.is_ready();
    (ready && wants_hearing()).then_some(&HEARING)
}

/// The best one first.
static ALL: [&Set; 3] = [&LARGE, &NORMAL, &SMALL];

/// Earlier versions downloaded their speech model.
const OLD: [&str; 2] = ["ggml-base.en.bin", "ggml-base.en.part"];

/// Which one fits a computer with this much memory, and this much on its
/// graphics card. In bytes.
fn fitting(memory: u64, card: u64) -> &'static Set {
    const GB: u64 = 1_000_000_000;
    if memory >= 12 * GB && card >= 57 * GB / 10 {
        &LARGE
    } else if memory >= 11 * GB || (memory >= 7 * GB && card >= 38 * GB / 10) {
        &NORMAL
    } else {
        &SMALL
    }
}

/// The local AI for this computer.
pub fn wanted() -> &'static Set {
    static SET: OnceLock<&Set> = OnceLock::new();
    SET.get_or_init(|| fitting(engine::total_memory(), engine::card_memory()))
}

/// The one that can work now. After new memory or a new graphics card, the
/// old one goes on until the better one is here.
pub fn usable() -> Option<&'static Set> {
    let not_too_large = ALL.iter().copied().skip_while(|set| *set != wanted());
    not_too_large.into_iter().find(|set| set.ai.is_ready())
}

/// Give the user back the space of files that nothing needs any more.
pub fn remove_unused() {
    if let Ok(folder) = folder() {
        for file in OLD {
            let _ = std::fs::remove_file(folder.join(file));
        }
    }
    if wanted().ai.is_ready() {
        remove_others();
    }
    if seeing().is_some() {
        // Holo does their work now.
        let _ = wanted().eyes.delete();
    }
}

/// The AI that was right for this computer before.
pub fn remove_others() {
    for set in ALL.iter().filter(|set| **set != wanted()) {
        let _ = set.ai.delete();
        let _ = set.eyes.delete();
    }
}

/// Free space to leave on the disk.
const SPARE_DISK: u64 = 500_000_000;
/// A lost connection is tried again, from where it stopped.
const TRIES: u32 = 6;

/// `%LOCALAPPDATA%\Hukum\models`
fn folder() -> Result<PathBuf> {
    std::env::var_os("LOCALAPPDATA")
        .map(|base| Path::new(&base).join("Hukum").join("models"))
        .ok_or_else(|| Error::failed("Windows did not say where to save files."))
}

/// The drive for the files, such as "C:", and its free space.
pub fn drive() -> Option<(String, u64)> {
    let mut folder = folder().ok()?;
    let name = folder.to_string_lossy().chars().take(2).collect();
    // The folder is made with the first download.
    while !folder.is_dir() {
        folder = folder.parent()?.to_path_buf();
    }
    Some((name, free_disk(&folder)?))
}

impl Model {
    /// Space that has to be free for the rest of the file.
    pub fn needs(&self) -> u64 {
        match self.size.saturating_sub(self.received()) {
            0 => 0,
            rest => rest + SPARE_DISK,
        }
    }

    pub fn path(&self) -> Result<PathBuf> {
        Ok(folder()?.join(self.file))
    }

    /// Quick: only a checked file ever gets this name.
    pub fn is_ready(&self) -> bool {
        self.path()
            .and_then(|path| std::fs::metadata(path).map_err(|_| Error::failed("missing")))
            .is_ok_and(|file| file.len() == self.size)
    }

    /// Reads the whole file. For "Repair".
    pub fn is_intact(&self) -> bool {
        self.is_ready()
            && self
                .path()
                .is_ok_and(|path| hash_file(&path) == self.sha256)
    }

    /// How much is already here, for "Continue".
    pub fn received(&self) -> u64 {
        if self.is_ready() {
            return self.size;
        }
        let part = self.path().map(|path| part_of(&path));
        part.ok()
            .and_then(|path| std::fs::metadata(path).ok())
            .map_or(0, |file| file.len().min(self.size))
    }

    pub fn delete(&self) -> Result<()> {
        let path = self.path()?;
        for path in [part_of(&path), path] {
            match std::fs::remove_file(path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(Error::failed(format!(
                        "the {} could not be deleted. Restart Hukum and try again.",
                        self.name
                    )));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Call this only after the user agreed. `progress` gets the bytes that
    /// are here so far.
    pub fn download(&self, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> Result<()> {
        if self.is_ready() {
            progress(self.size);
            return Ok(());
        }
        let source = Source {
            allowed: privacy::may_download,
            wait: Duration::from_secs(2),
        };
        self.fetch(&self.path()?, self.url, &source, cancel, progress)
    }

    fn fetch(
        &self,
        path: &Path,
        url: &str,
        source: &Source,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u64),
    ) -> Result<()> {
        let part = part_of(path);
        let folder = path.parent().unwrap_or(path);
        std::fs::create_dir_all(folder).map_err(|_| self.disk_error())?;
        let have = std::fs::metadata(&part).map_or(0, |file| file.len());
        let need = self.size.saturating_sub(have);
        if free_disk(folder).is_some_and(|free| free < need + SPARE_DISK) {
            return Err(Error::failed(format!(
                "there is not enough free disk space for the {}. Free {} MB and try again.",
                self.name,
                (need + SPARE_DISK) / 1_000_000
            )));
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| Error::failed("the download could not start. Restart Hukum."))?;
        let mut tries = 0;
        let mut best = have;
        loop {
            let result = runtime.block_on(self.receive(&part, url, source, cancel, progress));
            match result {
                Ok(()) => break,
                Err(Trouble::Final(error)) => return Err(error),
                Err(Trouble::Again) => {
                    let now = std::fs::metadata(&part).map_or(0, |file| file.len());
                    // Real progress earns new tries.
                    tries = if now > best { 1 } else { tries + 1 };
                    best = best.max(now);
                    if tries >= TRIES {
                        return Err(Error::failed(
                            "the download stopped. Check the internet, then try again. It goes \
                             on from where it stopped.",
                        ));
                    }
                    for _ in 0..(source.wait * tries).as_millis() / 50 {
                        if cancel.load(SeqCst) {
                            return Err(cancelled());
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        }
        if hash_file(&part) != self.sha256 {
            let _ = std::fs::remove_file(&part);
            return Err(Error::failed(format!(
                "the {} was damaged on the way, so it was deleted. Try again.",
                self.name
            )));
        }
        std::fs::rename(&part, path).map_err(|_| self.disk_error())
    }

    /// Get the rest of the file.
    async fn receive(
        &self,
        part: &Path,
        url: &str,
        source: &Source,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u64),
    ) -> std::result::Result<(), Trouble> {
        let last = |error: Error| Trouble::Final(error);
        let odd = || Trouble::Final(Error::failed("the download site gave an odd answer."));
        let mut have = std::fs::metadata(part).map_or(0, |file| file.len());
        if have > self.size {
            std::fs::remove_file(part).map_err(|_| last(self.disk_error()))?;
            have = 0;
        }
        progress(have);
        if have == self.size {
            return Ok(());
        }
        let client = reqwest::Client::builder()
            // Followed below, so that each address is checked.
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| Trouble::Again)?;
        let mut url = Url::parse(url).map_err(|_| odd())?;
        let mut hops = 0;
        let mut response = loop {
            if !(source.allowed)(&url) {
                return Err(odd());
            }
            let mut request = client.get(url.clone());
            if have > 0 {
                request = request.header(reqwest::header::RANGE, format!("bytes={have}-"));
            }
            let answer = tokio::select! {
                answer = request.send() => answer.map_err(|_| Trouble::Again)?,
                () = until(cancel) => return Err(last(cancelled())),
            };
            if !answer.status().is_redirection() {
                break answer;
            }
            hops += 1;
            let next = answer.headers().get(reqwest::header::LOCATION);
            url = next
                .filter(|_| hops <= 3)
                .and_then(|to| url.join(to.to_str().ok()?).ok())
                .ok_or_else(odd)?;
        };
        let mut options = std::fs::OpenOptions::new();
        match response.status().as_u16() {
            206 => {
                // It must really be the part that is missing.
                let range = response.headers().get(reqwest::header::CONTENT_RANGE);
                let expected = format!("bytes {have}-{}/{}", self.size - 1, self.size);
                if range.and_then(|r| r.to_str().ok()) != Some(expected.as_str()) {
                    return Err(odd());
                }
                options.append(true);
            }
            200 => {
                have = 0;
                options.write(true).truncate(true);
            }
            500..=599 | 429 | 408 => return Err(Trouble::Again),
            _ => return Err(odd()),
        }
        let mut file = options
            .create(true)
            .open(part)
            .map_err(|_| last(self.disk_error()))?;
        while have < self.size {
            let bytes = tokio::select! {
                bytes = response.chunk() => bytes.map_err(|_| Trouble::Again)?,
                () = until(cancel) => return Err(last(cancelled())),
            };
            let Some(bytes) = bytes else {
                return Err(Trouble::Again);
            };
            have += bytes.len() as u64;
            if have > self.size {
                drop(file);
                let _ = std::fs::remove_file(part);
                return Err(odd());
            }
            file.write_all(&bytes)
                .map_err(|_| last(self.disk_error()))?;
            progress(have);
        }
        file.sync_all().map_err(|_| last(self.disk_error()))
    }

    fn disk_error(&self) -> Error {
        Error::failed(format!(
            "the {} could not be saved. Is the disk full?",
            self.name
        ))
    }
}

struct Source {
    allowed: fn(&Url) -> bool,
    /// Before the second try. Later ones wait longer.
    wait: Duration,
}

enum Trouble {
    Again,
    Final(Error),
}

fn cancelled() -> Error {
    Error::failed("you cancelled the download. What is already here is kept for the next time.")
}

async fn until(cancel: &AtomicBool) {
    while !cancel.load(SeqCst) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn part_of(path: &Path) -> PathBuf {
    path.with_extension("part")
}

pub(crate) fn hash_file(path: &Path) -> String {
    let mut hash = Sha256::new();
    let Ok(mut file) = std::fs::File::open(path) else {
        return String::new();
    };
    let mut buffer = vec![0; 1 << 20];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => hash.update(&buffer[..count]),
            Err(_) => return String::new(),
        }
    }
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub fn free_disk(folder: &Path) -> Option<u64> {
    let mut free = 0;
    let folder = HSTRING::from(folder);
    unsafe { GetDiskFreeSpaceExW(&folder, Some(&mut free), None, None) }
        .is_ok()
        .then_some(free)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    const TEXT: &[u8] = b"the quick brown fox jumps over the lazy dog";

    fn model(sha256: &'static str) -> Model {
        Model {
            name: "test model",
            title: "Test",
            file: "unused",
            url: "",
            size: TEXT.len() as u64,
            sha256,
        }
    }

    /// Serves TEXT, but at most `most` bytes for each request.
    fn site(most: usize) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/file", listener.local_addr().unwrap());
        let ranges = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&ranges);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let lines: Vec<String> = BufReader::new(stream.try_clone().unwrap())
                    .lines()
                    .map_while(|line| line.ok().filter(|l| !l.is_empty()))
                    .collect();
                let range = lines
                    .iter()
                    .find_map(|l| {
                        l.to_lowercase()
                            .strip_prefix("range: bytes=")
                            .map(String::from)
                    })
                    .unwrap_or_default();
                let from: usize = range.trim_end_matches('-').parse().unwrap_or(0);
                seen.lock().unwrap().push(range);
                let rest = &TEXT[from..];
                let status = if from > 0 { "206 Partial" } else { "200 OK" };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\ncontent-range: bytes {from}-{}/{}\r\n\r\n",
                    rest.len(),
                    TEXT.len() - 1,
                    TEXT.len()
                );
                // Then the connection is lost.
                let _ = stream.write_all(&rest[..rest.len().min(most)]);
            }
        });
        (address, ranges)
    }

    fn place(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("hukum-models-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        folder.join(name)
    }

    const HERE: Source = Source {
        allowed: |_| true,
        wait: Duration::from_millis(1),
    };
    const RIGHT: &str = "05c6e08f1d9fdafa03147fcb8f82f124c76d2f70e3d989dc8aadb5e7d7450bec";

    #[test]
    fn a_lost_connection_goes_on_from_the_same_place() {
        let (url, ranges) = site(20);
        let path = place("lost.bin");
        let mut last = 0;
        let never = AtomicBool::new(false);
        let model = model(RIGHT);
        model
            .fetch(&path, &url, &HERE, &never, &mut |n| last = n)
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), TEXT);
        assert_eq!(last, TEXT.len() as u64);
        assert_eq!(*ranges.lock().unwrap(), ["", "20-", "40-"]);
        assert!(!part_of(&path).exists());
    }

    #[test]
    fn a_wrong_file_is_never_kept() {
        let (url, _) = site(1000);
        let path = place("wrong.bin");
        let never = AtomicBool::new(false);
        let error = model("00").fetch(&path, &url, &HERE, &never, &mut |_| {});
        assert!(error.unwrap_err().to_string().contains("damaged"));
        assert!(!path.exists() && !part_of(&path).exists());
    }

    #[test]
    fn cancelling_keeps_what_is_here_and_no_progress_gives_up() {
        let path = place("cancel.bin");
        std::fs::write(part_of(&path), &TEXT[..7]).unwrap();
        let (url, _) = site(0);
        let now = AtomicBool::new(true);
        let model = model(RIGHT);
        let error = model.fetch(&path, &url, &HERE, &now, &mut |_| {});
        assert!(error.unwrap_err().to_string().contains("cancelled"));
        assert_eq!(std::fs::read(part_of(&path)).unwrap(), &TEXT[..7]);

        now.store(false, SeqCst);
        let error = model.fetch(&path, &url, &HERE, &now, &mut |_| {});
        assert!(error.unwrap_err().to_string().contains("download stopped"));
        assert_eq!(std::fs::read(part_of(&path)).unwrap(), &TEXT[..7]);
    }

    #[test]
    fn memory_and_graphics_card_decide_which_model_fits() {
        const GB: u64 = 1_000_000_000;
        let title = |memory, card| fitting(memory * GB, card * GB / 10).ai.title;
        // A computer with 16 GB: without a card, with 4 GB and with 8 GB.
        assert_eq!(title(16, 0), "Qwen3.5 2B");
        assert_eq!(title(16, 41), "Qwen3.5 2B");
        assert_eq!(title(16, 85), "Qwen3.5 4B");
        // With 8 GB, only a card makes room for the normal one.
        assert_eq!(title(8, 0), "Qwen3.5 0.8B");
        assert_eq!(title(8, 41), "Qwen3.5 2B");
        assert_eq!(title(8, 85), "Qwen3.5 2B");
        assert_eq!(title(4, 0), "Qwen3.5 0.8B");
        // Without an answer from Windows.
        assert_eq!(title(0, 0), "Qwen3.5 0.8B");
    }

    #[test]
    fn a_download_stays_at_the_known_site() {
        let may = |url: &str| privacy::may_download(&Url::parse(url).unwrap());
        let mut names = Vec::new();
        let all = ALL.iter().copied().chain([&HEARING, &SEEING]);
        for model in all.flat_map(|set| [&set.ai, &set.eyes]) {
            assert!(may(model.url));
            assert!(model.sha256.len() == 64 && model.url.ends_with(".gguf"));
            assert!(!names.contains(&model.file), "one file for each name");
            names.push(model.file);
        }
        assert!(may("https://us.aws.cdn.hf.co/file"));
        for url in [
            "http://huggingface.co/x",
            "https://huggingface.co.evil.com/x",
            "https://evilhf.co/x",
            "https://huggingface.co:8443/x",
            "https://user@huggingface.co/x",
        ] {
            assert!(!may(url), "{url}");
        }
        let elsewhere = Source {
            allowed: privacy::may_download,
            wait: Duration::ZERO,
        };
        let (url, ranges) = site(1000);
        let never = AtomicBool::new(false);
        let result = model(RIGHT).fetch(&place("no.bin"), &url, &elsewhere, &never, &mut |_| {});
        assert!(result.is_err() && ranges.lock().unwrap().is_empty());
    }
}
