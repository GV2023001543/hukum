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

    #[test]
    fn typed_text_must_be_new() {
        assert!(text_was_added("", "Hello", "Hello"));
        assert!(text_was_added("Hello ", "Hello Hello", "Hello"));
        assert!(text_was_added("", "a\r\nb", "a\nb"));
        assert!(!text_was_added("Hello", "Hello", "Hello"));
        assert!(!text_was_added("", "Hell", "Hello"));
    }
}
