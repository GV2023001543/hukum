//! Routing and name matching (PRD section 7).

use crate::commands::{self, Command};
use crate::types::{Control, Error, Result};

/// Starting values from the PRD. Tune them with tests.
pub const MIN_SCORE: f64 = 0.85;
pub const MIN_LEAD: f64 = 0.10;
/// Shorter names must match exactly: "s" must not click "Send".
const MIN_PREFIX: usize = 3;
const MIN_SUGGESTION: f64 = 0.5;
const MAX_CHOICES: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Match {
    One(usize),
    /// Not clear. Best candidates first. Never act on this.
    Many(Vec<usize>),
    None,
}

/// Ignore case, extra spaces and "&".
pub fn normalize(name: &str) -> String {
    name.replace('&', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Labels such as "S&ave" use "&" inside a word, so also compare without it.
fn forms(name: &str) -> [String; 2] {
    [normalize(name), normalize(&name.replace('&', ""))]
}

/// Try exact, then starts-with, then fuzzy.
pub fn match_name(query: &str, names: &[&str]) -> Match {
    match match_exactly(query, names) {
        // The calculator calls its 7 "Seven", and other apps call it "7".
        Match::None => other_number(query).map_or(Match::None, |q| match_exactly(q, names)),
        found => found,
    }
}

fn other_number(query: &str) -> Option<&'static str> {
    const DIGITS: [(&str, &str); 10] = [
        ("0", "zero"),
        ("1", "one"),
        ("2", "two"),
        ("3", "three"),
        ("4", "four"),
        ("5", "five"),
        ("6", "six"),
        ("7", "seven"),
        ("8", "eight"),
        ("9", "nine"),
    ];
    let query = normalize(query);
    DIGITS.iter().find_map(|(digit, word)| {
        if query == *digit {
            Some(*word)
        } else {
            (query == *word).then_some(*digit)
        }
    })
}

fn match_exactly(query: &str, names: &[&str]) -> Match {
    let query = forms(query);
    if query[0].is_empty() {
        return Match::None;
    }
    let names: Vec<[String; 2]> = names.iter().map(|n| forms(n)).collect();
    let find = |test: &dyn Fn(&str, &str) -> bool| -> Vec<usize> {
        (0..names.len())
            .filter(|&i| names[i].iter().any(|n| query.iter().any(|q| test(n, q))))
            .collect()
    };

    let exact = find(&|n, q| n == q);
    if !exact.is_empty() {
        return one_or_many(exact);
    }
    if query[0].chars().count() >= MIN_PREFIX {
        let prefix = find(&|n, q| n.starts_with(q));
        if !prefix.is_empty() {
            return one_or_many(prefix);
        }
    }

    let mut scores: Vec<(usize, f64)> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (i, strsim::normalized_damerau_levenshtein(&query[0], &n[0])))
        .filter(|(_, score)| *score >= MIN_SUGGESTION)
        .collect();
    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    match scores.as_slice() {
        [] => Match::None,
        [best] if best.1 >= MIN_SCORE => Match::One(best.0),
        [best, next, ..] if best.1 >= MIN_SCORE && best.1 - next.1 >= MIN_LEAD => {
            Match::One(best.0)
        }
        _ => Match::Many(scores.iter().take(MAX_CHOICES).map(|s| s.0).collect()),
    }
}

fn one_or_many(mut found: Vec<usize>) -> Match {
    if found.len() == 1 {
        return Match::One(found[0]);
    }
    found.truncate(MAX_CHOICES);
    Match::Many(found)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// An exact built-in command.
    Rust(Command),
    /// One action that needs a model to understand it.
    OneStep,
    /// Several actions or apps.
    Steps,
}

/// Built-in commands always win. Refused ones never reach a model.
pub fn route(text: &str) -> Result<Route> {
    match commands::parse(text) {
        Ok(command) => Ok(Route::Rust(command)),
        // One word, or a command without its object, is not a goal.
        Err(Error::Failed(_)) if text.split_whitespace().count() > 1 => {
            Ok(if has_several_steps(text) {
                Route::Steps
            } else {
                Route::OneStep
            })
        }
        Err(error) => Err(error),
    }
}

/// "chrome and search for weather" is more than an app name.
pub fn has_several_steps(name: &str) -> bool {
    let name = format!(" {} ", normalize(name));
    name.contains([',', ';', ':']) || name.contains(" and ") || name.contains(" then ")
}

/// Only letters and digits, as whole words.
fn spoken(text: &str) -> String {
    let text: String = text
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    format!(
        " {} ",
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    )
}

/// Do the user's own words contain this?
pub fn mentions(orders: &str, subject: &str) -> bool {
    let subject = spoken(subject);
    !subject.trim().is_empty() && spoken(orders).contains(&subject)
}

/// Did the user say "click Download" or "hit the button named Start"? The name
/// must come right after the word for clicking.
pub fn says_click(orders: &str, name: &str) -> bool {
    const CLICKS: [&str; 10] = [
        "click", "press", "tap", "hit", "push", "select", "choose", "pick", "tick", "untick",
    ];
    const SMALL: [&str; 9] = [
        "on ", "the ", "button ", "link ", "tab ", "item ", "box ", "called ", "named ",
    ];
    let name = spoken(name);
    let name = name.trim_start();
    !name.is_empty()
        && CLICKS.iter().any(|click| {
            let click = format!(" {click} ");
            let orders = spoken(orders);
            orders.match_indices(&click).any(|(at, _)| {
                let mut rest = &orders[at + click.len()..];
                loop {
                    // A button can be called "Link settings".
                    if rest.starts_with(name) {
                        return true;
                    }
                    match SMALL.iter().find_map(|small| rest.strip_prefix(small)) {
                        Some(shorter) => rest = shorter,
                        None => return false,
                    }
                }
            })
        })
}

/// Small models like to type the whole request instead of doing it.
pub fn is_same_words(orders: &str, text: &str) -> bool {
    spoken(orders) == spoken(text) && spoken(text).split_whitespace().nth(1).is_some()
}

/// "Click next three times", "delete all of them": the same action again is
/// what the user wants.
pub fn wants_repeats(orders: &str) -> bool {
    const MANY: [&str; 21] = [
        "times", "twice", "thrice", "again", "until", "till", "every", "all", "each", "both",
        "more", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "repeat",
    ];
    let orders = spoken(orders);
    let words: Vec<&str> = orders.split_whitespace().collect();
    let is_number = |word: &str| word.chars().all(|c| c.is_ascii_digit());
    // "Delete 3 files", but not "press 8, then 5 and equals".
    let counts = |at: usize| {
        let before = at.checked_sub(1).map_or("", |at| words[at]);
        let after = words.get(at + 1).copied().unwrap_or_default();
        !["press", "click", "then", "and", "plus", "minus"].contains(&before)
            && !["", "then", "and", "plus", "minus", "equals"].contains(&after)
    };
    let many = |(at, word): (usize, &&str)| MANY.contains(word) || (is_number(word) && counts(at));
    words.iter().enumerate().any(many)
}

/// Did the user ask to change the setting with this name? One word of it is
/// enough, together with a word for changing.
pub fn asks_to_change(orders: &str, name: &str) -> bool {
    const CHANGES: [&str; 32] = [
        "turn",
        "switch",
        "change",
        "set",
        "make",
        "enable",
        "disable",
        "activate",
        "deactivate",
        "on",
        "off",
        "use",
        "choose",
        "select",
        "pick",
        "tick",
        "untick",
        "check",
        "uncheck",
        "increase",
        "decrease",
        "raise",
        "lower",
        "reduce",
        "adjust",
        "put",
        "stop",
        "start",
        "allow",
        "block",
        "mute",
        "unmute",
    ];
    const SMALL: [&str; 12] = [
        "the", "your", "you", "and", "for", "with", "when", "this", "that", "choose", "turn", "use",
    ];
    let (orders, name) = (spoken(orders), spoken(name));
    let orders: Vec<&str> = orders.split_whitespace().collect();
    let telling = |word: &&str| word.chars().count() >= 3 && !SMALL.contains(word);
    orders.iter().any(|word| CHANGES.contains(word))
        && name
            .split_whitespace()
            .filter(telling)
            .any(|word| orders.contains(&word))
}

pub fn asks_to_close(orders: &str) -> bool {
    const CLOSES: [&str; 7] = ["close", "exit", "quit", "leave", "shut", "end", "dismiss"];
    spoken(orders)
        .split_whitespace()
        .any(|word| CLOSES.contains(&word))
}

/// Do the user's words have the whole name of a button, such as "skip to the
/// next song" for "Next song"? A single word can be there by chance.
pub fn says_name(orders: &str, name: &str) -> bool {
    const SMALL: [&str; 20] = [
        "the", "a", "an", "this", "that", "it", "on", "in", "to", "of", "for", "and", "my", "me",
        "is", "page", "window", "screen", "app", "please",
    ];
    let words = spoken(name);
    let telling = words
        .split_whitespace()
        .filter(|word| !SMALL.contains(word));
    telling.count() >= 2 && mentions(orders, name)
}

/// Did the user ask Hukum to find the words itself?
pub fn asks_to_write(orders: &str) -> bool {
    let orders = spoken(orders);
    [" write ", " draft ", " compose "]
        .iter()
        .any(|word| orders.contains(word))
}

/// Seen with the cloud AI: "Hukum" in the user's quotes came back as an Arabic
/// word. If a text is what the user quoted, except for words in another
/// alphabet, give back exactly what the user wrote.
pub fn quoted_by_user(orders: &str, text: &str) -> Option<String> {
    let quotes = ['"', '\u{201c}', '\u{201d}'];
    let found: Vec<&str> = text.split_whitespace().collect();
    let mut same = orders.split(quotes).skip(1).step_by(2).filter(|quoted| {
        let wanted: Vec<&str> = quoted.split_whitespace().collect();
        let other = wanted.iter().zip(&found).filter(|(a, b)| a != b);
        wanted.len() == found.len()
            && wanted != found
            && other.clone().count() * 2 <= wanted.len()
            && other
                .into_iter()
                .all(|(a, b)| a.is_ascii() && !b.chars().any(|c| c.is_ascii_alphanumeric()))
    });
    let only = same.next()?;
    same.next().is_none().then(|| only.to_string())
}

/// Did the user name this site, and is it just its front page? A longer
/// address could carry text away.
pub fn names_site(orders: &str, url: &str) -> bool {
    let Ok(url) = url::Url::parse(url) else {
        return false;
    };
    let front_page = matches!(url.path(), "" | "/")
        && url.query().is_none()
        && url.fragment().is_none()
        && url.port().is_none();
    let host = url.host_str().unwrap_or_default();
    front_page
        && orders.to_lowercase().split_whitespace().any(|word| {
            let word = word.trim_matches(|c: char| !c.is_alphanumeric());
            let word = word
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_start_matches("www.");
            word.contains('.') && (host == word || host == format!("www.{word}"))
        })
}

/// The only control with exactly this name that is not visible now.
pub fn hidden_control(query: &str, controls: &[Control]) -> Option<usize> {
    let wanted = normalize(query);
    let fits = |c: &Control| !c.visible && c.is_clickable() && normalize(&c.name) == wanted;
    let mut found = (0..controls.len()).filter(|&i| fits(&controls[i]));
    found
        .next()
        .filter(|_| !wanted.is_empty() && found.next().is_none())
}

/// Match a name against the controls of one snapshot. Returned numbers are
/// positions in `controls`.
pub fn match_control(query: &str, controls: &[Control]) -> Match {
    let useful = |clickable: bool| -> Vec<usize> {
        (0..controls.len())
            .filter(|&i| {
                let c = &controls[i];
                c.visible && !c.name.trim().is_empty() && c.is_clickable() == clickable
            })
            .collect()
    };
    // Plain text is only considered if no clickable control matches at all.
    for pool in [useful(true), useful(false)] {
        let names: Vec<&str> = pool.iter().map(|&i| controls[i].name.as_str()).collect();
        match match_name(query, &names) {
            Match::One(n) => return Match::One(pool[n]),
            Match::Many(found) => {
                let found: Vec<usize> = found.into_iter().map(|n| pool[n]).collect();
                // One thing with a poor score is still not clear.
                let clear =
                    |i: &usize| match_name(query, &[controls[*i].name.as_str()]) == Match::One(0);
                return match same_control(&found, controls).filter(clear) {
                    Some(only) => Match::One(only),
                    None => Match::Many(found),
                };
            }
            Match::None => {}
        }
    }
    Match::None
}

/// Apps often nest one control in another with the same name, such as a link
/// inside a list item. That is one thing to a person. Returns the outermost.
fn same_control(found: &[usize], controls: &[Control]) -> Option<usize> {
    let outer = *found.iter().min()?;
    let name = normalize(&controls[outer].name);
    let inside = |mut i: usize| loop {
        if i == outer {
            return true;
        }
        match controls[i].parent {
            Some(parent) => i = parent,
            None => return false,
        }
    };
    found
        .iter()
        .all(|&i| normalize(&controls[i].name) == name && inside(i))
        .then_some(outer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::testing::control;

    #[test]
    fn a_button_must_be_named_after_a_word_for_clicking() {
        for orders in [
            "click Download",
            "open the page and press the Download button",
            "Hukum, click on Download, please",
            "now hit the button named Download",
            "press the link called Download",
        ] {
            assert!(says_click(orders, "Download"), "{orders}");
        }
        for orders in [
            "download the file",
            "click Save and open downloads",
            "click Downloads",
            "",
        ] {
            assert!(!says_click(orders, "Download"), "{orders}");
        }
        assert!(!says_click("click on the first one", ""));
        assert!(says_click("click the link settings", "Link settings"));

        assert!(wants_repeats("click next 3 times") && wants_repeats("skip two songs"));
        assert!(!wants_repeats("skip to the next song"));
        assert!(is_same_words(
            "Type Pune, then go on",
            "type pune then go on"
        ));
        assert!(!is_same_words("type Pune", "Pune") && !is_same_words("hello", "hello"));

        assert!(says_name("skip to the next song", "Next song"));
        assert_eq!(match_name("7", &["Seven", "Eight"]), Match::One(0));
        assert_eq!(match_name("seven", &["7", "8"]), Match::One(0));
        assert_eq!(match_name("7", &["Seven", "7"]), Match::One(1));
        assert!(!says_name("play the song", "Play"), "by chance");
        assert!(!says_name("what is on this page", "This page"));
        assert!(!says_name("skip to the next song", "Next song and pay"));
        assert!(!wants_repeats(
            "press 8, then the plus key, then 5, then equals"
        ));
        assert!(wants_repeats("delete 3 files") && wants_repeats("press next 3 times"));
        assert!(asks_to_change("turn on dark mode", "Choose your mode"));
        assert!(asks_to_change("switch Bluetooth off", "Bluetooth"));
        for orders in [
            "search the settings for night light",
            "open the Bluetooth page",
        ] {
            assert!(!asks_to_change(orders, "Choose your mode"), "{orders}");
            assert!(!asks_to_change(orders, "Bluetooth"), "{orders}");
        }
        assert!(asks_to_close("close this window") && !asks_to_close("press the 7 key"));
        assert!(asks_to_write("open Notepad and write a poem"));
        assert!(!asks_to_write("type hello and rewrite nothing"));
    }

    #[test]
    fn simple_commands_stay_local_and_goals_go_to_a_model() {
        for text in [
            "open notepad",
            "click Save",
            "search cats and dogs",
            "type a, then b",
        ] {
            assert!(matches!(route(text), Ok(Route::Rust(_))), "{text}");
        }
        assert_eq!(route("tick the box about news"), Ok(Route::OneStep));
        for text in [
            "work out 25 x 4, then copy it",
            "Chrome: open a new tab and search for \"weather\"",
            "find the biggest file and rename it",
        ] {
            assert_eq!(route(text), Ok(Route::Steps), "{text}");
        }
        for text in ["", "open", "click", "dance", "press win+r"] {
            assert!(route(text).is_err(), "{text}");
        }
        assert!(has_several_steps("chrome and search for weather"));
        assert!(!has_several_steps("Android Studio"));
    }

    #[test]
    fn only_the_users_words_count_as_an_order() {
        let orders = "Notepad: type \"Hello from Hukum\" and save as hukum-test.txt.";
        for subject in ["hello from hukum", "Save", "Save as", "hukum-test.txt"] {
            assert!(mentions(orders, subject), "{subject}");
        }
        for subject in ["Hello", "sav", "save all", "from me", "", "!!", "evil"] {
            let expected = subject == "Hello";
            assert_eq!(mentions(orders, subject), expected, "{subject}");
        }
    }

    #[test]
    fn a_site_must_be_named_by_the_user() {
        let orders = "Chrome: open wikipedia.org and search for \"Rust\".";
        for url in ["https://wikipedia.org", "https://www.wikipedia.org/"] {
            assert!(names_site(orders, url), "{url}");
        }
        for url in [
            "https://evil.com",
            "https://wikipedia.org.evil.com/",
            "https://evil.com/wikipedia.org",
            "https://wikipedia.org/?q=secret",
            "https://secret.wikipedia.org/",
            "https://wikipedia.org/secret",
        ] {
            assert!(!names_site(orders, url), "{url}");
        }
    }

    #[test]
    fn exact_match_ignores_case_spaces_and_ampersand() {
        assert_eq!(match_name("  sAvE ", &["Open", "&Save"]), Match::One(1));
        assert_eq!(match_name("save", &["S&ave"]), Match::One(0));
        assert_eq!(match_name("find next", &["Find   Next"]), Match::One(0));
        assert_eq!(
            match_name("bluetooth devices", &["Bluetooth & devices"]),
            Match::One(0)
        );
        assert_eq!(
            match_name("Bluetooth & devices", &["Bluetooth & devices"]),
            Match::One(0)
        );
    }

    #[test]
    fn exact_wins_over_starts_with() {
        assert_eq!(match_name("save", &["Save as", "Save"]), Match::One(1));
    }

    #[test]
    fn two_equal_names_are_never_clear() {
        assert_eq!(
            match_name("save", &["Save", "Save"]),
            Match::Many(vec![0, 1])
        );
    }

    #[test]
    fn starts_with_needs_one_result() {
        assert_eq!(match_name("sett", &["Settings", "Open"]), Match::One(0));
        assert_eq!(
            match_name("save", &["Save as", "Save all"]),
            Match::Many(vec![0, 1])
        );
    }

    #[test]
    fn very_short_names_do_not_match_by_prefix() {
        assert_eq!(match_name("s", &["Send message"]), Match::None);
        assert_eq!(match_name("se", &["Send message"]), Match::None);
    }

    #[test]
    fn fuzzy_accepts_a_small_typo() {
        assert_eq!(
            match_name("calcualtor", &["Calculator", "Calendar"]),
            Match::One(0)
        );
    }

    #[test]
    fn fuzzy_needs_a_clear_lead() {
        assert!(matches!(
            match_name("document x", &["document 1", "document 2"]),
            Match::Many(_)
        ));
    }

    #[test]
    fn weak_fuzzy_is_only_a_suggestion() {
        assert_eq!(match_name("sove", &["Save"]), Match::Many(vec![0]));
    }

    #[test]
    fn nothing_similar_or_empty_is_no_match() {
        assert_eq!(match_name("print", &["Zoom", "Bold"]), Match::None);
        assert_eq!(match_name(" & ", &["Zoom"]), Match::None);
        assert_eq!(match_name("zoom", &[]), Match::None);
    }

    #[test]
    fn a_label_does_not_compete_with_its_button() {
        let controls = [control(0, "Text", "Save"), control(1, "Button", "Save")];
        assert_eq!(match_control("save", &controls), Match::One(1));
    }

    #[test]
    fn nested_controls_with_one_name_count_once() {
        let mut controls = vec![
            control(0, "ListItem", "Home"),
            control(1, "Pane", ""),
            control(2, "Button", "Home"),
        ];
        controls[1].parent = Some(0);
        controls[2].parent = Some(1);
        assert_eq!(match_control("home", &controls), Match::One(0));
        controls[1].parent = None;
        assert_eq!(match_control("home", &controls), Match::Many(vec![0, 2]));
    }

    #[test]
    fn pressing_a_button_on_the_screen_is_not_a_key() {
        for text in ["press the Alpha button for me", "press the Jump link"] {
            assert_eq!(route(text), Ok(Route::OneStep), "{text}");
        }
        for text in ["press win+r button", "press win r", "press win+x"] {
            assert!(matches!(route(text), Err(Error::Refused(_))), "{text}");
        }
        assert!(matches!(route("press tab"), Ok(Route::Rust(_))));
    }

    #[test]
    fn the_users_own_quotes_win_over_another_alphabet() {
        let orders = "Notepad: type \"Hello from Hukum\" and save as \"a b.txt\"";
        let arabic = "Hello from \u{627}\u{644}\u{642}\u{627}\u{646}\u{648}\u{646}";
        assert_eq!(
            quoted_by_user(orders, arabic).as_deref(),
            Some("Hello from Hukum")
        );
        for text in [
            "Hello from Hukum",
            "Hello from Delhi",
            "Hello",
            "\u{627} \u{628} \u{62a}",
            "Hello to \u{627}",
        ] {
            assert_eq!(quoted_by_user(orders, text), None, "{text}");
        }
        assert_eq!(quoted_by_user("type Hello from Hukum", arabic), None);
    }

    /// Seen in VS Code: "click Delete" chose its nested "remote" controls.
    #[test]
    fn nested_controls_with_a_poor_score_stay_unclear() {
        let mut controls = vec![
            control(0, "Button", "remote"),
            control(1, "Button", "remote"),
        ];
        controls[1].parent = Some(0);
        assert_eq!(match_control("Delete", &controls), Match::Many(vec![0, 1]));
        assert_eq!(match_control("Remote", &controls), Match::One(0));
    }

    #[test]
    fn hidden_controls_are_ignored() {
        let mut controls = [control(0, "Button", "Save"), control(1, "Button", "Save")];
        controls[0].visible = false;
        assert_eq!(match_control("save", &controls), Match::One(1));
    }
}
