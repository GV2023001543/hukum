//! Understands how people really speak: "could you open notepad and turn the
//! sound down, please". Fixed rules come first. They are instant and always
//! give the same result. Only what they do not know goes to the local AI,
//! which chooses one label from a list. Rust checks that label again.

use crate::brain::services::Id;
use crate::commands::{
    self, Command, Direction, Folder, SettingsPage, Volume, WindowChange, check_url, parse_keys,
};
use crate::router;

/// What the local AI may answer.
pub const LABELS: &[&str] = &[
    "open_app",
    "open_folder",
    "open_settings",
    "open_website",
    "web_search",
    "volume_up",
    "volume_down",
    "mute",
    "scroll_up",
    "scroll_down",
    "minimize",
    "maximize",
    "close_window",
    "save",
    "copy",
    "paste",
    "undo",
    "select_all",
    "create_folder",
    "run_project",
    "on_screen",
    "chat",
    "fact",
    "explain",
    "task",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sorted {
    pub label: String,
    pub detail: String,
}

/// What a question about the screen is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Everything that can be seen.
    Screen,
    /// Only the window in front.
    Window,
}

/// What to do with a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Plan {
    /// Built-in commands, in this order. `sure` is false if the local AI
    /// chose one of them.
    Commands { list: Vec<Command>, sure: bool },
    /// One action on something in the window.
    OnScreen,
    /// A question that can only be answered by looking.
    Look(Scope),
    /// Small talk, or a short question for the local AI.
    Chat,
    /// A question that needs a better model.
    Explain,
    /// Work with several steps.
    Task,
}

/// Is this app in the Start menu?
pub type AppExists<'a> = &'a dyn Fn(&str) -> bool;

const FILLERS_BEFORE: &[&str] = &[
    "please",
    "can you",
    "could you",
    "would you",
    "will you",
    "can u",
    "i want you to",
    "i need you to",
    "i would like you to",
    "i'd like you to",
    "i want to",
    "i would like to",
    "i'd like to",
    "i need to",
    "kindly",
    "just",
    "now",
    "okay",
    "ok",
    "so",
    "um",
    "uh",
    "and",
    "then",
    "also",
    "quickly",
    "go ahead and",
    "let's",
    "help me",
];
const GREETINGS: &[&str] = &["hey", "hi", "hello", "yo"];
const FILLERS_AFTER: &[&str] = &[
    "please",
    "for me",
    "right now",
    "thanks",
    "thank you",
    "now",
    "a bit",
    "a little",
    "a little bit",
    "quickly",
    "if you can",
    "real quick",
    "okay",
    "ok",
];

/// How people and the speech model say or spell the name.
const NAMES: &[&str] = &[
    "hukum", "hukam", "hookum", "hookem", "hucum", "hokum", "hukkum", "hookam", "hookim", "hukim",
    "hoocum", "hukem", "hoo come", "who come", "hook um", "hook 'em", "hook em", "who come",
    "hu kum", "hoo kum", "hulkum", "ukum", "hukom", "hookom", "houkum", "hakum", "hockum",
    "hukums", "hooka", "hookah",
];

/// What the speech model writes when it does not know the word "Hukum". These
/// are also normal words, so a clear request has to follow.
const NEARLY: &[&str] = &[
    "look",
    "luke",
    "click",
    "hook",
    "book",
    "cook",
    "become",
    "huku",
    "hoku",
    "huck",
    "hug",
    "hockey",
    "hoop",
    "lookum",
    "who can",
    "who could",
    "how come",
    "huku's",
];
const NEARLY_ENDS: &[&str] = &[
    "whom", "him", "come", "um", "them", "on", "up", "who", "hm", "ham", "am", "in",
];
pub(crate) const STARTS: &[&str] = &[
    "open",
    "close",
    "start",
    "launch",
    "run",
    "stop",
    "cancel",
    "what",
    "what's",
    "who",
    "when",
    "where",
    "why",
    "how",
    "which",
    "search",
    "find",
    "set",
    "turn",
    "volume",
    "mute",
    "unmute",
    "type",
    "write",
    "click",
    "press",
    "scroll",
    "show",
    "hide",
    "minimize",
    "maximize",
    "create",
    "make",
    "tell me",
    "explain",
    "play",
    "pause",
    "switch",
    "go to",
    "take",
    "can you",
    "could you",
    "please",
    "is it",
    "do",
    "summarize",
    "translate",
    "read",
    "send",
    "help",
    "remember",
    "forget",
    "don't forget",
    "when i say",
];

/// Commands that are rare in ordinary talk. Questions are not.
const COMMANDS: &[&str] = &[
    "open",
    "close",
    "launch",
    "search",
    "type",
    "write",
    "click",
    "press",
    "scroll",
    "minimize",
    "maximize",
    "mute",
    "unmute",
    "create",
    "play",
    "pause",
    "volume",
    "set the volume",
    "set volume",
    "turn the volume",
    "turn up",
    "turn down",
    "turn on",
    "turn off",
    "switch to",
    "go to",
    "show me",
    "show my",
    "what time is it",
    "what's the time",
    "what is the time",
];

/// No request begins like this, but "how come you" and "who can come to" do.
const TALK: &[&str] = &[
    "you", "to", "and", "did", "didn't", "the", "he", "she", "his", "him", "her", "it", "that",
    "this", "of", "for", "but", "in", "or", "as", "at", "with", "we", "they", "so", "not", "was",
    "were", "no one", "nobody", "from", "by", "a", "an", "up", "come", "i think", "what a",
];

/// How much something sounded like "Hukum".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sounded {
    /// A little. The text has to show the name.
    Perhaps,
    /// Much. A clear command after it is enough.
    Likely,
    /// Without doubt.
    Surely,
}

pub(crate) fn is_edge(c: char) -> bool {
    c.is_whitespace() || ",.!?;:\u{2026}-\u{2013}\u{2014}\"".contains(c)
}

/// The rest after `start`, if the text begins with these whole words.
pub(crate) fn after<'a>(text: &'a str, start: &str) -> Option<&'a str> {
    let text = text.trim_start_matches(is_edge);
    let head = text.get(..start.len())?;
    let rest = &text[start.len()..];
    let whole = rest
        .chars()
        .next()
        .is_none_or(|c| !c.is_alphanumeric() && c != '\'');
    (head.eq_ignore_ascii_case(start) && whole).then_some(rest)
}

pub(crate) fn before<'a>(text: &'a str, end: &str) -> Option<&'a str> {
    let text = text.trim_end_matches(is_edge);
    let at = text.len().checked_sub(end.len())?;
    let tail = text.get(at..)?;
    let rest = &text[..at];
    let whole = rest
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric());
    (tail.eq_ignore_ascii_case(end) && whole).then_some(rest)
}

pub(crate) fn after_any<'a>(text: &'a str, starts: &[&str]) -> Option<&'a str> {
    starts
        .iter()
        .filter_map(|s| after(text, s))
        .min_by_key(|rest| rest.len())
}

/// Removes "Hukum" at the start. `None` if it is not there.
pub fn without_name(text: &str) -> Option<&str> {
    let rest = after_any(
        text,
        &["hey", "ok", "okay", "hi", "hello", "yo", "a", "the", "oh"],
    )
    .unwrap_or(text);
    after_any(rest, NAMES)
        .or_else(|| after_any(text, NAMES))
        .map(|rest| rest.trim_matches(is_edge))
}

/// Does the text begin with the name, or with a part of it such as "Hukumu"?
pub fn begins_with_name(text: &str) -> bool {
    let start = text.trim_start_matches(is_edge).get(..4);
    without_name(text).is_some() || start.is_some_and(|start| start.eq_ignore_ascii_case("huku"))
}

/// What the user wants, for speech in which the sound of the name was found.
/// `None`: the text says that it was not the name.
pub fn after_name(text: &str, sounded: Sounded) -> Option<&str> {
    match sounded {
        Sounded::Perhaps => after_heard_name(text).filter(may_be_request),
        Sounded::Likely => after_heard_name(text)
            .filter(may_be_request)
            .or_else(|| clear_start(text, 3, COMMANDS)),
        Sounded::Surely => after_sure_name(text),
    }
}

/// As [`after_name`], if only an earlier text said that it was the name.
pub fn after_confirmed_name(text: &str) -> Option<&str> {
    after_sure_name(text).filter(may_be_request)
}

fn may_be_request(rest: &&str) -> bool {
    after_any(rest, TALK).is_none()
}

/// The text of the name may be a little wrong if a clear request follows.
fn after_heard_name(text: &str) -> Option<&str> {
    if let Some(rest) = without_name(text) {
        return Some(rest);
    }
    let clear = |rest: &str| after_any(rest, STARTS).is_some();
    if let Some(mut rest) = after_any(text, NEARLY).or_else(|| after_like_name(text)) {
        let mut found = None;
        for _ in 0..4 {
            if clear(rest) {
                found = Some(rest.trim_matches(is_edge));
            }
            match after_any(rest, NEARLY_ENDS) {
                Some(shorter) => rest = shorter,
                None => break,
            }
        }
        if found.is_some() {
            return found;
        }
    }
    // Somebody else was talking just before the name.
    word_starts(text)
        .take(7)
        .filter_map(|rest| after_any(rest, NAMES))
        .find(|rest| clear(rest))
        .map(|rest| rest.trim_matches(is_edge))
}

/// The rest after a word such as "Pukem" or "Kookum", which the speech model
/// makes up for "Hukum".
fn after_like_name(text: &str) -> Option<&str> {
    let text = text.trim_start_matches(is_edge);
    let end = text
        .find(|c: char| !c.is_alphabetic())
        .unwrap_or(text.len());
    let word = text[..end].to_lowercase();
    let vowel = |c: char| "aeiou".contains(c);
    // Any beginning, such as "th".
    let rest = word.trim_start_matches(|c| !vowel(c));
    if word.len() - rest.len() > 2 {
        return None;
    }
    // Vowels, a sound like k, vowels, m.
    let middle = rest.trim_start_matches(vowel);
    let last = middle.trim_start_matches(|c| "kcgqh".contains(c));
    let close = last.trim_start_matches(vowel);
    let whole = middle.len() < rest.len() && last.len() < middle.len() && close.len() < last.len();
    (whole && ["m", "mb", "me", "ms", "mm"].contains(&close)).then(|| &text[end..])
}

/// Other people may have talked just before the name, and the text of the
/// name may be wrong.
fn after_sure_name(text: &str) -> Option<&str> {
    // "a hukum" is found at "a", so look for the name alone.
    word_starts(text)
        .take(12)
        .find_map(|rest| after_any(rest, NAMES))
        .map(|rest| rest.trim_matches(is_edge))
        .or_else(|| word_starts(text).take(12).find_map(after_heard_name))
        .or_else(|| clear_start(text, 4, STARTS))
}

/// The text from its first word on, from its second word on, and so on.
fn word_starts(text: &str) -> impl Iterator<Item = &str> {
    let words = text.split_whitespace();
    words.map(move |word| &text[word.as_ptr() as usize - text.as_ptr() as usize..])
}

/// A request that begins in the first words. Often the speech model writes
/// "Open, open Notepad" or "Open the search for lamps" for "Hukum, ...".
fn clear_start<'a>(text: &'a str, words: usize, starts: &[&str]) -> Option<&'a str> {
    let first = word_starts(text)
        .take(words)
        .find(|rest| after_any(rest, starts).is_some())?;
    let second = after(first, "open").map(|rest| after(rest, "the").unwrap_or(rest));
    let second = second.map(|rest| rest.trim_start_matches(is_edge));
    let whole = |rest: &&str| {
        after_any(rest, starts).is_some_and(|more| !more.trim_matches(is_edge).is_empty())
    };
    Some(second.filter(whole).unwrap_or(first))
}

const STOP: &[&str] = &[
    "stop",
    "stop it",
    "stop that",
    "cancel",
    "cancel that",
    "never mind",
    "nevermind",
    "quiet",
    "be quiet",
    "enough",
    "that's enough",
    "forget it",
    "wait stop",
    "no stop",
];
const YES: &[&str] = &["yes", "continue", "go on", "yes continue", "resume"];
const NUMBERS: &[&str] = &[
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven",
    "twelve",
];

/// Is this all that was said?
fn is_one_of(text: &str, words: &[&str]) -> bool {
    let text = text.to_lowercase();
    words.contains(&text.trim_matches(|c: char| !c.is_alphanumeric()))
}

/// Does this English text say not to do something?
pub(crate) fn says_not(text: &str) -> bool {
    let not = [
        "not", "no", "never", "without", "stop", "cancel", "nothing", "none", "avoid", "keep",
        "dont", "cannot",
    ];
    let text = text.to_lowercase().replace('\u{2019}', "'");
    text.split(|c: char| !c.is_alphanumeric() && c != '\'')
        .any(|word| not.contains(&word) || word.ends_with("n't"))
}

/// Hukum should stop what it does.
pub fn is_stop(text: &str) -> bool {
    is_one_of(text, STOP)
}

/// "Yes" or "no", as the answer to "Shall I continue?".
pub fn yes_or_no(text: &str) -> Option<bool> {
    if is_one_of(text, YES) {
        return Some(true);
    }
    is_one_of(text, &["no"]).then_some(false)
}

/// "Three", "number 3" and "click two" answer "Which one?".
pub fn chosen_number(text: &str) -> Option<usize> {
    let text = text.to_lowercase();
    let word = text
        .trim_start_matches("number ")
        .trim_start_matches("click ")
        .trim_matches(|c: char| !c.is_alphanumeric());
    let named = NUMBERS.iter().position(|name| *name == word);
    word.parse().ok().or(named.map(|at| at + 1))
}

/// Is this certainly something for Hukum? Then the speech model for English
/// was the right one.
pub(crate) fn is_clear(text: &str, app_exists: AppExists) -> bool {
    let text = clean(text);
    let known = |list: Vec<Command>| {
        list.iter().all(|command| match command {
            Command::OpenApp(name) => app_exists(name) || site(name).is_some(),
            _ => true,
        })
    };
    is_stop(text)
        || yes_or_no(text).is_some()
        || chosen_number(text).is_some()
        || sure(text, app_exists).is_some_and(known)
        || crate::context::wish(text, app_exists).is_some()
        || about_screen(text).is_some()
}

/// "3.5" has no end of a sentence in it.
pub(crate) fn sentences(text: &str) -> Vec<&str> {
    let mut all = Vec::new();
    let mut from = 0;
    for (at, letter) in text.char_indices() {
        if ".?!".contains(letter) && text[at + 1..].starts_with(' ') {
            all.push(text[from..=at].trim());
            from = at + 1;
        }
    }
    all.push(text[from..].trim());
    all.retain(|sentence| !sentence.is_empty());
    all
}

/// For speech: the last sentences can come from somebody else in the room.
/// After a whole command they only count if they are requests too.
pub fn without_others<'a>(text: &'a str, app_exists: AppExists) -> &'a str {
    let all = sentences(text);
    let Some((first, others)) = all.split_first().filter(|(_, rest)| !rest.is_empty()) else {
        return text;
    };
    let goes_on = ["and", "then", "also", "after that"];
    let more = others.iter().any(|sentence| {
        after_any(sentence, &goes_on).is_some() || after_any(clean(sentence), STARTS).is_some()
    });
    let whole = sure(first, app_exists)
        .is_some_and(|list| !list.iter().any(|c| matches!(c, Command::Type(_))));
    if whole && !more { first } else { text }
}

/// Without the name, politeness and the full stop. What is typed into a text
/// box stays exactly as it is.
pub fn clean(text: &str) -> &str {
    let mut text = without_name(text).unwrap_or(text).trim();
    // "hello there" is a greeting. "hello, open notepad" is more.
    if let Some(rest) = after_any(text, GREETINGS)
        && rest.split_whitespace().count() > 1
    {
        text = rest.trim_matches(is_edge);
    }
    loop {
        let rest = after_any(text, FILLERS_BEFORE).map(|r| r.trim_start_matches(is_edge));
        match rest {
            Some(rest) if !rest.is_empty() => text = rest,
            _ => break,
        }
    }
    if after(text, "type").is_some() {
        return text;
    }
    loop {
        text = text.trim_end_matches(is_edge);
        let rest = FILLERS_AFTER.iter().filter_map(|end| before(text, end));
        match rest.min_by_key(|rest| rest.len()) {
            Some(rest) if !rest.trim_matches(is_edge).is_empty() => text = rest,
            _ => return text,
        }
    }
}

/// "Ask the cloud AI ...", "... with the cloud AI": the rest, if the user
/// clearly wants the cloud AI. "Ask Gemini ..." also says which one.
pub fn for_cloud(text: &str) -> Option<(Option<Id>, &str)> {
    // Not "with Claude" or "let Claude": that can be a person.
    const SERVICES: &[(&str, Id)] = &[
        ("holo", Id::Holo),
        ("google gemini", Id::Gemini),
        ("gemini", Id::Gemini),
        ("groq", Id::Groq),
        ("openai", Id::OpenAi),
        ("open ai", Id::OpenAi),
        ("chatgpt", Id::OpenAi),
        ("claude", Id::Anthropic),
        ("openrouter", Id::OpenRouter),
        ("open router", Id::OpenRouter),
        ("ollama", Id::Ollama),
    ];
    if let Some(name) = after_any(text, &["ask", "use"]) {
        for (service, id) in SERVICES {
            if let Some(rest) = after(name, service)
                && !rest.trim_matches(is_edge).is_empty()
            {
                let rest = after_any(rest, &["to", "and", "for"]).unwrap_or(rest);
                return Some((Some(*id), rest.trim_matches(is_edge)));
            }
        }
    }
    const NAMES: &[&str] = &["the cloud ai", "cloud ai", "the cloud"];
    let named = |start: &str| -> Option<&str> { after_any(after(text, start)?, NAMES) };
    let first = ["ask", "use", "with", "using", "let"]
        .iter()
        .find_map(|start| named(start))
        .map(|rest| after_any(rest, &["to", "and", "for"]).unwrap_or(rest));
    let last = || {
        NAMES.iter().find_map(|name| {
            let rest = before(text, name)?;
            ["with", "using"].iter().find_map(|word| before(rest, word))
        })
    };
    first
        .or_else(last)
        .map(|rest| rest.trim_matches(is_edge))
        .filter(|rest| !rest.is_empty())
        .map(|rest| (None, rest))
}

/// Lower case, single spaces, no marks at the edges of words.
pub(crate) fn plain(text: &str) -> String {
    text.to_lowercase()
        .replace('\u{2019}', "'")
        .split_whitespace()
        .map(|word| word.trim_matches(|c: char| ",.!?;:\"".contains(c)))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

const ARTICLES: &[&str] = &["the", "my", "a", "an", "your", "this", "that"];

pub(crate) fn no_article(text: &str) -> &str {
    let mut text = text.trim_matches(is_edge);
    while let Some(rest) = after_any(text, ARTICLES) {
        let rest = rest.trim_matches(is_edge);
        if rest.is_empty() {
            break;
        }
        text = rest;
    }
    text
}

fn folder(text: &str) -> Option<Folder> {
    let text = plain(no_article(text));
    if text == "music folder" {
        return Some(Folder::Music);
    }
    let text = text.strip_suffix(" folder").unwrap_or(&text);
    Some(match text {
        "downloads" | "download" | "downloaded files" => Folder::Downloads,
        "documents" | "document" | "docs" => Folder::Documents,
        "desktop" => Folder::Desktop,
        "pictures" => Folder::Pictures,
        "videos" => Folder::Videos,
        _ => return None,
    })
}

fn settings(text: &str) -> Option<SettingsPage> {
    let text = plain(no_article(text))
        .replace("wi-fi", "wifi")
        .replace("wi fi", "wifi");
    let text = text.strip_suffix(" page").unwrap_or(&text);
    let named = [" settings", " options"]
        .iter()
        .find_map(|end| text.strip_suffix(end));
    let page = SettingsPage::named(named.unwrap_or(text))?;
    // "Open the camera" is the app.
    let alone = [
        SettingsPage::BLUETOOTH,
        SettingsPage::WIFI,
        SettingsPage::DISPLAY,
    ];
    (named.is_some() || alone.contains(&page)).then_some(page)
}

/// "Take me to the mouse page", said while Windows Settings is open.
pub fn settings_page(text: &str) -> Option<SettingsPage> {
    let text = clean(text);
    let place = after_any(
        text,
        &[
            "open",
            "open up",
            "show me",
            "show",
            "go to",
            "go into",
            "take me to",
            "bring me to",
            "switch to",
        ],
    )?;
    let place = plain(no_article(place.trim_matches(is_edge)));
    SettingsPage::named(place.strip_suffix(" page")?)
}

/// "wikipedia dot org" and "github.com", but not "report.txt".
fn website(text: &str) -> Option<String> {
    let text = no_article(text)
        .to_lowercase()
        .replace(" dot ", ".")
        .replace(" slash ", "/");
    let text = text.trim_matches(is_edge);
    let text = text
        .strip_suffix(" website")
        .or_else(|| text.strip_suffix(" page"))
        .unwrap_or(text);
    if text.contains(char::is_whitespace) {
        return None;
    }
    if text.contains("://") {
        return check_url(text).ok();
    }
    let host = text.split(['/', '?', '#']).next()?;
    let ending = host.rsplit_once('.')?.1;
    let known = [
        "com", "org", "net", "in", "io", "ai", "dev", "gov", "edu", "co", "uk", "us", "app", "de",
        "fr", "info", "me", "tv", "eu",
    ];
    known
        .contains(&ending)
        .then(|| check_url(&format!("https://{text}")).ok())
        .flatten()
}

/// Apps that people ask for and that are websites too.
const SITES: &[(&str, &str, &str)] = &[
    ("youtube", "YouTube", "https://www.youtube.com/"),
    ("whatsapp", "WhatsApp", "https://web.whatsapp.com/"),
    ("telegram", "Telegram", "https://web.telegram.org/"),
    ("gmail", "Gmail", "https://mail.google.com/"),
    ("google", "Google", "https://www.google.com/"),
    ("google maps", "Google Maps", "https://www.google.com/maps"),
    ("maps", "Google Maps", "https://www.google.com/maps"),
    ("google drive", "Google Drive", "https://drive.google.com/"),
    ("google docs", "Google Docs", "https://docs.google.com/"),
    (
        "google calendar",
        "Google Calendar",
        "https://calendar.google.com/",
    ),
    ("spotify", "Spotify", "https://open.spotify.com/"),
    ("netflix", "Netflix", "https://www.netflix.com/"),
    ("instagram", "Instagram", "https://www.instagram.com/"),
    ("facebook", "Facebook", "https://www.facebook.com/"),
    ("linkedin", "LinkedIn", "https://www.linkedin.com/"),
    ("twitter", "X", "https://x.com/"),
    ("reddit", "Reddit", "https://www.reddit.com/"),
    ("discord", "Discord", "https://discord.com/app"),
    ("slack", "Slack", "https://app.slack.com/"),
    ("github", "GitHub", "https://github.com/"),
    ("figma", "Figma", "https://www.figma.com/"),
    ("notion", "Notion", "https://www.notion.so/"),
    ("chatgpt", "ChatGPT", "https://chatgpt.com/"),
    ("wikipedia", "Wikipedia", "https://www.wikipedia.org/"),
    ("amazon", "Amazon", "https://www.amazon.com/"),
];

/// The name of the website, if this is exactly its start page. A Google page
/// can be any search, so it does not count.
pub fn site_of_home(url: &str) -> Option<&'static str> {
    SITES
        .iter()
        .find(|(_, name, home)| *home == url && !name.starts_with("Google"))
        .map(|(_, name, _)| *name)
}

/// The name and address of a website, for an app that is not installed.
pub fn site(name: &str) -> Option<(&'static str, &'static str)> {
    let name = plain(no_article(name));
    let name = ["app", "website", "please"]
        .iter()
        .fold(name.as_str(), |n, word| before(n, word).unwrap_or(n).trim());
    let squeezed = name.replace([' ', '-'], "");
    SITES
        .iter()
        .find(|(known, _, _)| known.replace(' ', "") == squeezed)
        .map(|(_, shown, url)| (*shown, *url))
}

/// A document the user names with its ending.
fn document(text: &str) -> Option<Command> {
    let explicit = after_any(no_article(text), &["file", "document"])
        .map(|rest| after_any(rest, &["called", "named"]).unwrap_or(rest));
    let name = explicit.unwrap_or(text).trim_matches(is_edge);
    let (name, place) = split_place(name);
    let name = no_article(name).trim_matches(is_edge);
    if name.contains([',', ';']) || name.split_whitespace().count() > 8 {
        return None;
    }
    let known = crate::files::is_document(name);
    (known || (explicit.is_some() && !name.is_empty())).then(|| Command::OpenFile {
        name: name.to_string(),
        place,
    })
}

/// "Invoices in my documents" is ("Invoices", Documents).
fn split_place(text: &str) -> (&str, Option<Folder>) {
    for word in ["in", "on", "inside", "to", "from", "under", "at"] {
        let mark = format!(" {word} ");
        let lower = text.to_ascii_lowercase();
        if let Some(at) = lower.rfind(&mark)
            && let Some(place) = folder(&text[at + mark.len()..])
        {
            return (text[..at].trim_matches(is_edge), Some(place));
        }
    }
    (text, None)
}

fn create_folder(text: &str) -> Option<Command> {
    let rest = after_any(text, &["create", "make", "add", "new", "set up"])?;
    let rest = after(rest, "me").unwrap_or(rest);
    let rest = no_article(rest);
    let rest = after_any(rest, &["new", "empty"]).unwrap_or(rest);
    let (rest, early) = match after_any(rest, &["folder", "directory"]) {
        Some(rest) => (rest, None),
        // "a Taxes folder on the desktop"
        None => {
            let lower = rest.to_ascii_lowercase();
            let at = lower.find(" folder")?;
            let name = rest[..at].trim_matches(is_edge);
            if name.split_whitespace().count() > 4 {
                return None;
            }
            (&rest[at + 7..], Some(name))
        }
    };
    // "on my desktop named Trip" and "named Trip on my desktop"
    let mut place = None;
    let mut rest = rest.trim_matches(is_edge);
    let named = ["called", "named", "with the name", "name", "titled"];
    if let Some(at) = named
        .iter()
        .filter_map(|n| rest.to_ascii_lowercase().find(&format!(" {n} ")))
        .min()
        && let (_, Some(found)) = split_place(&format!("x {}", &rest[..at]))
    {
        place = Some(found);
        rest = &rest[at..];
    }
    let rest = after_any(rest, &named)
        .unwrap_or(rest)
        .trim_matches(is_edge);
    let (name, later) = if rest.is_empty() {
        ("", None)
    } else if let (_, Some(found)) = split_place(&format!("x {rest}"))
        && after_any(rest, &["in", "on", "inside", "to", "under", "at"])
            .is_some_and(|r| folder(r).is_some())
    {
        ("", Some(found))
    } else {
        split_place(rest)
    };
    let name = early.unwrap_or(name).trim_matches(is_edge);
    Some(Command::CreateFolder {
        name: name.to_string(),
        place: place.or(later).unwrap_or(Folder::Desktop),
    })
}

fn number(text: &str) -> Option<u8> {
    const TENS: &[(&str, u8)] = &[
        ("zero", 0),
        ("five", 5),
        ("ten", 10),
        ("fifteen", 15),
        ("twenty", 20),
        ("twenty five", 25),
        ("thirty", 30),
        ("forty", 40),
        ("fifty", 50),
        ("sixty", 60),
        ("seventy", 70),
        ("seventy five", 75),
        ("eighty", 80),
        ("ninety", 90),
        ("one hundred", 100),
        ("a hundred", 100),
        ("hundred", 100),
        ("full", 100),
        ("max", 100),
        ("maximum", 100),
        ("half", 50),
    ];
    let text = text.trim_end_matches('%').trim();
    let text = text.strip_suffix(" percent").unwrap_or(text);
    let text = text
        .strip_suffix(" per cent")
        .unwrap_or(text)
        .replace('-', " ");
    text.parse()
        .ok()
        .or_else(|| TENS.iter().find(|(word, _)| *word == text).map(|(_, n)| *n))
        .filter(|n| *n <= 100)
}

fn volume(text: &str) -> Option<Volume> {
    let words: Vec<&str> = text.split(' ').collect();
    if words.len() > 9 {
        return None;
    }
    let has = |any: &[&str]| words.iter().any(|w| any.contains(w));
    let sound = has(&["volume", "sound", "audio"]);
    let subject = sound
        || has(&[
            "it", "music", "song", "video", "speaker", "speakers", "that",
        ]);
    if has(&["volume"]) {
        for mark in [" to ", " at ", "volume "] {
            if let Some((_, level)) = text.rsplit_once(mark)
                && let Some(level) = number(level)
            {
                return Some(Volume::To(level));
            }
        }
    }
    if has(&["unmute"]) || (sound && text.contains("back on")) || text == "turn the sound on" {
        return Some(Volume::Unmute);
    }
    let verb = words[0];
    if verb == "mute" || verb == "silence" || (sound && verb == "turn" && has(&["off"])) {
        return Some(Volume::Mute);
    }
    let turns = ["turn", "put", "bring", "crank"].contains(&verb) && subject;
    let up = has(&["louder"])
        || (turns && has(&["up"]))
        || (sound && has(&["up", "increase", "raise", "higher"]));
    let down = has(&["quieter", "softer"])
        || (turns && has(&["down"]))
        || (sound && has(&["down", "decrease", "lower", "reduce"]))
        || ["it's too loud", "it is too loud", "too loud"].contains(&text);
    match (up, down) {
        (true, false) => Some(Volume::Up),
        (false, true) => Some(Volume::Down),
        _ => None,
    }
}

fn scroll(text: &str) -> Option<Direction> {
    let words: Vec<&str> = text.split(' ').collect();
    let known = [
        "scroll", "go", "page", "move", "up", "down", "the", "this", "a", "bit", "little", "more",
        "further", "on", "slightly", "again",
    ];
    let ok = (words[0] == "scroll"
        || (words[0] == "page" && words.len() == 2)
        || (["go", "move"].contains(&words[0]) && words.contains(&"page")))
        && words.iter().all(|w| known.contains(w));
    match (ok, words.contains(&"up"), words.contains(&"down")) {
        (true, true, false) => Some(Direction::Up),
        (true, false, true) => Some(Direction::Down),
        _ => None,
    }
}

/// "Scroll all the way down to the end of this page".
fn scroll_to_end(text: &str) -> Option<Direction> {
    const AROUND: &[&str] = &[
        "scroll", "go", "jump", "move", "back", "up", "down", "all", "way", "right", "to", "the",
        "very", "of", "this", "page", "document", "list", "window", "website", "site", "file",
    ];
    let mut words: Vec<&str> = text.split(' ').collect();
    let whole = ["page", "document", "list", "website", "site"];
    let moves = words[0] == "scroll"
        || (["go", "jump", "move"].contains(&words[0]) && words.iter().any(|w| whole.contains(w)));
    let ends = ["end", "bottom", "top", "start", "beginning"];
    let at = words.iter().position(|word| ends.contains(word))?;
    let end = words.remove(at);
    if !moves || !words.contains(&"to") || !words.iter().all(|word| AROUND.contains(word)) {
        return None;
    }
    Some(match end {
        "end" | "bottom" => Direction::Down,
        _ => Direction::Up,
    })
}

/// "Put the words see you on Friday into this document": the user says that
/// it is a text, and where it ends.
fn words_to_type(text: &str) -> Option<&str> {
    let rest = after_any(text, &["put", "write", "type", "enter", "insert", "add"])?;
    let rest = after_any(
        rest,
        &[
            "the words",
            "the word",
            "the text",
            "the sentence",
            "the line",
        ],
    )?;
    let rest = [
        "document", "page", "note", "file", "text", "editor", "window",
    ]
    .iter()
    .find_map(|place| before(rest, place))?;
    let rest = ["this", "the", "my"].iter().find_map(|w| before(rest, w))?;
    let rest = ["into", "in", "to", "on"]
        .iter()
        .find_map(|w| before(rest, w))?;
    let words = rest.trim_matches(is_edge);
    (!words.is_empty()).then_some(words)
}

/// "Look at the Storage page" and "go to the View tab": the name of a part of
/// the open app.
pub fn part_of_app(text: &str) -> Option<&str> {
    let rest = after_any(
        clean(text),
        &[
            "look at",
            "go to",
            "go into",
            "open",
            "show me",
            "show",
            "take me to",
            "see",
            "switch to",
            "visit",
        ],
    )?;
    let name = ["page", "tab", "section"]
        .iter()
        .find_map(|part| before(rest, part))?;
    let name = no_article(name.trim());
    (!name.is_empty() && name.split(' ').count() <= 4).then_some(name)
}

/// Fixed phrases without a name in them.
fn fixed(text: &str) -> Option<Command> {
    let keys = |keys| parse_keys(keys).ok().map(Command::Press);
    let without = |words: &str, small: &[&str]| -> String {
        words
            .split(' ')
            .filter(|w| !small.contains(w))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let core = without(
        text,
        &[
            "the", "this", "my", "that", "it", "current", "all", "of", "and", "a", "an", "active",
        ],
    );
    Some(match core.as_str() {
        "minimize" | "minimise" | "minimize window" | "minimise window" | "hide window"
        | "shrink window" => Command::Window(WindowChange::Minimize),
        "maximize"
        | "maximise"
        | "maximize window"
        | "maximise window"
        | "full screen"
        | "make full screen"
        | "make window full screen"
        | "make window bigger"
        | "make window full size"
        | "enlarge window"
        | "make window larger"
        | "make window as big as possible" => Command::Window(WindowChange::Maximize),
        "close window" | "shut window" | "close app" | "quit app" | "exit app"
        | "close program" => Command::Window(WindowChange::Close),
        "close" | "quit" | "exit" if text != core => Command::Window(WindowChange::Close),
        "save" | "save file" | "save document" | "save changes" | "save work" | "save page" => {
            return keys("ctrl+s");
        }
        "copy" | "copy text" | "copy selection" => return keys("ctrl+c"),
        "paste" | "paste here" | "paste text" => return keys("ctrl+v"),
        "undo" | "undo last change" | "undo last step" => return keys("ctrl+z"),
        "redo" => return keys("ctrl+y"),
        "select" | "select everything" | "select text"
            if text != "select" && text != "select this" =>
        {
            return keys("ctrl+a");
        }
        "new tab" | "open new tab" => return keys("ctrl+t"),
        "next tab" | "go to next tab" => return keys("ctrl+tab"),
        "previous tab" | "go to previous tab" | "last tab" => return keys("ctrl+shift+tab"),
        "go back" | "back" => return keys("alt+left"),
        "go forward" => return keys("alt+right"),
        "refresh" | "reload" | "refresh page" | "reload page" => return keys("f5"),
        "show numbers" => Command::ShowNumbers,
        "what time is" | "what's time" | "what is time" | "tell me time" | "time"
        | "what time is now" | "what's time now" | "what is time now" => Command::Time,
        "what day is"
        | "what day is today"
        | "what's date"
        | "what is date"
        | "what's today's date"
        | "what is today's date"
        | "what's date today"
        | "what is date today"
        | "tell me date"
        | "today's date"
        | "date"
        | "what date is"
        | "what date is today" => Command::Date,
        "how much battery is left"
        | "how much battery do i have"
        | "battery"
        | "battery level"
        | "what's battery level"
        | "what is battery level"
        | "how much battery is remaining"
        | "how much battery do i have left" => Command::Battery,
        _ => return None,
    })
}

const PROJECT_WORDS: &[&str] = &[
    "project",
    "code",
    "program",
    "app",
    "application",
    "script",
    "server",
    "website",
];

fn run_project(text: &str) -> bool {
    let Some(rest) = after_any(
        text,
        &["run", "start", "execute", "launch", "build and run"],
    ) else {
        return false;
    };
    let rest = plain(no_article(rest));
    let rest = rest.strip_suffix(" in vs code").unwrap_or(&rest);
    let rest = rest.strip_suffix(" in visual studio code").unwrap_or(rest);
    // "my python project" too, but "launch the app store" is an app.
    let mut words = rest.split(' ').collect::<Vec<_>>();
    let last = words.pop().unwrap_or_default();
    PROJECT_WORDS.contains(&last) && words.len() <= 1
}

/// One built-in command, if the rules know this phrase for certain.
pub fn phrase(text: &str, app_exists: AppExists) -> Option<Command> {
    let text = clean(text);
    let words = plain(text);
    if words.is_empty() {
        return None;
    }
    if let Some(command) = fixed(&words) {
        return Some(command);
    }
    if let Some(answer) = sum(text) {
        return Some(Command::Answer(answer));
    }
    if let Some(change) = volume(&words) {
        return Some(Command::Volume(change));
    }
    if let Some(direction) = scroll(&words) {
        return Some(Command::Scroll(direction));
    }
    if let Some(direction) = scroll_to_end(&words) {
        return Some(Command::ScrollToEnd(direction));
    }
    if let Some(words) = words_to_type(text) {
        return Some(Command::Type(words.into()));
    }
    if run_project(text) {
        return Some(Command::RunProject);
    }
    if let Some(command) = create_folder(text) {
        return Some(command);
    }
    if let Some(rest) = after_any(
        text,
        &[
            "search for",
            "search the web for",
            "search google for",
            "google",
            "look up",
            "search the internet for",
            "search online for",
            "find online",
        ],
    ) {
        let rest = rest.trim_matches(is_edge);
        let rest = before(rest, "on google")
            .or_else(|| before(rest, "on the web"))
            .or_else(|| before(rest, "online"))
            .unwrap_or(rest)
            .trim();
        // "google chrome" is an app.
        if !rest.is_empty() && plain(rest) != "chrome" {
            return Some(Command::Search(rest.to_string()));
        }
    }
    if let Some(rest) = after_any(text, &["close", "quit", "exit", "shut down", "kill"]) {
        let name = no_article(rest);
        if after(text, "close").is_some()
            || after(text, "quit").is_some()
            || after(text, "exit").is_some()
        {
            let name = before(name, "window").unwrap_or(name).trim();
            if !name.is_empty() && app_exists(name) {
                return Some(Command::CloseApp(name.to_string()));
            }
        }
    }
    let opens = after_any(text, &["open", "open up"]);
    let shows = after_any(
        text,
        &[
            "launch",
            "start",
            "start up",
            "fire up",
            "bring up",
            "run",
            "show me",
            "show",
            "go to",
            "take me to",
            "switch to",
            "navigate to",
            "visit",
            "pull up",
            "bring me to",
            "i need",
            "get me",
            "give me",
        ],
    );
    let target = opens.or(shows)?.trim_matches(is_edge);
    let name = no_article(target);
    if name.is_empty() {
        return None;
    }
    if let Some(folder) = folder(target) {
        return Some(Command::OpenFolder(folder));
    }
    if let Some(page) = settings(target)
        && (opens.is_some() || plain(name).contains("settings"))
    {
        return Some(Command::OpenSettings(page));
    }
    if let Some(url) = website(target) {
        return Some(Command::OpenUrl(url));
    }
    if app_exists(name) {
        return Some(Command::OpenApp(name.to_string()));
    }
    if opens.is_some() {
        return document(target);
    }
    None
}

/// Zero to twenty and the tens, as the speech model may write them.
fn quantity(word: &str) -> Option<f64> {
    const WORDS: &[&str] = &[
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
        "twenty",
    ];
    let plain = word.replace(',', "");
    if plain.starts_with(|c: char| c.is_ascii_digit()) || plain.starts_with('.') {
        return plain.parse().ok();
    }
    WORDS
        .iter()
        .position(|w| *w == word)
        .map(|n| n as f64)
        .or_else(|| number(word).map(f64::from))
}

/// Spoken "17 times 23" is often written "17x23". "0x17" is something else.
fn apart(text: &str) -> String {
    let word = |word: &str| {
        let digits = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
        match word.split_once(['x', 'X', '×']) {
            Some((a, b)) if digits(a) && digits(b) && a != "0" => format!("{a} x {b}"),
            _ => word.to_string(),
        }
    };
    text.split(' ').map(word).collect::<Vec<_>>().join(" ")
}

/// A speech model writes "open what's app". "What's app development" stays.
pub fn app_names(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    for heard in ["what's app", "what\u{2019}s app", "whats app", "what sapp"] {
        for before in [
            "open ", "launch ", "start ", "close ", "on ", "in ", "to ", "use ",
        ] {
            let Some(at) = lower.find(&format!("{before}{heard}")) else {
                continue;
            };
            let end = at + before.len() + heard.len();
            let whole = (at == 0 || lower[..at].ends_with(' '))
                && !lower[end..].starts_with(|c: char| c.is_alphanumeric());
            if whole {
                return format!("{}WhatsApp{}", &text[..at + before.len()], &text[end..]);
            }
        }
    }
    text.to_string()
}

/// Sums are worked out here, because a small model gets them wrong.
fn sum(text: &str) -> Option<String> {
    let start = [
        "what is",
        "what's",
        "how much is",
        "calculate",
        "work out",
        "whats",
        "compute",
    ];
    let asked = after_any(text, &start).unwrap_or(text);
    let told = told_sum(asked).map(|sum| {
        let signs = [
            ('*', " times "),
            ('/', " divided by "),
            ('+', " plus "),
            ('-', " minus "),
        ];
        let words = |sum: String, (sign, word): (char, &str)| sum.replace(sign, word);
        signs.into_iter().fold(sum, words)
    });
    let asked = told.as_deref().unwrap_or(asked);
    let mut line = format!(" {} ", apart(&plain(asked)));
    for (from, to) in [
        (" multiplied by ", " * "),
        (" divided by ", " / "),
        (" times ", " * "),
        (" plus ", " + "),
        (" minus ", " - "),
        (" over ", " / "),
        (" x ", " * "),
        (" × ", " * "),
        (" ÷ ", " / "),
        (" percent of ", " % "),
        ("% of ", " % "),
    ] {
        line = line.replace(from, to);
    }
    let shown = line.trim().to_string();
    if let Some(rest) = line.trim().strip_prefix("the square root of ") {
        return root(rest);
    }
    if let Some(rest) = line.trim().strip_prefix("square root of ") {
        return root(rest);
    }
    for mark in ["+", "*", "/"] {
        line = line.replace(mark, &format!(" {mark} "));
    }
    let words: Vec<&str> = line.split_whitespace().collect();
    if words.len() < 3 || words.len() % 2 == 0 || words.len() > 15 {
        return None;
    }
    let mut terms = vec![quantity(words[0])?];
    let mut signs = Vec::new();
    for pair in words[1..].chunks(2) {
        let next = quantity(pair[1])?;
        let last = terms.last_mut()?;
        match pair[0] {
            "*" => *last *= next,
            "/" if next == 0.0 => return Some("Nothing can be divided by zero.".into()),
            "/" => *last /= next,
            "%" => *last = *last / 100.0 * next,
            sign @ ("+" | "-") => {
                signs.push(if sign == "+" { 1.0 } else { -1.0 });
                terms.push(next);
            }
            _ => return None,
        }
    }
    let rest = terms[1..]
        .iter()
        .zip(&signs)
        .map(|(term, sign)| term * sign);
    let result = terms[0] + rest.sum::<f64>();
    let shown = shown
        .replace(" % ", " percent of ")
        .replace(" * ", " times ")
        .replace(" / ", " divided by ")
        .replace(" + ", " plus ")
        .replace(" - ", " minus ");
    Some(format!("{shown} is {}.", tidy_number(result)?))
}

/// The keys for Calculator: "25 x 4 =" is "25*4=". Anything else than a sum
/// gives nothing, so no other key can get there.
pub(crate) fn sum_keys(text: &str) -> Option<String> {
    let mut keys = format!(" {} ", text.trim().to_lowercase());
    for (from, to) in [
        (" multiplied by ", "*"),
        (" divided by ", "/"),
        (" times ", "*"),
        (" plus ", "+"),
        (" minus ", "-"),
        (" equals ", "="),
        ("x", "*"),
        ("×", "*"),
        ("÷", "/"),
        (",", ""),
        (" ", ""),
    ] {
        keys = keys.replace(from, to);
    }
    let known = |c: char| c.is_ascii_digit() || "+-*/.=".contains(c);
    let fine = keys.len() <= 60 && keys.contains(|c: char| c.is_ascii_digit());
    (fine && keys.chars().all(known)).then_some(keys)
}

/// "Twenty one".
fn two_words((tens, ones): (&str, &str)) -> Option<f64> {
    const TENS: [&str; 8] = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    let tens = TENS.iter().position(|word| *word == tens)? as f64 * 10.0 + 20.0;
    let ones = quantity(ones).filter(|n| (1.0..10.0).contains(n) && n.fract() == 0.0)?;
    Some(tens + ones)
}

/// "Multiply 6 by 7" is "6*7", and "subtract 2 from 9" is "9-2".
fn told_sum(text: &str) -> Option<String> {
    let text = plain(text);
    let (verb, rest) = text.split_once(' ')?;
    let (sign, joints): (_, &[&str]) = match verb {
        "add" => ('+', &[" and ", " to ", " with ", " plus "]),
        "multiply" => ('*', &[" by ", " and ", " with ", " times "]),
        "divide" => ('/', &[" by "]),
        "subtract" => ('-', &[" from "]),
        _ => return None,
    };
    let (a, b) = joints.iter().find_map(|joint| rest.split_once(joint))?;
    let digits = |words: &str| {
        let words = words.trim();
        quantity(words)
            .or_else(|| two_words(words.split_once([' ', '-'])?))
            .and_then(tidy_number)
    };
    let (a, b) = (digits(a)?, digits(b)?);
    Some(if sign == '-' {
        format!("{b}-{a}")
    } else {
        format!("{a}{sign}{b}")
    })
}

/// What to type when Calculator is open: "press nine, then minus, four and
/// equals", "multiply 6 by 7 on this calculator".
pub fn calculator_keys(text: &str) -> Option<String> {
    let mut text = plain(clean(text));
    for end in [
        " on this calculator",
        " on the calculator",
        " in this calculator",
        " in the calculator",
        " with this calculator",
        " with the calculator",
        " using the calculator",
        " on calculator",
        " in calculator",
        " here",
    ] {
        if let Some(rest) = text.strip_suffix(end) {
            text.truncate(rest.len());
        }
    }
    if let Some(sum) = told_sum(&text) {
        return Some(sum + "=");
    }
    let rest = after_any(
        &text,
        &["press", "click", "tap", "hit", "push", "enter", "punch in"],
    )?;
    let (mut keys, mut count) = (String::new(), 0);
    let words: Vec<&str> = rest
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';'))
        .map(|word| word.trim_end_matches('.'))
        .filter(|word| !word.is_empty())
        .collect();
    let mut at = 0;
    while let Some(word) = words.get(at) {
        at += 1;
        let key = match *word {
            "and" | "then" | "after" | "that" | "next" | "followed" | "by" | "the" | "key"
            | "button" | "sign" | "finally" => continue,
            "plus" | "+" => "+".into(),
            "minus" | "-" => "-".into(),
            "times" | "multiply" | "multiplied" | "x" | "*" => "*".into(),
            "divide" | "divided" | "/" => "/".into(),
            "point" | "dot" => ".".into(),
            "equals" | "equal" | "=" => "=".into(),
            word => {
                // "Twenty five" is one number.
                let both = words.get(at).and_then(|next| two_words((word, next)));
                at += usize::from(both.is_some());
                let one = || quantity(word).or_else(|| two_words(word.split_once('-')?));
                tidy_number(both.or_else(one)?)?
            }
        };
        keys += &key;
        count += 1;
    }
    // One key is a click on it.
    (count > 1).then(|| sum_keys(&keys)).flatten()
}

/// What a finished sum, such as "2+3*4=", must give.
pub(crate) fn sum_result(keys: &str) -> Option<f64> {
    let line = keys.strip_suffix('=')?.replace('-', " - ");
    let answer = sum(&line)?;
    let (_, result) = answer.strip_suffix('.')?.rsplit_once(" is ")?;
    result.parse().ok()
}

fn root(of: &str) -> Option<String> {
    let value = quantity(of.trim())?;
    let result = tidy_number(value.sqrt())?;
    Some(format!("The square root of {} is {result}.", of.trim()))
}

/// At most four digits after the point.
fn tidy_number(value: f64) -> Option<String> {
    if !value.is_finite() || value.abs() >= 1e15 {
        return None;
    }
    let text = format!("{value:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    Some(if text == "-0" { "0" } else { text }.to_string())
}

/// Where a request may be divided. Longer ones first.
const JOINTS: &[&str] = &[
    ", and then ",
    " and then ",
    ", then ",
    " then ",
    ", and ",
    " and also ",
    " and ",
    ". ",
    ", ",
    "; ",
    "? ",
    "! ",
];

/// The parts, each with the joint before it.
fn split(text: &str) -> Vec<(&str, &str)> {
    let mut parts = Vec::new();
    let (mut start, mut joint) = (0, "");
    let lower = text.to_ascii_lowercase();
    let mut at = 0;
    while at < text.len() {
        let found = JOINTS.iter().find(|j| lower[at..].starts_with(**j));
        match found {
            Some(found) => {
                parts.push((joint, &text[start..at]));
                joint = &text[at..at + found.len()];
                at += found.len();
                start = at;
            }
            None => at += text[at..].chars().next().map_or(1, char::len_utf8),
        }
    }
    parts.push((joint, &text[start..]));
    parts
}

/// What people do with something that is visible in a window.
const ON_SCREEN: &[&str] = &[
    "click", "press", "tap", "hit", "push", "select", "choose", "pick", "tick", "untick", "check",
    "uncheck", "type", "enter", "write", "put", "fill", "scroll", "go to", "follow", "clear",
];
const THINGS: &[&str] = &[
    "button", "link", "checkbox", "tab", "field", "box", "icon", "item",
];

/// "Tick the box and then click Alpha": the steps for the open window, each in
/// the user's words. `None`: it is only one, or it needs more than that window.
pub fn steps_here(text: &str) -> Option<Vec<String>> {
    // What is in quotes may contain any word.
    if text.contains(['"', '\u{201c}', '\u{201d}']) {
        return None;
    }
    let mut steps: Vec<String> = Vec::new();
    for (joint, part) in split(clean(text)) {
        let part = part.trim_matches(is_edge);
        let part = after_any(part, &["then", "and", "also"]).unwrap_or(part);
        if part.is_empty() {
            continue;
        }
        let verb = ON_SCREEN.iter().find(|verb| after(part, verb).is_some());
        let ends = plain(part);
        let is_thing = THINGS
            .iter()
            .any(|thing| ends.ends_with(&format!(" {thing}")));
        match (verb, steps.last_mut()) {
            (Some(&"write"), _) if !is_thing && !is_named_place(&ends) => return None,
            (Some(_), _) => steps.push(part.to_string()),
            // "Press the alpha button and then the beta button".
            (None, Some(last)) if is_thing && after(part, "the").is_some() => {
                let verb = ON_SCREEN.iter().find(|verb| after(last, verb).is_some())?;
                steps.push(format!("{verb} {part}"));
            }
            // "Press 8, then the plus key, then 5, then equals".
            (None, Some(last)) if is_next_key(last, part) => {
                let verb = ON_SCREEN.iter().find(|verb| after(last, verb).is_some())?;
                steps.push(format!("{verb} {part}"));
            }
            // "Type bread and butter" is one step.
            (None, Some(last)) if !has_second_verb(part) && after(last, "type").is_some() => {
                last.push_str(joint);
                last.push_str(part);
            }
            _ => return None,
        }
    }
    (steps.len() > 1).then_some(steps)
}

/// A number, a sign or something that is called a key, after another one.
fn is_next_key(last: &str, part: &str) -> bool {
    const SIGNS: [&str; 10] = [
        "plus", "minus", "times", "equals", "equal", "point", "divide", "multiply", "percent",
        "clear",
    ];
    let name = plain(after(part, "the").unwrap_or(part));
    let is_key = before(&name, "key").is_some_and(|name| !name.trim().is_empty());
    let is_number = !name.is_empty() && name.chars().all(|c| c.is_ascii_digit());
    after_any(last, &["press", "click", "tap", "hit", "push"]).is_some()
        && name.split(' ').count() <= 3
        && (is_key || is_number || SIGNS.contains(&name.as_str()))
}

/// "In the city field", and not a poem that somebody has to make up.
fn is_named_place(text: &str) -> bool {
    [" field", " box", " form"]
        .iter()
        .any(|place| text.contains(place))
}

/// "click on the Save button" is Save.
fn click(text: &str) -> Option<Command> {
    const KEYS: &[&str] = &[
        "win", "windows", "alt", "ctrl", "control", "shift", "cmd", "command", "fn", "super",
        "option", "key", "keys", "delete", "del", "power",
    ];
    let clicks = after_any(text, &["click", "click on", "tap", "tap on"]).or_else(|| {
        // "Go to the jump link".
        let rest = after_any(text, &["go to", "follow"])?;
        before(rest, "link").is_some().then_some(rest)
    });
    // "Select the city field", so that the keyboard is there.
    let field = || {
        let rest = after_any(
            text,
            &["select", "choose", "go to", "click", "click on", "click in"],
        )?;
        let rest = after(rest, "the").unwrap_or(rest).trim_matches(is_edge);
        let name = before(rest, "text field").or_else(|| before(rest, "text box"));
        let name = name
            .or_else(|| before(rest, "field"))
            .or_else(|| before(rest, "box"))?;
        let name = name.trim_matches(is_edge);
        let words = name.split_whitespace().count();
        ((1..=3).contains(&words) && !has_second_verb(name)).then(|| name.to_string())
    };
    if let Some(name) = field() {
        return Some(Command::Click(name));
    }
    let presses = after_any(text, &["press", "press on", "hit", "push"]);
    let rest = clicks.or(presses)?;
    // "Press the 7 key", on the screen. "The enter key" is on the keyboard.
    let rest = after(rest, "the").unwrap_or(rest).trim_matches(is_edge);
    let words = plain(rest);
    if let (None, Some(name)) = (clicks, before(rest, "key")) {
        let name = name.trim_matches(is_edge);
        let words = plain(name);
        if let Ok(keys) = parse_keys(&words) {
            return Some(Command::Press(keys));
        }
        let is_plain = words.chars().all(char::is_alphanumeric) && !KEYS.contains(&words.as_str());
        let is_f = words.starts_with('f') && words[1..].parse::<u8>().is_ok();
        return (is_plain && !words.is_empty() && !is_f).then(|| Command::Click(name.to_string()));
    }
    let is_key = |w: &str| {
        KEYS.contains(&w) || (w.starts_with('f') && w[1..].parse::<u8>().is_ok()) || w.contains('+')
    };
    if clicks.is_none() {
        if let Ok(keys) = parse_keys(&words) {
            return Some(Command::Press(keys));
        }
        if words.split(' ').any(is_key) {
            return None;
        }
    }
    let mut name = after(rest, "the").unwrap_or(rest).trim_matches(is_edge);
    // "The button that is called Beta".
    for (at, _) in name.match_indices(' ') {
        let (before, rest) = name.split_at(at);
        let what = plain(before);
        let what = what.strip_suffix(" that is").unwrap_or(&what);
        let is_thing = ["button", "link", "icon", "tab", "checkbox", "one"].contains(&what);
        let called = after_any(rest.trim(), &["called", "named", "labelled", "labeled"]);
        if let (true, Some(called)) = (is_thing, called) {
            name = called.trim_matches(is_edge);
            break;
        }
    }
    for end in [
        "in this window",
        "in the window",
        "on the screen",
        "on this page",
        "here",
    ] {
        name = before(name, end).map_or(name, |n| n.trim_matches(is_edge));
    }
    for end in ["button", "link", "icon", "tab", "checkbox"] {
        name = before(name, end).map_or(name, |n| n.trim_matches(is_edge));
    }
    let words = name.split_whitespace().count();
    if name.is_empty() || words > 4 || has_second_verb(name) {
        return None;
    }
    match name.parse() {
        Ok(number) if clicks.is_some() => Some(Command::ClickNumber(number)),
        Ok(_) => Some(Command::Click(name.to_string())),
        Err(_) => Some(Command::Click(name.to_string())),
    }
}

/// "Type Hyderabad in the city field".
pub fn wants_typing(text: &str) -> bool {
    after_any(clean(text), &["type", "write", "enter", "fill", "put"]).is_some()
}

/// "Open the File menu" in the window that is open.
fn menu(text: &str) -> Option<String> {
    let rest = after_any(text, &["open", "show", "click", "click on", "go to"])?;
    let rest = after(rest, "the").unwrap_or(rest);
    let name = before(rest, "menu")?.trim_matches(is_edge);
    let words = plain(name);
    let usual = !["", "start", "main", "context", "power"].contains(&words.as_str());
    (usual && words.split(' ').count() <= 2 && !has_second_verb(name)).then(|| name.to_string())
}

const VERBS: &[&str] = &[
    "write", "type", "put", "send", "email", "reply", "add", "fill", "edit", "change", "rename",
    "move", "delete", "remove", "sort", "buy", "order", "book", "join", "attach", "find",
    "compare", "check", "open", "close", "save", "click", "press", "select", "choose", "copy",
    "paste", "go", "scroll", "tell", "show", "create", "make", "search", "run", "start", "stop",
    "submit", "read", "download", "upload", "share", "post", "print", "enter", "play", "pick",
];

/// Is there more than one thing to do? "terms and conditions" is one.
pub(crate) fn has_second_verb(text: &str) -> bool {
    split(text).iter().skip(1).any(|(_, part)| {
        let part = plain(clean(part));
        VERBS.contains(&part.split(' ').next().unwrap_or_default())
    })
}

/// "type Pune in the city field" is about a place on the screen.
fn names_a_box(text: &str) -> bool {
    let text = plain(text);
    [" box", " field", " bar", " column", " cell"]
        .iter()
        .any(|end| text.ends_with(end))
        && [" in ", " into "].iter().any(|word| text.contains(word))
}

/// The exact commands of the PRD, and the phrases above.
fn known(text: &str, app_exists: AppExists) -> Option<Command> {
    let words = clean(text);
    if let Some(command) = click(words) {
        return Some(command);
    }
    if let Some(name) = menu(words) {
        return Some(Command::Click(name));
    }
    if after(words, "type").is_some() && names_a_box(words) {
        return None;
    }
    let exact = commands::parse(clean(text)).ok();
    match exact {
        // The phrases know more about names.
        Some(Command::OpenApp(name)) => phrase(text, app_exists)
            .or_else(|| (!router::has_several_steps(&name)).then_some(Command::OpenApp(name))),
        Some(Command::Search(words)) => phrase(text, app_exists).or(Some(Command::Search(words))),
        Some(command) => Some(command),
        None => phrase(text, app_exists),
    }
}

/// Takes all the text that follows, whatever it says.
fn is_open_ended(command: &Command) -> bool {
    matches!(command, Command::Type(_) | Command::Search(_))
}

/// Several commands in one sentence. `None` unless every part is one.
fn sequence(text: &str, one: &mut dyn FnMut(&str) -> Option<Command>) -> Option<Vec<Command>> {
    let parts = split(text);
    if parts.len() < 2 {
        return None;
    }
    let mut list: Vec<Command> = Vec::new();
    for (joint, part) in parts {
        if part.trim_matches(is_edge).is_empty() {
            continue;
        }
        if let Some(mut command) = one(part) {
            // "open Downloads and create a folder named Test": there.
            if let Command::CreateFolder { place, .. } = &mut command
                && let Some(Command::OpenFolder(open)) = list.last()
                && !plain(part).contains("desktop")
                && *place == Folder::Desktop
            {
                *place = *open;
            }
            list.push(command);
            continue;
        }
        // "type milk and bread": the rest belongs to the text.
        match list.last_mut() {
            Some(Command::Type(words) | Command::Search(words)) => {
                words.push_str(joint);
                words.push_str(part);
            }
            _ => return None,
        }
    }
    (list.len() > 1).then_some(list)
}

/// "I want to write something, open Notepad": first a reason, then an order.
fn after_reason(text: &str, app_exists: AppExists) -> Option<Command> {
    let text = without_name(text).unwrap_or(text);
    let parts = split(text);
    let (last, reasons) = parts.split_last()?;
    let is_reason = |text: &str| {
        let starts = [
            "i want",
            "i need",
            "i have to",
            "i'd like",
            "i would like",
            "i feel",
            "what",
            "i am",
            "i'm",
            "let me",
            "it's",
            "it is",
            "my",
            "this",
            "that",
            "there is",
            "i can't",
            "i cannot",
        ];
        after_any(text, &starts).is_some()
    };
    let all = reasons.iter().all(|(_, part)| is_reason(part));
    if reasons.is_empty() || !all || last.0.contains("and") {
        return None;
    }
    known(last.1, app_exists).filter(|command| match command {
        Command::OpenApp(name) => app_exists(name),
        Command::OpenFolder(_)
        | Command::OpenSettings(_)
        | Command::OpenUrl(_)
        | Command::Volume(_)
        | Command::Window(_) => true,
        _ => false,
    })
}

/// For commands that are about a thing with a name.
fn verb_of(command: &Command) -> Option<&'static str> {
    match command {
        Command::OpenApp(_)
        | Command::OpenFolder(_)
        | Command::OpenSettings(_)
        | Command::OpenUrl(_) => Some("open"),
        Command::CloseApp(_) => Some("close"),
        _ => None,
    }
}

/// The commands the fixed rules are sure about.
pub fn sure(text: &str, app_exists: AppExists) -> Option<Vec<Command>> {
    if let Some(command) = after_reason(text, app_exists) {
        return Some(vec![command]);
    }
    let text = clean(text);
    let whole = known(text, app_exists);
    // "type a, then b" is one command.
    if whole
        .as_ref()
        .is_some_and(|c| matches!(c, Command::Type(_)))
    {
        return whole.map(|command| vec![command]);
    }
    let one = |part: &str| {
        let command = match known(part, app_exists)? {
            Command::OpenApp(name) if !app_exists(&name) => {
                // An unknown name in the middle is not a sure thing.
                Command::OpenUrl(site(&name)?.1.to_string())
            }
            other => other,
        };
        Some(command)
    };
    // "Open Notepad and Chrome": the verb is for both.
    let mut verb = None;
    let list = sequence(text, &mut |part| {
        let found = one(part).or_else(|| {
            let verb = verb.filter(|_| part.split_whitespace().count() <= 4)?;
            one(&format!("{verb} {part}")).filter(|c| verb_of(c) == Some(verb))
        });
        verb = found.as_ref().and_then(verb_of);
        found
    });
    if let Some(list) = list {
        // "search cats and dogs" has one command.
        let useful = whole
            .as_ref()
            .is_none_or(|w| !is_open_ended(w) || list.len() > 1);
        if useful {
            return Some(list);
        }
    }
    whole
        .filter(|command| match command {
            Command::OpenApp(name) => !router::has_several_steps(name) || app_exists(name),
            // "Save and close" can be the name of a button.
            Command::Click(name) => {
                let name = name.to_lowercase();
                ![", ", " then ", "; "]
                    .iter()
                    .any(|joint| name.contains(joint))
            }
            _ => true,
        })
        .map(|command| vec![command])
}

/// Words that must be in the request before a label with an effect counts.
fn is_backed(label: &str, text: &str) -> bool {
    let text = format!(" {} ", plain(text));
    let any = |words: &[&str]| words.iter().any(|w| text.contains(&format!(" {w}")));
    match label {
        "close_window" => any(&["close", "shut", "exit", "quit", "get rid", "end this"]),
        "save" => any(&["save", "store", "keep"]),
        "paste" => any(&["paste", "insert", "put"]) && any(&["paste", "clipboard", "copied"]),
        "undo" => any(&[
            "undo",
            "revert",
            "take back",
            "take that back",
            "bring back",
            "go back a",
            "reverse",
        ]),
        "select_all" => any(&["select", "mark", "highlight"]) && any(&["all", "every", "whole"]),
        "copy" => any(&["copy", "clipboard"]),
        "mute" => any(&[
            "mute", "silen", "sound", "quiet", "audio", "volume", "noise", "shut up", "hush",
        ]),
        "volume_up" | "volume_down" => any(&[
            "volume",
            "sound",
            "loud",
            "quiet",
            "audio",
            "hear",
            "noise",
            "soft",
            "turn up",
            "turn down",
            "music up",
            "music down",
            "song up",
            "song down",
        ]),
        "scroll_up" | "scroll_down" => any(&[
            "scroll", "page", "up", "down", "further", "top", "bottom", "lower", "higher",
        ]),
        "minimize" => {
            any(&[
                "minimi", "hide", "shrink", "out of", "away", "small", "down",
            ]) && any(&["window", "this", "it", "app", "everything"])
        }
        "maximize" => any(&["maximi", "full", "big", "large", "whole screen"]),
        "create_folder" => any(&["folder", "directory"]),
        "run_project" => {
            any(&["run", "start", "launch", "execute", "fire", "boot", "try"])
                && any(PROJECT_WORDS)
                && !any(&["test", "command", "install"])
        }
        _ => true,
    }
}

/// Verbs that are about writing, sending or changing something.
fn is_work(text: &str) -> bool {
    let first = plain(text);
    let first = first.split(' ').next().unwrap_or_default();
    [
        "write",
        "type",
        "put",
        "send",
        "email",
        "message",
        "reply",
        "text",
        "call",
        "add",
        "fill",
        "edit",
        "change",
        "rename",
        "move",
        "delete",
        "remove",
        "sort",
        "organize",
        "organise",
        "buy",
        "order",
        "book",
        "join",
        "attach",
        "forward",
        "compose",
        "draft",
        "translate",
        "summarize",
        "summarise",
        "find",
        "compare",
        "check",
    ]
    .contains(&first)
}

/// Turn a label into a command, if the request really says that.
fn labelled(sorted: &Sorted, text: &str, app_exists: AppExists) -> Option<Command> {
    let label = sorted.label.as_str();
    if !is_backed(label, text) || text.split_whitespace().count() > 14 {
        return None;
    }
    let detail = no_article(sorted.detail.trim());
    let said = || !detail.is_empty() && router::mentions(text, detail);
    let command = match label {
        "open_app" => {
            // "vscode" for "vs code" is fine. A different app is not.
            let squeeze = |t: &str| t.to_lowercase().replace([' ', '-', '.'], "");
            let same = said() || squeeze(text).contains(&squeeze(detail));
            if detail.is_empty() || !same || is_work(text) || !app_exists(detail) {
                return None;
            }
            Command::OpenApp(detail.to_string())
        }
        "open_folder" => {
            let place = folder(detail)?;
            let named = plain(text);
            let word = format!("{place:?}").to_lowercase();
            if is_work(text) || !named.contains(word.trim_end_matches('s')) {
                return None;
            }
            Command::OpenFolder(place)
        }
        "open_settings" => Command::OpenSettings(settings(detail)?),
        "open_website" => {
            let url = website(detail).or_else(|| website(&format!("{detail}.com")))?;
            let host = url::Url::parse(&url).ok()?.host_str()?.to_string();
            let name = host
                .trim_start_matches("www.")
                .split('.')
                .next()?
                .to_string();
            let words = plain(text);
            let goes = [
                "go to", "open", "visit", "site", "take me", "bring", "show", "page",
            ]
            .iter()
            .any(|word| words.contains(word));
            if is_work(text) || !goes || !router::mentions(text, &name) {
                return None;
            }
            // Only the front page: a longer address was not said.
            Command::OpenUrl(format!("https://{host}/"))
        }
        "web_search" => Command::Search(if said() {
            detail.to_string()
        } else {
            clean(text).to_string()
        }),
        "volume_up" => Command::Volume(Volume::Up),
        "volume_down" => Command::Volume(Volume::Down),
        "mute" => Command::Volume(Volume::Mute),
        "scroll_up" => Command::Scroll(Direction::Up),
        "scroll_down" => Command::Scroll(Direction::Down),
        "minimize" => Command::Window(WindowChange::Minimize),
        "maximize" => Command::Window(WindowChange::Maximize),
        "close_window" => Command::Window(WindowChange::Close),
        "save" => Command::Press(parse_keys("ctrl+s").ok()?),
        "copy" => Command::Press(parse_keys("ctrl+c").ok()?),
        "paste" => Command::Press(parse_keys("ctrl+v").ok()?),
        "undo" => Command::Press(parse_keys("ctrl+z").ok()?),
        "select_all" => Command::Press(parse_keys("ctrl+a").ok()?),
        "create_folder" => create_folder(&format!("create folder {detail}"))
            .filter(|_| router::mentions(text, split_place(detail).0))?,
        "run_project" => Command::RunProject,
        _ => return None,
    };
    Some(command)
}

/// Is it about something in the window? "tick the box", "the second one".
fn points_at_screen(text: &str) -> bool {
    let text = format!(" {} ", plain(text));
    let first = text
        .trim_start()
        .split(' ')
        .next()
        .unwrap_or_default()
        .to_string();
    let verbs = [
        "select", "choose", "pick", "tick", "untick", "click", "press", "hit", "tap", "toggle",
    ];
    if verbs.contains(&first.as_str()) {
        return true;
    }
    [
        " click ",
        " press ",
        " tick ",
        " untick ",
        " check the ",
        " select the ",
        " choose ",
        " button",
        " box",
        " field",
        " checkbox",
        " link",
        " menu",
        " icon",
        " tab ",
    ]
    .iter()
    .any(|w| text.contains(w))
}

fn is_question(text: &str) -> bool {
    let text = plain(text);
    let first = text.split(' ').next().unwrap_or_default();
    [
        "what", "what's", "why", "how", "who", "who's", "when", "where", "which", "is", "are",
        "does", "do", "did", "can", "should", "explain", "tell", "describe", "define", "whats",
    ]
    .contains(&first)
}

/// Can this only be answered by looking? "What does this error mean",
/// "summarize this page", "what is on my screen". `None`: not certainly.
pub fn about_screen(text: &str) -> Option<Scope> {
    // With its own text after a colon or in quotes, it is about that.
    let own = text
        .split_once(':')
        .is_some_and(|(_, rest)| rest.starts_with(char::is_whitespace) && !rest.trim().is_empty());
    if own || text.contains(['"', '\u{201c}']) || has_second_verb(text) {
        return None;
    }
    let text = plain(clean(text));
    if text.split(' ').count() > 24 {
        return None;
    }
    let says = |words: &[&str]| {
        let text = format!(" {text} ");
        words.iter().any(|word| text.contains(&format!(" {word} ")))
    };
    // "How do I take a picture of the screen" needs no look.
    let wants_help = after_any(&text, &["how do i", "how can i", "how to", "how do you"]).is_some();
    let looks = after_any(
        &text,
        &[
            "read",
            "look at",
            "look",
            "see",
            "describe",
            "summarize",
            "summarise",
            "summary of",
            "sum up",
            "translate",
            "analyze",
            "analyse",
            "count",
            "tell me about",
        ],
    )
    .is_some();
    let asks = is_question(&text) || looks || after_any(&text, &["will", "was", "were"]).is_some();
    if !asks {
        return None;
    }
    let whole = [
        "on my screen",
        "on the screen",
        "on this screen",
        "on screen",
        "on my display",
        "what do you see",
        "what can you see",
        "what are you seeing",
        "what am i looking at",
        "which windows are open",
        "what windows are open",
        "which apps are open",
        "what apps are open",
    ];
    let screen = ["my screen", "the screen", "this screen"];
    if !wants_help && (says(&whole) || (looks && says(&screen))) {
        return Some(Scope::Screen);
    }
    let things = [
        "page",
        "web page",
        "webpage",
        "website",
        "site",
        "window",
        "article",
        "document",
        "pdf",
        "text",
        "paragraph",
        "post",
        "tweet",
        "comment",
        "mail",
        "email",
        "message",
        "chat",
        "conversation",
        "letter",
        "error",
        "error message",
        "warning",
        "popup",
        "pop up",
        "dialog",
        "notification",
        "picture",
        "image",
        "photo",
        "chart",
        "graph",
        "diagram",
        "table",
        "spreadsheet",
        "sheet",
        "slide",
        "form",
        "code",
        "function",
        "problem",
        "question",
        "video",
        "recipe",
        "contract",
        "invoice",
        "bill",
        "map",
    ];
    let broken = ["error", "error message", "warning", "problem", "code"];
    let named = |things: &[&str]| {
        things.iter().any(|thing| {
            let thing = format!("this {thing}");
            says(&[&thing]) || says(&[&format!("{thing}'s")])
        })
    };
    if named(if wants_help { &broken } else { &things }) {
        return Some(Scope::Window);
    }
    // Without a name: only the short ones that mean what is in front.
    let short = [
        "what is this",
        "what's this",
        "what does this say",
        "what does this mean",
        "what does it say",
        "what does it mean",
        "what does the error say",
        "what does the error mean",
        "what is the error",
        "what's the error",
        "what is wrong here",
        "what's wrong here",
        "what is this about",
        "what's this about",
        "what is written here",
        "what's written here",
        "read this",
        "read it",
        "read this out",
        "read it out",
        "read this out loud",
        "read this aloud",
        "read this to me",
        "read it to me",
        "read the page",
        "read the error",
        "read the message",
        "explain this",
        "explain this to me",
        "explain the error",
        "summarize this",
        "summarise this",
        "summarize it",
        "summarize the page",
        "summarise the page",
        "describe this",
        "translate this",
    ];
    let start = |short: &&str| {
        after(&text, short).is_some_and(|rest| {
            let rest = rest.trim();
            rest.is_empty()
                || ["for me", "please", "to me", "here"].contains(&rest)
                || (short.starts_with("translate") && rest.split(' ').count() <= 3)
        })
    };
    (!wants_help && short.iter().any(start)).then_some(Scope::Window)
}

/// Things that change, so an answer from memory would be wrong.
fn is_about_now(text: &str) -> bool {
    let text = format!(" {} ", plain(text));
    [
        "weather",
        "news",
        "price",
        "cost",
        "score",
        "today",
        "tonight",
        "tomorrow",
        "yesterday",
        "latest",
        "current",
        "now",
        "who won",
        "stock",
        "near me",
        "buy",
        "cheap",
        "offer",
        "traffic",
        "exchange rate",
        "this week",
        "this year",
        "recent",
        "release",
        "live",
        "schedule",
        "how much is",
        "bitcoin",
        "forecast",
        "rain",
        "match",
    ]
    .iter()
    .any(|word| text.contains(&format!(" {word}")))
}

/// "turn this photo into black and white in paint": something that is open,
/// and the app to do it in. That is work, not a question.
fn works_in_an_app(text: &str, app_exists: AppExists) -> bool {
    let text = plain(text);
    !is_question(&text)
        && text.split(' ').any(|w| w == "this")
        && text
            .rsplit_once(" in ")
            .is_some_and(|(_, app)| app_exists(app))
}

/// "Calculator: work out 25 x 4" and "use the calculator to work out 25 x 4".
fn begins_with_an_app(text: &str, app_exists: AppExists) -> bool {
    let use_it = after(text, "use").and_then(|rest| {
        let end = rest.to_ascii_lowercase().find(" to ")?;
        Some(&rest[..end])
    });
    let before = text.split_once(": ").map(|(app, _)| app);
    before
        .or(use_it)
        .is_some_and(|app| app_exists(no_article(app.trim())))
}

/// Sort a request. `ask` is the local AI. It gives `None` if it cannot help.
pub fn plan(
    text: &str,
    app_exists: AppExists,
    ask: &mut dyn FnMut(&str) -> Option<Sorted>,
) -> Plan {
    if let Some(list) = sure(text, app_exists) {
        return Plan::Commands { list, sure: true };
    }
    let text = clean(text);
    if let Some(scope) = about_screen(text) {
        return Plan::Look(scope);
    }
    let Some(whole) = ask(text) else {
        // Without the local AI: a careful guess from the words.
        return if points_at_screen(text) && !has_second_verb(text) {
            Plan::OnScreen
        } else if is_question(text) {
            Plan::Explain
        } else if has_second_verb(text) {
            Plan::Task
        } else {
            Plan::OnScreen
        };
    };

    // Several commands, and the local AI understands each part.
    let is_talk = matches!(
        whole.label.as_str(),
        "explain" | "fact" | "chat" | "web_search"
    );
    let mut sure = true;
    if !is_talk && !is_question(text) {
        let list = sequence(text, &mut |part| {
            known(part, app_exists)
                .filter(|c| !matches!(c, Command::OpenApp(name) if !app_exists(name)))
                .or_else(|| {
                    sure = false;
                    ask(clean(part)).and_then(|sorted| {
                        let ok = sorted.label != "web_search";
                        ok.then(|| labelled(&sorted, part, app_exists)).flatten()
                    })
                })
        });
        if let Some(list) = list {
            return Plan::Commands { list, sure };
        }
    }

    let several = has_second_verb(text);
    let look_back = is_question(text) && whole.label == "web_search" && !is_about_now(text);
    if !several
        && !look_back
        && let Some(command) = labelled(&whole, text, app_exists)
        && !(is_question(text) && !matches!(command, Command::Search(_)))
    {
        return Plan::Commands {
            list: vec![command],
            sure: false,
        };
    }
    let words = text.split_whitespace().count();
    let small = (is_question(text) && words <= 8 && router::mentions(text, "your"))
        || (words <= 14 && after_any(text, &["how do you say", "translate"]).is_some())
        || (is_question(text) && words <= 8 && router::mentions(text, "stand for"));
    match whole.label.as_str() {
        "chat" => Plan::Chat,
        _ if small => Plan::Chat,
        "explain" | "fact" if begins_with_an_app(text, app_exists) => Plan::Task,
        "explain" if works_in_an_app(text, app_exists) => Plan::Task,
        "fact" | "web_search" if words <= 16 && !several => Plan::Chat,
        "fact" | "explain" => Plan::Explain,
        "on_screen" if !several => Plan::OnScreen,
        _ if points_at_screen(text) && !several => Plan::OnScreen,
        _ if is_question(text) => Plan::Explain,
        _ => Plan::Task,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_stop_words() {
        for (text, wanted) in [
            ("Three.", Some(3)),
            ("number 12", Some(12)),
            ("Click two", Some(2)),
            ("open three", None),
        ] {
            assert_eq!(chosen_number(text), wanted, "{text}");
        }
        assert!(is_stop("Never mind.") && !is_stop("stop the music"));
        assert_eq!(yes_or_no("Yes, continue."), None);
        assert_eq!(yes_or_no("Go on!"), Some(true));
        assert_eq!(yes_or_no("No."), Some(false));
    }

    #[test]
    fn the_cloud_is_only_used_when_the_user_says_so() {
        for (text, rest) in [
            (
                "ask the cloud AI why the sky is blue",
                "why the sky is blue",
            ),
            ("Use the cloud to plan my week", "plan my week"),
            ("use cloud AI: explain gravity", "explain gravity"),
            ("explain gravity with the cloud AI", "explain gravity"),
        ] {
            assert_eq!(for_cloud(text), Some((None, rest)), "{text}");
        }
        for (text, id, rest) in [
            (
                "Ask Gemini why the sky is blue",
                Id::Gemini,
                "why the sky is blue",
            ),
            (
                "ask Google Gemini, why is it blue",
                Id::Gemini,
                "why is it blue",
            ),
            (
                "use Claude to explain gravity",
                Id::Anthropic,
                "explain gravity",
            ),
            ("ask holo to click Save", Id::Holo, "click Save"),
        ] {
            assert_eq!(for_cloud(text), Some((Some(id), rest)), "{text}");
        }
        for text in [
            "what is the cloud",
            "open the cloud storage folder",
            "ask Ravi about the cloud",
            "use the cloud",
            "ask Claude",
            "send a message to Claude",
            "let Claude know that I am late",
            "open Gemini",
        ] {
            assert_eq!(for_cloud(text), None, "{text}");
        }
    }

    #[test]
    fn some_questions_can_only_be_answered_by_looking() {
        for text in [
            "what's on my screen",
            "What is on the screen right now?",
            "read my screen",
            "describe the screen for me",
            "what do you see",
            "what am I looking at?",
            "tell me what is on my screen",
            "is there an error on my screen",
            "which apps are open",
        ] {
            assert_eq!(about_screen(text), Some(Scope::Screen), "{text}");
        }
        for text in [
            "summarize this page",
            "please summarise this article",
            "what does this error mean",
            "what does this error message say?",
            "how do I fix this error",
            "why does this code not work",
            "who wrote this email",
            "is this website safe",
            "explain this chart to me",
            "translate this page to Hindi",
            "translate this into Telugu",
            "what is this?",
            "what does this say",
            "read this out loud",
            "read this to me please",
            "what is this video about",
        ] {
            assert_eq!(about_screen(text), Some(Scope::Window), "{text}");
        }
        for text in [
            "why is my screen so dark",
            "how do I take a picture of the screen",
            "what is a screen reader",
            "click the red button on the screen",
            "translate this to Hindi: good morning",
            "what does \"serendipity\" mean",
            "explain gravity",
            "summarize the French revolution",
            "what is this year's budget",
            "summarize this page and save it to a file",
            "close this window",
            "maximize this window",
            "send this message",
            "play this video",
            "read a book to me",
            "who won the match",
            "how do I print this page",
        ] {
            assert_eq!(about_screen(text), None, "{text}");
        }
    }

    #[test]
    fn words_of_other_people_do_not_count() {
        for (text, wanted) in [
            (
                "Open Notepad. The document says that the outcome is good",
                "Open Notepad.",
            ),
            ("Turn the volume up. I think we", "Turn the volume up."),
            ("Open Notepad. Type hello", "Open Notepad. Type hello"),
            (
                "Open Notepad. Then write a poem",
                "Open Notepad. Then write a poem",
            ),
            (
                "Type I am late. The train had a problem",
                "Type I am late. The train had a problem",
            ),
            (
                "How do I learn chess? I know the rules",
                "How do I learn chess? I know the rules",
            ),
            ("Open Notepad", "Open Notepad"),
        ] {
            assert_eq!(without_others(text, &exists), wanted, "{text}");
        }
    }

    #[test]
    fn a_misheard_name_needs_a_clear_request() {
        for (text, rest) in [
            ("Hukum, open Notepad", "open Notepad"),
            ("Look whom, open Notepad", "open Notepad"),
            ("Look who him. Open Notepad", "Open Notepad"),
            ("Click on Open Notepad", "Open Notepad"),
            ("Look up. What time is it", "What time is it"),
            ("Look come set the volume to 30%", "set the volume to 30%"),
            ("Huku, can you open Excel", "can you open Excel"),
            (
                "Click on which planet is the biggest",
                "which planet is the biggest",
            ),
            ("Pukem, open the calculator", "open the calculator"),
            ("Kookum open the calculator", "open the calculator"),
            ("Thukum, open the calculator", "open the calculator"),
            ("Huku's open Notepad", "open Notepad"),
            ("How come open Notepad", "open Notepad"),
            ("Who can open the calculator", "open the calculator"),
            (
                "How can we use it? Hukum, which planet is the biggest",
                "which planet is the biggest",
            ),
        ] {
            assert_eq!(after_heard_name(text), Some(rest), "{text}");
        }
        for text in [
            "Huku can come to the meeting tomorrow afternoon",
            "Look, um, I think we should talk about the budget",
            "Took him to the airport",
            "Book him a ticket for the next train please",
            "Look",
            "Open the window",
            "Who can come to the meeting tomorrow",
            "How come you are late",
            "Token ring networks are old",
            "Could you pass me the salt",
            "They said hukum is an order in Hindi",
        ] {
            assert_eq!(after_heard_name(text), None, "{text}");
        }
    }

    #[test]
    fn a_likely_name_needs_a_command_but_no_name_in_the_text() {
        for (text, rest) in [
            ("Open the calculator.", "Open the calculator."),
            ("Put now open the calculator", "open the calculator"),
            ("Open, open Notepad", "open Notepad"),
            (
                "Open the search for the weather in Delhi",
                "search for the weather in Delhi",
            ),
            (
                "Search for open source games",
                "Search for open source games",
            ),
            ("What time is it?", "What time is it?"),
            ("Hukum, why is the sky blue", "why is the sky blue"),
        ] {
            assert_eq!(after_name(text, Sounded::Likely), Some(rest), "{text}");
        }
        for text in [
            "What are you doing here",
            "Who can come to the meeting tomorrow",
            "I told him to open the door",
            "Stop it, please",
        ] {
            assert_eq!(after_name(text, Sounded::Likely), None, "{text}");
        }
        assert_eq!(after_name("Open the calculator", Sounded::Perhaps), None);
    }

    /// "How come you" sounds a lot like the name.
    #[test]
    fn talk_is_not_a_request() {
        for text in [
            "Hukum you did not call him",
            "Hukum to the meeting tomorrow",
            "Hukum, and then we left",
            "Hukum a ticket for the next train",
            "Hukum come to the meeting",
        ] {
            for sounded in [Sounded::Perhaps, Sounded::Likely] {
                assert_eq!(after_name(text, sounded), None, "{text}");
            }
            assert_eq!(after_confirmed_name(text), None, "{text}");
        }
        for (text, rest) in [
            ("Hukum, open YouTube", "open YouTube"),
            ("Hukum, today's weather", "today's weather"),
            ("Hukum", ""),
        ] {
            assert_eq!(after_name(text, Sounded::Perhaps), Some(rest), "{text}");
            assert_eq!(after_confirmed_name(text), Some(rest), "{text}");
        }
        // The sound alone was clear enough.
        let clear = after_name("Hukum, the lights", Sounded::Surely);
        assert_eq!(clear, Some("the lights"));
    }

    #[test]
    fn a_sure_name_is_found_behind_other_talk() {
        for (text, rest) in [
            ("Hukum, open Notepad", "open Notepad"),
            (
                "the children like the school. Hukum, open Notepad",
                "open Notepad",
            ),
            ("Oh, hookum what time is it?", "what time is it"),
            ("and then look whom, open Notepad", "open Notepad"),
            ("Welcome, open Notepad", "open Notepad"),
            ("Open Notepad", "Open Notepad"),
            ("Hukum", ""),
        ] {
            assert_eq!(after_sure_name(text), Some(rest), "{text}");
        }
        for text in [
            "In other news, the government presented the budget",
            "Thank you",
        ] {
            assert_eq!(after_sure_name(text), None, "{text}");
        }
    }

    fn exists(name: &str) -> bool {
        [
            "notepad",
            "calculator",
            "vs code",
            "visual studio code",
            "chrome",
            "google chrome",
            "spotify",
            "paint",
            "whatsapp",
            "word",
            "excel",
            "snipping tool",
            "calculator app",
        ]
        .contains(&plain(name).as_str())
    }

    fn commands(text: &str) -> Vec<Command> {
        sure(text, &exists).unwrap_or_default()
    }

    fn app(name: &str) -> Command {
        Command::OpenApp(name.into())
    }

    #[test]
    fn the_name_is_found_and_removed() {
        for text in [
            "Hukum, open Notepad.",
            "hey Hukum open Notepad",
            "Hookum. open Notepad",
            "Okay, Hukum: open Notepad!",
            "Hook 'em, open Notepad",
        ] {
            assert_eq!(without_name(text), Some("open Notepad"), "{text}");
        }
        assert_eq!(without_name("Hukum."), Some(""));
        for text in [
            "open Notepad",
            "",
            "Hukumat is a word",
            "hook the lamp",
            "him",
        ] {
            assert_eq!(without_name(text), None, "{text}");
        }
    }

    #[test]
    fn politeness_is_removed_but_typed_text_is_not_touched() {
        assert_eq!(
            clean("Hukum, could you please open Notepad for me, please?"),
            "open Notepad"
        );
        assert_eq!(clean("type thank you."), "type thank you.");
        assert_eq!(clean("please"), "please");
        assert_eq!(
            commands("type Hello, and then bye"),
            [Command::Type("Hello, and then bye".into())]
        );
    }

    #[test]
    fn everyday_phrases() {
        let press = |keys| Command::Press(parse_keys(keys).unwrap());
        let cases = [
            ("Launch the calculator for me.", app("calculator")),
            ("Bring up Chrome", app("Chrome")),
            (
                "open my downloads folder",
                Command::OpenFolder(Folder::Downloads),
            ),
            (
                "take me to the documents folder",
                Command::OpenFolder(Folder::Documents),
            ),
            ("open my pictures", Command::OpenFolder(Folder::Pictures)),
            ("show my music folder", Command::OpenFolder(Folder::Music)),
            (
                "open Bluetooth",
                Command::OpenSettings(SettingsPage::BLUETOOTH),
            ),
            (
                "open the Wi-Fi settings",
                Command::OpenSettings(SettingsPage::WIFI),
            ),
            (
                "go to github.com",
                Command::OpenUrl("https://github.com".into()),
            ),
            (
                "open wikipedia dot org",
                Command::OpenUrl("https://wikipedia.org".into()),
            ),
            ("turn the volume up", Command::Volume(Volume::Up)),
            ("turn it down a bit", Command::Volume(Volume::Down)),
            ("make it louder", Command::Volume(Volume::Up)),
            (
                "set the volume to 30 percent",
                Command::Volume(Volume::To(30)),
            ),
            ("set the volume to thirty", Command::Volume(Volume::To(30))),
            ("volume 45%", Command::Volume(Volume::To(45))),
            ("mute", Command::Volume(Volume::Mute)),
            ("turn the sound off", Command::Volume(Volume::Mute)),
            ("unmute", Command::Volume(Volume::Unmute)),
            ("scroll down a little", Command::Scroll(Direction::Down)),
            (
                "scroll down to the end of the page",
                Command::ScrollToEnd(Direction::Down),
            ),
            (
                "scroll to the bottom",
                Command::ScrollToEnd(Direction::Down),
            ),
            (
                "go back to the top of this page",
                Command::ScrollToEnd(Direction::Up),
            ),
            (
                "put the words see you on Friday into this document",
                Command::Type("see you on Friday".into()),
            ),
            ("go up the page", Command::Scroll(Direction::Up)),
            (
                "minimize this window",
                Command::Window(WindowChange::Minimize),
            ),
            ("close it", Command::Window(WindowChange::Close)),
            ("close Notepad", Command::CloseApp("Notepad".into())),
            ("save this file", press("ctrl+s")),
            ("undo that", press("ctrl+z")),
            ("select everything", press("ctrl+a")),
            ("open a new tab", press("ctrl+t")),
            (
                "search for cheap flights to Goa",
                Command::Search("cheap flights to Goa".into()),
            ),
            (
                "google the score of the India match",
                Command::Search("the score of the India match".into()),
            ),
            ("what time is it?", Command::Time),
            ("What's the time?", Command::Time),
            ("what's today's date", Command::Date),
            ("how much battery is left", Command::Battery),
            ("run my project", Command::RunProject),
            ("start the python project", Command::RunProject),
            ("run the code", Command::RunProject),
            (
                "open report.pdf",
                Command::OpenFile {
                    name: "report.pdf".into(),
                    place: None,
                },
            ),
            (
                "open the file budget in downloads",
                Command::OpenFile {
                    name: "budget".into(),
                    place: Some(Folder::Downloads),
                },
            ),
        ];
        for (text, want) in cases {
            assert_eq!(commands(text), [want], "{text}");
        }
    }

    #[test]
    fn a_reason_before_the_order_is_skipped() {
        for (text, want) in [
            ("I want to write something, open Notepad", app("Notepad")),
            (
                "i need to connect my headphones, open bluetooth",
                Command::OpenSettings(SettingsPage::BLUETOOTH),
            ),
            (
                "What networks are there? Open wifi settings.",
                Command::OpenSettings(SettingsPage::WIFI),
            ),
        ] {
            assert_eq!(commands(text), [want], "{text}");
        }
        assert_eq!(commands("write a letter, open notepad"), []);
    }

    #[test]
    fn what_is_said_to_an_open_calculator() {
        for (text, keys) in [
            ("multiply 6 by 7 on this calculator", "6*7="),
            ("Subtract four from twenty five.", "25-4="),
            ("add 12 and 30 here", "12+30="),
            ("divide ninety-nine by 2", "99/2="),
            ("press nine and after that minus, four and equals", "9-4="),
            ("press 8, then the plus key, then 5, then equals", "8+5="),
            ("hit 2.5 times twenty one", "2.5*21"),
            ("press 1 2 3 divided by 4 and then equals.", "123/4="),
        ] {
            assert_eq!(calculator_keys(text).as_deref(), Some(keys), "{text}");
        }
        for text in [
            "press the 7 key",
            "press the clear button",
            "press plus and equals",
            "press 5 and then close the window",
            "add milk and bread",
            "add 5 to my shopping list",
            "what is 6 times 7",
            "press enter",
        ] {
            assert_eq!(calculator_keys(text), None, "{text}");
        }
        assert_eq!(sum("multiply 6 by 7"), sum("6 times 7"));
        assert!(sum("subtract 2 from 9").unwrap().contains(" is 7."));
    }

    #[test]
    fn pages_of_windows_settings_have_many_names() {
        let label = |text: &str| match commands(text).as_slice() {
            [Command::OpenSettings(page)] => Some(page.label()),
            _ => None,
        };
        for (text, page) in [
            ("show me the mouse settings", "Mouse"),
            ("open sound settings", "Sound"),
            ("take me to the date and time settings", "Date & time"),
            ("go to the default apps settings", "Default apps"),
            ("open the wallpaper settings", "Background"),
            ("open the battery settings page", "Power"),
        ] {
            assert_eq!(label(text), Some(page), "{text}");
        }
        for text in [
            "open the camera",
            "open clock",
            "show me the time",
            "open storage",
        ] {
            assert_eq!(label(text), None, "{text}");
        }
        let page = |text: &str| settings_page(text).map(SettingsPage::label);
        assert_eq!(
            page("take me to the Windows Update page"),
            Some("Windows Update")
        );
        assert_eq!(page("go to the storage page"), Some("Storage"));
        assert_eq!(page("go to the jobs page"), None);
        assert_eq!(page("go to storage"), None);
    }

    #[test]
    fn steps_for_the_open_window_are_told_apart() {
        for (text, steps) in [
            (
                "press the alpha button and then the beta button",
                vec!["press the alpha button", "press the beta button"],
            ),
            (
                "tick the checkbox and then click alpha",
                vec!["tick the checkbox", "click alpha"],
            ),
            (
                "write Delhi in the city field and then press alpha",
                vec!["write Delhi in the city field", "press alpha"],
            ),
            (
                "select the city field and type bread and butter",
                vec!["select the city field", "type bread and butter"],
            ),
            (
                "go to the jump link and scroll back up",
                vec!["go to the jump link", "scroll back up"],
            ),
        ] {
            assert_eq!(steps_here(text).unwrap(), steps, "{text}");
        }
        for text in [
            "click alpha",
            "open notepad and type hello",
            "select the box and write a poem about rain",
            "click save and close the window",
            "type \"a and then press b\" and press enter",
            "play music and then the radio button",
        ] {
            assert_eq!(steps_here(text), None, "{text}");
        }
    }

    #[test]
    fn clicks_are_understood_and_keys_stay_keys() {
        for (text, name) in [
            ("click on the Save button", "Save"),
            ("press the Alpha button for me", "Alpha"),
            ("press next", "next"),
            ("click the button that is called beta", "beta"),
            ("click the link named Jump link", "Jump"),
            ("press the save button in this window", "save"),
            ("click Save and close", "Save and close"),
            ("click Save As", "Save As"),
            ("select the city field", "city"),
            ("click in the first name box", "first name"),
        ] {
            assert_eq!(commands(text), [Command::Click(name.into())], "{text}");
        }
        let click = |name: &str| vec![Command::Click(name.into())];
        assert_eq!(commands("press the 7 key"), click("7"));
        assert_eq!(commands("press the plus key"), click("plus"));
        assert_eq!(commands("open the File menu"), click("File"));
        for other in [
            "open the start menu",
            "press the windows key",
            "press the f12 key",
        ] {
            let found = sure(other, &|_| false);
            let clicks = matches!(found.as_deref(), Some([Command::Click(_)]));
            assert!(!clicks, "{other}: {found:?}");
        }
        assert_eq!(
            commands("press the enter key"),
            [Command::Press(parse_keys("enter").unwrap())]
        );
        assert_eq!(
            steps_here("press 8, then the plus key, then 5, then equals").unwrap(),
            ["press 8", "press the plus key", "press 5", "press equals"]
        );
        assert_eq!(commands("click 12"), [Command::ClickNumber(12)]);
        assert_eq!(
            commands("press enter"),
            [Command::Press(parse_keys("enter").unwrap())]
        );
        for text in [
            "press win r",
            "press win+x",
            "press the windows key",
            "press alt f4",
            "hit f12",
            "type Ravi in the name field",
        ] {
            assert_eq!(commands(text), [], "{text}");
        }
    }

    #[test]
    fn well_known_websites() {
        for (name, shown) in [
            ("youtube", "YouTube"),
            ("You Tube", "YouTube"),
            ("the WhatsApp app", "WhatsApp"),
            ("Git Hub", "GitHub"),
            ("google maps", "Google Maps"),
        ] {
            assert_eq!(site(name).map(|s| s.0), Some(shown), "{name}");
        }
        for name in ["notepad", "google chrome", "bank", ""] {
            assert_eq!(site(name), None, "{name}");
        }
        for (_, _, url) in SITES {
            assert_eq!(check_url(url).as_deref().ok(), Some(*url));
        }
    }

    #[test]
    fn whatsapp_is_one_word() {
        for (heard, meant) in [
            ("open what's app", "open WhatsApp"),
            ("Please open Whats app.", "Please open WhatsApp."),
            (
                "send it on what\u{2019}s app now",
                "send it on WhatsApp now",
            ),
            ("what's app development", "what's app development"),
            ("reopen what's apple", "reopen what's apple"),
            ("open what's apple", "open what's apple"),
        ] {
            assert_eq!(app_names(heard), meant);
        }
    }

    #[test]
    fn sums_for_calculator() {
        for (text, keys, result) in [
            ("25*4=", "25*4=", Some(100.0)),
            ("25 x 4 =", "25*4=", Some(100.0)),
            ("1,200 plus 5 equals", "1200+5=", Some(1205.0)),
            ("2+3*4=", "2+3*4=", Some(14.0)),
            ("10-2.5=", "10-2.5=", Some(7.5)),
            ("5/0=", "5/0=", None),
            ("5+5", "5+5", None),
            ("7", "7", None),
        ] {
            assert_eq!(sum_keys(text).as_deref(), Some(keys), "{text}");
            assert_eq!(sum_result(keys), result, "{text}");
        }
        for text in ["hello", "5+5\n", "(1+2)*3", "", "=", "5 apples", "50%"] {
            let keys = sum_keys(text);
            assert!(keys.is_none() || keys.as_deref() == Some("5+5"), "{text}");
        }
    }

    #[test]
    fn sums_are_exact() {
        for (text, result) in [
            ("what is 17 times 6?", "102"),
            ("What's 15 percent of 240", "36"),
            ("what is 15% of 240", "36"),
            ("144 divided by 12", "12"),
            ("how much is 2 plus 3 times 4", "14"),
            ("1,000 minus 0.5", "999.5"),
            ("10 / 4", "2.5"),
            ("two plus two", "4"),
            ("what is the square root of 81", "9"),
            ("what is 0.1 plus 0.2", "0.3"),
            ("what is 17x23?", "391"),
        ] {
            let Some(Command::Answer(answer)) = commands(text).pop() else {
                panic!("{text}");
            };
            assert!(
                answer.ends_with(&format!(" is {result}.")),
                "{text}: {answer}"
            );
        }
        for text in [
            "what is love",
            "what is 5",
            "what is 0x17",
            "7 up",
            "what is my name plus yours",
        ] {
            assert_eq!(commands(text), [], "{text}");
        }
    }

    #[test]
    fn folders_are_created_with_the_right_name_and_place() {
        for (text, name, place) in [
            (
                "create a folder called Invoices in documents",
                "Invoices",
                Folder::Documents,
            ),
            (
                "make a new folder on my desktop named Trip Photos",
                "Trip Photos",
                Folder::Desktop,
            ),
            ("create a new folder named Work", "Work", Folder::Desktop),
            (
                "make me a Taxes folder in my downloads",
                "Taxes",
                Folder::Downloads,
            ),
            (
                "create folder Bits and Bobs in downloads",
                "Bits and Bobs",
                Folder::Downloads,
            ),
            ("create a folder in documents", "", Folder::Documents),
        ] {
            let want = Command::CreateFolder {
                name: name.into(),
                place,
            };
            assert_eq!(commands(text), [want], "{text}");
        }
    }

    #[test]
    fn a_folder_is_made_where_the_user_is() {
        for (text, wanted) in [
            (
                "open Downloads and create a folder named Test",
                Folder::Downloads,
            ),
            (
                "open Downloads and create a folder named Test on the desktop",
                Folder::Desktop,
            ),
            (
                "open Downloads and create a folder named Test in documents",
                Folder::Documents,
            ),
        ] {
            let made = commands(text).pop();
            let place = wanted;
            let name = "Test".into();
            assert_eq!(made, Some(Command::CreateFolder { name, place }), "{text}");
        }
    }

    #[test]
    fn several_commands_in_one_sentence() {
        assert_eq!(
            commands("Hukum, open VS Code and run my project."),
            [app("VS Code"), Command::RunProject]
        );
        assert_eq!(
            commands("open notepad, then type milk, eggs and bread"),
            [app("notepad"), Command::Type("milk, eggs and bread".into())]
        );
        assert_eq!(
            commands("open Spotify and make it louder"),
            [app("Spotify"), Command::Volume(Volume::Up)]
        );
        assert_eq!(
            commands("Open Notepad. Turn the volume down."),
            [app("Notepad"), Command::Volume(Volume::Down)]
        );
        assert_eq!(
            commands("search cats and dogs"),
            [Command::Search("cats and dogs".into())]
        );
    }

    #[test]
    fn one_verb_can_be_for_several_things() {
        assert_eq!(
            commands("open Notepad, Spotify and VS Code"),
            [app("Notepad"), app("Spotify"), app("VS Code")]
        );
        assert_eq!(
            commands("open Notepad and the downloads folder and mute"),
            [
                app("Notepad"),
                Command::OpenFolder(Folder::Downloads),
                Command::Volume(Volume::Mute)
            ]
        );
        assert_eq!(
            commands("close Notepad and Spotify"),
            [
                Command::CloseApp("Notepad".into()),
                Command::CloseApp("Spotify".into())
            ]
        );
        // A website that is no app.
        assert_eq!(
            commands("open Notepad and GitHub"),
            [
                app("Notepad"),
                Command::OpenUrl(site("github").unwrap().1.into())
            ]
        );
    }

    #[test]
    fn real_work_is_never_a_sure_command() {
        for text in [
            "open notepad and a new document",
            "open notepad and blender",
            "open notepad and write a poem about spotify",
            "close notepad and the deal with ravi",
            "open excel, make a budget table for january and save it as budget.xlsx",
            "open wikipedia, find the population of france and write it in notepad",
            "who wrote romeo and juliet",
            "write a python script that scrapes a website and saves it to csv",
            "run the tests and fix them",
            "click the blue submit button and then tell me what happened",
            "close the deal with ravi",
            "start a new life",
            "show me how to cook rice",
            "",
            "Hukum",
        ] {
            assert_eq!(commands(text), [], "{text}");
        }
    }

    #[test]
    fn labels_of_the_local_ai_are_checked() {
        let label = |label: &str, detail: &str, text: &str| {
            let sorted = Sorted {
                label: label.into(),
                detail: detail.into(),
            };
            plan(text, &exists, &mut |_| Some(sorted.clone()))
        };
        let command = |plan: Plan| match plan {
            Plan::Commands { list, sure: false } => list.into_iter().next(),
            _ => None,
        };
        assert_eq!(
            command(label("mute", "", "make the noise stop")),
            Some(Command::Volume(Volume::Mute))
        );
        assert_eq!(
            command(label("open_app", "paint", "i feel like using paint")),
            Some(app("paint"))
        );
        // It invents an app, closes for no reason, or opens when asked to write.
        assert_eq!(
            command(label("open_app", "excel", "i feel like drawing")),
            None
        );
        assert_eq!(
            command(label("close_window", "", "i am done with ravi")),
            None
        );
        assert_eq!(
            command(label("open_app", "notepad", "write it in notepad")),
            None
        );
        assert_eq!(command(label("run_project", "", "launch the rocket")), None);
        assert_eq!(
            command(label("open_website", "evil.com", "show me something nice")),
            None
        );
        assert_eq!(
            command(label(
                "create_folder",
                "Evil in desktop",
                "a folder for school"
            )),
            None
        );
        assert_eq!(label("fact", "", "who wrote romeo and juliet"), Plan::Chat);
        assert_eq!(label("explain", "", "what does cpu stand for"), Plan::Chat);
        assert_eq!(
            label("explain", "", "make this text shorter in notepad"),
            Plan::Task
        );
        assert_eq!(
            label("explain", "", "Calculator: work out 25 x 4 and check it"),
            Plan::Task
        );
        assert_eq!(
            label("fact", "", "use the calculator to work out the tip"),
            Plan::Task
        );
        assert_eq!(
            label("explain", "", "my question: why is the sky blue"),
            Plan::Explain
        );
        assert_eq!(
            label("explain", "", "write a poem about rain in notepad style"),
            Plan::Explain
        );
        assert_eq!(
            label("save", "", "who wrote romeo and juliet"),
            Plan::Explain
        );
        assert_eq!(
            label(
                "open_app",
                "notepad",
                "open wikipedia, find the population and write it in notepad"
            ),
            Plan::Task
        );
    }

    #[test]
    fn it_still_works_without_the_local_ai() {
        let alone = |text: &str| plan(text, &exists, &mut |_| None);
        assert_eq!(alone("tick the box about news"), Plan::OnScreen);
        assert_eq!(alone("why is the sky blue"), Plan::Explain);
        assert_eq!(alone("find the biggest file and rename it"), Plan::Task);
        assert!(matches!(
            alone("open notepad"),
            Plan::Commands { sure: true, .. }
        ));
    }

    /// Seen in a test: only these words are in the text, and nothing else is
    /// taken for a text or for the end of a page.
    #[test]
    fn a_text_and_the_end_of_a_page_are_only_what_the_user_called_so() {
        for text in [
            "jump down to the end using the link",
            "go to the top",
            "scroll to the comments",
            "put Chennai into the box for the city",
            "write the text for a birthday card",
            "add the word urgent to the title",
        ] {
            let found = phrase(text, &|_| false);
            let typed = matches!(found, Some(Command::Type(_) | Command::ScrollToEnd(_)));
            assert!(!typed, "{text}: {found:?}");
        }
        assert_eq!(part_of_app("look at the Storage page"), Some("Storage"));
        assert_eq!(part_of_app("go to the View tab"), Some("View"));
        assert_eq!(part_of_app("look at the cats"), None);
        assert_eq!(part_of_app("open a new file"), None);
    }
}
