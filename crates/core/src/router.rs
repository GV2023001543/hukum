//! Name matching (PRD section 7). Choosing between Rust, Qwen and Holo is
//! added here in M3 and M4.

use crate::types::Control;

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
                return match same_control(&found, controls) {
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
    fn hidden_controls_are_ignored() {
        let mut controls = [control(0, "Button", "Save"), control(1, "Button", "Save")];
        controls[0].visible = false;
        assert_eq!(match_control("save", &controls), Match::One(1));
    }
}
