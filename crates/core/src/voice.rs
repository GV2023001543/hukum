//! Voice input: record, then recognize on this computer. Sound stays in
//! memory and is thrown away afterwards. Nothing here runs a command.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use sha2::{Digest, Sha256};
use url::Url;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::privacy;
use crate::types::{Error, Result};

const MODEL_URL: &str =
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin";
const MODEL_SIZE: u64 = 147_964_211;
const MODEL_SHA256: &str = "a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002";

/// What the recognizer needs.
const RATE: u32 = 16_000;
const FRAME: usize = RATE as usize / 50;
const LONGEST: Duration = Duration::from_secs(12);
/// The recognizer looks at this much sound, in steps of 20 ms. The full 30
/// seconds would take twice as long.
const WINDOW: i32 = 768;
/// Examples of commands make short ones much clearer to the model.
const HINT: &str = "Open Notepad. Open downloads. Open Bluetooth settings. Click Save. Click 3. \
                    Type hello. Press Ctrl+S. Scroll down. Volume up. Mute. Minimize window. \
                    Close window. Search weather. Show numbers.";

// ----- The model file -----

/// `%LOCALAPPDATA%\Hukum\models\ggml-base.en.bin`
pub fn model_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(Path::new(&base).join("Hukum/models/ggml-base.en.bin"))
}

/// Only a checked file ever gets this name.
pub fn is_ready() -> bool {
    model_path()
        .and_then(|path| std::fs::metadata(path).ok())
        .is_some_and(|file| file.len() == MODEL_SIZE)
}

pub fn delete_model() -> Result<()> {
    match model_path().map(std::fs::remove_file) {
        Some(Err(error)) if error.kind() != std::io::ErrorKind::NotFound => Err(Error::failed(
            "the speech model could not be deleted. Restart Hukum and try again.",
        )),
        _ => Ok(()),
    }
}

/// Call this only after the user agreed. `progress` gets 0 to 100.
pub fn download(cancel: &AtomicBool, progress: &mut dyn FnMut(u8)) -> Result<()> {
    let path = model_path()
        .ok_or_else(|| Error::failed("Windows did not say where to save the speech model."))?;
    let part = path.with_extension("part");
    let result = fetch(&part, cancel, progress).and_then(|()| {
        std::fs::rename(&part, &path)
            .map_err(|_| Error::failed("the speech model could not be saved. Try again."))
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

fn fetch(part: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(u8)) -> Result<()> {
    let offline = |_| Error::failed("the download did not work. Check the internet and try again.");
    let disk = |_| Error::failed("the speech model could not be saved. Is the disk full?");
    let wrong = || Error::failed("the file was not the expected one, so it was deleted.");
    if let Some(folder) = part.parent() {
        std::fs::create_dir_all(folder).map_err(disk)?;
    }
    let mut file = std::fs::File::create(part).map_err(disk)?;
    let client = reqwest::Client::builder()
        // Followed below, so that each address is checked.
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(30))
        .build()
        .map_err(offline)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Error::failed("the download could not start. Restart Hukum."))?;

    let hash = runtime.block_on(async {
        let mut url = Url::parse(MODEL_URL).map_err(|_| wrong())?;
        let mut hops = 0;
        let mut response = loop {
            if !privacy::may_download(&url) {
                return Err(wrong());
            }
            let response = client.get(url.clone()).send().await.map_err(offline)?;
            if !response.status().is_redirection() {
                break response.error_for_status().map_err(offline)?;
            }
            hops += 1;
            let next = response.headers().get(reqwest::header::LOCATION);
            url = next
                .filter(|_| hops <= 3)
                .and_then(|to| url.join(to.to_str().ok()?).ok())
                .ok_or_else(wrong)?;
        };
        let (mut hash, mut size) = (Sha256::new(), 0);
        while let Some(bytes) = response.chunk().await.map_err(offline)? {
            if cancel.load(SeqCst) {
                return Err(Error::failed("you cancelled the download."));
            }
            size += bytes.len() as u64;
            if size > MODEL_SIZE {
                return Err(wrong());
            }
            hash.update(&bytes);
            file.write_all(&bytes).map_err(disk)?;
            progress((size * 100 / MODEL_SIZE) as u8);
        }
        Ok(hash.finalize())
    })?;
    let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    if hash != MODEL_SHA256 {
        return Err(wrong());
    }
    file.sync_all().map_err(disk)
}

// ----- Recording -----

/// Record until the user stops talking, `done` is set or time runs out.
/// Returns 16 kHz mono sound.
pub fn listen(done: &AtomicBool) -> Result<Vec<f32>> {
    let no_mic = |_| {
        Error::failed(
            "the microphone did not start. Check it in Windows Settings, Privacy & security, \
             Microphone.",
        )
    };
    let device = cpal::default_host()
        .default_input_device()
        .ok_or_else(|| Error::failed("Windows has no microphone. Connect one and try again."))?;
    let config = device.default_input_config().map_err(no_mic)?;
    let (rate, format) = (config.sample_rate(), config.sample_format());
    let (tx, rx) = mpsc::channel();
    let stream = match format {
        SampleFormat::F32 => input::<f32>(&device, config.into(), tx),
        SampleFormat::I16 => input::<i16>(&device, config.into(), tx),
        SampleFormat::I32 => input::<i32>(&device, config.into(), tx),
        _ => return Err(Error::failed("this microphone uses an unknown format.")),
    }
    .map_err(no_mic)?;
    stream.play().map_err(no_mic)?;

    let end = Instant::now() + LONGEST;
    let mut sound = Vec::new();
    let mut pause = Pause::new(rate);
    while !done.load(SeqCst) && Instant::now() < end {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(part) => {
                let finished = pause.add(&part);
                sound.extend(part);
                if finished {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Error::failed("the microphone was disconnected. Try again."));
            }
        }
    }
    drop(stream);
    if !pause.spoke() {
        return Err(Error::failed(
            "I did not hear anything. Check the microphone and speak a little louder.",
        ));
    }
    Ok(resample(&sound, rate))
}

/// The sender goes away on an error, which ends the recording.
fn input<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    tx: Sender<Vec<f32>>,
) -> std::result::Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels.max(1));
    let tx = std::sync::Arc::new(std::sync::Mutex::new(Some(tx)));
    let on_error = std::sync::Arc::clone(&tx);
    device.build_input_stream(
        config,
        move |data: &[T], _: &_| {
            let mono = data.chunks(channels).map(|frame| {
                let sum: f32 = frame.iter().map(|s| s.to_sample::<f32>()).sum();
                sum / channels as f32
            });
            if let Ok(tx) = tx.lock()
                && let Some(tx) = tx.as_ref()
            {
                let _ = tx.send(mono.collect());
            }
        },
        move |error| {
            use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
            if !matches!(error.kind(), DeviceChanged | RealtimeDenied | Xrun)
                && let Ok(mut tx) = on_error.lock()
            {
                tx.take();
            }
        },
        None,
    )
}

/// Notices when the user stops talking.
struct Pause {
    /// Samples in 20 ms.
    frame: usize,
    left: Vec<f32>,
    /// The quietest frame so far.
    noise: f32,
    loud: u32,
    quiet: u32,
}

impl Pause {
    const LOUD_FRAMES: u32 = 8;
    const QUIET_FRAMES: u32 = 55;

    fn new(rate: u32) -> Self {
        Self {
            frame: (rate / 50).max(1) as usize,
            left: Vec::new(),
            noise: 0.02,
            loud: 0,
            quiet: 0,
        }
    }

    fn spoke(&self) -> bool {
        self.loud >= Self::LOUD_FRAMES
    }

    /// True once there was speech and then about a second of silence.
    fn add(&mut self, sound: &[f32]) -> bool {
        self.left.extend_from_slice(sound);
        let whole = self.left.len() - self.left.len() % self.frame;
        for frame in self.left[..whole].chunks(self.frame) {
            let power = frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32;
            let level = power.sqrt();
            // Exact silence means the microphone is still starting.
            if level > 0.0 {
                self.noise = self.noise.min(level);
            }
            if level > (self.noise * 3.5).max(0.004) {
                self.loud += 1;
                self.quiet = 0;
            } else {
                self.quiet += 1;
            }
        }
        self.left.drain(..whole);
        self.spoke() && self.quiet >= Self::QUIET_FRAMES
    }
}

/// Change to 16 kHz. A low-pass filter first removes what 16 kHz cannot
/// hold, or it would come back as noise.
fn resample(sound: &[f32], rate: u32) -> Vec<f32> {
    if rate == RATE || sound.is_empty() {
        return sound.to_vec();
    }
    const HALF: isize = 24;
    let step = f64::from(rate) / f64::from(RATE);
    let cutoff = (1.0 / step).min(1.0) * 0.92;
    let count = (sound.len() as f64 / step) as usize;
    let reach = (HALF as f64 * step.max(1.0)) as isize;
    (0..count)
        .map(|i| {
            let center = i as f64 * step;
            let first = center.floor() as isize;
            let (mut sum, mut weights) = (0.0, 0.0);
            for at in (first - reach + 1)..=(first + reach) {
                let x = at as f64 - center;
                let angle = std::f64::consts::PI * x * cutoff;
                let sinc = if angle.abs() < 1e-9 {
                    1.0
                } else {
                    angle.sin() / angle
                };
                let window = 0.5 + 0.5 * (std::f64::consts::PI * x / reach as f64).cos();
                let weight = sinc * window;
                weights += weight;
                if let Some(sample) = usize::try_from(at).ok().and_then(|at| sound.get(at)) {
                    sum += f64::from(*sample) * weight;
                }
            }
            (sum / weights) as f32
        })
        .collect()
}

// ----- Recognizing -----

pub struct Ear(WhisperContext);

impl Ear {
    /// Takes a moment, so keep it for the next command.
    pub fn new() -> Result<Self> {
        let path = model_path()
            .filter(|_| is_ready())
            .ok_or_else(|| Error::failed("voice needs its speech model. Get it in Settings."))?;
        // The library prints a lot otherwise.
        whisper_rs::install_logging_hooks();
        let mut params = WhisperContextParameters::default();
        params.use_gpu(false);
        WhisperContext::new_with_params(&path, params)
            .map(Self)
            .map_err(|_| {
                Error::failed(
                    "the speech model did not load. Delete it in Settings and download it again.",
                )
            })
    }

    /// 16 kHz mono sound to a command. The user checks it before it runs.
    pub fn recognize(&self, sound: &[f32]) -> Result<String> {
        let failed = |_| Error::failed("the speech could not be recognized. Try again.");
        let mut params = FullParams::new(SamplingStrategy::BeamSearch {
            beam_size: 5,
            patience: -1.0,
        });
        let cores = std::thread::available_parallelism().map_or(4, usize::from);
        params.set_n_threads((cores / 2).clamp(1, 8) as i32);
        params.set_language(Some("en"));
        params.set_initial_prompt(HINT);
        params.set_audio_ctx(WINDOW);
        params.set_no_context(true);
        params.set_no_timestamps(true);
        params.set_single_segment(true);
        params.set_suppress_nst(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);

        // Very short sound is not accepted, so add silence.
        let mut sound = sound.to_vec();
        sound.resize(sound.len().max(RATE as usize * 3 / 2) + FRAME * 10, 0.0);
        let mut state = self.0.create_state().map_err(failed)?;
        state.full(params, &sound).map_err(failed)?;
        let text: String = state.as_iter().map(|part| part.to_string()).collect();
        let text = tidy(&text);
        if text.is_empty() {
            return Err(Error::failed("I did not understand that. Say it again."));
        }
        Ok(text)
    }
}

/// The model writes sentences and notes such as [BLANK_AUDIO].
fn tidy(text: &str) -> String {
    let (mut out, mut depth) = (String::new(), 0_u32);
    for letter in text.chars() {
        match letter {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 && !letter.is_control() => out.push(letter),
            _ => {}
        }
    }
    let words: Vec<&str> = out.split_whitespace().collect();
    words
        .join(" ")
        .trim_matches(|c: char| ".,!?\"".contains(c) || c.is_whitespace())
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hertz: f32, rate: u32, seconds: f32, loudness: f32) -> Vec<f32> {
        (0..(rate as f32 * seconds) as usize)
            .map(|i| (i as f32 * hertz * std::f32::consts::TAU / rate as f32).sin() * loudness)
            .collect()
    }

    fn level(sound: &[f32]) -> f32 {
        (sound.iter().map(|s| s * s).sum::<f32>() / sound.len() as f32).sqrt()
    }

    #[test]
    fn sentences_become_commands() {
        assert_eq!(tidy(" Open Notepad."), "Open Notepad");
        assert_eq!(tidy(" [BLANK_AUDIO] (music) "), "");
        assert_eq!(tidy("\"Search  weather\"!"), "Search weather");
        assert_eq!(tidy("Open wikipedia.org"), "Open wikipedia.org");
    }

    #[test]
    fn resampling_keeps_speech_and_removes_what_does_not_fit() {
        for rate in [44_100, 48_000, 8_000] {
            let low = resample(&tone(440.0, rate, 0.5, 0.5), rate);
            assert!((low.len() as i64 - 8000).abs() <= 1, "{rate}");
            let expected = tone(440.0, RATE, 0.5, 0.5);
            let middle = 1000..7000;
            let wrong: Vec<f32> = middle.map(|i| low[i] - expected[i]).collect();
            assert!(level(&wrong) < 0.01, "{rate}: {}", level(&wrong));
        }
        let high = resample(&tone(12_000.0, 48_000, 0.5, 0.5), 48_000);
        assert!(level(&high[1000..7000]) < 0.01);
    }

    #[test]
    fn recording_ends_after_speech_and_a_pause() {
        let rate = 16_000;
        let hiss = |seconds| tone(200.0, rate, seconds, 0.001);
        let mut pause = Pause::new(rate);
        assert!(!pause.add(&hiss(3.0)), "silence alone must not end it");
        assert!(!pause.spoke());
        assert!(!pause.add(&tone(200.0, rate, 0.6, 0.2)));
        assert!(pause.spoke());
        assert!(!pause.add(&hiss(0.5)), "a short pause is part of speech");
        assert!(!pause.add(&tone(200.0, rate, 0.6, 0.2)));
        assert!(pause.add(&hiss(1.3)));
    }

    #[test]
    fn the_download_stays_at_the_known_site() {
        let may = |url: &str| privacy::may_download(&Url::parse(url).unwrap());
        assert!(may(MODEL_URL));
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
    }
}
