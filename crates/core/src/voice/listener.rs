//! Finds "Hukum" in running sound and takes the request that follows, until
//! the user stops talking. Other people may talk and a television may run
//! meanwhile. It gets the sound in pieces, so tests can use recorded speech.

use std::collections::VecDeque;
use std::path::Path;

use sherpa_onnx::{SileroVadModelConfig, VadModelConfig, VoiceActivityDetector};

use super::RATE;
use super::name::NameFinder;
use crate::intent::Sounded;
use crate::types::{Error, Result};

/// The speech detector works in these steps: 32 ms.
const STEP: usize = 512;
const fn steps(milliseconds: usize) -> usize {
    milliseconds * RATE as usize / 1000 / STEP
}

/// Sound kept from before the name.
const KEPT: usize = steps(3000);
/// The name itself and the moment until it is noticed.
const NAME: usize = steps(1000);
/// So much of that must be speech.
const TALKED: usize = steps(160);

/// How sure the name finder must be. From `SURE` on, Hukum reacts at once.
/// Below, the text of the request decides. Measured with 10 hours of other
/// people's speech: 80 times an hour, 20 times, and once in 3 hours.
const PERHAPS: f32 = 0.12;
const LIKELY: f32 = 0.6;
const SURE: f32 = 0.978;
/// The same name is not counted twice: the finder has to forget it first.
const FORGOTTEN: f32 = 0.08;

/// Silence that ends a request. The first value starts recognizing early.
const MAYBE_END: usize = steps(400);
const END: usize = steps(800);
/// What comes later than this after the user's last word is not kept. It
/// could be somebody else.
const AFTER: usize = steps(300);
/// After only "Hukum": time to think.
const THINKING: usize = steps(6000);
const LONGEST: usize = steps(16_000);
/// A pause after only the name.
const ONLY_NAME: usize = steps(300);
/// If there is no pause, the text is looked at after this time, and again
/// until it shows whether it was the name.
const LOOK: usize = steps(1000);
/// This much speech after the name counts as a request.
const REQUEST: usize = steps(200);
/// The end of the name itself, after it was noticed, is not a request yet.
const NAME_END: usize = steps(150);
/// The level is taken from this much sound, so that single loud moments of
/// other people do not count.
const SMOOTH: usize = steps(160);

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Something sounded like the name. The text may decide later, so do not
    /// show anything yet.
    Woke,
    /// How much it sounded like the name. Follows `Woke`, and comes again if
    /// the rest of the name makes it clearer.
    Name(Sounded),
    /// The user may be done, or only said the name. The same sound comes
    /// again with `Heard`, if nothing more is said.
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
    finder: NameFinder,
    /// The finder forgot the last name, so the next one is a new one.
    ready: bool,
    mode: Mode,
    /// Listen for the name when there is no request.
    by_name: bool,
    left: Vec<f32>,
    /// The last seconds, and the level of each step in dB.
    sound: VecDeque<f32>,
    levels: VecDeque<f32>,
    /// Whether somebody was talking in these steps.
    speech: VecDeque<bool>,
    /// How loud the room is without the user, and how loud the user is.
    room: f32,
    voice: f32,
    /// Steps of talk without any pause.
    talk: usize,
    /// Steps since anybody, and since the user, said something.
    silent: usize,
    quiet: usize,
    request: Vec<f32>,
    request_steps: usize,
    /// Steps in which the user spoke after the name.
    spoken: usize,
    offered: bool,
    sounded: Option<Sounded>,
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
        let vad = folder.join("vad.onnx");
        // The library ends the whole program if a file is missing.
        if !vad.is_file() {
            return Err(broken());
        }
        let vad = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(vad.to_string_lossy().into_owned()),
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
        Ok(Self {
            vad: VoiceActivityDetector::create(&vad, 30.0).ok_or_else(broken)?,
            finder: NameFinder::new(folder).ok_or_else(broken)?,
            ready: true,
            mode: Mode::Idle,
            by_name: false,
            left: Vec::new(),
            sound: VecDeque::new(),
            levels: VecDeque::new(),
            speech: VecDeque::new(),
            room: -60.0,
            voice: -30.0,
            talk: 0,
            silent: usize::MAX / 2,
            quiet: usize::MAX / 2,
            request: Vec::new(),
            request_steps: 0,
            spoken: 0,
            offered: false,
            sounded: None,
            level: 0.0,
        })
    }

    /// Listen for the name, or only after a button.
    pub fn set_by_name(&mut self, on: bool) {
        self.by_name = on;
        if !self.is_hearing() {
            self.rest();
        }
    }

    /// Is somebody talking right now?
    pub fn is_speech(&self) -> bool {
        self.silent == 0
    }

    pub fn is_hearing(&self) -> bool {
        matches!(self.mode, Mode::Hearing { .. })
    }

    /// The name was said, and now the user waits for a sign.
    pub fn waits_for_request(&self) -> bool {
        self.mode == (Mode::Hearing { named: true })
            && self.quiet >= ONLY_NAME
            && !self.has_request(true)
    }

    fn has_request(&self, named: bool) -> bool {
        self.spoken >= REQUEST + if named { NAME_END } else { 0 }
    }

    /// The user pressed the button. No name is needed.
    pub fn start(&mut self) {
        self.begin(false);
        // The user did not speak yet, so this is only a first guess.
        self.room = self.part(0..self.levels.len(), 30).unwrap_or(-60.0);
        self.voice = self.room + 6.0;
    }

    fn begin(&mut self, named: bool) {
        self.mode = Mode::Hearing { named };
        self.request.clear();
        self.request_steps = 0;
        self.spoken = 0;
        self.offered = false;
        self.sounded = None;
        self.quiet = 0;
    }

    /// The text showed that it was the name.
    pub fn confirm(&mut self) {
        if self.is_hearing() {
            self.sounded = Some(Sounded::Surely);
        }
    }

    /// The text showed a whole request, such as "stop". That can be shorter
    /// than anything that would count by its sound.
    pub fn has_words(&mut self) {
        self.spoken = self.spoken.max(REQUEST + NAME_END);
    }

    /// For tests: the room, the user, now, and whether that counts as the user.
    pub fn levels_now(&self) -> String {
        let now = self.levels.back().copied().unwrap_or(-90.0);
        let user = if self.is_user() { "user" } else { "others" };
        let (room, voice) = (self.room, self.voice);
        format!(
            "room {room:.0} user {voice:.0} now {now:.0} dB, {user}, quiet {}",
            self.quiet
        )
    }

    /// Finish now with what was said so far, or forget it.
    pub fn finish(&mut self, keep: bool) -> Option<Event> {
        if !self.is_hearing() {
            return None;
        }
        let request = self.said();
        let said = keep && self.spoken > 0;
        self.rest();
        Some(if said {
            Event::Heard(request)
        } else {
            Event::Quiet
        })
    }

    /// The request until the user's last word.
    fn said(&self) -> Vec<f32> {
        let extra = self.quiet.saturating_sub(AFTER) * STEP;
        self.request[..self.request.len().saturating_sub(extra)].to_vec()
    }

    fn rest(&mut self) {
        self.mode = if self.by_name {
            Mode::Waiting
        } else {
            Mode::Idle
        };
        self.request = Vec::new();
        self.level = 0.0;
    }

    /// 16 kHz mono sound, in pieces of any size.
    pub fn feed(&mut self, sound: &[f32]) -> Vec<Event> {
        let mut events = Vec::new();
        self.left.extend_from_slice(sound);
        let whole = self.left.len() - self.left.len() % STEP;
        let ready: Vec<f32> = self.left.drain(..whole).collect();
        for step in ready.chunks(STEP) {
            self.step(step, &mut events);
        }
        events
    }

    fn step(&mut self, step: &[f32], events: &mut Vec<Event>) {
        if self.mode == Mode::Idle {
            return;
        }
        self.vad.accept_waveform(step);
        // Finished pieces are not needed here.
        self.vad.clear();
        let speech = self.vad.detected();
        self.silent = if speech {
            0
        } else {
            self.silent.saturating_add(1)
        };
        self.talk = if speech { self.talk + 1 } else { 0 };
        if self.talk > LONGEST && self.mode == Mode::Waiting {
            // It keeps all sound until there is a pause, and a television has none.
            self.vad.reset();
            self.talk = 0;
        }
        let power = step.iter().map(|s| s * s).sum::<f32>() / step.len() as f32;
        self.levels.push_back(power.max(1e-9).log10() * 10.0);
        self.sound.extend(step);
        self.speech.push_back(speech);
        if self.levels.len() > KEPT {
            self.levels.pop_front();
            self.speech.pop_front();
            self.sound.drain(..STEP);
        }

        if let Some(score) = self.finder.feed(step).filter(|_| self.by_name) {
            // A fan or a click can sound a little like the name. Nobody said it.
            let recent = self.speech.iter().rev().take(NAME);
            let talked = recent.filter(|speech| **speech).count() >= TALKED;
            self.judge(if talked { score } else { 0.0 }, events);
        }
        if let Mode::Hearing { named } = self.mode {
            self.hear(step, speech, named, events);
        }
    }

    /// Was this the name?
    fn judge(&mut self, score: f32, events: &mut Vec<Event>) {
        let sounded = match score {
            SURE.. => Some(Sounded::Surely),
            LIKELY.. => Some(Sounded::Likely),
            PERHAPS.. => Some(Sounded::Perhaps),
            _ => None,
        };
        let sure = Some(Sounded::Surely);
        let waiting = match self.mode {
            Mode::Waiting => true,
            // Said again because nothing seemed to happen.
            Mode::Hearing { named: true } if self.sounded == sure => {
                sounded == sure && !self.has_request(true)
            }
            // The first one was perhaps somebody on television, and this one
            // is the user.
            Mode::Hearing { named: true } => sounded >= self.sounded,
            _ => false,
        };
        if sounded.is_some() && self.ready && waiting {
            self.ready = false;
            self.wake();
            events.push(Event::Woke);
        } else if score < FORGOTTEN {
            self.ready = true;
        }
        let hearing = self.mode == (Mode::Hearing { named: true });
        if let Some(now) = sounded
            && hearing
            && !self.ready
            && sounded > self.sounded
        {
            self.sounded = sounded;
            events.push(Event::Name(now));
        }
    }

    fn wake(&mut self) {
        self.begin(true);
        let name = self.levels.len().saturating_sub(NAME);
        self.voice = self.part(name..self.levels.len(), 85).unwrap_or(-30.0);
        self.room = self.part(0..name, 50).unwrap_or(-60.0);
        self.request = self.sound.range(name * STEP..).copied().collect();
    }

    /// The level that so many percent of these steps do not reach.
    fn part(&self, steps: std::ops::Range<usize>, percent: usize) -> Option<f32> {
        let mut levels: Vec<f32> = self.levels.range(steps).copied().collect();
        levels.sort_by(f32::total_cmp);
        levels
            .get(levels.len().saturating_sub(1) * percent / 100)
            .copied()
    }

    /// The user is close to the microphone, others are not. So only sound
    /// that is about as loud as the name was counts as the user.
    fn is_user(&self) -> bool {
        let last = self.levels.len().min(SMOOTH);
        let levels = self.levels.range(self.levels.len() - last..);
        let power: f32 = levels.map(|level| 10_f32.powf(level / 10.0)).sum();
        let now = (power / last.max(1) as f32).log10() * 10.0;
        let between = self.room + 0.45 * (self.voice - self.room);
        now >= between.max(self.voice - 14.0).min(self.voice - 3.0)
    }

    fn hear(&mut self, step: &[f32], speech: bool, named: bool, events: &mut Vec<Event>) {
        self.request.extend_from_slice(step);
        self.request_steps += 1;
        let now = self.levels.back().copied().unwrap_or(-90.0);
        if !named && speech {
            self.voice = self.voice.max(now - 3.0);
        }
        let speech = speech && self.is_user();
        self.spoken += usize::from(speech);
        self.quiet = if speech { 0 } else { self.quiet + 1 };
        // Quiet speech should be visible too.
        self.level = self.level * 0.6 + ((now + 55.0) / 40.0).clamp(0.0, 1.0) * 0.4;

        if self.request_steps >= LONGEST {
            events.extend(self.finish(true));
            return;
        }
        // Perhaps it was not the name. Do not wait for a pause to find out.
        let sure = self.sounded == Some(Sounded::Surely);
        // The first look can come in the middle of a word, so look again.
        if named && !sure && !self.offered && self.request_steps.is_multiple_of(LOOK) {
            events.push(Event::Maybe(self.said()));
            return;
        }
        if !self.has_request(named) {
            // Only the name so far. Was it the name?
            if named && self.quiet == ONLY_NAME && !self.offered {
                self.offered = true;
                events.push(Event::Maybe(self.said()));
            } else if self.request_steps >= THINKING && self.quiet >= MAYBE_END {
                // Perhaps a very short word. The text decides.
                events.extend(self.finish(named && self.spoken > 0));
            }
        } else if speech {
            self.offered = false;
        } else if self.quiet >= END {
            events.extend(self.finish(true));
        } else if self.quiet >= MAYBE_END && !self.offered {
            self.offered = true;
            events.push(Event::Maybe(self.said()));
        }
    }
}
