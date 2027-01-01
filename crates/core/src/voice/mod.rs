//! Voice, all of it on this computer:
//!
//! microphone -> speech or not -> "Hukum" -> the whole request -> text
//!
//! Sound stays in memory and is thrown away. Until "Hukum" is heard, only
//! the last few seconds are kept. They only become text if they sounded like
//! the name, to find out whether it really was the name.

mod agree;
pub mod better;
pub mod chime;
pub mod ear;
pub mod listener;
pub mod mic;
pub mod mouth;
pub mod name;
mod net;

use std::path::{Path, PathBuf};

pub use agree::agree;
pub use ear::{Ear, Said};
pub use listener::{Event, Listener};
pub use mic::Mic;
pub use mouth::Mouth;

use crate::intent::{self, Sounded};
use crate::tongue::{self, Tongue};

/// What all models here need.
pub const RATE: u32 = 16_000;

/// How a request began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// With a button.
    Button,
    /// With something that sounded like the name.
    Name(Sounded),
    /// And the text of its beginning said so too.
    Confirmed,
}

impl Start {
    /// What the user wants, without the name.
    pub fn rest(self, text: &str) -> Option<&str> {
        if Tongue::of(text).is_some() {
            return match self {
                Self::Button => Some(tongue::without_name(text).unwrap_or(text)),
                Self::Name(sounded) => tongue::after_name(text, sounded),
                Self::Confirmed => tongue::after_name(text, Sounded::Likely),
            };
        }
        match self {
            Self::Button => Some(intent::without_name(text).unwrap_or(text)),
            Self::Name(sounded) => intent::after_name(text, sounded),
            Self::Confirmed => intent::after_confirmed_name(text),
        }
    }

    /// An early text, such as "Hukum, and", can end in the middle of a word.
    /// Then it does not show yet that this was not the name.
    pub fn may_clear_up(self, text: &str) -> bool {
        self.is_open() && (text.trim().is_empty() || intent::begins_with_name(text))
    }

    /// The name is in the text, but what follows does not look like a request.
    /// The quick model may have misheard it, so [`Start::request`] asks
    /// the better one.
    fn in_doubt(self, text: &str) -> Option<&str> {
        let rest = intent::without_name(text).filter(|rest| !rest.is_empty())?;
        (self != Self::Button && self.rest(text).is_none()).then_some(rest)
    }

    /// The whole request, with the words of both models. `better` gets the
    /// words of the quick one without the name. `None`: nobody asked Hukum.
    pub fn request(
        self,
        text: &str,
        apps: &[&str],
        better: impl FnOnce(&str) -> Option<String>,
    ) -> Option<String> {
        let clear = |text: &str| is_clear(text, apps);
        if let Some(rest) = self.rest(text) {
            if is_done(rest, apps) {
                return Some(rest.to_string());
            }
            let text = better(rest).map(|text| agree(rest, &text, &clear));
            return Some(text.unwrap_or_else(|| rest.to_string()));
        }
        let rest = self.in_doubt(text)?;
        let better = better(rest)?;
        let is_asked = |both: &String| self.rest(&format!("Hukum, {both}")).is_some();
        let word = || agree::first_word_of_better(rest, &better);
        Some(agree(rest, &better, &clear))
            .filter(is_asked)
            .or_else(|| word().filter(is_asked))
    }

    /// Only the text can tell whether it was the name.
    pub fn is_open(self) -> bool {
        matches!(self, Self::Name(sounded) if sounded < Sounded::Surely)
    }
}

/// Is this certainly a whole command?
pub fn is_clear(text: &str, apps: &[&str]) -> bool {
    tongue::is_clear(text, apps)
}

/// "Stop" and "volume up" are certain already, and should be quick.
pub fn is_done(rest: &str, apps: &[&str]) -> bool {
    rest.is_empty() || rest.split_whitespace().count() <= 2 && is_clear(rest, apps)
}

/// Does the first text already show a whole request behind the name? After
/// only the name, the models make up one word at most, such as "Hukum, and".
pub fn is_whole(rest: &str, apps: &[&str]) -> bool {
    rest.split_whitespace().nth(1).is_some() || tongue::is_clear(rest, apps)
}

/// The small models for speech and the name come with Hukum.
pub fn folder() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    let near = exe.parent().unwrap_or(Path::new("")).join("voice");
    let installed =
        std::env::var_os("LOCALAPPDATA").map(|base| Path::new(&base).join("Hukum").join("voice"));
    match installed {
        Some(installed) if !near.is_dir() => installed,
        _ => near,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIKELY: Start = Start::Name(Sounded::Likely);

    #[test]
    fn half_a_word_after_the_name_is_not_an_answer() {
        for text in [
            "Hukum, and",
            "Hukum, but",
            "Hukumuru",
            "",
            "Hukum, you raise my",
        ] {
            assert_eq!(LIKELY.rest(text).filter(|rest| !rest.is_empty()), None);
            assert!(LIKELY.may_clear_up(text), "{text}");
        }
        for text in ["I told him to open the door", "Thank you"] {
            assert!(!LIKELY.may_clear_up(text), "{text}");
        }
        // Nothing is open any more.
        assert!(!Start::Name(Sounded::Surely).may_clear_up("Hukum, and"));
        assert!(!Start::Button.may_clear_up(""));
    }

    #[test]
    fn the_better_words_decide_in_doubt() {
        let ask = |start: Start, quick: &str, better: Option<&str>| {
            start.request(quick, &["notepad"], |_| better.map(str::to_string))
        };
        // The quick model misheard "when".
        for start in [LIKELY, Start::Confirmed] {
            let both = ask(start, "Hukum, in will it rain", Some("When will it rain?"));
            assert_eq!(both.as_deref(), Some("When will it rain?"));
            assert_eq!(ask(start, "Hukum, in will it rain", None), None);
            // "Who can come to the meeting" in other people's talk.
            let talk = ask(
                start,
                "Hukum to the meeting",
                Some("Who came to the meeting?"),
            );
            assert_eq!(talk, None);
        }
        let none = ask(LIKELY, "I told him so", Some("Open Notepad."));
        assert_eq!(none, None, "no name, no request");
        let quick = ask(LIKELY, "Hukum, open note bad", None);
        assert_eq!(quick.as_deref(), Some("open note bad"), "it took too long");
        let stop = Start::Button.request("stop", &[], |_| panic!("certain already"));
        assert_eq!(stop.as_deref(), Some("stop"));
    }
}
