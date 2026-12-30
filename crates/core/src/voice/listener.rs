//! Finds "Hukum" in running sound and takes the request that follows, until
//! the user stops talking. It gets the sound in pieces, so tests can use
//! recorded speech.

use std::collections::VecDeque;
use std::path::Path;

use sherpa_onnx::{
    KeywordSpotter, KeywordSpotterConfig, OnlineSpeechDenoiser, OnlineSpeechDenoiserConfig,
    OnlineStream, SileroVadModelConfig, VadModelConfig, VoiceActivityDetector,
};

use super::RATE;
use crate::types::{Error, Result};

/// The speech detector works in these steps: 32 ms.
const STEP: usize = 512;
const fn steps(milliseconds: usize) -> usize {
    milliseconds * RATE as usize / 1000 / STEP
}

/// Sound kept from before the name.
const KEPT: usize = RATE as usize * 3;
/// The name needs a pause before it, or "book him" would count too.
const PAUSE_BEFORE: usize = steps(200);
/// Speech is noticed late, so this much sound before it is looked at too.
/// With less, the name is cut. With more, noise hides its beginning.
const HEAD: usize = steps(400);
/// "Okay Hukum" may take this long before the name itself.
const LEAD: usize = steps(1000);
/// Silence that ends a request. The first value starts recognizing early.
const MAYBE_END: usize = steps(450);
const END: usize = steps(900);
/// After only "Hukum": time to think.
const THINKING: usize = steps(6000);
const LONGEST: usize = steps(16_000);
/// A pause after only the name.
const ONLY_NAME: usize = steps(300);
/// The two streams find the name at almost the same time.
const SECOND: usize = steps(600);
/// This much speech after the name counts as a request.
const REQUEST: usize = steps(200);

/// The name as the model hears it, in different accents.
const NAME: &[&str] = &[
    "HH UH1 K AH0 M",
    "HH UW1 K AH0 M",
    "HH UH1 K UH0 M",
    "HH UW1 K UW0 M",
    "HH UW1 K UH0 M",
    "HH UH1 K UH1 M",
    "HH UW1 K UH1 M",
    "HH UH1 K IH0 M",
    "HH UW1 K IH0 M",
    "HH UH1 K AH1 M",
    "HH UW1 K AH1 M",
    "HH UW1 K UW1 M",
    "HH UH0 K UH1 M",
    "HH UW0 K UH1 M",
    "HH UW0 K UW1 M",
];

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// It sounded like the name. The text decides later, so do not show
    /// anything yet.
    Woke,
    /// It was the name: it was also found in the sound without noise, or in
    /// the noise, whichever came second.
    Sure,
    /// The user may be done, or only said the name. The same sound comes again with `Heard`, if
    /// nothing more is said.
    Maybe(Vec<f32>),
    /// The whole request, with the name.
    Heard(Vec<f32>),
    /// Nothing was said.
    Quiet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// The microphone is on, but only a button starts a request.
    Idle,
    /// Listening for the name.
    Waiting,
    Hearing {
        /// The name is at the start.
        named: bool,
    },
}

pub struct Listener {
    vad: VoiceActivityDetector,
    /// Takes the noise of the room away before the name is searched.
    cleaner: OnlineSpeechDenoiser,
    spotter: KeywordSpotter,
    /// The same sound twice: as it is, and with the noise taken away. In a
    /// quiet room the first one hears more, in a noisy one the second.
    names: [OnlineStream; 2],
    /// Steps given to `names` since it was new.
    name_steps: usize,
    mode: Mode,
    /// Listen for the name when there is no request.
    by_name: bool,
    left: Vec<f32>,
    /// The last seconds, and for each step whether it was speech.
    sound: VecDeque<f32>,
    speech: VecDeque<bool>,
    /// Steps since the last speech.
    quiet: usize,
    request: Vec<f32>,
    request_steps: usize,
    /// Steps with speech after the name.
    spoken: usize,
    offered: bool,
    /// Which of the two streams did not find the name yet, and for how many
    /// steps it still may.
    second: Option<(usize, usize)>,
    /// Hukum is talking, so there is no pause before the name.
    talking: bool,
    /// For the picture on the screen: 0 to 1.
    pub level: f32,
}

impl Listener {
    pub fn new(folder: &Path) -> Result<Self> {
        let broken = || {
            Error::failed(
                "a part of Hukum's voice is missing. Install Hukum again. Your settings stay.",
            )
        };
        let file = |name: &str| {
            let path = folder.join(name);
            // The library ends the whole program if a file is missing.
            path.is_file()
                .then(|| path.to_string_lossy().into_owned())
                .ok_or_else(broken)
        };
        let vad = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(file("vad.onnx")?),
                threshold: 0.5,
                min_silence_duration: 0.1,
                min_speech_duration: 0.1,
                window_size: STEP as i32,
                max_speech_duration: 20.0,
            },
            sample_rate: RATE as i32,
            num_threads: 1,
            ..Default::default()
        };
        let mut config = KeywordSpotterConfig::default();
        let model = &mut config.model_config;
        model.transducer.encoder = Some(file("encoder.onnx")?);
        model.transducer.decoder = Some(file("decoder.onnx")?);
        model.transducer.joiner = Some(file("joiner.onnx")?);
        model.tokens = Some(file("tokens.txt")?);
        model.num_threads = 1;
        // Measured with 48 spoken examples in five kinds of noise, and with
        // 450 s of ordinary talk: a score of 5 finds a few more, but then
        // ordinary talk wakes it too.
        config.keywords_score = 4.0;
        config.keywords_threshold = 0.05;
        config.max_active_paths = 8;
        let lines: Vec<String> = NAME.iter().map(|name| format!("{name} @HUKUM")).collect();
        config.keywords_buf = Some(lines.join("\n"));

        let vad = VoiceActivityDetector::create(&vad, 30.0).ok_or_else(broken)?;
        let spotter = KeywordSpotter::create(&config).ok_or_else(broken)?;
        let mut cleaner = OnlineSpeechDenoiserConfig::default();
        cleaner.model.gtcrn.model = Some(file("clean.onnx")?);
        let cleaner = OnlineSpeechDenoiser::create(&cleaner).ok_or_else(broken)?;
        Ok(Self {
            vad,
            cleaner,
            names: [spotter.create_stream(), spotter.create_stream()],
            spotter,
            name_steps: 0,
            mode: Mode::Idle,
            by_name: false,
            left: Vec::new(),
            sound: VecDeque::new(),
            speech: VecDeque::new(),
            quiet: usize::MAX / 2,
            request: Vec::new(),
            request_steps: 0,
            spoken: 0,
            offered: false,
            second: None,
            talking: false,
            level: 0.0,
        })
    }

    /// Listen for the name, or only after a button.
    pub fn set_by_name(&mut self, on: bool) {
        self.by_name = on;
        if !matches!(self.mode, Mode::Hearing { .. }) {
            self.rest();
        }
    }

    pub fn set_talking(&mut self, on: bool) {
        self.talking = on;
    }

    pub fn is_hearing(&self) -> bool {
        matches!(self.mode, Mode::Hearing { .. })
    }

    /// The name was said, and now the user waits for a sign.
    pub fn waits_for_request(&self) -> bool {
        self.mode == (Mode::Hearing { named: true })
            && self.quiet >= ONLY_NAME
            && self.spoken < REQUEST + steps(150)
    }

    /// The user pressed the button. No name is needed.
    pub fn start(&mut self) {
        self.mode = Mode::Hearing { named: false };
        self.second = None;
        self.request.clear();
        self.request_steps = 0;
        self.spoken = 0;
        self.offered = false;
        self.quiet = 0;
    }

    /// Finish now with what was said so far, or forget it.
    pub fn finish(&mut self, keep: bool) -> Option<Event> {
        if !self.is_hearing() {
            return None;
        }
        let request = std::mem::take(&mut self.request);
        let said = keep && self.spoken > 0;
        self.rest();
        Some(if said {
            Event::Heard(request)
        } else {
            Event::Quiet
        })
    }

    fn rest(&mut self) {
        self.mode = if self.by_name {
            Mode::Waiting
        } else {
            Mode::Idle
        };
        self.request = Vec::new();
        self.level = 0.0;
        self.new_name();
    }

    fn new_name(&mut self) {
        self.names = [self.spotter.create_stream(), self.spotter.create_stream()];
        self.cleaner.reset();
        self.name_steps = 0;
    }

    /// 16 kHz mono sound, in pieces of any size.
    pub fn feed(&mut self, sound: &[f32]) -> Vec<Event> {
        let mut events = Vec::new();
        self.left.extend_from_slice(sound);
        let whole = self.left.len() - self.left.len() % STEP;
        let ready: Vec<f32> = self.left.drain(..whole).collect();
        for step in ready.chunks(STEP) {
            if let Some(event) = self.step(step) {
                events.push(event);
            }
        }
        events
    }

    fn step(&mut self, step: &[f32]) -> Option<Event> {
        if self.mode == Mode::Idle {
            return None;
        }
        self.vad.accept_waveform(step);
        // Finished pieces are not needed here.
        self.vad.clear();
        let speech = self.vad.detected();
        self.quiet = if speech {
            0
        } else {
            self.quiet.saturating_add(1)
        };
        self.sound.extend(step);
        self.speech.push_back(speech);
        if self.sound.len() > KEPT {
            self.sound.drain(..STEP);
            self.speech.pop_front();
        }
        match self.mode {
            Mode::Idle => None,
            Mode::Waiting => self.wait(step),
            Mode::Hearing { named } => self.hear(step, speech, named),
        }
    }

    /// Looking for the name costs more than looking for speech, so it only
    /// happens around speech.
    fn wait(&mut self, step: &[f32]) -> Option<Event> {
        if self.quiet > steps(500) {
            if self.name_steps > 0 {
                self.new_name();
            }
            return None;
        }
        if self.name_steps == 0 {
            let before = self.sound.len().min(STEP * HEAD);
            let start: Vec<f32> = self
                .sound
                .range(self.sound.len() - before..)
                .copied()
                .collect();
            self.look_at(&start);
            self.name_steps = before / STEP;
        } else {
            self.look_at(step);
            self.name_steps += 1;
        }
        for at in 0..self.names.len() {
            while let Some(ago) = self.find_name(at) {
                if self.talking || self.has_pause(ago) {
                    return Some(self.wake(ago, 1 - at));
                }
            }
        }
        // A long talk near the computer: do not let the stream grow.
        if self.name_steps > steps(20_000) {
            self.new_name();
        }
        None
    }

    /// How many steps ago the name began in this stream, if it is there.
    fn find_name(&self, at: usize) -> Option<usize> {
        let name = &self.names[at];
        while self.spotter.is_ready(name) {
            self.spotter.decode(name);
            let Some(found) = self.spotter.get_result(name) else {
                continue;
            };
            if found.keyword.is_empty() {
                continue;
            }
            let start = found.timestamps.first().copied().unwrap_or(0.0).max(0.0);
            let start = (start * RATE as f32) as usize / STEP;
            self.spotter.reset(name);
            return Some(self.name_steps.saturating_sub(start));
        }
        None
    }

    fn look_at(&self, sound: &[f32]) {
        self.names[0].accept_waveform(RATE as i32, sound);
        let clean = self.cleaner.run(sound, RATE as i32);
        if !clean.samples.is_empty() {
            self.names[1].accept_waveform(RATE as i32, &clean.samples);
        }
    }

    /// Was there a pause shortly before the name, which began `ago` steps
    /// before now?
    fn has_pause(&self, ago: usize) -> bool {
        let now = self.speech.len();
        let end = now.saturating_sub(ago.saturating_sub(steps(150)));
        let start = now.saturating_sub(ago + LEAD + PAUSE_BEFORE);
        let mut run = 0;
        // Before the first sound there was silence.
        if start == 0 && now < KEPT / STEP {
            run = PAUSE_BEFORE;
        }
        self.speech.range(start..end).any(|speech| {
            run = if *speech { 0 } else { run + 1 };
            run >= PAUSE_BEFORE
        }) || run >= PAUSE_BEFORE
    }

    fn wake(&mut self, ago: usize, other: usize) -> Event {
        let from = self.sound.len().saturating_sub((ago + steps(400)) * STEP);
        self.start();
        self.mode = Mode::Hearing { named: true };
        self.request = self.sound.range(from..).copied().collect();
        self.second = Some((other, SECOND));
        Event::Woke
    }

    fn hear(&mut self, step: &[f32], speech: bool, named: bool) -> Option<Event> {
        self.request.extend_from_slice(step);
        self.request_steps += 1;
        self.spoken += usize::from(speech);
        let power = step.iter().map(|s| s * s).sum::<f32>() / step.len() as f32;
        // Quiet speech should be visible too.
        let level = ((power.sqrt().max(1e-5).log10() * 20.0 + 55.0) / 40.0).clamp(0.0, 1.0);
        self.level = self.level * 0.6 + level * 0.4;

        if let Some((stream, left)) = self.second {
            self.look_at(step);
            self.name_steps += 1;
            if self.find_name(stream).is_some() {
                self.second = None;
                return Some(Event::Sure);
            }
            self.second = left.checked_sub(1).map(|left| (stream, left));
        }

        // The end of the name itself is not a request yet.
        let has_request = self.spoken >= if named { REQUEST + steps(150) } else { REQUEST };
        if self.request_steps >= LONGEST {
            return self.finish(true);
        }
        if !has_request {
            // Only the name so far. Was it the name?
            if named && self.quiet == ONLY_NAME && !self.offered {
                self.offered = true;
                return Some(Event::Maybe(self.request.clone()));
            }
            return (self.request_steps >= THINKING && self.quiet >= MAYBE_END).then(|| {
                if named && self.spoken > 0 {
                    // Perhaps a very short word. The text decides.
                    return self.finish(true).unwrap_or(Event::Quiet);
                }
                self.finish(false).unwrap_or(Event::Quiet)
            });
        }
        if speech {
            self.offered = false;
        } else if self.quiet >= END {
            return self.finish(true);
        } else if self.quiet >= MAYBE_END && !self.offered {
            self.offered = true;
            return Some(Event::Maybe(self.request.clone()));
        }
        None
    }
}
