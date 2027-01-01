//! Telugu and Hindi. A request in one of them becomes the English request
//! with the same meaning, and then all other rules of Hukum apply, above all
//! the safety rules. Only fixed rules here: they are instant, and what they
//! do not know for certain goes to the local AI.
//!
//! The speech models and people spell the same word in many ways, so words
//! are compared by their sound. Both scripts have the same order of letters
//! in Unicode, so one table is enough for both.

mod words;

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use windows::System::UserProfile::GlobalizationPreferences;

use crate::intent::{self, Sounded, is_edge};
use words::{HINDI_AND, HINDI_ORDER, Kind, TALK, TELUGU_NOT, TELUGU_ORDER, VERBS, WORDS};

/// Telugu and Hindi wait until English is more accurate (decided by the user
/// on 1 January 2027). To bring them back, undo the commit that added this:
/// it also took out their speech models and the switches in Settings.
pub const OFFERED: bool = false;

/// A language besides English.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tongue {
    Hindi,
    Telugu,
}

impl Tongue {
    pub const ALL: [Self; 2] = [Self::Hindi, Self::Telugu];

    /// The language of a text, by its letters.
    pub fn of(text: &str) -> Option<Self> {
        text.chars().find_map(Self::of_letter)
    }

    fn of_letter(letter: char) -> Option<Self> {
        match letter {
            '\u{0900}'..='\u{097F}' => Some(Self::Hindi),
            '\u{0C00}'..='\u{0C7F}' => Some(Self::Telugu),
            _ => None,
        }
    }

    /// The language of most of the letters. `None` is English.
    pub fn of_most(text: &str) -> Option<Self> {
        let tongue = Self::of(text)?;
        let count = |is: fn(&char) -> bool| text.chars().filter(is).count();
        let own = count(|c| Self::of_letter(*c).is_some());
        (own > count(char::is_ascii_alphabetic)).then_some(tongue)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Hindi => "Hindi",
            Self::Telugu => "Telugu",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Hindi => "hi",
            Self::Telugu => "te",
        }
    }
}

/// The languages that the user of this PC probably speaks: those in the
/// language list of Windows, and in India all.
pub fn of_this_pc() -> Vec<Tongue> {
    static HERE: OnceLock<Vec<Tongue>> = OnceLock::new();
    HERE.get_or_init(|| {
        let region = GlobalizationPreferences::HomeGeographicRegion().unwrap_or_default();
        let list = GlobalizationPreferences::Languages();
        let list: Vec<String> = list
            .map(|list| list.into_iter().map(|tag| tag.to_string_lossy()).collect())
            .unwrap_or_default();
        spoken_with(&region.to_string_lossy(), &list)
    })
    .clone()
}

fn spoken_with(region: &str, languages: &[String]) -> Vec<Tongue> {
    let has = |tongue: &Tongue| {
        let start = |tag: &String| tag.split('-').next() == Some(tongue.code());
        region == "IN" || languages.iter().any(start)
    };
    Tongue::ALL.into_iter().filter(has).collect()
}

/// What was said, if the language is not known? The sound of a short request
/// says little about that, so it also counts whether the text makes sense in
/// its language. `likely` says how much it sounds like each language, from 0
/// to 1, and `read` gives the text from the speech model of one. `None` is
/// English.
pub fn best(
    likely: &[(Option<Tongue>, f32)],
    apps: &[&str],
    mut read: impl FnMut(Option<Tongue>) -> String,
) -> String {
    let mut likely: Vec<_> = likely
        .iter()
        .map(|(tongue, likely)| (*tongue, likely.max(LEAST).ln()))
        .collect();
    likely.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut best: Option<(Option<Tongue>, f32, String)> = None;
    for (tongue, mut points) in likely {
        // Reading takes time, so not if this language cannot win anymore.
        if best.as_ref().is_some_and(|best| best.1 >= points + CLEAR) {
            break;
        }
        let text = read(tongue);
        if text.trim().is_empty() {
            continue;
        }
        points += if is_clear(&text, apps) { CLEAR } else { 0.0 };
        if best.as_ref().is_none_or(|best| points > best.1) {
            best = Some((tongue, points, text));
        }
    }
    let Some((tongue, _, text)) = best else {
        return String::new();
    };
    // The other models write English words with English letters, but the
    // model for English knows them better.
    let rest = without_name(&text).unwrap_or(&text);
    if tongue.is_some() && Tongue::of(rest).is_none() && !rest.is_empty() {
        return Some(read(None))
            .filter(|text| !text.trim().is_empty())
            .unwrap_or(text);
    }
    text
}

/// Is this certainly a whole request, in any language?
pub fn is_clear(text: &str, apps: &[&str]) -> bool {
    if Tongue::of(text).is_some() {
        return english(text, apps).is_some();
    }
    intent::is_clear(text, &|name| {
        apps.iter().any(|app| app.eq_ignore_ascii_case(name))
    })
}

/// Below this, the numbers of the language finder mean nothing.
const LEAST: f32 = 0.001;
/// As much as sounding 20 times more like a language.
const CLEAR: f32 = 3.0;

/// What a word means for Hukum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum W {
    // Orders
    Open,
    Close,
    Play,
    /// To put on a song, or to put something somewhere.
    Put,
    /// To start a song, an app or a project.
    Run,
    /// "I want to hear", "let me hear".
    Hear,
    Pause,
    Resume,
    Stop,
    On,
    Off,
    More,
    Less,
    Mute,
    Unmute,
    Scroll,
    Go,
    Search,
    Type,
    Write,
    Click,
    Press,
    Show,
    Tell,
    Make,
    Save,
    Copy,
    Paste,
    Undo,
    Redo,
    Select,
    Refresh,
    Minimize,
    Maximize,
    Want,
    Cancel,
    Yes,
    No,
    /// Only makes other words an order: "ఓపెన్ చెయ్యి", "ओपन करो".
    Do,
    /// Do not.
    Not,
    // Where, how much and which one
    Up,
    Down,
    Back,
    Forward,
    Big,
    Small,
    Full,
    Any,
    Another,
    Next,
    Previous,
    Again,
    New,
    All,
    One,
    Nth(&'static str),
    Number(u8),
    Percent,
    // Things
    Sound,
    Window,
    Screen,
    App,
    Tab,
    Page,
    Folder,
    Button,
    Box,
    Settings,
    Panel(&'static str),
    Media(&'static str),
    Music,
    Project,
    Time,
    Now,
    Today,
    Date,
    Battery,
    HowMuch,
    What,
    /// Who, where, when, which: a question and no order.
    Ask,
    /// Something to write or tell. That is work for an AI.
    Work,
    Name(&'static str),
    Place(&'static str),
    Key(&'static str),
    /// Another word that is known in English.
    Word(&'static str),
    // Small words
    And,
    In,
    To,
    Of,
    About,
    /// The words before it are what the user wants to have written.
    Quote,
    Named,
    This,
    My,
    Filler,
    /// "is", "too". It can be a part of a title.
    Soft,
}
use W::*;

/// The sound of a word in plain letters. Long and short vowels, breathy
/// sounds and double letters are the same, and the vowel that is not written
/// is left out.
fn sound(word: &str) -> String {
    let mut out = String::new();
    let mut joins = false;
    for letter in word.chars() {
        let Some(_) = Tongue::of_letter(letter) else {
            joins = false;
            if letter.is_ascii_alphanumeric() {
                out.push(letter.to_ascii_lowercase());
            }
            continue;
        };
        // The same place in both scripts.
        let place = letter as u32 & 0x7F;
        let next = match place {
            0x01 | 0x02 => "n",
            // "అప్" is up, "ఆఫ్" is off.
            0x05 => "@",
            0x06 | 0x3E => "a",
            0x07 | 0x08 | 0x3F | 0x40 => "i",
            0x09 | 0x0A | 0x41 | 0x42 => "u",
            0x0B | 0x43 => "ru",
            0x0D..=0x0F | 0x45..=0x47 => "e",
            0x10 | 0x48 => "ai",
            0x11..=0x14 | 0x49..=0x4C => "o",
            0x15 | 0x16 | 0x58 | 0x59 => "k",
            0x17 | 0x18 | 0x5A => "g",
            0x19 | 0x1E | 0x23 | 0x28 | 0x29 => "n",
            0x1A | 0x1B => "c",
            0x1C | 0x1D | 0x5B => "j",
            0x1F | 0x20 | 0x24 | 0x25 => "t",
            0x21 | 0x22 | 0x26 | 0x27 | 0x5C | 0x5D => "d",
            // "కాపీ" is a copy, "కాఫీ" is coffee.
            0x2A => "p",
            0x2B | 0x5E => "f",
            0x2C | 0x2D => "b",
            // "వాల్యూం" and "వాల్యూమ్"
            0x2E => "n",
            0x2F | 0x5F => "y",
            0x30 | 0x31 => "r",
            0x32..=0x34 => "l",
            0x35 => "v",
            0x36..=0x38 => "s",
            0x39 => "h",
            0x4D => {
                joins = true;
                continue;
            }
            0x66..=0x6F => {
                out.push(char::from(b'0' + (place - 0x66) as u8));
                continue;
            }
            _ => continue,
        };
        // "క్క" sounds like "క", but "కక" is two of them.
        if !(joins && out.ends_with(next)) {
            out.push_str(next);
        }
        joins = false;
    }
    out
}

/// One word, and where it is in the text.
struct Token {
    from: usize,
    to: usize,
    sound: String,
}

/// Words, also where the script changes: "YouTubeలో" is two.
fn tokens(text: &str) -> Vec<Token> {
    #[derive(PartialEq, Clone, Copy)]
    enum Script {
        None,
        Indian,
        Latin,
    }
    let mut all: Vec<Token> = Vec::new();
    let mut before = Script::None;
    let mut letters = text.char_indices().peekable();
    while let Some((at, letter)) = letters.next() {
        let next = letters.peek().map(|(_, c)| *c);
        let script = if Tongue::of_letter(letter).is_some() && !"।॥".contains(letter) {
            Script::Indian
        } else if letter.is_ascii_alphanumeric()
            || (letter == '.'
                && before == Script::Latin
                && next.is_some_and(|c| c.is_ascii_alphanumeric()))
        {
            Script::Latin
        } else if matches!(letter, '\u{200C}' | '\u{200D}') {
            before
        } else {
            Script::None
        };
        let end = at + letter.len_utf8();
        if script == Script::None {
        } else if script == before {
            all.last_mut().unwrap().to = end;
        } else {
            all.push(Token {
                from: at,
                to: end,
                sound: String::new(),
            });
        }
        before = script;
    }
    for token in &mut all {
        token.sound = sound(&text[token.from..token.to]);
    }
    all
}

fn dictionary() -> &'static HashMap<String, &'static [W]> {
    static ALL: OnceLock<HashMap<String, &'static [W]>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut all = HashMap::new();
        for (forms, means) in WORDS {
            for form in forms.split('|') {
                all.entry(sound(form.trim())).or_insert(*means);
            }
        }
        all
    })
}

/// "పాత" is old and "పాట" is a song. They only sound alike, so the spelling
/// decides first, if it is one of the known ones.
fn spelled(word: &str) -> Option<&'static [W]> {
    static ALL: OnceLock<HashMap<&'static str, &'static [W]>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        let mut all = HashMap::new();
        for (forms, means) in WORDS {
            for form in forms.split('|') {
                all.entry(form.trim()).or_insert(*means);
            }
        }
        all
    });
    all.get(word).copied()
}

/// A known verb with one of its endings.
fn verb(word: &str) -> Option<Vec<W>> {
    static STEMS: OnceLock<Vec<String>> = OnceLock::new();
    let stems = STEMS.get_or_init(|| VERBS.iter().map(|v| sound(v.stem)).collect());
    let mut best: Option<(usize, Vec<W>)> = None;
    for (stem, verb) in stems.iter().zip(VERBS) {
        let Some(end) = word.strip_prefix(stem.as_str()) else {
            continue;
        };
        let found = match verb.kind {
            Kind::Hindi if HINDI_AND.contains(&end) => vec![verb.means, And],
            Kind::Hindi if HINDI_ORDER.contains(&end) => vec![verb.means],
            Kind::TeluguU if end == "i" => vec![verb.means, And],
            Kind::TeluguI if end == "i" => vec![verb.means],
            Kind::TeluguU | Kind::TeluguI if TELUGU_NOT.contains(&end) => vec![verb.means, Not],
            // "వేడుక" is a party, "వెదుకు" is an order.
            Kind::TeluguU if end.is_empty() => continue,
            Kind::TeluguU | Kind::TeluguI if TELUGU_ORDER.contains(&end) => vec![verb.means],
            _ => continue,
        };
        if best.as_ref().is_none_or(|(length, _)| *length < stem.len()) {
            best = Some((stem.len(), found));
        }
    }
    best.map(|(_, found)| found)
}

/// A long word that was heard or written a little wrong.
fn nearly(word: &str) -> Option<&'static [W]> {
    const LONG: usize = 7;
    if word.len() < LONG {
        return None;
    }
    let mut found: Option<&'static [W]> = None;
    for (known, means) in dictionary() {
        let same_start = known.as_bytes().first() == word.as_bytes().first();
        if known.len() >= LONG
            && same_start
            && known.len().abs_diff(word.len()) <= 1
            && strsim::levenshtein(known, word) == 1
        {
            if found.is_some_and(|other| other != *means) {
                return None;
            }
            found = Some(means);
        }
    }
    found
}

/// "ఎంటర్నొక్కు": a thing and an order without a space.
fn two_in_one(word: &str) -> Option<Vec<W>> {
    const SHORT: usize = 3;
    (SHORT..word.len().saturating_sub(SHORT)).find_map(|at| {
        let mut means = dictionary().get(word.get(..at)?)?.to_vec();
        means.extend(verb(&word[at..])?);
        Some(means)
    })
}

/// Endings of Telugu nouns, as they sound.
const NOUN_ENDS: &[(&str, W)] = &[
    ("loni", In),
    ("loki", In),
    ("lo", In),
    ("ni", To),
    ("nu", To),
    ("ki", To),
    ("ku", To),
];

/// One word of the request with its meaning, or `None` if it is unknown.
#[derive(Debug, Clone, Copy)]
struct Part {
    from: usize,
    to: usize,
    means: Option<W>,
}

fn meaning_of(word: &str) -> Option<Vec<W>> {
    dictionary()
        .get(word)
        .map(|means| means.to_vec())
        .or_else(|| verb(word))
}

/// The parts of the text. The longest known phrase wins.
fn parts(text: &str) -> Vec<Part> {
    const LONGEST: usize = 4;
    let words = tokens(text);
    let is_telugu = Tongue::of(text) == Some(Tongue::Telugu);
    let mut all: Vec<Part> = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let mut found: Option<(usize, Vec<W>)> = None;
        for count in (1..=LONGEST.min(words.len() - at)).rev() {
            let joined: String = words[at..at + count]
                .iter()
                .map(|w| w.sound.as_str())
                .collect();
            // Verbs only change alone. A phrase is in the list.
            let means = if count == 1 {
                let word = &words[at];
                spelled(&text[word.from..word.to])
                    .map(<[W]>::to_vec)
                    .or_else(|| meaning_of(&joined))
            } else {
                dictionary().get(&joined).map(|means| means.to_vec())
            };
            let means = means.or_else(|| {
                let (stem, end) = NOUN_ENDS
                    .iter()
                    .filter(|_| is_telugu)
                    .find_map(|(end, means)| Some((joined.strip_suffix(end)?, *means)))?;
                let mut means = dictionary().get(stem)?.to_vec();
                means.push(end);
                Some(means)
            });
            if let Some(means) = means {
                found = Some((count, means));
                break;
            }
        }
        let word = &words[at];
        // "दो" is "two", but after a verb it only makes an order.
        if word.sound == "do" && found.as_ref().is_none_or(|(count, _)| *count == 1) {
            let after_verb = all.last().is_some_and(|last| {
                last.means
                    .is_some_and(|w| w == Do || w == Close || VERBS.iter().any(|v| v.means == w))
            });
            found = Some((1, vec![if after_verb { Do } else { Number(2) }]));
        }
        if found.is_none()
            && let Ok(number) = word.sound.parse::<u8>()
        {
            found = Some((1, vec![Number(number)]));
        }
        if found.is_none() {
            let means = nearly(&word.sound).map(<[W]>::to_vec);
            found = means.or_else(|| two_in_one(&word.sound)).map(|m| (1, m));
        }
        let (count, means) = found.map_or((1, None), |(count, means)| (count, Some(means)));
        let (from, to) = (word.from, words[at + count - 1].to);
        match means {
            None => all.push(Part {
                from,
                to,
                means: None,
            }),
            Some(means) => {
                for (i, means) in means.into_iter().enumerate() {
                    let from = if i == 0 { from } else { to };
                    all.push(Part {
                        from,
                        to,
                        means: Some(means),
                    });
                }
            }
        }
        at += count;
    }
    all
}

/// Says nothing about what to do.
fn is_small(means: W) -> bool {
    matches!(
        means,
        Do | And | In | To | Of | About | Quote | This | My | Filler | Soft | One | Now
    )
}

/// One order.
struct Clause<'a> {
    text: &'a str,
    parts: &'a [Part],
}

impl Clause<'_> {
    fn has(&self, means: W) -> bool {
        self.at(means).is_some()
    }

    fn at(&self, means: W) -> Option<usize> {
        self.parts.iter().position(|p| p.means == Some(means))
    }

    fn any(&self, all: &[W]) -> bool {
        all.iter().any(|means| self.has(*means))
    }

    fn find<T>(&self, test: impl Fn(W) -> Option<T>) -> Option<T> {
        self.parts.iter().find_map(|p| test(p.means?))
    }

    /// Are these the only words that matter?
    fn only(&self, allowed: &[W]) -> bool {
        self.only_if(|means| allowed.contains(&means))
    }

    fn only_if(&self, test: impl Fn(W) -> bool) -> bool {
        self.parts
            .iter()
            .all(|p| p.means.is_some_and(|means| is_small(means) || test(means)))
    }

    fn site(&self) -> Option<&'static str> {
        self.parts.windows(2).find_map(|pair| match pair {
            [
                Part {
                    means: Some(Name(site)),
                    ..
                },
                Part {
                    means: Some(In), ..
                },
            ] => Some(*site),
            _ => None,
        })
    }

    /// The user's own words between these parts, without small words at the
    /// ends.
    fn words(&self, parts: &[Part]) -> &str {
        let is_end = |p: &&Part| matches!(p.means, Some(To | Of | About | Filler | Quote | Do));
        let first = parts.iter().find(|p| p.means != Some(Filler));
        let last = parts.iter().rev().find(|p| !is_end(p));
        match (first, last) {
            (Some(first), Some(last)) if first.from < last.to => {
                self.text[first.from..last.to].trim_matches(is_edge)
            }
            _ => "",
        }
    }

    fn english(&self, apps: &[&str]) -> Option<String> {
        if self.any(&[Not]) || !self.parts.iter().any(|p| p.means.is_some()) {
            return None;
        }
        // The order matters: what the user dictates may contain any word.
        self.typing()
            .or_else(|| self.searching())
            .or_else(|| self.short_answer())
            .or_else(|| self.asking())
            .or_else(|| self.creating_folder())
            .or_else(|| self.sound())
            .or_else(|| self.moving())
            .or_else(|| self.keys())
            .or_else(|| self.window())
            .or_else(|| self.stopping())
            .or_else(|| self.playing())
            .or_else(|| self.clicking())
            .or_else(|| self.clicking_english())
            .or_else(|| self.opening(apps))
    }

    fn typing(&self) -> Option<String> {
        let typed = self.at(Type);
        let at = typed.or_else(|| self.at(Write))?;
        let quote = self.at(Quote);
        // "Write a letter" is work for an AI, "టైప్ చెయ్యి" is dictation.
        if self.has(Work) && quote.is_none() || self.any(&[Box, Button]) {
            return None;
        }
        let is_hindi = Tongue::of(self.text) == Some(Tongue::Hindi);
        if typed.is_none() && quote.is_none() && !is_hindi {
            return None;
        }
        let after = &self.parts[at + 1..];
        let after = &after[after
            .iter()
            .position(|p| p.means != Some(Do))
            .unwrap_or(after.len())..];
        let mut before = &self.parts[..quote.filter(|quote| *quote < at).unwrap_or(at)];
        let mut app = None;
        if let [first, second, rest @ ..] = before
            && let (Some(Name(name)), Some(In)) = (first.means, second.means)
        {
            app = Some(name);
            before = rest;
        }
        let words = match (self.words(before), self.words(after)) {
            (words, "") | ("", words) => words,
            _ => return None,
        };
        // "Write about the meeting", "write something".
        let is_about = before.iter().any(|p| matches!(p.means, Some(About | Any)));
        if words.is_empty() || (typed.is_none() && quote.is_none() && is_about) {
            return None;
        }
        Some(match app {
            Some(app) => format!("open {app} and type {words}"),
            None => format!("type {words}"),
        })
    }

    fn searching(&self) -> Option<String> {
        let at = self.at(Search)?;
        let site = self.site();
        let after = &self.parts[at + 1..];
        let mut before = &self.parts[..at];
        if site.is_some()
            && let Some(end) = before.iter().position(|p| p.means == Some(In))
        {
            // The site is said first, or right before the verb.
            before = if end <= 2 {
                &before[end + 1..]
            } else if end + 1 == at {
                &before[..end - 1]
            } else {
                return None;
            };
        }
        let words = match (self.words(before), self.words(after)) {
            (words, "") | ("", words) if !words.is_empty() => words,
            _ => return None,
        };
        Some(match site {
            Some(site) => format!("search {site} for {words}"),
            None => format!("search {words}"),
        })
    }

    /// "Yes", "the second one", "stop".
    fn short_answer(&self) -> Option<String> {
        let mut all = self
            .parts
            .iter()
            .filter(|p| p.means != Some(Filler))
            .map(|p| p.means);
        let only = match (all.next(), all.next(), all.next()) {
            (Some(Some(one)), None, _) | (Some(Some(one)), Some(Some(Do)), None) => one,
            _ => return None,
        };
        Some(match only {
            Yes => "yes".into(),
            No => "no".into(),
            Cancel => "cancel".into(),
            Stop | Close => "stop".into(),
            Number(number) => number.to_string(),
            _ => return None,
        })
    }

    /// The time, the date and the battery.
    fn asking(&self) -> Option<String> {
        let asks = [
            HowMuch, What, Tell, Show, Today, Percent, Time, Date, Battery,
        ];
        // Not "what is on that date".
        if !self.only(&asks) || self.has(In) && !self.has(Battery) {
            return None;
        }
        Some(
            if self.has(Battery) {
                "how much battery is left"
            } else if self.has(Time) {
                "what time is it"
            } else if self.has(Date) {
                "what is today's date"
            } else {
                return None;
            }
            .into(),
        )
    }

    fn creating_folder(&self) -> Option<String> {
        if !self.has(Folder) || !self.has(Make) {
            return None;
        }
        // "డెస్క్‌టాప్ మీద", "in downloads".
        let place = self.find(|means| match means {
            Place(place) => Some(place),
            _ => None,
        });
        let end = self.at(Named)?;
        let from = match self.parts[..end].iter().position(|p| p.means == Some(In)) {
            Some(at) if place.is_some() => at + 1,
            Some(_) => return None,
            None => 0,
        };
        let known = self.parts[end..].iter().all(|p| p.means.is_some());
        let mut name = &self.parts[from..end];
        while let [first, rest @ ..] = name
            && matches!(first.means, Some(One | New))
        {
            name = rest;
        }
        let name = self.words(name);
        if name.is_empty() || !known {
            return None;
        }
        Some(match place {
            Some(place) => format!("create a folder named {name} in {place}"),
            None => format!("create a folder named {name}"),
        })
    }

    fn sound(&self) -> Option<String> {
        // "సాంగ్ తగ్గించు": the sound of the song.
        let quieter = self.any(&[More, Less]);
        let about = |means| {
            matches!(means, Sound)
                || quieter && matches!(means, Media(_) | Music)
                || matches!(
                    means,
                    More | Less
                        | Up
                        | Down
                        | Mute
                        | Unmute
                        | Full
                        | Number(_)
                        | Percent
                        | Put
                        | Stop
                        | Close
                        | Off
                        | On
                        | App
                )
        };
        if !self.only_if(about) {
            return None;
        }
        if self.has(Unmute) {
            return Some("unmute".into());
        }
        if self.has(Mute) {
            return Some("mute".into());
        }
        let number = self.find(|means| match means {
            Number(number) => Some(number),
            Full => Some(100),
            _ => None,
        });
        if !self.has(Sound) {
            return match (self.has(More), self.has(Less)) {
                (true, false) if number.is_none() => Some("volume up".into()),
                (false, true) if number.is_none() => Some("volume down".into()),
                _ => None,
            };
        }
        // "తగ్గించు 20కి" and "50 చెయ్యి", but not "increase by 20".
        let to = self
            .parts
            .windows(2)
            .any(|p| matches!(p[0].means, Some(Number(_) | Percent)) && p[1].means == Some(To));
        if let Some(number) = number.filter(|n| *n <= 100)
            && (to || !quieter)
        {
            return Some(format!("set the volume to {number}"));
        }
        let up = self.any(&[More, Up]);
        let down = self.any(&[Less, Down]);
        match (up, down) {
            (true, false) => Some("volume up".into()),
            (false, true) => Some("volume down".into()),
            (false, false) if self.any(&[Stop, Close, Off]) => Some("mute".into()),
            (false, false) if self.has(On) => Some("unmute".into()),
            _ => None,
        }
    }

    /// Scrolling, and back and forward in a browser.
    fn moving(&self) -> Option<String> {
        if !self.only(&[
            Scroll, Go, Up, Down, Back, Forward, Page, Tab, Next, Previous,
        ]) {
            return None;
        }
        if self.any(&[Next, Previous]) {
            return self.has(Tab).then(|| {
                let which = if self.has(Next) { "next" } else { "previous" };
                format!("{which} tab")
            });
        }
        Some(
            match (
                self.has(Up),
                self.has(Down),
                self.has(Back),
                self.has(Forward),
            ) {
                (true, false, false, false) => "scroll up",
                (false, true, false, false) => "scroll down",
                (false, false, true, false) => "go back",
                (false, false, false, true) => "go forward",
                _ => return None,
            }
            .into(),
        )
    }

    fn keys(&self) -> Option<String> {
        const SIMPLE: &[(W, &str)] = &[
            (Save, "save this"),
            (Copy, "copy this"),
            (Paste, "paste"),
            (Undo, "undo"),
            (Redo, "redo"),
            (Refresh, "refresh the page"),
        ];
        // "అన్నీ" sounds like "అని".
        if self.only(&[Select, All]) && self.has(Select) && self.any(&[All, Quote]) {
            return Some("select all".into());
        }
        if self.only(&[New, Tab, Open]) && self.has(New) && self.has(Tab) {
            return Some("open new tab".into());
        }
        if let Some(key) = self.find(|means| match means {
            Key(key) => Some(key),
            _ => None,
        }) {
            let known = self.only(&[Key(key), Press, Button]) && self.has(Press);
            return known.then(|| format!("press {key}"));
        }
        SIMPLE
            .iter()
            .find(|(means, _)| self.has(*means) && self.only(&[*means, Page, Word("file")]))
            .map(|(_, english)| (*english).into())
    }

    fn window(&self) -> Option<String> {
        let window = [Window, Screen, App];
        let all = |more: &[W]| self.only(&[&window, more].concat());
        let named = self.any(&window);
        if self.has(Minimize) && all(&[Minimize]) || named && self.has(Small) && all(&[Small]) {
            return Some("minimize window".into());
        }
        // "बड़ा" sounds like "बढ़ा".
        let bigger = named && self.any(&[Big, More]) && all(&[Big, More]);
        if self.has(Maximize) && all(&[Maximize]) || bigger {
            return Some("maximize window".into());
        }
        // Not "the other app": this could be any of them.
        (named && self.any(&[Close, Off]) && all(&[Close, Off])).then(|| "close this window".into())
    }

    fn stopping(&self) -> Option<String> {
        let media = |means| matches!(means, Media(_) | Music);
        if !self.any(&[Pause, Stop, Close, Off]) {
            return None;
        }
        let ends = |means| matches!(means, Pause | Stop | Close | Off) || media(means);
        if self.only_if(ends) {
            let named = self.find(|means| media(means).then_some(())).is_some();
            return Some(if named || self.has(Pause) {
                "pause the video".into()
            } else {
                "stop".into()
            });
        }
        None
    }

    fn playing(&self) -> Option<String> {
        let media = self.find(|means| match means {
            Media(word) => Some(word),
            _ => None,
        });
        let plays = self.has(Play);
        let may_play = self.any(&[Put, Run, Hear, Show, Open, Want, On]);
        if self.has(Resume) {
            let known = self.only_if(|m| matches!(m, Resume | Play | Media(_) | Music));
            return known.then(|| "resume".into());
        }
        // Without "video" or "song" it could be something else.
        let named = media.is_some() || self.any(&[Music, Again]);
        if !plays && !(may_play && named) || self.any(&[Work, Ask, What, HowMuch, Time]) {
            return None;
        }
        // "Movie times" are no movie.
        let is_media = |p: &Part| matches!(p.means, Some(Media(_) | Music));
        let last_media = self.parts.iter().rposition(is_media);
        let last_unknown = self.parts.iter().rposition(|p| p.means.is_none());
        if !plays && last_unknown > last_media {
            return None;
        }
        let on = self.site();
        if on.is_some_and(|site| !["youtube", "spotify", "netflix"].contains(&site)) {
            return None;
        }
        let verbs = |means| {
            matches!(
                means,
                Play | Put | Run | Hear | Show | Open | Want | On | Do
            )
        };
        // One of the videos in the list, or another one.
        let which = self.find(|means| match means {
            Nth(which) => Some(which),
            _ => None,
        });
        let is_list = |m| verbs(m) || matches!(m, Nth(_) | Media(_) | Another | Next | Name(_));
        if on.is_none_or(|site| site == "youtube") && self.only_if(is_list) {
            if let Some(which) = which {
                return Some(format!("play the {which} video"));
            }
            if self.any(&[Another, Next]) {
                return Some(format!("play another {}", media.unwrap_or("video")));
            }
        }
        // The film that is open: "ప్లే చెయ్యి", "फिर से चलाओ".
        if self.only_if(|m| matches!(m, Play | Run | Again | Media("video")))
            && (plays || self.has(Again))
        {
            return Some("resume".into());
        }
        let mut words: Vec<&str> = Vec::new();
        let mut at = 0;
        while at < self.parts.len() {
            let part = &self.parts[at];
            match part.means {
                Some(Name(site)) if Some(site) == on => {}
                Some(means) if verbs(means) => {}
                Some(Any) => words.insert(0, "any"),
                Some(Media(word) | Word(word) | Nth(word)) => words.push(word),
                Some(Music) => words.push("music"),
                Some(New) => words.push("new"),
                _ => {
                    // A title: the user's words up to the next known one.
                    let known = |p: &Part| {
                        p.means.is_some_and(|m| {
                            verbs(m) || matches!(m, Media(_) | Word(_) | Music | In | Any)
                        })
                    };
                    let rest = &self.parts[at..];
                    let count = rest.iter().position(known).unwrap_or(rest.len());
                    let title = &rest[..count];
                    if title.iter().any(|p| p.means.is_none()) {
                        words.push(self.words(title));
                    }
                    at += count.max(1);
                    continue;
                }
            }
            at += 1;
        }
        words.retain(|word| !word.is_empty());
        // Only "any song": then music is better than nothing.
        let words = match words[..] {
            [] => return None,
            ["song" | "songs" | "music"] | ["any", "song" | "songs" | "music"] => {
                "some music".into()
            }
            ["any", "video" | "movie" | "videos" | "movies"] => "any good telugu movie".replace(
                "telugu",
                &Tongue::of(self.text)
                    .map_or("", Tongue::name)
                    .to_lowercase(),
            ),
            _ => words.join(" "),
        };
        Some(match on.filter(|site| *site != "youtube") {
            Some(site) => format!("play {words} on {site}"),
            None => format!("play {words}"),
        })
    }

    /// "Alpha నొక్కు": the name of a button in English letters.
    fn clicking_english(&self) -> Option<String> {
        let latin = |p: &Part| self.text[p.from..p.to].starts_with(|c: char| c.is_ascii());
        let first = self.parts.iter().position(latin)?;
        let last = self.parts.iter().rposition(latin)?;
        let name = &self.parts[first..=last];
        let others = self.parts[..first].iter().chain(&self.parts[last + 1..]);
        let clicks = |m: W| is_small(m) || matches!(m, Click | Press | Button);
        let known = others.into_iter().all(|p| p.means.is_some_and(clicks));
        let is_new = name.iter().all(latin) && name.iter().any(|p| p.means.is_none());
        (known && is_new && self.any(&[Click, Press]))
            .then(|| format!("click {}", self.words(name)))
    }

    /// A button whose English name is known.
    fn clicking(&self) -> Option<String> {
        let name = self.find(|means| match means {
            Word(word) => Some(word),
            _ => None,
        })?;
        let known = self.only(&[Word(name), Click, Press, Button]);
        (known && self.any(&[Click, Press])).then(|| format!("click {name}"))
    }

    fn opening(&self, apps: &[&str]) -> Option<String> {
        let closes = self.any(&[Close, Off, Stop]);
        let opens = self.any(&[Open, Show, Want, On, Run, Go, Put]);
        // "Put it on Facebook" is work with a post.
        if closes == opens || self.has(Put) && self.has(In) || self.has(Ask) {
            return None;
        }
        if self.has(Project) && self.has(Run) && self.only(&[Project, Run]) {
            return Some("run my project".into());
        }
        let small = |means| {
            matches!(
                means,
                Open | Show | Want | On | Run | Go | Put | Close | Off | Stop | App
            )
        };
        let thing = |means| match means {
            Name(name) | Place(name) | Panel(name) => Some(name),
            _ => None,
        };
        let all = |means| {
            small(means) || thing(means).is_some() || matches!(means, Folder | Settings | Page)
        };
        let mut names = self.parts.iter().filter_map(|p| p.means.and_then(thing));
        if let (Some(name), None) = (names.next(), names.next())
            && self.only_if(all)
        {
            let is_panel = self.has(Panel(name));
            return match (closes, is_panel) {
                // Not "turn off WiFi": the settings are a start.
                (true, true) => None,
                (true, false) => Some(format!("close {name}")),
                (false, true) => Some(format!("open {name} settings")),
                (false, false) if self.has(Place(name)) => Some(format!("open {name} folder")),
                (false, false) => Some(format!("open {name}")),
            };
        }
        if self.has(Settings) && opens && self.only_if(|m| small(m) || m == Settings) {
            return Some("open settings".into());
        }
        // The name of another app in the Start menu.
        let known = |p: &Part| p.means.is_none_or(|m| is_small(m) || small(m));
        if !self.parts.iter().all(known) {
            return None;
        }
        let first = self.parts.iter().position(|p| p.means.is_none())?;
        let last = self.parts.iter().rposition(|p| p.means.is_none())?;
        let said = self.words(&self.parts[first..=last]);
        let app = app_by_sound(said, apps)?;
        Some(if closes {
            format!("close {app}")
        } else {
            format!("open {app}")
        })
    }
}

/// Only the consonants, because vowels differ most between the spellings.
fn bones(word: &str) -> String {
    let mut plain = String::new();
    if Tongue::of(word).is_some() {
        plain = sound(word);
    } else {
        let lower = word.to_lowercase();
        let letters: Vec<char> = lower
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        for (i, &letter) in letters.iter().enumerate() {
            let next = letters.get(i + 1);
            let same = letter.to_string();
            plain.push_str(match letter {
                'c' if next == Some(&'h') => "c",
                'c' if next.is_some_and(|n| "eiy".contains(*n)) => "s",
                'c' | 'q' | 'k' => "k",
                'm' => "n",
                'w' => "v",
                'x' => "ks",
                'z' => "j",
                'h' if i > 0 => "",
                _ => &same,
            });
        }
    }
    let mut out = String::new();
    for letter in plain.chars().filter(|c| !"@aeiouy".contains(*c)) {
        if !out.ends_with(letter) {
            out.push(letter);
        }
    }
    out
}

/// "ఒబిఎస్" has no English letters, but one app may sound like it.
fn app_by_sound<'a>(said: &str, apps: &[&'a str]) -> Option<&'a str> {
    let wanted = bones(said);
    if wanted.len() < 3 {
        return None;
    }
    let mut found = apps.iter().filter(|name| bones(name) == wanted);
    found.next().filter(|_| found.next().is_none()).copied()
}

/// The same request in English, if the rules know it for certain. `apps` are
/// the names in the Start menu.
pub fn english(text: &str, apps: &[&str]) -> Option<String> {
    if let Some(sum) = sum(text) {
        return Some(sum);
    }
    let text = without_name(text).unwrap_or(text);
    Tongue::of(text)?;
    let all = parts(text);
    let soft = ends_of_orders(&all);
    if soft.is_empty() {
        return orders(text, &all, &[], apps);
    }
    // "వాల్యూమ్ పెంచు క్రోమ్ ఓపెన్ చెయ్యి" is two orders without an "and". In
    // "సెర్చ్ చెయ్యి బిర్యానీ" the order only comes first.
    orders(text, &all, &soft, apps).or_else(|| {
        let is_order = |p: &Part| p.means.is_some_and(is_verb);
        let more = all[soft[0]..].iter().any(is_order);
        let quoted = all.iter().any(|p| p.means == Some(Quote));
        (!more || quoted)
            .then(|| orders(text, &all, &[], apps))
            .flatten()
    })
}

/// "25 गुणा 4 कितना होता है"
fn sum(text: &str) -> Option<String> {
    const SIGNS: [(&str, &[&str]); 4] = [
        ("+", &["ప్లస్", "प्लस", "जमा", "+"]),
        ("-", &["మైనస్", "माइनस", "-"]),
        ("*", &["ఇంటూ", "इंटू", "गुणा", "गुना", "*", "x", "×"]),
        ("/", &["బై", "बाय", "भाग", "/", "÷"]),
    ];
    let text = without_name(text).unwrap_or(text);
    let words: Vec<&str> = text
        .split_whitespace()
        .map(|w| w.trim_matches(is_edge))
        .collect();
    let is_number = |word: &str| word.parse::<f64>().is_ok_and(f64::is_finite);
    let (at, sign) = words.windows(3).enumerate().find_map(|(at, three)| {
        let sign = SIGNS.iter().find(|(_, names)| names.contains(&three[1]))?;
        (is_number(three[0]) && is_number(three[2])).then_some((at, sign.0))
    })?;
    // "How much does it become".
    let is_filler = |w: &&str| ["होता", "होते", "होती", "होगा", "है", "అవుతుంది"].contains(w);
    let mut rest = [&words[..at], &words[at + 3..]].concat();
    rest.retain(|word| !is_filler(word));
    let rest = rest.join(" ");
    let parts = parts(&rest);
    let rest = Clause {
        text: &rest,
        parts: &parts,
    };
    rest.only(&[HowMuch, What, Tell])
        .then(|| format!("what is {} {sign} {}", words[at], words[at + 2]))
}

fn is_verb(means: W) -> bool {
    means != Do && VERBS.iter().any(|v| v.means == means) || matches!(means, Type | Play | Click)
}

/// Where one order ends and something else follows.
fn ends_of_orders(all: &[Part]) -> Vec<usize> {
    let mut ends = Vec::new();
    for at in 1..all.len() {
        let (Some(last), next) = (all[at - 1].means, all[at].means) else {
            continue;
        };
        let goes_on = matches!(next, Some(Do | Filler | Soft | Not | And | To | Quote | In));
        // "ఓపెన్ చెయ్యి", "खोलो", but not "ఓపెన్" alone: that can be a name.
        if (last == Do || VERBS.iter().any(|v| v.means == last)) && !goes_on {
            ends.push(at);
        }
    }
    ends
}

/// The orders between "and" and these other ends.
fn orders(text: &str, all: &[Part], soft: &[usize], apps: &[&str]) -> Option<String> {
    let mut done: Vec<String> = Vec::new();
    let mut from = 0;
    for at in 0..=all.len() {
        let and = all.get(at).is_some_and(|p| p.means == Some(And));
        if at < all.len() && !and && !soft.contains(&at) {
            continue;
        }
        let next = if and { at + 1 } else { at };
        if from >= at {
            from = from.max(next);
            continue;
        }
        let parts = &all[from..at];
        match (Clause { text, parts }).english(apps) {
            Some(english) => {
                done.push(english);
                from = next;
            }
            // "राम और श्याम लिखो": the "and" is a part of the words.
            None if at < all.len() => {}
            None => return None,
        }
    }
    (!done.is_empty()).then(|| done.join(" and "))
}

/// Does the text say "do not"? A translation has to say it too.
pub fn says_not(text: &str) -> bool {
    parts(text)
        .iter()
        .any(|p| matches!(p.means, Some(Not | No | Cancel)))
}

/// Is it a question?
pub fn asks(text: &str) -> bool {
    let ends = text.trim_end().ends_with('?');
    let asks = |p: &Part| matches!(p.means, Some(Ask | What | HowMuch));
    ends || parts(text).iter().any(asks)
}

/// Does the text have all these words, by their sound? "లాగిన్ బటన్ నొక్కు"
/// says "Login". A word that was really translated does not count.
pub fn says(text: &str, words: &str) -> bool {
    const SURE: usize = 2;
    // "సేవ్‌ని": the endings of Telugu nouns.
    const ENDS: [&str; 6] = ["", "n", "k", "l", "ln", "lk"];
    let said: Vec<String> = tokens(text)
        .iter()
        .map(|word| bones(&text[word.from..word.to]))
        .collect();
    let is_said = |word: &str| {
        let wanted = bones(word);
        wanted.len() >= SURE
            && said.iter().any(|said| {
                let end = said.strip_prefix(&wanted);
                end.is_some_and(|end| ENDS.contains(&end))
            })
    };
    let mut words = tokens(words)
        .into_iter()
        .map(|word| &words[word.from..word.to])
        .peekable();
    words.peek().is_some() && words.all(is_said)
}

/// Is this word "Hukum"? The models also write "కుకుం", "కొకున్", "कोकुम".
fn is_name(word: &str) -> bool {
    let sound = sound(word);
    let Some(rest) = sound.strip_prefix(['h', 'k', 'b']) else {
        return false;
    };
    let vowels = |c: char| "aeiou".contains(c);
    let middle = rest.trim_start_matches(vowels);
    let Some(end) = middle.strip_prefix('k') else {
        return false;
    };
    // "हुक्म" has no second vowel, "कुक" is no name.
    let end = end.trim_start_matches(vowels);
    middle.len() < rest.len() && ["n", "nd", "nl", "ng", "nr"].contains(&end)
}

/// The beginning of the request stuck to the name: "हुकुमिट टाइम".
fn starts_like_name(word: &str) -> bool {
    let ends = word.char_indices().skip(3).map(|(at, _)| at);
    ends.take(4).any(|end| is_name(&word[..end]))
}

/// Not the name, but what may be written for it: "కుపన్", "భగుమ్".
fn is_like_name(word: &str) -> bool {
    let sound = sound(word);
    let vowels = |c: char| "@aeiou".contains(c);
    let bones: String = sound.chars().filter(|c| !vowels(*c)).collect();
    let mut bones = bones.chars();
    bones.next().is_some_and(|c| "hkgbc".contains(c))
        && bones.next().is_some_and(|c| "kgp".contains(c))
        && bones.next().is_none_or(|c| "nl".contains(c))
        && bones.next().is_none()
}

/// The rest after "Hukum" in Telugu or Hindi letters.
pub fn without_name(text: &str) -> Option<&str> {
    let words = tokens(text);
    // One other word may come before it, such as "ఏయ్" or "अरे".
    let at = words.iter().take(2).position(|word| {
        let word = &text[word.from..word.to];
        Tongue::of(word).is_some() && is_name(word)
    })?;
    let rest = text[words[at].to..].trim_matches(|c| is_edge(c) || "।'’".contains(c));
    Some(rest)
}

/// As `intent::after_name`: what the user wants, if the text shows that it
/// was really the name. The more it sounded like the name, the less the text
/// has to show.
pub fn after_name(text: &str, sounded: Sounded) -> Option<&str> {
    let is_talk = |rest: &str| {
        let first = rest.split(|c: char| c.is_whitespace()).next();
        first.is_some_and(|word| TALK.contains(&word.trim_matches(is_edge)))
    };
    let is_sure = sounded == Sounded::Surely;
    if let Some(rest) = without_name(text) {
        return (is_sure || !is_talk(rest)).then_some(rest);
    }
    let words = tokens(text);
    let after = |word: &Token| text[word.to..].trim_matches(is_edge);
    let first = words.first().filter(|_| sounded != Sounded::Perhaps)?;
    let word = &text[first.from..first.to];
    let like_name = is_like_name(word) || starts_like_name(word);
    if is_sure {
        // Somebody else was talking just before the name.
        let mut start = words.iter().take(12);
        if let Some(name) = start.find(|word| is_name(&text[word.from..word.to])) {
            return Some(after(name));
        }
        if like_name {
            return Some(after(first));
        }
    }
    // The text of the name is wrong, but this is a clear order.
    let rest = like_name.then(|| after(first));
    rest.into_iter()
        .chain([text])
        .find(|text| english(text, &[]).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spellings_of_one_sound_are_the_same() {
        for (a, b) in [
            ("చెయ్యి", "చేయి"),
            ("వాల్యూమ్", "వాల్యూం"),
            ("మూసెయ్యి", "ముసేయి"),
            ("నోట్‌ప్యాడ్", "నోట్ప్యాడ్"),
            ("ढूंढो", "ढूँढो"),
            ("फ़िल्म", "फिल्म"),
            ("हाँ", "हां"),
        ] {
            assert_eq!(sound(a), sound(b), "{a} {b}");
        }
        // Press, and do not press.
        assert_ne!(sound("నొక్కు"), sound("నొక్కకు"));
        assert_eq!(sound("५०"), "50");
    }

    #[test]
    fn names_are_found_by_their_sound() {
        for (text, words) in [
            ("ఈ పేజీలో లాగిన్ బటన్ నొక్కు", "Login"),
            ("सेव बटन दबाओ", "Save"),
            ("సేవ్‌ని నొక్కు", "save"),
            ("నెక్స్ట్ స్టెప్ మీద క్లిక్ చెయ్యి", "Next step"),
            ("Submit బటన్ నొక్కు", "Submit"),
        ] {
            assert!(says(text, words), "{text}: {words}");
        }
        for (text, words) in [
            ("పంపు బటన్ నొక్కు", "Send"),
            ("लाल बटन दबाओ", "Delete"),
            ("ఈ పేజీలో లాగిన్ బటన్ నొక్కు", "Login with Google"),
            ("ఈ పేజీ మూసెయ్యి", ""),
            ("ఇది నొక్కు", "OK"),
        ] {
            assert!(!says(text, words), "{text}: {words}");
        }
    }

    #[test]
    fn the_language_that_makes_sense_wins() {
        let languages = [None, Some(Tongue::Hindi), Some(Tongue::Telugu)];
        let read = std::cell::RefCell::new(0);
        let best_of = |all: [(&str, f32); 3]| {
            let likely = [0, 1, 2].map(|at| (languages[at], all[at].1));
            *read.borrow_mut() = 0;
            best(&likely, &["Notepad"], |tongue| {
                *read.borrow_mut() += 1;
                let at = languages.iter().position(|other| *other == tongue);
                all[at.unwrap()].0.into()
            })
        };
        // All from real recordings.
        assert_eq!(
            best_of([
                ("Hukum, YouTube color.", 0.07),
                ("हुकुम YouTube खोलो.", 0.05),
                ("హుకుం YouTube follow.", 0.06),
            ]),
            "हुकुम YouTube खोलो."
        );
        assert_eq!(
            best_of([
                ("Hukum, open notepad.", 0.04),
                ("हुकुम अपन्य उत्पाद.", 0.11),
                ("హుకుం అపన్నోత్పాద్.", 0.14),
            ]),
            "Hukum, open notepad."
        );
        // Long ones are told apart by their sound.
        assert_eq!(
            best_of([
                ("Hukum, Telangana Rajadani Amity.", 0.02),
                ("हुकुम तेलंगाना राज्य धानी ये मिटी.", 0.1),
                ("హుకుం తెలంగాణ రాజధాని ఏమిటి.", 0.6),
            ]),
            "హుకుం తెలంగాణ రాజధాని ఏమిటి."
        );
        assert_eq!(
            best_of([
                ("Hukum, why is the sky blue?", 0.06),
                ("", 0.01),
                ("He come wise disky blue.", 0.14),
            ]),
            "Hukum, why is the sky blue?"
        );
        assert_eq!(*read.borrow(), 4);
        // What sounds like one language and makes sense in it needs no more.
        assert_eq!(
            best_of([("wrong", 0.03), ("wrong", 0.02), ("క్రోమ్ తెరువు", 0.8)]),
            "క్రోమ్ తెరువు"
        );
        assert_eq!(*read.borrow(), 1);
        assert_eq!(best_of([("", 0.3), (" ", 0.3), ("", 0.3)]), "");
    }

    #[test]
    fn a_name_in_other_letters_does_not_change_the_language() {
        let most = Tongue::of_most;
        assert_eq!(most("Playing “సామజవరగమన” on YouTube."), None);
        assert_eq!(most("ఇది YouTube లో ఒక పాట."), Some(Tongue::Telugu));
        assert_eq!(most("यह एक गाना है।"), Some(Tongue::Hindi));
        assert_eq!(most("Done."), None);
    }

    #[test]
    fn windows_knows_what_the_user_speaks() {
        let list = |tags: &[&str]| tags.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        assert_eq!(spoken_with("IN", &list(&["en-IN"])), Tongue::ALL);
        assert_eq!(spoken_with("US", &list(&["en-US", "te"])), [Tongue::Telugu]);
        assert_eq!(spoken_with("GB", &list(&["en-GB", "hil-PH"])), []);
        assert_eq!(serde_json::to_string(&Tongue::Hindi).unwrap(), "\"hindi\"");
    }

    #[test]
    fn no_word_has_two_meanings() {
        let mut seen: HashMap<&str, &[W]> = HashMap::new();
        for (forms, means) in WORDS {
            for form in forms.split('|').map(str::trim) {
                let old = seen.insert(form, means);
                assert!(old.is_none_or(|old| old == *means), "{form}");
            }
        }
    }

    #[test]
    fn words_that_sound_alike_are_told_apart_by_their_spelling() {
        for (text, want) in [
            ("పాత పాటలు ప్లే చెయ్యి", "play old songs"),
            ("विंडो छोटा करो", "minimize window"),
            ("चौथा वीडियो चलाओ", "play the fourth video"),
            ("वॉल्यूम साठ करो", "set the volume to 60"),
            ("सात", "7"),
        ] {
            assert_eq!(english(text, &[]).as_deref(), Some(want), "{text}");
        }
    }

    #[test]
    fn orders_not_to_do_something_are_not_done() {
        for text in [
            "క్రోమ్ ఓపెన్ చెయ్యకు",
            "క్రోమ్ ఓపెన్ చేయవద్దు",
            "ఎంటర్ నొక్కకు",
            "సౌండ్ పెంచొద్దు",
            "వాల్యూమ్ పెంచకండి",
            "क्रोम मत खोलो",
            "नोटपैड बंद मत करना",
        ] {
            assert_eq!(english(text, &[]), None, "{text}");
            assert!(says_not(text), "{text}");
        }
        assert!(!says_not("క్రోమ్ ఓపెన్ చెయ్యి"));
        assert!(!says_not("क्रोम खोलो"));
    }

    #[test]
    fn the_name_is_found_in_both_scripts() {
        for (text, rest) in [
            ("హుకుం YouTube ఓపెన్ చెయ్యి.'", "YouTube ఓపెన్ చెయ్యి"),
            ("కొకున్ ఈ విండో మూసేయి.", "ఈ విండో మూసేయి"),
            ("కుకుం, ఆపు", "ఆపు"),
            ("हुकुम: downloads folder खोलो.", "downloads folder खोलो"),
            ("हुक्म आज की तारीख क्या है?", "आज की तारीख क्या है"),
            ("अरे हुकुम, क्रोम खोलो", "क्रोम खोलो"),
            ("హుకుం", ""),
        ] {
            assert_eq!(without_name(text), Some(rest), "{text}");
        }
        for text in ["कौन है", "క్రోమ్ ఓపెన్ చెయ్యి", "కుక్క", "खाना खाया", "कम करो"]
        {
            assert_eq!(without_name(text), None, "{text}");
        }
        for (text, perhaps, likely, surely) in [
            ("हुकुम का इक्का", None, None, Some("का इक्का")),
            (
                "హుకుం, ఫోటోలు చూపించు",
                Some("ఫోటోలు చూపించు"),
                Some("ఫోటోలు చూపించు"),
                Some("ఫోటోలు చూపించు"),
            ),
            // The model wrote something else for the name.
            ("కుపన్ క్రోమ్ తెరువు", None, Some("క్రోమ్ తెరువు"), Some("క్రోమ్ తెరువు")),
            ("కుపన్ ఏదో చెప్పు", None, None, Some("ఏదో చెప్పు")),
            (
                "हुकुमिट टाइम क्या हुआ है",
                None,
                Some("टाइम क्या हुआ है"),
                Some("टाइम क्या हुआ है"),
            ),
            ("క్రోమ్ తెరువు", None, Some("క్రోమ్ తెరువు"), Some("క్రోమ్ తెరువు")),
            // Somebody else was talking.
            (
                "वो कल घर आया था हुकुम क्रोम खोलो",
                None,
                None,
                Some("क्रोम खोलो"),
            ),
            ("वो कल घर आया था", None, None, None),
        ] {
            assert_eq!(after_name(text, Sounded::Perhaps), perhaps, "{text}");
            assert_eq!(after_name(text, Sounded::Likely), likely, "{text}");
            assert_eq!(after_name(text, Sounded::Surely), surely, "{text}");
        }
    }

    #[test]
    fn apps_are_found_by_their_sound() {
        let apps = [
            "OBS Studio",
            "Zoom Workplace",
            "Audacity",
            "Blender",
            "Zoom",
        ];
        for (text, want) in [
            ("బ్లెండర్ ఓపెన్ చెయ్యి", "open Blender"),
            ("ब्लेंडर खोलो", "open Blender"),
            ("ऑडेसिटी बंद करो", "close Audacity"),
        ] {
            assert_eq!(english(text, &apps).as_deref(), Some(want), "{text}");
        }
        assert_eq!(english("తలుపు ఓపెన్ చెయ్యి", &apps), None);
    }
}
