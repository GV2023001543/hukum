//! A task with several steps, planned at once by the local AI. A small model
//! is much better at this than at finding its way on the screen: it only says
//! what to open, type, press and click, and Rust does it with all its checks.

use serde::Deserialize;
use serde_json::{Value, json};
use url::Url;

use crate::commands::{self, Command, Folder};
use crate::intent;
use crate::router;

/// One step of the plan. Nothing here was checked yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Planned {
    Open(String),
    Type(String),
    /// A text that has to be made up first.
    Write(String),
    Press(String),
    /// The name of a control.
    Click(String),
    Search(String),
    /// Website and words.
    SearchOn(String, String),
    /// The user wants to know something that is on the screen.
    Look(String),
}

pub const MOST_STEPS: usize = 10;

pub const SYSTEM: &str = "\
You plan a task for a Windows PC. A program carries out your plan exactly, step by step. Answer \
with JSON: the list of steps.
Steps:
- open: an app, a folder (downloads, documents, desktop, pictures), a web address, or a settings \
page such as bluetooth settings or display settings
- type: the exact words, sum or file name, written at the cursor
- write: a text that somebody has to make up first, such as a poem, a letter or a list. what = \
what it should say. It is written and then typed for you
- press: keys, such as enter, tab, ctrl+a, ctrl+s, ctrl+t
- click: the name of a button, tab, menu item or link in the app
- web_search: search words, for a search on the whole web
- site_search: a website and the words to search there, such as youtube.com: cat videos
- look: only if the user wants to know something that must be read from the screen. what = the \
question
Only do what the user asked for. Do not check, close, save or press enter if it is not needed.
Do not open a browser before a web address, web_search or site_search. They open it.
How to:
- save a file with a name: press ctrl+s, type the name, press enter
- new folder: open the folder that it goes into, press ctrl+shift+n, type the name, press enter
- new tab: press ctrl+t
- Calculator: open calculator, type the sum with = at the end. 5 percent of 80 is 80*5/100=
- something that you know, such as a capital city: do not search it, type the answer";

pub const EXAMPLES: &[(&str, &[(&str, &str)])] = &[
    (
        "open word and write a short thank you note to my teacher",
        &[
            ("open", "word"),
            ("write", "a short thank you note to my teacher"),
        ],
    ),
    (
        "Edge: go to bbc.com in a new tab",
        &[
            ("open", "edge"),
            ("press", "ctrl+t"),
            ("type", "bbc.com"),
            ("press", "enter"),
        ],
    ),
    (
        "make a folder called Photos on the desktop",
        &[
            ("open", "desktop"),
            ("press", "ctrl+shift+n"),
            ("type", "Photos"),
            ("press", "enter"),
        ],
    ),
    (
        "write buy milk in notepad and save it as list.txt",
        &[
            ("open", "notepad"),
            ("type", "buy milk"),
            ("press", "ctrl+s"),
            ("type", "list.txt"),
            ("press", "enter"),
        ],
    ),
    (
        "find out how much battery is left in the settings",
        &[
            ("open", "battery settings"),
            ("look", "How much battery is left?"),
        ],
    ),
    (
        "find shoes for running on flipkart",
        &[("site_search", "flipkart.com: running shoes")],
    ),
    (
        "what is 20 percent of 50, use the calculator",
        &[("open", "calculator"), ("type", "50*20/100=")],
    ),
    (
        "look up the highest mountain and put it in a new note",
        &[("open", "notepad"), ("type", "Mount Everest")],
    ),
    (
        "Settings: go to the sound page and mute the microphone",
        &[("open", "sound settings"), ("click", "Mute")],
    ),
    (
        "open my pictures and sort them by size",
        &[("open", "pictures"), ("click", "Sort"), ("click", "Size")],
    ),
];

const KINDS: &[&str] = &[
    "open",
    "type",
    "write",
    "press",
    "click",
    "web_search",
    "site_search",
    "look",
];

pub fn format() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["steps"],
        "properties": {"steps": {
            "type": "array",
            "minItems": 1,
            "maxItems": MOST_STEPS,
            "items": {
                "type": "object",
                "additionalProperties": false,
                "required": ["do", "what"],
                "properties": {
                    "do": {"enum": KINDS},
                    "what": {"type": "string", "maxLength": 600},
                },
            },
        }},
    })
}

/// Everything that the model reads before it plans this request. The training
/// in adapt.rs uses the same, or it would teach something else.
pub fn messages(request: &str) -> Vec<Value> {
    let message = |role: &str, text: &str| json!({"role": role, "content": text});
    let mut all = vec![message("system", SYSTEM)];
    for (request, steps) in EXAMPLES {
        all.push(message("user", request));
        all.push(message("assistant", &example(steps)));
    }
    all.push(message("user", request));
    all
}

/// How the model sees one of the examples.
pub fn example(steps: &[(&str, &str)]) -> String {
    let steps: Vec<Value> = steps
        .iter()
        .map(|(kind, what)| json!({"do": kind, "what": what}))
        .collect();
    json!({"steps": steps}).to_string()
}

pub fn read(reply: &str) -> Option<Vec<Planned>> {
    #[derive(Deserialize)]
    struct Item {
        r#do: String,
        what: String,
    }
    #[derive(Deserialize)]
    struct Steps {
        steps: Vec<Item>,
    }
    let steps = serde_json::from_str::<Steps>(reply).ok()?.steps;
    if steps.is_empty() || steps.len() > MOST_STEPS {
        return None;
    }
    steps
        .into_iter()
        .map(|item| {
            let what = item.what.trim().to_string();
            if what.is_empty() {
                return None;
            }
            Some(match item.r#do.as_str() {
                "open" => Planned::Open(what),
                "type" => Planned::Type(unquoted(&what).to_string()),
                "write" => Planned::Write(what),
                "press" => Planned::Press(what),
                "click" => Planned::Click(unquoted(&what).to_string()),
                "web_search" => Planned::Search(what),
                "site_search" => match what.split_once(':') {
                    Some((site, words)) if !words.trim().is_empty() => {
                        Planned::SearchOn(site.trim().into(), words.trim().into())
                    }
                    _ => Planned::Search(what),
                },
                "look" => Planned::Look(what),
                _ => return None,
            })
        })
        .collect()
}

fn unquoted(text: &str) -> &str {
    let quotes = ['"', '\u{201c}', '\u{201d}'];
    match text
        .strip_prefix(quotes)
        .and_then(|t| t.strip_suffix(quotes))
    {
        Some(inside) if !inside.contains(quotes) && !inside.trim().is_empty() => inside,
        _ => text,
    }
}

const BROWSERS: &[&str] = &[
    "chrome",
    "google chrome",
    "edge",
    "microsoft edge",
    "firefox",
    "brave",
    "browser",
];
/// "Write a poem" wants a poem, not the word "poem".
const TEXTS: &[&str] = &[
    "poem",
    "poems",
    "tips",
    "letter",
    "story",
    "essay",
    "paragraph",
    "paragraphs",
    "email",
    "mail",
    "application",
    "lines",
    "sentences",
    "list",
    "message",
    "summary",
    "article",
    "speech",
    "joke",
    "jokes",
    "recipe",
    "ideas",
    "reasons",
    "wish",
    "wishes",
    "invitation",
];

fn has_word(text: &str, words: &[&str]) -> bool {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| words.contains(&word))
}

fn is_browser(app: &str) -> bool {
    BROWSERS.contains(&app.to_lowercase().as_str())
}

/// Something that File Explorer shows.
fn is_folder(place: &str) -> bool {
    ["file explorer", "explorer"].contains(&place.to_lowercase().as_str())
        || matches!(
            commands::parse(&format!("open {}", place.to_lowercase())),
            Ok(Command::OpenFolder(_))
        )
}

fn opens(step: &Planned) -> bool {
    matches!(
        step,
        Planned::Open(_) | Planned::Search(_) | Planned::SearchOn(..)
    )
}

/// Mistakes that the small model makes again and again, seen in tests.
pub fn tidy(goal: &str, plan: Vec<Planned>, app_exists: &dyn Fn(&str) -> bool) -> Vec<Planned> {
    if let Some(search) = one_site_search(goal, &plan) {
        return vec![search];
    }
    let is_quoted = |text: &str| {
        let mut quotes = goal.split(['"', '\u{201c}', '\u{201d}']).skip(1).step_by(2);
        quotes.any(|quote| quote.trim() == text)
    };
    let mut plan = plan;
    // Then it did not understand the request. Step by step is better.
    let repeats = |step: &Planned| matches!(step, Planned::Type(text) | Planned::Write(text) if router::is_same_words(goal, text));
    if plan.iter().any(repeats) {
        return Vec::new();
    }
    // "Press the login button and then save" is for the window in front. The
    // model likes to open a browser first.
    let clicks = |goal: &str| {
        let first = goal.split_whitespace().next().unwrap_or_default();
        ["click", "press", "tap", "hit", "push"].contains(&first.to_lowercase().as_str())
    };
    if clicks(goal)
        && matches!(plan.first(), Some(Planned::Open(name)) if !router::mentions(goal, name))
        && let Some(first) = plan.iter().position(|s| matches!(s, Planned::Click(_)))
    {
        plan.drain(..first);
    }
    // "Write Delhi in the city field" is for the open window, not for Notepad.
    let here = has_word(
        goal,
        &["field", "box", "checkbox", "button", "form", "link"],
    );
    let strays = |step: &Planned| match step {
        Planned::Open(name) => {
            let mut words = name.split_whitespace();
            here && !words.any(|word| router::mentions(goal, word))
        }
        _ => false,
    };
    let wrong = |(at, step): (usize, &Planned)| {
        // Before a click, the name that follows tells whether it is right.
        strays(step) && !matches!(plan.get(at + 1), Some(Planned::Click(_)))
    };
    if plan.iter().enumerate().any(wrong) {
        return Vec::new();
    }
    let mut out: Vec<Planned> = Vec::new();
    let mut plan = plan.into_iter().peekable();
    while let Some(step) = plan.next() {
        // Only before a click: that name has to be in the window. Typing
        // could go to the wrong app.
        if let (Planned::Open(name), Some(Planned::Click(_))) = (&step, plan.peek())
            && is_invented(goal, name, app_exists)
        {
            continue;
        }
        let last = out.last().cloned();
        match (last, step) {
            // Settings, then "Display": there is a direct way.
            (Some(Planned::Open(app)), Planned::Click(name)) => match direct_way(&app, &name) {
                Some(direct) => {
                    out.pop();
                    out.push(Planned::Open(direct));
                }
                None => out.push(Planned::Click(name)),
            },
            // The keyboard is in the page now, and that page is the user's.
            (Some(Planned::Open(app)), Planned::Type(text)) if is_browser(&app) => {
                out.push(Planned::Press("ctrl+t".into()));
                out.push(Planned::Type(text));
            }
            // Without a click, Explorer would only jump to a name.
            (Some(Planned::Open(place)), Planned::Type(text))
                if is_folder(&place) && has_word(goal, &["search", "find", "look"]) =>
            {
                out.push(Planned::Press("ctrl+f".into()));
                out.push(Planned::Type(text));
            }
            // The new folder is selected. Enter opens it.
            (Some(Planned::Press(keys)), Planned::Open(name))
                if keys.eq_ignore_ascii_case("enter")
                    && matches!(&out[..], [.., Planned::Press(new), Planned::Type(typed), _]
                        if new.eq_ignore_ascii_case("ctrl+shift+n")
                            && typed.eq_ignore_ascii_case(&name)) =>
            {
                out.push(Planned::Press(keys));
            }
            (_, Planned::Type(text))
                if has_word(goal, &["write", "draft", "compose"])
                    && has_word(&text, TEXTS)
                    && text.split_whitespace().count() <= 20
                    && !text.contains('\n')
                    && !is_quoted(&text) =>
            {
                out.push(Planned::Write(text));
            }
            // It wrote the text already.
            (_, Planned::Write(text)) if text.len() > 100 => out.push(Planned::Type(text)),
            (_, step) => out.push(step),
        }
    }
    // "Notepad: type three lines" does not say "open".
    let named = goal.split_once(':').map(|(app, _)| app.trim());
    if let Some(app) = named
        && !out.first().is_some_and(opens)
        && app_exists(app)
    {
        out.insert(0, Planned::Open(app.to_string()));
    }
    let asks = [
        "tell me",
        "read",
        "show me the result",
        "what is",
        "how much",
    ]
    .iter()
    .any(|words| router::mentions(goal, words));
    let looks = out.iter().any(|step| matches!(step, Planned::Look(_)));
    if asks && !looks && out.iter().any(opens) {
        out.push(Planned::Look(goal.to_string()));
    }
    out
}

/// Does this plan begin with an app that the user did not name, although it
/// goes on with something to click? Then the click may be meant for the window
/// that is open. Gives back the names to look for there.
pub fn doubtful_start(goal: &str, plan: &[Planned]) -> Vec<String> {
    let Some(Planned::Open(app)) = plan.first() else {
        return Vec::new();
    };
    let named = app
        .split_whitespace()
        .any(|word| router::mentions(goal, word));
    if named {
        return Vec::new();
    }
    let said = |name: &str| {
        let mut words = name.split_whitespace().filter(|w| w.chars().count() > 2);
        words.any(|word| router::mentions(goal, word))
    };
    plan.iter()
        .filter_map(clicked)
        .filter(|name| said(name))
        .collect()
}

/// The model writes "press Alpha" for a button too.
fn clicked(step: &Planned) -> Option<String> {
    match step {
        Planned::Click(name) => Some(name.clone()),
        Planned::Press(keys) if commands::parse_keys(keys).is_err() => Some(keys.clone()),
        _ => None,
    }
}

/// Is one of the names in the open window? All its words have to be in one
/// control: "Library" fits "Library reference".
pub fn is_here(names: &[String], controls: &[&str]) -> bool {
    let words = |text: &str| -> Vec<String> {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_string)
            .collect()
    };
    let controls: Vec<Vec<String>> = controls.iter().map(|name| words(name)).collect();
    names.iter().any(|name| {
        let name = words(name);
        !name.is_empty()
            && controls
                .iter()
                .any(|control| name.iter().all(|word| control.contains(word)))
    })
}

/// The plan for the window that is open. Nothing if text has to be typed: only
/// a look at the screen tells where it belongs.
pub fn without_start(plan: Vec<Planned>) -> Vec<Planned> {
    let rest = plan.into_iter().skip(1);
    let rest: Vec<Planned> = rest
        .map(|step| match clicked(&step) {
            Some(name) => Planned::Click(name),
            None => step,
        })
        .collect();
    let only_clicks = rest.iter().all(|step| matches!(step, Planned::Click(_)));
    if only_clicks { rest } else { Vec::new() }
}

/// "Skip to the next song" is for the window in front. The model likes to open
/// a "music player" first, but there is none.
fn is_invented(goal: &str, name: &str, app_exists: &dyn Fn(&str) -> bool) -> bool {
    let goes = commands::parse(&format!("open {}", name.to_lowercase()));
    let named = || {
        name.split_whitespace()
            .any(|word| router::mentions(goal, word))
    };
    matches!(goes, Ok(Command::OpenApp(_)))
        && !["settings", "windows settings"].contains(&name.to_lowercase().as_str())
        && !is_folder(name)
        && !app_exists(name)
        && intent::site(name).is_none()
        && !named()
}

/// "Save it as a.txt on the desktop": the whole path goes into the file name
/// box. Gives back that path.
pub fn save_place(
    goal: &str,
    steps: &mut Vec<Planned>,
    path_of: &dyn Fn(Folder) -> Option<String>,
) -> Option<String> {
    let (folder, word) = [
        (Folder::Desktop, "desktop"),
        (Folder::Downloads, "downloads"),
        (Folder::Documents, "documents"),
    ]
    .into_iter()
    .find(|(_, word)| router::mentions(goal, word))?;
    let at = steps.windows(2).position(|pair| {
        matches!(pair, [Planned::Press(keys), Planned::Type(name)]
            if keys.eq_ignore_ascii_case("ctrl+s") && !name.contains(['\\', '/', ':']))
    })?;
    let Planned::Type(name) = &mut steps[at + 1] else {
        return None;
    };
    let path = format!("{}\\{name}", path_of(folder)?);
    name.clone_from(&path);
    // It opened the folder instead of saving there.
    if steps.len() > at + 2
        && matches!(steps.last(), Some(Planned::Open(what)) if router::mentions(what, word))
    {
        steps.pop();
    }
    Some(path)
}

/// Folders and settings pages that open at once.
fn direct_way(app: &str, name: &str) -> Option<String> {
    let known = |text: &str| {
        matches!(
            commands::parse(&format!("open {}", text.to_lowercase())),
            Ok(Command::OpenSettings(_) | Command::OpenFolder(_))
        )
    };
    let page = match app.to_lowercase().as_str() {
        "settings" | "windows settings" => format!("{name} settings"),
        "file explorer" | "explorer" => name.to_string(),
        _ => return None,
    };
    known(&page).then_some(page)
}

/// "Open YouTube and search for lofi music" is one address.
fn one_site_search(goal: &str, plan: &[Planned]) -> Option<Planned> {
    let site = SITES
        .iter()
        .map(|(name, ..)| *name)
        .find(|name| names(goal, name))?;
    if !has_word(goal, &["search", "find", "look", "play", "watch"]) {
        return None;
    }
    let mut words = None;
    for step in plan {
        match step {
            Planned::Open(what) if is_browser(what) || names(what, site) => {}
            Planned::Press(_) | Planned::Click(_) => {}
            Planned::Type(text) if names(text, site) && !text.contains(' ') => {}
            Planned::Type(text) | Planned::Search(text) | Planned::SearchOn(_, text)
                if words.is_none() =>
            {
                words = Some(text.clone());
            }
            _ => return None,
        }
    }
    // Only the user's own words.
    let words = words.filter(|words| router::mentions(goal, words))?;
    Some(Planned::SearchOn(site.to_string(), words))
}

/// Also "wikipedia.org".
fn names(text: &str, site: &str) -> bool {
    router::mentions(text, site)
}

/// Search pages that are the same for everybody. Other sites are searched
/// with Google.
const SITES: &[(&str, &str, &str)] = &[
    ("youtube", "https://www.youtube.com/results", "search_query"),
    (
        "wikipedia",
        "https://en.wikipedia.org/w/index.php",
        "search",
    ),
    ("amazon", "https://www.amazon.in/s", "k"),
    ("flipkart", "https://www.flipkart.com/search", "q"),
    ("github", "https://github.com/search", "q"),
    ("google maps", "https://www.google.com/maps/search/", "q"),
];

/// Search words on one site. The address is made here, never by the model.
pub fn search_on(site: &str, words: &str) -> Command {
    let site = site.to_lowercase();
    let known = SITES.iter().find(|(name, ..)| site.contains(name));
    let url = known.and_then(|(_, page, field)| {
        let mut url = Url::parse(page).ok()?;
        url.query_pairs_mut().append_pair(field, words);
        Some(url.to_string())
    });
    match url {
        Some(url) => Command::OpenUrl(url),
        None => Command::Search(format!("{words} {site}")),
    }
}

/// Did the user name this site and all the search words?
pub fn is_named_search(orders: &str, url: &str) -> bool {
    let Ok(url) = Url::parse(url) else {
        return false;
    };
    SITES.iter().any(|(name, page, field)| {
        let same = Url::parse(page).is_ok_and(|p| p.host() == url.host() && p.path() == url.path());
        let mut pairs = url.query_pairs();
        let words = pairs.next().filter(|(key, _)| key == field);
        same && pairs.next().is_none()
            && url.fragment().is_none()
            && router::mentions(orders, name)
            && words.is_some_and(|(_, words)| {
                let mut words = words.split_whitespace().peekable();
                words.peek().is_some() && words.all(|word| router::mentions(orders, word))
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exists(name: &str) -> bool {
        ["notepad", "calculator", "chrome"].contains(&name.to_lowercase().as_str())
    }

    #[test]
    fn an_app_that_nobody_named_is_not_opened_before_a_click() {
        let open = |name: &str| Planned::Open(name.into());
        let next = || Planned::Click("Next song".into());
        let goal = "skip to the next song";
        let plan = vec![open("music player"), next()];
        assert_eq!(tidy(goal, plan, &exists), [next()]);
        // It exists, or the user named it.
        let plan = vec![open("Chrome"), next()];
        assert_eq!(tidy(goal, plan.clone(), &exists), plan);
        let plan = vec![open("Winamp"), next()];
        assert_eq!(tidy("next song in winamp", plan.clone(), &exists), plan);
        let plan = vec![open("browser"), Planned::Press("ctrl+t".into()), next()];
        assert_eq!(tidy("press the next song button", plan, &exists), [next()]);
        let plan = vec![open("chrome"), next()];
        let goal = "press the next song button in chrome";
        assert_eq!(tidy(goal, plan.clone(), &exists), plan);
        // The text must not go into another app.
        let plan = vec![open("Mail"), Planned::Type("Hi".into())];
        assert_eq!(tidy("send a hello", plan.clone(), &exists), plan);
    }

    #[test]
    fn the_request_itself_is_never_typed() {
        let other = vec![
            Planned::Open("notepad".into()),
            Planned::Type("Delhi".into()),
        ];
        assert!(tidy("write Delhi in the city field", other, &exists).is_empty());
        let goal = "select the city field and type Mumbai";
        assert!(tidy(goal, vec![Planned::Type(goal.into())], &exists).is_empty());
        let right = vec![
            Planned::Click("City".into()),
            Planned::Type("Mumbai".into()),
        ];
        assert_eq!(tidy(goal, right.clone(), &exists), right);
    }

    #[test]
    fn plans_are_read_and_strange_ones_are_not() {
        for (_, steps) in EXAMPLES {
            assert_eq!(read(&example(steps)).unwrap().len(), steps.len());
        }
        let reply = r#"{"steps":[{"do":"type","what":"\"Hello from Hukum\""},
            {"do":"site_search","what":"youtube.com: lofi music"}]}"#;
        assert_eq!(
            read(reply).unwrap(),
            [
                Planned::Type("Hello from Hukum".into()),
                Planned::SearchOn("youtube.com".into(), "lofi music".into()),
            ]
        );
        let many = example(&[("press", "enter"); MOST_STEPS + 1]);
        for reply in [
            "",
            "[]",
            r#"{"steps":[]}"#,
            r#"{"steps":[{"do":"format","what":"c:"}]}"#,
            r#"{"steps":[{"do":"type","what":" "}]}"#,
            &many,
        ] {
            assert_eq!(read(reply), None, "{reply}");
        }
    }

    #[test]
    fn small_mistakes_are_corrected() {
        let open = |what: &str| Planned::Open(what.into());
        let click = |what: &str| Planned::Click(what.into());
        let look = Planned::Look("the scale".into());
        assert_eq!(
            tidy(
                "x",
                vec![open("settings"), click("Display"), look.clone()],
                &exists
            ),
            [open("Display settings"), look]
        );
        assert_eq!(
            tidy(
                "x",
                vec![open("File Explorer"), click("Documents"), click("Sort")],
                &exists
            ),
            [open("Documents"), click("Sort")]
        );
        let lines = Planned::Type("a".into());
        assert_eq!(
            tidy("Notepad: type a", vec![lines.clone()], &exists),
            [open("Notepad"), lines.clone()]
        );
        let kind = |goal: &str, text: &str| {
            let plan = tidy(goal, vec![Planned::Type(text.into())], &exists);
            plan.into_iter().next().unwrap()
        };
        let poem = "a poem about rain";
        assert_eq!(
            kind("write a poem about rain", poem),
            Planned::Write(poem.into())
        );
        assert_eq!(
            kind("write \"a poem about rain\"", poem),
            Planned::Type(poem.into())
        );
        assert_eq!(
            kind("write buy milk", "buy milk"),
            Planned::Type("buy milk".into())
        );
        // Not an app.
        assert_eq!(tidy("Note: type a", vec![lines.clone()], &exists), [lines]);
    }

    /// Seen in the test session: a form was open, and Word was opened for it.
    #[test]
    fn what_is_in_the_open_window_needs_no_other_app() {
        use Planned::{Click, Open, Press, Type};
        let form = "fill in the name Asha and the city Pune, tick Gift wrap and press Preview";
        let plan = vec![
            Open("word".into()),
            Type("Asha".into()),
            Click("Gift wrap".into()),
            Press("enter".into()),
            Click("Preview".into()),
        ];
        let names = doubtful_start(form, &plan);
        assert_eq!(names, ["Gift wrap", "Preview"]);
        assert!(is_here(&names, &["Name", "Gift wrap", "Preview"]));
        assert!(!is_here(&names, &["File", "Home", "Insert"]));
        assert!(without_start(plan).is_empty());

        let boxes = "mark the little box next to Tick me and press Alpha";
        let plan = vec![
            Open("word".into()),
            Click("tick me".into()),
            Press("alpha".into()),
        ];
        assert_eq!(doubtful_start(boxes, &plan), ["tick me", "alpha"]);
        let here = [Click("tick me".into()), Click("alpha".into())];
        assert_eq!(without_start(plan), here);

        let library = "take me to the page with the library reference";
        let plan = vec![Open("settings".into()), Click("Library".into())];
        let names = doubtful_start(library, &plan);
        assert!(is_here(&names, &["Tutorial", "Library reference"]));

        // The user named the app, or there is nothing to click.
        let named = [Open("word".into()), Click("Insert".into())];
        assert!(doubtful_start("open word and click insert", &named).is_empty());
        let poem = [Open("word".into()), Type("Roses".into())];
        assert!(doubtful_start("a poem about roses", &poem).is_empty());
        // The name is the model's own idea.
        let dark = [Open("settings".into()), Click("Personalization".into())];
        assert!(doubtful_start("make everything dark", &dark).is_empty());
    }

    #[test]
    fn browsers_new_folders_and_results() {
        let open = |what: &str| Planned::Open(what.into());
        let write = |what: &str| Planned::Type(what.into());
        let press = |what: &str| Planned::Press(what.into());
        let enter = || press("enter");
        assert_eq!(
            tidy(
                "open chrome and go to bbc.com",
                vec![open("chrome"), write("bbc.com"), enter()],
                &exists
            ),
            [open("chrome"), press("ctrl+t"), write("bbc.com"), enter()]
        );
        for place in ["file explorer", "downloads"] {
            let goal = format!("open {place} and search for my resume");
            assert_eq!(
                tidy(&goal, vec![open(place), write("resume"), enter()], &exists),
                [open(place), press("ctrl+f"), write("resume"), enter()]
            );
        }
        let new_folder = vec![
            open("downloads"),
            press("ctrl+shift+n"),
            write("School"),
            enter(),
            open("School"),
        ];
        let plan = tidy(
            "make a folder School in downloads and open it",
            new_folder,
            &exists,
        );
        assert_eq!(plan[3..], [enter(), enter()]);
        let plan = tidy(
            "open calculator, add 1 and 2, and tell me the result",
            vec![open("calculator"), write("1+2=")],
            &exists,
        );
        assert!(matches!(plan[..], [_, _, Planned::Look(_)]));
        for (goal, plan) in [
            (
                "open youtube and play tamil songs",
                vec![open("youtube"), write("tamil songs"), enter()],
            ),
            (
                "Chrome: open youtube.com and search for tamil songs",
                vec![
                    open("chrome"),
                    press("ctrl+t"),
                    write("youtube.com"),
                    enter(),
                    write("tamil songs"),
                ],
            ),
        ] {
            assert_eq!(
                tidy(goal, plan, &exists),
                [Planned::SearchOn("youtube".into(), "tamil songs".into())]
            );
        }
        // Something else has to be done too.
        let plan = vec![open("youtube"), write("songs"), enter(), open("notepad")];
        assert_eq!(
            tidy("play songs on youtube and open notepad", plan, &exists).len(),
            4
        );
    }

    #[test]
    fn a_file_is_saved_where_the_user_said() {
        let path = |_: Folder| Some("C:\\Users\\a\\Desktop".to_string());
        let steps = || {
            vec![
                Planned::Open("notepad".into()),
                Planned::Type("call the bank".into()),
                Planned::Press("ctrl+s".into()),
                Planned::Type("todo.txt".into()),
                Planned::Press("enter".into()),
                Planned::Open("desktop".into()),
            ]
        };
        let mut plan = steps();
        let goal = "write call the bank in notepad and save it as todo.txt on the desktop";
        let place = save_place(goal, &mut plan, &path).unwrap();
        assert_eq!(place, "C:\\Users\\a\\Desktop\\todo.txt");
        assert_eq!(plan[3], Planned::Type(place));
        assert_eq!(plan.len(), 5);
        let mut plan = steps();
        assert_eq!(save_place("save it as todo.txt", &mut plan, &path), None);
        assert_eq!(plan, steps());
    }

    #[test]
    fn a_site_is_searched_without_a_question_only_with_the_users_words() {
        let Command::OpenUrl(url) = search_on("YouTube.com", "lofi music") else {
            panic!();
        };
        assert_eq!(
            url,
            "https://www.youtube.com/results?search_query=lofi+music"
        );
        assert!(is_named_search(
            "open YouTube and search for lofi music",
            &url
        ));
        assert!(!is_named_search("open YouTube and search for music", &url));
        assert!(!is_named_search("search for lofi music", &url));
        for url in [
            "https://www.youtube.com/results?search_query=lofi&x=secret",
            "https://www.youtube.com/watch?search_query=lofi",
            "https://evil.example/results?search_query=lofi",
            "https://www.youtube.com/results",
        ] {
            assert!(!is_named_search("youtube lofi secret", url), "{url}");
        }
        assert!(matches!(search_on("ebay.in", "lamp"), Command::Search(w) if w == "lamp ebay.in"));
    }
}
