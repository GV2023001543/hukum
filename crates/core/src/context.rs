//! What a request means where the user already is. "Play any Telugu comedy
//! movie" is for the YouTube page that is open, not for a new web search.
//! Only fixed rules: what a web page says never decides what is done.

use url::Url;

use crate::intent::{
    AppExists, after, after_any, before, clean, has_second_verb, is_edge, no_article, plain, site,
};
use crate::types::{Control, Snapshot};

/// A request that depends on what is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wish {
    /// Find a video and play it.
    Play(String),
    /// The same search again, but not the same video.
    Another,
    /// One of the videos in the results.
    Pick(Nth),
    Pause,
    Resume,
    Search {
        words: String,
        on: On,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nth {
    /// 0 is the first one.
    At(usize),
    Last,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum On {
    /// "Search YouTube for", one of `plan::SITES`.
    Site(&'static str),
    /// "Search here for".
    Here,
    /// "Search the settings for".
    Settings,
    /// The user did not say it.
    Open,
}

impl Wish {
    /// Fixed words for the log and the history.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Play(_) | Self::Another | Self::Pick(_) | Self::Resume => "play video",
            Self::Pause => "pause video",
            Self::Search { .. } => "search in app",
        }
    }
}

const ORDER: &[&[&str]] = &[
    &["first", "1st", "one", "1", "top"],
    &["second", "2nd", "two", "2"],
    &["third", "3rd", "three", "3"],
    &["fourth", "4th", "four", "4"],
    &["fifth", "5th", "five", "5"],
    &["sixth", "6th", "six", "6"],
    &["seventh", "7th", "seven", "7"],
    &["eighth", "8th", "eight", "8"],
    &["ninth", "9th", "nine", "9"],
    &["tenth", "10th", "ten", "10"],
];
const VIDEOS: &[&str] = &[
    "video", "movie", "film", "song", "result", "clip", "episode",
];

/// `None`: nothing here depends on what is open, or it is not certain.
pub fn wish(text: &str, app_exists: AppExists) -> Option<Wish> {
    let text = clean(text);
    let text = one_word(text);
    let text = clean(&text);
    // "Open YouTube and play lofi music" is one wish.
    let (text, opened) = match after_opening_youtube(text) {
        Some(rest) => (rest, true),
        None => (text, false),
    };
    control(text)
        .or_else(|| play(text, app_exists))
        .or_else(|| search(text, opened, app_exists))
}

/// Speech recognition writes "you tube".
fn one_word(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    match lower.find("you tube") {
        Some(at) => format!("{}YouTube{}", &text[..at], &text[at + 8..]),
        None => text.to_string(),
    }
}

fn after_opening_youtube(text: &str) -> Option<&str> {
    let rest = after_any(text, &["open", "go to", "launch", "start", "open up"])?;
    let rest = after(rest, "youtube")?;
    let joint = rest.trim_start().starts_with(',');
    let rest = match after_any(rest, &["and then", "and", "then"]) {
        Some(rest) => rest,
        None if joint => rest,
        None => return None,
    };
    let rest = rest.trim_matches(is_edge);
    (!rest.is_empty()).then_some(rest)
}

fn nth(word: &str) -> Option<Nth> {
    if word == "last" {
        return Some(Nth::Last);
    }
    ORDER
        .iter()
        .position(|names| names.contains(&word))
        .map(Nth::At)
}

/// Requests for the video that is open, or for the list of videos.
fn control(text: &str) -> Option<Wish> {
    let words = plain(text);
    let thing = |rest: &str| {
        let rest = no_article(rest.trim());
        rest.is_empty()
            || ["it", "this", "that", "playing", "playback", "music"].contains(&rest)
            || VIDEOS.contains(&rest)
            || VIDEOS.iter().any(|v| {
                rest.strip_prefix("this ")
                    .or_else(|| rest.strip_prefix("that "))
                    == Some(v)
            })
    };
    if after_any(&words, &["pause"]).is_some_and(thing)
        || after_any(&words, &["stop", "stop playing"])
            .is_some_and(|rest| !rest.trim().is_empty() && thing(rest) && rest.trim() != "it")
    {
        return Some(Wish::Pause);
    }
    if after_any(
        &words,
        &["play", "resume", "continue", "continue playing", "unpause"],
    )
    .is_some_and(thing)
        && !matches!(words.as_str(), "continue" | "play music")
    {
        return Some(Wish::Resume);
    }
    let rest = after_any(&words, &["play", "watch", "open", "show me", "put on"])?.trim();
    let another = [
        "another",
        "another one",
        "something else",
        "a different one",
        "different one",
        "some other one",
        "the next one",
        "next one",
    ];
    let is_another = after_any(rest, &["another", "a different", "the next", "next"])
        .is_some_and(|rest| VIDEOS.contains(&rest.trim()));
    if another.contains(&rest) || is_another {
        return Some(Wish::Another);
    }
    // "The second one", "the second video", "video number 2".
    let rest = no_article(rest);
    let list: Vec<&str> = rest.split(' ').collect();
    match list[..] {
        [which, "one"] => nth(which),
        [which, noun] if VIDEOS.contains(&noun) && which.parse::<u8>().is_err() => nth(which),
        [noun, which] if VIDEOS.contains(&noun) || noun == "number" => nth(which),
        [noun, "number", which] if VIDEOS.contains(&noun) => nth(which),
        _ => None,
    }
    .map(Wish::Pick)
}

fn play(text: &str, app_exists: AppExists) -> Option<Wish> {
    let starts = [
        "play",
        "play me",
        "watch",
        "put on",
        "listen to",
        "let's watch",
        "lets watch",
        "i want to watch",
        "i want to listen to",
        "i want to hear",
        "i would like to watch",
        "i'd like to watch",
    ];
    let mut rest = after_any(text, &starts).map(|rest| rest.trim_matches(is_edge));
    // "Search YouTube for Telugu movies and play one."
    if rest.is_none() {
        let ends = [
            "and play it",
            "and play one",
            "and play any",
            "and play any one",
            "and play one of them",
            "and play the first one",
            "and play the first",
            "and play the best one",
        ];
        let found = ends.iter().find_map(|end| before(text, end))?;
        rest = match search(found, true, app_exists)? {
            Wish::Search {
                on: On::Site("youtube") | On::Open,
                words,
            } => return named(&words),
            _ => None,
        };
    }
    let mut rest = rest?;
    for end in [
        "please",
        "for me",
        "now",
        "there",
        "here",
        "on youtube",
        "in youtube",
        "from youtube",
        "youtube",
    ] {
        rest = before(rest, end).unwrap_or(rest).trim_matches(is_edge);
    }
    // Another place, an app, a game or a file.
    let words = format!(" {} ", plain(rest));
    let elsewhere = [" on ", " in ", " using ", " with ", " from "]
        .iter()
        .filter_map(|joint| words.rsplit_once(joint))
        .any(|(_, place)| {
            let mine = place.starts_with("my ");
            let place = no_article(place.trim());
            mine || app_exists(place)
                || site(place).is_some()
                || ["me", "you", "computer", "pc", "this pc"].contains(&place)
        });
    let is_game = [" game ", " games ", " chess ", " cards ", " sudoku "]
        .iter()
        .any(|word| words.contains(word));
    let is_file = [".mp3", ".mp4", ".mkv", ".wav", ".avi", ".m4a"]
        .iter()
        .any(|end| rest.to_ascii_lowercase().ends_with(end));
    if elsewhere || is_game || is_file || has_second_verb(rest) || app_exists(rest) {
        return None;
    }
    named(rest)
}

/// "any Telugu comedy movie" searches for "Telugu comedy movie".
fn named(rest: &str) -> Option<Wish> {
    let mut words = rest.trim_matches(is_edge);
    while let Some(rest) = after_any(
        words,
        &["any", "some", "a", "an", "one", "any one of", "any good"],
    ) {
        words = rest.trim_matches(is_edge);
    }
    let thing = no_article(words);
    let empty = thing.is_empty() || VIDEOS.contains(&plain(thing).as_str());
    (!empty).then(|| Wish::Play(words.to_string()))
}

/// Sites with their own search page, as in `plan::SITES`.
const NAMED: &[&str] = &[
    "google maps",
    "youtube",
    "wikipedia",
    "amazon",
    "flipkart",
    "github",
];

fn search(text: &str, on_youtube: bool, app_exists: AppExists) -> Option<Wish> {
    let rest = after_any(text, &["search", "find", "look for", "look up", "find me"])?;
    let is_find = after(text, "search").is_none();
    let mut on = if on_youtube {
        On::Site("youtube")
    } else {
        On::Open
    };
    let mut rest = rest.trim_matches(is_edge);
    // "Search YouTube for", "search on Amazon for", "search here for".
    let place = after_any(rest, &["on", "in"]).unwrap_or(rest);
    for name in NAMED {
        if let Some(after_site) = after(place, name)
            && let Some(words) = after(after_site, "for")
        {
            on = On::Site(name);
            rest = words;
        }
    }
    if let Some(words) = after_any(
        rest,
        &[
            "here for",
            "this page for",
            "this site for",
            "this app for",
            "this website for",
        ],
    ) {
        on = On::Here;
        rest = words;
    }
    rest = after(rest, "for").unwrap_or(rest).trim_matches(is_edge);
    if on == On::Open
        && let Some(words) = in_settings(no_article(place), rest)
        && !has_second_verb(words)
    {
        let words = words.to_string();
        let on = On::Settings;
        return Some(Wish::Search { words, on });
    }
    for name in NAMED {
        for joint in ["on", "in"] {
            if let Some(words) = before(rest, &format!("{joint} {name}")) {
                on = On::Site(name);
                rest = words.trim_matches(is_edge);
            }
        }
    }
    for end in [
        "here",
        "on this page",
        "on this site",
        "on this website",
        "in this app",
        "in this window",
    ] {
        if let Some(words) = before(rest, end) {
            on = On::Here;
            rest = words.trim_matches(is_edge);
        }
    }
    // The user wants the whole web, or another app.
    let words = format!(" {} ", plain(rest));
    let web = [
        " the web ",
        " web ",
        " the internet ",
        " internet ",
        " online ",
        " google ",
        " bing ",
    ]
    .iter()
    .any(|w| words.starts_with(w) || words.ends_with(w));
    let elsewhere = [" on ", " in "]
        .iter()
        .filter_map(|joint| words.rsplit_once(joint))
        .any(|(_, place)| {
            let mine = place.starts_with("my ");
            let place = no_article(place.trim());
            mine || app_exists(place) || site(place).is_some()
        });
    // "Look up" is for the web, unless the user names a place.
    let unclear = (after(text, "look up").is_some() && on == On::Open)
        || is_find && (words.starts_with(" out ") || words.starts_with(" my "));
    if rest.is_empty() || web || elsewhere || unclear || has_second_verb(rest) {
        return None;
    }
    let words = rest.to_string();
    Some(Wish::Search { words, on })
}

/// "The settings for night light", or "night light in the settings".
fn in_settings<'a>(place: &'a str, rest: &'a str) -> Option<&'a str> {
    let first = after_any(place, &["settings for", "windows settings for"]);
    let last = ["in settings", "in the settings", "in windows settings"]
        .iter()
        .find_map(|end| before(rest, end));
    let words = first.or(last)?.trim_matches(is_edge);
    (!words.is_empty()).then_some(words)
}

/// "Search Wikipedia for black hole and open the article": the search, and
/// what comes after it.
pub fn search_first<'a>(text: &'a str, app_exists: AppExists) -> Option<(Wish, &'a str)> {
    const NEXT: [&str; 8] = [
        "open", "click", "play", "select", "choose", "press", "show", "scroll",
    ];
    let text = clean(text);
    [", and then ", " and then ", ", then ", " then ", " and "]
        .iter()
        .find_map(|joint| {
            let (first, rest) = text.split_once(joint)?;
            after_any(rest, &NEXT)?;
            match wish(first, app_exists)? {
                found @ Wish::Search { .. } => Some((found, rest)),
                _ => None,
            }
        })
}

// ----- Where the user is -----

pub fn is_youtube(url: &Url) -> bool {
    url.scheme() == "https"
        && matches!(
            url.host_str(),
            Some("www.youtube.com" | "youtube.com" | "m.youtube.com")
        )
}

/// The video of a page or a link.
pub fn video_id(url: &Url) -> Option<String> {
    let id = |url: &Url| {
        let pair = url.query_pairs().find(|(key, _)| key == "v");
        pair.map(|(_, id)| id.into_owned())
    };
    (is_youtube(url) && url.path() == "/watch")
        .then(|| id(url))
        .flatten()
        .filter(|id| !id.is_empty())
}

/// Does this page show the results for these words?
pub fn shows_results(url: &Url, words: &str) -> bool {
    is_youtube(url)
        && url.path() == "/results"
        && url
            .query_pairs()
            .any(|(key, value)| key == "search_query" && plain(&value) == plain(words))
}

/// Other places that play music and films in their own way. Looking at their
/// screen is better than YouTube.
pub fn is_other_player(exe: &str, url: Option<&Url>) -> bool {
    const APPS: &[&str] = &["spotify.exe", "vlc.exe", "netflix.exe", "applemusic.exe"];
    const SITES: &[&str] = &[
        "spotify.com",
        "netflix.com",
        "primevideo.com",
        "hotstar.com",
        "music.youtube.com",
        "jiosaavn.com",
        "gaana.com",
        "music.apple.com",
        "zee5.com",
        "sonyliv.com",
        "aha.video",
    ];
    APPS.contains(&exe) || SITES.iter().any(|site| url.is_some_and(|u| is_at(u, site)))
}

fn is_at(url: &Url, site: &str) -> bool {
    url.host_str()
        .is_some_and(|host| host == site || host.ends_with(&format!(".{site}")))
}

/// Websites that people search from inside. Google is not one of them: a
/// search there is a web search.
pub fn has_own_search(url: &Url) -> Option<&'static str> {
    const SITES: &[(&str, &str)] = &[
        ("youtube.com", "YouTube"),
        ("wikipedia.org", "Wikipedia"),
        ("flipkart.com", "Flipkart"),
        ("github.com", "GitHub"),
        ("netflix.com", "Netflix"),
        ("primevideo.com", "Prime Video"),
        ("hotstar.com", "Hotstar"),
        ("spotify.com", "Spotify"),
        ("reddit.com", "Reddit"),
        ("linkedin.com", "LinkedIn"),
        ("stackoverflow.com", "Stack Overflow"),
        ("ebay.com", "eBay"),
        ("ebay.in", "eBay"),
        ("myntra.com", "Myntra"),
        ("pinterest.com", "Pinterest"),
    ];
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let host = url.host_str()?;
    if host == "www.google.com" && url.path().starts_with("/maps") {
        return Some("Google Maps");
    }
    if ["amazon.com", "amazon.in", "amazon.co.uk", "amazon.de"]
        .iter()
        .any(|site| is_at(url, site))
    {
        return Some("Amazon");
    }
    SITES
        .iter()
        .find(|(site, _)| is_at(url, site))
        .map(|(_, name)| *name)
}

/// The place to type search words in. In a browser only the page counts, not
/// the address bar.
pub fn search_box(snapshot: &Snapshot, is_browser: bool) -> Option<usize> {
    let controls = &snapshot.controls;
    let in_page = |control: &Control| {
        let mut above = control.parent;
        while let Some(i) = above {
            if controls[i].kind == "Document" {
                return true;
            }
            above = controls[i].parent;
        }
        false
    };
    controls.iter().position(|c| {
        let labels = [&c.name, &c.automation_id, &c.class_name];
        matches!(c.kind.as_str(), "Edit" | "ComboBox")
            && c.visible
            && c.enabled
            && !c.is_password
            && c.can(crate::types::Ability::SetValue)
            && labels.iter().any(|label| {
                let label = label.to_lowercase();
                label.contains("search") || label.starts_with("find ")
            })
            && (!is_browser || in_page(c))
    })
}

// ----- Choosing a video -----

#[derive(Debug, Clone, PartialEq)]
pub struct Video {
    pub title: String,
    pub minutes: Option<f32>,
}

/// YouTube names its links "Title 2 hours, 1 minute".
pub fn read_video(name: &str) -> Video {
    let mut title = name.trim();
    let mut minutes = None;
    let mut last_unit = 0.0;
    loop {
        // A comma joins the parts of one time. Other numbers belong to the
        // title.
        let part = if last_unit == 0.0 {
            Some(title)
        } else {
            title.strip_suffix(',')
        };
        let Some((rest, unit)) = part.and_then(|t| t.rsplit_once(' ')) else {
            break;
        };
        let (rest, number) = rest.rsplit_once(' ').unwrap_or(("", rest));
        let unit = match unit {
            "second" | "seconds" => 1.0 / 60.0,
            "minute" | "minutes" => 1.0,
            "hour" | "hours" => 60.0,
            _ => break,
        };
        let Ok(number) = number.parse::<u16>() else {
            break;
        };
        if unit <= last_unit {
            break;
        }
        *minutes.get_or_insert(0.0) += f32::from(number) * unit;
        last_unit = unit;
        title = rest.trim_end();
    }
    Video {
        title: title.to_string(),
        minutes,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Movie,
    Song,
    Any,
}

/// Words that say what kind is wanted, not which one.
const GENERAL: &[&str] = &[
    "any",
    "some",
    "a",
    "an",
    "the",
    "good",
    "best",
    "nice",
    "new",
    "latest",
    "recent",
    "old",
    "top",
    "popular",
    "famous",
    "hit",
    "hits",
    "super",
    "full",
    "movie",
    "movies",
    "film",
    "films",
    "video",
    "videos",
    "song",
    "songs",
    "music",
    "with",
    "of",
    "in",
    "for",
    "and",
    "by",
    "me",
    "to",
    "hd",
    "telugu",
    "hindi",
    "tamil",
    "malayalam",
    "kannada",
    "bengali",
    "marathi",
    "punjabi",
    "english",
    "korean",
    "japanese",
    "spanish",
    "french",
    "bollywood",
    "tollywood",
    "hollywood",
    "dubbed",
    "comedy",
    "funny",
    "action",
    "horror",
    "romantic",
    "romance",
    "love",
    "thriller",
    "family",
    "kids",
    "cartoon",
    "animated",
    "sad",
    "happy",
    "devotional",
    "drama",
    "crime",
    "adventure",
    "war",
    "relaxing",
    "lofi",
    "melody",
];

fn words_of(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

fn kind_of(words: &[String]) -> Kind {
    let has = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
    if has(&[
        "trailer",
        "trailers",
        "teaser",
        "scene",
        "scenes",
        "clip",
        "clips",
        "review",
        "reviews",
        "interview",
        "making",
        "explained",
        "short",
        "shorts",
        "bgm",
    ]) {
        Kind::Any
    } else if has(&["song", "songs", "jukebox"]) {
        Kind::Song
    } else if has(&["movie", "movies", "film", "films"]) {
        Kind::Movie
    } else {
        Kind::Any
    }
}

/// The video that fits best, or `None` if the user should choose. YouTube
/// puts the best matches first, so its order counts most.
pub fn choose(words: &str, videos: &[Video], seen: &[String]) -> Option<usize> {
    let wanted = words_of(words);
    let kind = kind_of(&wanted);
    // "Play Pushpa": then the title must say so.
    let names: Vec<&String> = wanted
        .iter()
        .filter(|w| !GENERAL.contains(&w.as_str()))
        .collect();
    let mut best: Option<(f32, usize)> = None;
    for (at, video) in videos.iter().enumerate() {
        if seen.contains(&video.title) {
            continue;
        }
        let title = words_of(&video.title);
        let all = title.join(" ");
        let has = |word: &String| all.contains(word.as_str());
        let found = names.iter().filter(|w| has(w)).count();
        // Another alphabet cannot be compared, so the order decides.
        let latin = title.iter().any(|w| w.is_ascii() && w.len() > 2);
        if latin && found * 2 < names.len() {
            continue;
        }
        let told = |list: &[&str]| title.iter().any(|w| list.contains(&w.as_str()));
        let mut score = -(at as f32) * 6.0;
        let fits = wanted.iter().filter(|w| has(w)).count();
        score += 30.0 * fits as f32 / wanted.len().max(1) as f32;
        match kind {
            Kind::Movie => {
                // Anything shorter is a scene, a song or a trailer.
                if video.minutes.is_none_or(|m| m < 60.0) {
                    continue;
                }
                if told(&[
                    "scene",
                    "scenes",
                    "jukebox",
                    "songs",
                    "collection",
                    "trailer",
                    "explained",
                    "reaction",
                    "live",
                ]) {
                    score -= 40.0;
                }
            }
            Kind::Song => {
                if video.minutes.is_some_and(|m| (1.0..=12.0).contains(&m)) {
                    score += 10.0;
                }
                if told(&["reaction", "trailer", "teaser", "review"]) {
                    score -= 30.0;
                }
            }
            Kind::Any => {
                if video.minutes.is_some_and(|m| m < 1.0) {
                    score -= 10.0;
                }
            }
        }
        if best.is_none_or(|(top, _)| score > top) {
            best = Some((score, at));
        }
    }
    best.map(|(_, at)| at)
}

/// What the player of YouTube says about itself, in the class of its element.
/// This is right also while its buttons are hidden.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mode {
    /// `None`: it is loading.
    pub playing: Option<bool>,
    pub ad: bool,
}

pub fn read_mode(class: &str) -> Mode {
    let has = |word: &str| class.split_whitespace().any(|w| w == word);
    let playing = if has("paused-mode") || has("ended-mode") {
        Some(false)
    } else if has("buffering-mode") || has("unstarted-mode") {
        None
    } else {
        has("playing-mode").then_some(true)
    };
    Mode {
        playing,
        ad: has("ad-showing"),
    }
}

/// Past and whole time in seconds, from "0 Minutes 5 Seconds of 2 Hours 1
/// Minutes 31 Seconds".
pub fn read_time(text: &str) -> Option<(u32, u32)> {
    let seconds = |text: &str| -> Option<u32> {
        let words: Vec<&str> = text.split_whitespace().collect();
        let mut all = None;
        for pair in words.windows(2) {
            let Ok(number) = pair[0].parse::<u32>() else {
                continue;
            };
            let unit = match pair[1].trim_matches(',').to_lowercase().as_str() {
                "second" | "seconds" => 1,
                "minute" | "minutes" => 60,
                "hour" | "hours" => 3600,
                _ => return None,
            };
            *all.get_or_insert(0) += number.checked_mul(unit)?;
        }
        all
    };
    let (past, whole) = text.split_once(" of ")?;
    Some((seconds(past)?, seconds(whole)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_says_what_it_does() {
        let mode = |class: &str| {
            let mode = read_mode(&format!("html5-video-player ytp-autohide {class}"));
            (mode.playing, mode.ad)
        };
        assert_eq!(mode("playing-mode"), (Some(true), false));
        assert_eq!(mode("ad-showing playing-mode"), (Some(true), true));
        assert_eq!(mode("ad-created paused-mode"), (Some(false), false));
        assert_eq!(mode("ended-mode"), (Some(false), false));
        assert_eq!(mode("playing-mode buffering-mode"), (None, false));
        assert_eq!(mode("buffering-mode unstarted-mode"), (None, false));
        assert_eq!(mode(""), (None, false));
    }
    use crate::types::testing::control as make;
    use crate::types::{Ability, WindowInfo};

    fn exists(name: &str) -> bool {
        ["notepad", "chrome", "spotify", "vlc", "solitaire"].contains(&name.to_lowercase().as_str())
    }

    fn played(text: &str) -> Option<String> {
        match wish(text, &exists) {
            Some(Wish::Play(words)) => Some(words),
            _ => None,
        }
    }

    #[test]
    fn a_wish_to_watch_has_only_the_words_to_search() {
        for (text, words) in [
            ("Play any Telugu comedy movie", "Telugu comedy movie"),
            ("play any Telugu comedy movie.", "Telugu comedy movie"),
            ("please play some lofi music", "lofi music"),
            (
                "play the lion king trailer on YouTube",
                "the lion king trailer",
            ),
            (
                "Open YouTube and play any Telugu comedy movie",
                "Telugu comedy movie",
            ),
            ("open you tube, play a hindi song", "hindi song"),
            ("I want to watch a horror movie", "horror movie"),
            (
                "search YouTube for Telugu movies and play one",
                "Telugu movies",
            ),
            (
                "search for telugu movies and play the first one",
                "telugu movies",
            ),
            ("play rock and roll music", "rock and roll music"),
        ] {
            assert_eq!(played(text).as_deref(), Some(words), "{text}");
        }
        for text in [
            "play lofi music on Spotify",
            "play chess with me",
            "play solitaire",
            "play a game",
            "play holiday.mp4",
            "play the songs from my music folder",
            "play some music and open notepad",
            "open youtube",
            "watch out for the rain in chrome",
            "display settings",
            "what is a good telugu movie",
        ] {
            assert_eq!(played(text), None, "{text}");
        }
    }

    #[test]
    fn the_open_video_and_the_list_are_understood() {
        for (text, expected) in [
            ("pause", Wish::Pause),
            ("pause the video", Wish::Pause),
            ("stop the movie", Wish::Pause),
            ("play", Wish::Resume),
            ("resume the video", Wish::Resume),
            ("continue playing", Wish::Resume),
            ("play it", Wish::Resume),
            ("play another one", Wish::Another),
            ("play another movie", Wish::Another),
            ("play something else", Wish::Another),
            ("play the second one", Wish::Pick(Nth::At(1))),
            ("open the first video", Wish::Pick(Nth::At(0))),
            ("play video number three", Wish::Pick(Nth::At(2))),
            ("play number 4", Wish::Pick(Nth::At(3))),
            ("play the last one", Wish::Pick(Nth::Last)),
        ] {
            assert_eq!(wish(text, &exists), Some(expected), "{text}");
        }
        for text in [
            "stop",
            "stop it",
            "continue",
            "open the first tab",
            "open notepad",
            "open 2 windows",
            "click 3",
            "close the video",
        ] {
            assert_eq!(wish(text, &exists), None, "{text}");
        }
    }

    #[test]
    fn a_search_says_where() {
        for (text, words, on) in [
            ("search for shoes", "shoes", On::Open),
            ("find red shoes", "red shoes", On::Open),
            (
                "search YouTube for cat videos",
                "cat videos",
                On::Site("youtube"),
            ),
            (
                "search for cat videos on YouTube",
                "cat videos",
                On::Site("youtube"),
            ),
            (
                "open youtube and search for lofi",
                "lofi",
                On::Site("youtube"),
            ),
            ("search on Amazon for a lamp", "a lamp", On::Site("amazon")),
            ("search here for invoices", "invoices", On::Here),
            (
                "search the settings for night light",
                "night light",
                On::Settings,
            ),
            ("search for mouse in settings", "mouse", On::Settings),
            ("find invoices on this page", "invoices", On::Here),
            ("search for cats and dogs", "cats and dogs", On::Open),
        ] {
            let words = words.to_string();
            assert_eq!(
                wish(text, &exists),
                Some(Wish::Search { words, on }),
                "{text}"
            );
        }
        for text in [
            "search the web for shoes",
            "search google for shoes",
            "search for shoes on google",
            "search for shoes online",
            "search for songs on spotify",
            "find out who won",
            "find my resume",
            "look up cheap flights to goa",
            "search",
            "search for shoes and open notepad",
        ] {
            assert_eq!(wish(text, &exists), None, "{text}");
        }
    }

    #[test]
    fn the_address_says_where_the_user_is() {
        let url = |text: &str| Url::parse(text).unwrap();
        let results = url("https://www.youtube.com/results?search_query=telugu+comedy+movie");
        assert!(shows_results(&results, "Telugu comedy movie"));
        assert!(!shows_results(&results, "telugu comedy"));
        assert!(!is_youtube(&url(
            "https://youtube.com.evil.example/watch?v=a"
        )));
        assert!(!is_youtube(&url("https://music.youtube.com/watch?v=a")));
        let watch = url("https://www.youtube.com/watch?v=AwucEgasL64&pp=yg");
        assert_eq!(video_id(&watch).as_deref(), Some("AwucEgasL64"));
        assert_eq!(video_id(&url("https://www.youtube.com/shorts/abc")), None);
        assert_eq!(video_id(&url("https://evil.example/watch?v=a")), None);
        assert_eq!(has_own_search(&watch), Some("YouTube"));
        assert_eq!(
            has_own_search(&url("https://www.amazon.in/")),
            Some("Amazon")
        );
        for other in [
            "https://www.google.com/search?q=a",
            "https://notyoutube.com/",
            "chrome://newtab/",
        ] {
            assert_eq!(has_own_search(&url(other)), None, "{other}");
        }
        assert!(is_other_player(
            "chrome.exe",
            Some(&url("https://www.netflix.com/browse"))
        ));
        assert!(!is_other_player("chrome.exe", Some(&watch)));
    }

    #[test]
    fn lengths_are_read_from_the_names() {
        for (name, title, minutes) in [
            (
                "Vivaha Bhojanambu | Full Movie 2 hours, 1 minute",
                "Vivaha Bhojanambu | Full Movie",
                Some(121.0),
            ),
            ("Best Scenes 21 minutes", "Best Scenes", Some(21.0)),
            (
                "Learn it in 5 minutes 3 minutes, 30 seconds",
                "Learn it in 5 minutes",
                Some(3.5),
            ),
            ("Radio lofi", "Radio lofi", None),
            ("Apollo 13", "Apollo 13", None),
            ("", "", None),
        ] {
            let video = read_video(name);
            assert_eq!(video.title, title, "{name}");
            assert_eq!(video.minutes, minutes, "{name}");
        }
        assert_eq!(
            read_time("0 Minutes 5 Seconds of 2 Hours 1 Minutes 31 Seconds"),
            Some((5, 7291))
        );
        assert_eq!(read_time("Live"), None);
    }

    /// Real names of a results page.
    const PAGE: &[&str] = &[
        "Jigris Movie Marriage Dance Comedy Scene 😂 | Latest Telugu Comedy Videos | iDream 21 minutes",
        "Bhuvana Vijayam Movie Comedy Scenes Back to Back | Telugu Scenes | Vennela Kishore 24 minutes",
        "Vivaha Bhojanambu | Full Movie | Satya Akkala, Sundeep Kishan, Dayanand Reddy 2 hours, 1 minute",
        "Raghava Lawrence Taapsee Pannu Telugu Horror Comedy Movie 2 hours, 15 minutes",
        "Telugu Comedy Movie Scenes Collection 3 hours, 5 minutes",
    ];

    #[test]
    fn a_movie_is_a_whole_movie() {
        let videos: Vec<Video> = PAGE.iter().map(|name| read_video(name)).collect();
        assert_eq!(choose("Telugu comedy movie", &videos, &[]), Some(3));
        let seen = [videos[3].title.clone()];
        assert_eq!(choose("Telugu comedy movie", &videos, &seen), Some(2));
        // The user names one, and it is not here.
        assert_eq!(choose("Pushpa movie", &videos, &[]), None);
        assert_eq!(choose("Vivaha Bhojanambu movie", &videos, &[]), Some(2));
        // A scene is wanted.
        assert_eq!(choose("Telugu comedy scenes", &videos, &[]), Some(1));
        assert_eq!(choose("Telugu comedy movie", &videos[..2], &[]), None);
        assert_eq!(choose("anything", &[], &[]), None);
    }

    #[test]
    fn the_box_for_searching_is_in_the_page() {
        let mut address = make(0, "Edit", "Search or type an address");
        address.class_name = "OmniboxViewViews".into();
        let page = make(1, "Document", "YouTube");
        let mut search = make(2, "ComboBox", "Search");
        search.parent = Some(1);
        search.abilities = vec![Ability::SetValue, Ability::Expand];
        let mut snapshot = Snapshot {
            id: 1,
            window: WindowInfo {
                id: 1,
                pid: 1,
                title: String::new(),
                class_name: String::new(),
                exe: "chrome.exe".into(),
                elevated: false,
            },
            controls: vec![address, page, search],
            complete: true,
            took: std::time::Duration::ZERO,
        };
        assert_eq!(search_box(&snapshot, true), Some(2));
        snapshot.controls[2].visible = false;
        assert_eq!(search_box(&snapshot, true), None);
        assert_eq!(search_box(&snapshot, false), Some(0));
    }
}
