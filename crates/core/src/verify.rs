//! Did the action really work? Sending a click is not proof.
//! M1 looks for the expected change, or failing that, any change. M3 makes
//! this stricter.

use crate::router::normalize;
use crate::types::{Control, Snapshot};

/// The same control in a newer snapshot.
pub fn find_again<'a>(control: &Control, after: &'a Snapshot) -> Option<&'a Control> {
    let same = |c: &&Control| {
        c.kind == control.kind
            && c.automation_id == control.automation_id
            && c.class_name == control.class_name
            && c.name == control.name
    };
    after.controls.iter().filter(same).min_by_key(|c| {
        let ((ax, ay), (bx, by)) = (c.bounds.center(), control.bounds.center());
        (ax - bx).abs() + (ay - by).abs()
    })
}

/// Anything a person could notice, ignoring order and IDs.
fn fingerprint(snapshot: &Snapshot) -> Vec<String> {
    let mut lines: Vec<String> = snapshot
        .controls
        .iter()
        .filter(|c| c.visible)
        .map(|c| {
            format!(
                "{}|{}|{}|{}|{}|{}|{:?}",
                c.kind, c.name, c.automation_id, c.enabled, c.focused, c.state, c.bounds
            )
        })
        .collect();
    lines.sort_unstable();
    lines
}

/// The number on the display of Calculator, from "Display is 1,205".
pub fn calculator_shows(snapshot: &Snapshot) -> Option<f64> {
    let display = |c: &&Control| c.automation_id == "CalculatorResults";
    let name = &snapshot.controls.iter().find(display)?.name;
    let words = name.replace(',', "").replace('\u{2212}', "-");
    words.split_whitespace().last()?.parse().ok()
}

/// Sums here have at most four digits after the point.
pub fn same_number(a: f64, b: f64) -> bool {
    (a - b).abs() <= 0.0001_f64.max(b.abs() * 1e-9)
}

pub fn screen_changed(before: &Snapshot, after: &Snapshot) -> bool {
    before.window.title != after.window.title || fingerprint(before) != fingerprint(after)
}

/// Compare text while ignoring how each app stores line breaks.
pub fn text_was_added(before: &str, after: &str, typed: &str) -> bool {
    let plain = |s: &str| s.replace("\r\n", "\n").replace('\r', "\n");
    let (before, after, typed) = (plain(before), plain(after), plain(typed));
    after.matches(&typed).count() > before.matches(&typed).count()
        || (before != after && after.contains(&typed))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    All,
    /// The first thing that is not on the screen.
    Missing(String),
    /// The goal names nothing that Rust can look for.
    NothingToCheck,
}

/// Things in the goal that should be on the screen at the end: quoted text,
/// file names, web addresses, and the number after "shows".
fn expected(goal: &str) -> Vec<String> {
    let goal = goal.replace(['\u{201C}', '\u{201D}'], "\"");
    let mut parts = goal.split('"');
    let mut plain = parts.next().unwrap_or_default().to_string();
    let mut found = Vec::new();
    while let Some(quoted) = parts.next() {
        let Some(after) = parts.next() else { break };
        found.push(quoted.trim().to_string());
        plain += &format!(" {after}");
    }
    let mut before = "";
    for word in plain.split_whitespace() {
        // Windows show the name of a file, not its folder.
        let word = word.rsplit('\\').next().unwrap_or(word);
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        let named = word.rsplit_once('.').is_some_and(|(name, ending)| {
            !name.is_empty() && ending.len() >= 2 && ending.chars().all(|c| c.is_ascii_alphabetic())
        });
        let number = matches!(before, "shows" | "show") && word.parse::<f64>().is_ok();
        if named || number {
            found.push(word.to_string());
        }
        before = word;
    }
    found.retain(|f| !f.is_empty());
    found
}

/// Compare the goal with everything visible at the end.
pub fn goal_seen(goal: &str, screen: &[String]) -> Seen {
    let expected = expected(goal);
    if expected.is_empty() {
        return Seen::NothingToCheck;
    }
    let screen: Vec<String> = screen.iter().map(|s| normalize(s)).collect();
    expected
        .into_iter()
        .find(|e| !screen.iter().any(|s| s.contains(&normalize(e))))
        .map_or(Seen::All, Seen::Missing)
}

/// For `left_out`: a click on a drawn page, which has no name to compare.
pub const DRAWN: &str = "*";

/// Words that say nothing about which thing is meant.
const COMMON: &[&str] = &[
    "a", "an", "and", "the", "to", "of", "in", "on", "at", "for", "from", "with", "into", "by",
    "as", "up", "out", "off", "about", "next", "this", "that", "it", "its", "my", "me", "i", "you",
    "your", "please", "can", "could", "would", "will", "is", "are", "be", "now", "then", "again",
    "all", "some", "one", "first", "second", "third", "last", "left", "right", "top", "bottom",
    "little", "small", "big", "round", "called", "named", "name", "words", "word", "text",
    "button", "link", "tab", "menu", "item", "box", "checkbox", "field", "page", "window",
    "screen", "app", "file", "folder", "document", "option", "icon", "list", "website", "site",
    "picture", "open", "click", "press", "go", "show", "find", "type", "choose", "select", "pick",
    "close", "save", "set", "turn", "switch", "here", "there", "end",
];

/// Parts that ask for an answer or for a new text. Names cannot tell whether
/// that was done.
const QUESTIONS: &[&str] = &[
    "what", "which", "who", "whose", "when", "where", "why", "how", "whether", "if",
];
/// The same, as the first word.
const NOT_BY_NAME: &[&str] = &[
    "tell",
    "read",
    "check",
    "see",
    "write",
    "draft",
    "compose",
    "describe",
    "summarize",
    "explain",
    "calculate",
    "work",
    "wait",
    "make",
];

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_string)
        .collect()
}

/// "open Downloads and create a folder named Test" has two parts. What is in
/// quotes stays together.
fn parts(goal: &str) -> Vec<String> {
    let goal = goal.replace(['\u{201C}', '\u{201D}'], "\"");
    let split = |text: &str| {
        let breaks = [" and then ", " then ", " and ", ", ", "; ", ": "];
        breaks
            .iter()
            .fold(text.to_string(), |text, at| text.replace(at, "\n"))
    };
    let pieces: Vec<String> = goal
        .split('"')
        .enumerate()
        .map(|(at, piece)| {
            if at % 2 == 0 {
                split(piece)
            } else {
                piece.replace('\n', " ")
            }
        })
        .collect();
    let whole = pieces.join("\"");
    let trim = |part: &str| part.trim().trim_end_matches(['.', '!', '?']).to_string();
    whole.split('\n').map(trim).collect()
}

/// A model says that it is done. Is there a part of the request with a name in
/// it that nobody clicked, typed or opened? `did` has the names of what Hukum
/// really did. Gives back the first such part, and nothing if it cannot tell.
pub fn left_out(goal: &str, did: &[String], title: &str) -> Option<String> {
    if did.last().is_some_and(|last| last == DRAWN) {
        return None;
    }
    let known: Vec<String> = did
        .iter()
        .map(String::as_str)
        .chain([title])
        .flat_map(words)
        .collect();
    parts(goal).into_iter().find(|part| {
        let all = words(part);
        let has_number = all.iter().any(|w| w.chars().any(|c| c.is_ascii_digit()));
        let asks = all.iter().any(|w| QUESTIONS.contains(&w.as_str()))
            || all
                .first()
                .is_some_and(|w| NOT_BY_NAME.contains(&w.as_str()));
        if has_number || asks {
            return false;
        }
        // The first word says what to do, such as "sort" or "mark".
        let names: Vec<&String> = all
            .iter()
            .skip(1)
            .filter(|w| w.chars().count() > 1 && !COMMON.contains(&w.as_str()))
            .collect();
        !names.is_empty()
            && !names
                .iter()
                .any(|name| known.iter().any(|k| same_word(name, k)))
    })
}

/// Do these two name the same thing? "Stop the music" and "Stop music" do.
pub fn is_alike(request: &str, name: &str) -> bool {
    let (request, name) = (words(request), words(name));
    let says = |word: &&String| word.chars().count() > 1 && !COMMON.contains(&word.as_str());
    request
        .iter()
        .filter(says)
        .any(|a| name.iter().filter(says).any(|b| same_word(a, b)))
}

/// "Setting" and "settings".
fn same_word(a: &str, b: &str) -> bool {
    a == b || (a.len().min(b.len()) >= 4 && (a.starts_with(b) || b.starts_with(a)))
}

/// A browser shows the address in the title until the page has a name.
pub fn is_loading(title: &str) -> bool {
    let page = title.split(" - ").next().unwrap_or_default().trim();
    page.contains('/') && page.contains('.') && !page.contains(char::is_whitespace)
}

/// The request ends with saving, but the title of the window still has the mark
/// for changes that are not saved, as in "*a.txt - Notepad".
pub fn is_unsaved(goal: &str, title: &str) -> bool {
    let wants = parts(goal)
        .last()
        .is_some_and(|part| words(part).iter().any(|word| word == "save"));
    wants && title.trim_start().starts_with(['*', '\u{25cf}'])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::testing::{control, window};
    use std::time::Duration;

    fn snapshot(controls: Vec<Control>) -> Snapshot {
        Snapshot {
            id: 1,
            window: window("a.exe", "A", "A"),
            controls,
            complete: true,
            took: Duration::ZERO,
        }
    }

    #[test]
    fn the_calculator_display_is_read() {
        for (name, number) in [
            ("Display is 100", Some(100.0)),
            ("Display is 1,205.5", Some(1205.5)),
            ("Display is -5", Some(-5.0)),
            ("Display is Cannot divide by zero", None),
        ] {
            let mut display = control(0, "Text", name);
            display.automation_id = "CalculatorResults".into();
            assert_eq!(calculator_shows(&snapshot(vec![display])), number);
        }
        let other = control(0, "Text", "Display is 7");
        assert_eq!(calculator_shows(&snapshot(vec![other])), None);
        assert!(same_number(33.3333, 100.0 / 3.0));
        assert!(!same_number(20.0, 14.0));
    }

    #[test]
    fn same_screen_is_not_a_change() {
        let a = snapshot(vec![control(0, "Button", "Save"), control(1, "Text", "Hi")]);
        let mut b = a.clone();
        b.controls.reverse();
        assert!(!screen_changed(&a, &b));
    }

    #[test]
    fn new_text_state_or_title_is_a_change() {
        let a = snapshot(vec![control(0, "CheckBox", "Bold")]);
        let mut b = a.clone();
        b.controls[0].state = "on".into();
        assert!(screen_changed(&a, &b));
        let mut b = a.clone();
        b.window.title = "B".into();
        assert!(screen_changed(&a, &b));
        let mut b = a.clone();
        b.controls.push(control(1, "Text", "100"));
        assert!(screen_changed(&a, &b));
    }

    #[test]
    fn finds_the_nearest_same_control() {
        let after = snapshot(vec![
            control(0, "Button", "More"),
            control(5, "Button", "More"),
        ]);
        assert_eq!(
            find_again(&control(4, "Button", "More"), &after)
                .unwrap()
                .id
                .index,
            5
        );
        assert!(find_again(&control(4, "Button", "Less"), &after).is_none());
    }

    #[test]
    fn the_goal_says_what_to_look_for() {
        let seen = |goal: &str, screen: &[&str]| {
            goal_seen(
                goal,
                &screen.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            )
        };
        let save = "type \"Hello from Hukum\" and save as hukum-test.txt.";
        assert_eq!(
            seen(save, &["hukum-test.txt - Notepad", "hello from hukum"]),
            Seen::All
        );
        assert_eq!(
            seen(save, &["Untitled - Notepad", "Hello from Hukum"]),
            Seen::Missing("hukum-test.txt".into())
        );
        let sum = "work out 25 x 4 and check that it shows 100";
        assert_eq!(seen(sum, &["Display is 100"]), Seen::All);
        assert_eq!(seen(sum, &["Display is 25"]), Seen::Missing("100".into()));
        assert_eq!(seen("open the biggest file", &["x"]), Seen::NothingToCheck);
        assert_eq!(seen("say \"hi", &["x"]), Seen::NothingToCheck);
        let path = "save as C:\\Users\\me\\a.txt";
        assert_eq!(seen(path, &["a.txt - Notepad"]), Seen::All);
    }

    /// All of these were seen in the test session of January 2027.
    #[test]
    fn a_part_that_nobody_did_is_found() {
        let left = |goal: &str, did: &[&str], title: &str| {
            let did: Vec<String> = did.iter().map(|d| d.to_string()).collect();
            left_out(goal, &did, title)
        };
        let missing = [
            (
                "File Explorer: open Downloads and create a folder named \"Test\".",
                &["File Explorer", "Navigation Pane", "New"][..],
                "Downloads - File Explorer",
                "create a folder named \"Test\"",
            ),
            (
                "File Explorer: open Documents and sort by date modified.",
                &["documents", "Sort", "Ascending"],
                "Documents - File Explorer",
                "sort by date modified",
            ),
            (
                "open the delivery information",
                &["Only necessary"],
                "Green Leaf shop - Google Chrome",
                "open the delivery information",
            ),
            (
                "mark the little box next to Tick me and press Alpha",
                &["Tick me"],
                "Hukum test page - Google Chrome",
                "press Alpha",
            ),
            (
                "scroll down to the end of this page and press Subscribe",
                &["down", "down"],
                "Garden magazine - Google Chrome",
                "press Subscribe",
            ),
            (
                "find the opening hours",
                &["About us"],
                "About us - Google Chrome",
                "find the opening hours",
            ),
            (
                "press the Continue button",
                &[],
                "Booking - Google Chrome",
                "press the Continue button",
            ),
            (
                "put the words see you on Friday into this document",
                &["File"],
                "hukum-live.txt - Notepad",
                "put the words see you on Friday into this document",
            ),
        ];
        for (goal, did, title, part) in missing {
            assert_eq!(left(goal, did, title), Some(part.into()), "{goal}");
        }
        let done = [
            (
                "Chrome: open a new tab and search for \"weather\".",
                &["chrome", "new tab", "weather", "enter"][..],
                "weather - Google Search",
            ),
            (
                "Notepad: type \"Hello from Hukum\" and save as hukum-test.txt.",
                &["Hello from Hukum", "save", "hukum-test.txt", "enter"],
                "hukum-test.txt - Notepad",
            ),
            (
                "Calculator: work out 25 x 4 and check that it shows 100.",
                &["calculator", "25*4="],
                "Calculator",
            ),
            (
                "fill in the name Asha and the city Pune, tick Gift wrap and press Preview",
                &["Asha", "City", "Pune", "Gift wrap", "Preview"],
                "Gift form",
            ),
            (
                "open the View menu and then open Zoom",
                &["View", "Zoom"],
                "a.txt - Notepad",
            ),
            ("pick the file called notes.txt", &["notes"], "files"),
            ("hit the second button from the left", &["Beta"], "Test"),
            ("skip to the next song", &[DRAWN], "Playing Blue Sky"),
            (
                "show me the pull requests",
                &["Pull requests  (2.7k)"],
                "Pull requests",
            ),
            (
                "look for cooking videos about biryani",
                &["Search", "biryani"],
                "biryani - YouTube",
            ),
            (
                "Settings: open Bluetooth settings.",
                &["Bluetooth settings"],
                "Settings",
            ),
            ("type \"bread and butter\"", &["bread and butter"], "a"),
            ("write a short note to my teacher", &["Dear"], "Untitled"),
            (
                "accept the terms and conditions",
                &["I accept the terms"],
                "a",
            ),
            ("close this window", &["Close"], "a"),
            ("go back", &["Back"], "a"),
        ];
        for (goal, did, title) in done {
            assert_eq!(left(goal, did, title), None, "{goal}");
        }
    }

    #[test]
    fn a_page_without_a_name_is_still_loading() {
        let address = "en.wikipedia.org/w/index.php?search=Rust+programming";
        assert!(is_loading(&format!("{address} - Google Chrome")));
        for title in [
            "Rust programming - Search results - Wikipedia - Google Chrome",
            "AC/DC and St. Louis - Google Chrome",
            "a.txt - Notepad",
            "",
        ] {
            assert!(!is_loading(title), "{title}");
        }
    }

    /// Seen with Holo: it saved an empty file, and then it typed the text.
    #[test]
    fn a_change_after_saving_is_not_saved() {
        let save = "Notepad: type \"Hello from Hukum\" and save as hukum-test.txt.";
        assert!(is_unsaved(save, "*hukum-test.txt - Notepad"));
        assert!(!is_unsaved(save, "hukum-test.txt - Notepad"));
        assert!(!is_unsaved("type hello", "*hello - Notepad"));
        let more = "save as a.txt and then type hello";
        assert!(!is_unsaved(more, "*a.txt - Notepad"));
    }

    #[test]
    fn typed_text_must_be_new() {
        assert!(text_was_added("", "Hello", "Hello"));
        assert!(text_was_added("Hello ", "Hello Hello", "Hello"));
        assert!(text_was_added("", "a\r\nb", "a\nb"));
        assert!(!text_was_added("Hello", "Hello", "Hello"));
        assert!(!text_was_added("", "Hell", "Hello"));
    }
}
