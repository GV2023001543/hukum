//! Speech to text on this computer, with TinyASR. There is one speech model
//! for English, and one for each other language that the user speaks.

use std::path::Path;

use tinyasr::{DEFAULT_BEAM, Expected, Models, lid};

use super::{RATE, Start};
use crate::intent::{self, Sounded};
use crate::tongue::{self, Tongue};
use crate::types::{Error, Result};

/// How much likelier the name gets after it was heard once.
const AGAIN: f32 = 1.0;
/// The model takes at most 20 seconds at once.
const LONGEST: usize = RATE as usize * 19;

/// What people say to Hukum and what a model for ordinary talk does not
/// expect, and how much likelier it gets. Measured: more is not better.
const ENGLISH: (&[&str], f32) = (&["Notepad", "Calculator", "YouTube", "screenshot"], 1.5);
const HINDI: (&[&str], f32) = (
    &[
        "YouTube",
        "नोटपैड",
        "क्रोम",
        "वॉल्यूम",
        "आवाज़",
        "स्क्रॉल",
        "पॉज़",
        "म्यूट",
        "विंडो",
        "सेटिंग्स",
        "कैलकुलेटर",
        "डाउनलोड्स",
        "स्क्रीनशॉट",
        "ओपन",
        "बंद",
        "खोलो",
        "करो",
        "चलाओ",
    ],
    1.0,
);
const TELUGU: (&[&str], f32) = (
    &[
        "YouTube",
        "నోట్‌ప్యాడ్",
        "క్రోమ్",
        "వాల్యూమ్",
        "సౌండ్",
        "స్క్రోల్",
        "పాజ్",
        "మ్యూట్",
        "విండో",
        "సెట్టింగ్స్",
        "కాలిక్యులేటర్",
        "డౌన్‌లోడ్స్",
        "స్క్రీన్‌షాట్",
        "ఓపెన్",
        "క్లోజ్",
        "చెయ్యి",
        "ప్లే",
    ],
    1.0,
);

/// What was said, and when each word began.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Said {
    pub text: String,
    /// In seconds. Empty if it is not known.
    starts: Vec<f32>,
}

impl Said {
    /// When did the last part of the text begin?
    pub fn start_of(&self, rest: &str) -> Option<f32> {
        let count = rest.split_whitespace().count();
        let first = self.starts.len().checked_sub(count)?;
        self.starts.get(first).copied()
    }
}

/// The speech model of one language. `None` is English.
struct Pack(Option<Tongue>, Models);

impl Pack {
    fn load(folder: &Path, tongue: Option<Tongue>) -> Option<Self> {
        let file = match tongue {
            None => "speech.tzf",
            Some(Tongue::Hindi) => "hindi.tzf",
            Some(Tongue::Telugu) => "telugu.tzf",
        };
        let mut models = Models::for_requests(&folder.join(file)).ok()?;
        models.set_threads(threads());
        Some(Self(tongue, models))
    }

    fn read(&self, sound: &[f32], start: Start) -> Option<Said> {
        let (names, (words, more)): (&[&str], _) = match self.0 {
            None => (&["Hukum", "Hukum,"], ENGLISH),
            Some(Tongue::Hindi) => (&["हुकुम"], HINDI),
            Some(Tongue::Telugu) => (&["హుకుం"], TELUGU),
        };
        let words: Vec<_> = words.iter().map(|word| (*word, more)).collect();
        let expected = Expected {
            names,
            // Measured: more finds it in more noise, but also in other words.
            once: match start {
                Start::Button => AGAIN,
                Start::Name(Sounded::Perhaps) => 4.0,
                Start::Name(Sounded::Likely) | Start::Confirmed => 5.0,
                Start::Name(Sounded::Surely) => 6.0,
            },
            again: AGAIN,
            words: &words,
        };
        let code = self.0.map_or("en", Tongue::code);
        let done = self.1.decode(sound, code, DEFAULT_BEAM, &expected).ok()?;
        let words: Vec<&str> = done.iter().map(|word| word.text.as_str()).collect();
        let text = tidy(&words.join(" "));
        // Notes and repeated sentences were taken out: then the times are of
        // other words.
        let same = text.split_whitespace().count() == words.len();
        let starts = done.iter().filter(|_| same).map(|word| word.start);
        Some(Said {
            starts: starts.collect(),
            text,
        })
    }
}

fn threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(4, usize::from);
    (cores / 2).clamp(1, 4)
}

pub struct Ear {
    english: Pack,
    others: Vec<Pack>,
    /// Which language does it sound like?
    finder: Option<lid::Model>,
}

impl Ear {
    /// Takes a moment, so keep it for the next command. If the files of
    /// another language are not there, English still works.
    pub fn new(folder: &Path, tongues: &[Tongue]) -> Result<Self> {
        let english = Pack::load(folder, None).ok_or_else(|| {
            Error::failed("the speech model is missing or damaged. Install Hukum again.")
        })?;
        let mut finder = None;
        if !tongues.is_empty() {
            finder = lid::Model::from_file(folder.join("languages.bin")).ok();
        }
        let load = |tongue: &Tongue| Pack::load(folder, Some(*tongue));
        let others = match &mut finder {
            Some(finder) => {
                finder.set_threads(threads());
                tongues.iter().filter_map(load).collect()
            }
            None => Vec::new(),
        };
        Ok(Self {
            english,
            others,
            finder,
        })
    }

    /// 16 kHz mono sound to text, in the letters of its language. `apps` are
    /// the names in the Start menu.
    pub fn recognize(&self, sound: &[f32], start: Start, apps: &[&str]) -> Result<Said> {
        let sound = &sound[..sound.len().min(LONGEST)];
        let mut all_read = Vec::new();
        let mut read = |tongue: Option<Tongue>| {
            let pack = self.others.iter().find(|pack| pack.0 == tongue);
            let said = pack.unwrap_or(&self.english).read(sound, start);
            let said = said.unwrap_or_default();
            all_read.push(said.clone());
            said.text
        };
        let text = match &self.finder {
            Some(finder) if !self.others.is_empty() => {
                let all = finder.predict_parallel(sound, lid::Mode::Fast);
                let likely = |tongue: Option<Tongue>| {
                    let code = tongue.map_or("en", Tongue::code);
                    let at = finder.languages().iter().position(|c| c == code);
                    let likely = at.and_then(|at| all.get(at)).copied();
                    (tongue, likely.unwrap_or_default())
                };
                let others = self.others.iter().map(|pack| pack.0);
                let likely: Vec<_> = others.chain([None]).map(likely).collect();
                tongue::best(&likely, apps, read)
            }
            _ => read(None),
        };
        if text.is_empty() {
            return Err(Error::failed("I did not understand that. Say it again."));
        }
        let known = all_read.into_iter().find(|said| said.text == text);
        Ok(known.unwrap_or(Said {
            text,
            starts: Vec::new(),
        }))
    }
}

/// The model writes sentences and notes such as [BLANK_AUDIO].
fn tidy(text: &str) -> String {
    let (mut out, mut depth) = (String::new(), 0_u32);
    for letter in text.chars() {
        match letter {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            _ if depth > 0 || letter.is_control() => {}
            // The full stop of Hindi.
            '।' => out.push('.'),
            _ => out.push(letter),
        }
    }
    let words: Vec<&str> = out.split_whitespace().collect();
    let text = words.join(" ");
    // Sometimes the model writes the same sentence twice.
    let mut all = intent::sentences(&text);
    all.dedup_by_key(|sentence| {
        let letters = sentence.chars().filter(|c| !intent::is_edge(*c));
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
    fn the_request_begins_after_the_name() {
        let said = Said {
            text: "Hukum, open my notes".into(),
            starts: vec![0.5, 1.1, 1.4, 1.6],
        };
        assert_eq!(said.start_of("open my notes"), Some(1.1));
        assert_eq!(said.start_of(""), None);
        assert_eq!(said.start_of("more words than that, much more"), None);
        assert_eq!(Said::default().start_of("open"), None);
    }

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
        assert_eq!(tidy("हुकुम, क्रोम खोलो।"), "हुकुम, क्रोम खोलो");
        assert_eq!(tidy("क्रोम खोलो। क्रोम खोलो।"), "क्रोम खोलो");
        // The signs for vowels are no letters for Unicode, but they count.
        assert_eq!(tidy("మూడు. మీడి."), "మూడు. మీడి");
    }
}
