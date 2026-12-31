//! Speech to text on this computer, with TinyASR.

use std::path::Path;

use tinyasr::{DEFAULT_BEAM, Expected, Models};

use super::RATE;
use crate::intent::{self, Sounded};
use crate::types::{Error, Result};

/// How much likelier the expected words get.
const WORD: f32 = 1.5;
/// And the name, after it was heard once.
const AGAIN: f32 = 1.0;
/// The model takes at most 20 seconds at once.
const LONGEST: usize = RATE as usize * 19;
/// What people say to Hukum and what a model for ordinary talk does not expect.
const EXPECTED: [&str; 4] = ["Notepad", "Calculator", "YouTube", "screenshot"];

pub struct Ear {
    models: Models,
}

impl Ear {
    /// Takes a moment, so keep it for the next command.
    pub fn new(folder: &Path) -> Result<Self> {
        let broken =
            |_| Error::failed("the speech model is missing or damaged. Install Hukum again.");
        let mut models = Models::for_requests(&folder.join("speech.tzf")).map_err(broken)?;
        let cores = std::thread::available_parallelism().map_or(4, usize::from);
        models.set_threads((cores / 2).clamp(1, 4));
        Ok(Self { models })
    }

    /// 16 kHz mono sound to text. `name` says how much the beginning sounded
    /// like the name, or nothing if the user pressed a button.
    pub fn recognize(&self, sound: &[f32], name: Option<Sounded>) -> Result<String> {
        let failed = || Error::failed("I did not understand that. Say it again.");
        let expected = Expected {
            names: &["Hukum", "Hukum,"],
            // Measured: more finds it in more noise, but also in other words.
            once: match name {
                None => AGAIN,
                Some(Sounded::Perhaps) => 4.0,
                Some(Sounded::Likely) => 5.0,
                Some(Sounded::Surely) => 6.0,
            },
            again: AGAIN,
            words: &EXPECTED.map(|word| (word, WORD)),
        };
        let sound = &sound[..sound.len().min(LONGEST)];
        let done = self
            .models
            .decode(sound, "en", DEFAULT_BEAM, &expected)
            .map_err(|_| failed())?;
        let words: Vec<String> = done.into_iter().map(|word| word.text).collect();
        let text = tidy(&words.join(" "));
        if text.is_empty() {
            return Err(failed());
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
    let text = words.join(" ");
    // Sometimes the model writes the same sentence twice.
    let mut all = intent::sentences(&text);
    all.dedup_by_key(|sentence| {
        let letters = sentence.chars().filter(|c| c.is_alphanumeric());
        letters.collect::<String>().to_lowercase()
    });
    all.join(" ")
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
        assert_eq!(
            tidy("Hukum, volume up. Hukum, volume up."),
            "Hukum, volume up"
        );
        assert_eq!(tidy("Type 3.5. Press enter."), "Type 3.5. Press enter");
    }
}
