//! Did the action really work? Sending a click is not proof.
//! M1 looks for the expected change, or failing that, any change. M3 makes
//! this stricter.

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
    fn typed_text_must_be_new() {
        assert!(text_was_added("", "Hello", "Hello"));
        assert!(text_was_added("Hello ", "Hello Hello", "Hello"));
        assert!(text_was_added("", "a\r\nb", "a\nb"));
        assert!(!text_was_added("Hello", "Hello", "Hello"));
        assert!(!text_was_added("", "Hell", "Hello"));
    }
}
