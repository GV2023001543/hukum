//! Speech to text on this computer, with Whisper.

use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use super::RATE;
use crate::models::SPEECH;
use crate::types::{Error, Result};

const FRAME: usize = RATE as usize / 50;
/// The recognizer looks at this much sound, in steps of 20 ms. The full 30
/// seconds would take twice as long.
const WINDOW: i32 = 832;
/// Examples make short commands and the name much clearer to the model.
const HINT: &str = "Hukum, open Notepad. Hukum, open VS Code and run my project. Hukum, what time \
                    is it? Open downloads. Open Bluetooth settings. Click Save. Click 3. Type \
                    hello. Press Ctrl+S. Scroll down. Volume up. Mute. Minimize window. Search \
                    weather. Show numbers. Hukum, stop.";

pub struct Ear(WhisperContext);

impl Ear {
    /// Takes a moment, so keep it for the next command.
    pub fn new() -> Result<Self> {
        if !SPEECH.is_ready() {
            return Err(Error::failed(
                "voice needs its speech model. Get it in Settings.",
            ));
        }
        let path = SPEECH.path()?;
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

    /// 16 kHz mono sound to text.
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

    #[test]
    fn sentences_become_commands() {
        assert_eq!(tidy(" Open Notepad."), "Open Notepad");
        assert_eq!(tidy(" [BLANK_AUDIO] (music) "), "");
        assert_eq!(tidy("\"Search  weather\"!"), "Search weather");
        assert_eq!(tidy("Open wikipedia.org"), "Open wikipedia.org");
    }
}
