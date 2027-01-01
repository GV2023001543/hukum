//! Two speech models heard the same request. The quick one knows the name
//! "Hukum" and where the request begins. The better one knows more words,
//! but writes anything for the name: "Come, open Notepad".

/// More words than that are not the name.
const NAME_WORDS: usize = 4;
/// So many letters at the beginning say where the request begins.
const BEGINNING: usize = 14;
/// If more than this part of the letters is different, the better model wrote
/// something that nobody said, such as "I'm not sure."
const TOO_DIFFERENT: f64 = 0.6;

/// Right after "Hukum", the first word of a request often sounds like this.
/// No request begins so.
const MISHEARD: [(&str, &str); 7] = [
    ("up in", "open"),
    ("up on", "open"),
    ("up and", "open"),
    ("up an", "open"),
    ("up a", "open"),
    ("upon", "open"),
    ("opening", "open"),
];

/// What the user wants. `quick` is the request without the name. `better` may
/// begin with something for the name. `is_clear` says whether a text is
/// certainly a whole command.
pub fn agree(quick: &str, better: &str, is_clear: &dyn Fn(&str) -> bool) -> String {
    let better = &with_first_word(quick, request_in(quick, better));
    let first = quick.trim();
    if better.is_empty() || first.is_empty() || difference(first, better) >= TOO_DIFFERENT {
        return repaired(first, is_clear);
    }
    let (better, first) = (repaired(better, is_clear), repaired(first, is_clear));
    if !is_clear(&better) && is_clear(&first) {
        return first;
    }
    better
}

/// The same, if no request begins with the first word of `quick`: "in will it
/// rain". Then that word of the better model counts: "When will it rain?"
pub fn first_word_of_better(quick: &str, better: &str) -> Option<String> {
    let (_, rest) = quick.trim().split_once(' ')?;
    let same = request_in(rest, better);
    if same.is_empty() || difference(rest, same) >= TOO_DIFFERENT {
        return None;
    }
    let before = better.trim().strip_suffix(same)?;
    let word = before.split_whitespace().next_back()?;
    Some(format!("{word} {same}"))
}

/// "Hukum, what is" can become "Hukumot is". If the better model lost the first
/// word that way, the quick one knows it.
fn with_first_word(quick: &str, better: &str) -> String {
    let Some((word, rest)) = quick.trim().split_once(' ') else {
        return better.to_string();
    };
    let (rest, all, own) = (beginning(rest), beginning(quick), beginning(better));
    let fits = strsim::levenshtein(&rest, &own);
    if own.is_empty() || fits > 1 || fits >= strsim::levenshtein(&all, &own) {
        return better.to_string();
    }
    format!("{word} {better}")
}

/// Puts back what the name did to the first word.
fn repaired(text: &str, is_clear: &dyn Fn(&str) -> bool) -> String {
    let small = text.to_lowercase();
    for (wrong, right) in MISHEARD {
        if let Some(rest) = small.strip_prefix(wrong)
            && rest.starts_with(' ')
        {
            return format!("{right}{}", &text[wrong.len()..]);
        }
    }
    // "Closed this window", "maximized the window".
    let Some((first, rest)) = text.split_once(' ') else {
        return text.to_string();
    };
    let forms = [first.strip_suffix("ed"), first.strip_suffix('d')];
    let now = |verb: &str| format!("{verb} {rest}");
    let commands = forms.into_iter().flatten().map(now);
    let mut clear = commands.filter(|command| is_clear(command) && !is_clear(text));
    clear.next().unwrap_or_else(|| text.to_string())
}

/// The part of `better` that begins like `quick`.
fn request_in<'a>(quick: &str, better: &'a str) -> &'a str {
    let better = better.trim();
    let starts = std::iter::once(0).chain(
        better
            .match_indices(char::is_whitespace)
            .map(|(at, space)| at + space.len()),
    );
    let wanted = beginning(quick);
    let cost = |rest: &str| strsim::levenshtein(&wanted, &beginning(rest));
    starts
        .take(NAME_WORDS + 1)
        .map(|at| &better[at..])
        .min_by_key(|rest| cost(rest))
        .unwrap_or(better)
}

fn letters(text: &str) -> String {
    let text = text.chars().filter(|c| c.is_alphanumeric());
    text.flat_map(char::to_lowercase).collect()
}

fn beginning(text: &str) -> String {
    letters(text).chars().take(BEGINNING).collect()
}

fn difference(a: &str, b: &str) -> f64 {
    1.0 - strsim::normalized_levenshtein(&letters(a), &letters(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clear(text: &str) -> bool {
        ["open notepad", "save this", "stop"].contains(&text.to_lowercase().trim_matches('.'))
    }

    #[test]
    fn the_better_words_count_without_the_name() {
        for (quick, better, both) in [
            ("open note bad", "Come, open Notepad.", "open Notepad."),
            ("say this", "I can save this.", "save this."),
            (
                "When is Easter in the year 2018",
                "When is Easter in the year two thousand and eighteen?",
                "When is Easter in the year two thousand and eighteen?",
            ),
            (
                "is it going to ring",
                "Is it going to rain?",
                "Is it going to rain?",
            ),
        ] {
            assert_eq!(agree(quick, better, &clear), both, "{quick}");
        }
    }

    #[test]
    fn the_name_does_not_damage_the_first_word() {
        for (quick, better, both) in [
            (
                "up and calculator",
                "Come up in Calculator.",
                "open Calculator.",
            ),
            (
                "what is the capital of India",
                "Hukumot is the capital of India.",
                "what is the capital of India.",
            ),
            (
                "closed this window",
                "Hukum closed this window.",
                "close this window.",
            ),
            ("upload the file", "Upload the file.", "Upload the file."),
            ("the red one", "The red one.", "The red one."),
        ] {
            let clear = |text: &str| text.to_lowercase().starts_with("close this");
            assert_eq!(agree(quick, better, &clear), both, "{quick}");
        }
    }

    #[test]
    fn a_wrong_first_word_is_taken_from_the_better_words() {
        let word = first_word_of_better;
        let both = word("in will it rain", "Come, when will it rain?");
        assert_eq!(both.as_deref(), Some("when will it rain?"));
        // Never without a word before: "I told him to open the door."
        let both = word("to open the door", "I told him to open the door.");
        assert_eq!(both.as_deref(), Some("to open the door."));
        assert_eq!(word("and open the door", "Open the door."), None);
        assert_eq!(word("but", "But."), None);
        assert_eq!(word("in will it rain", "Thank you very much."), None);
    }

    #[test]
    fn in_doubt_the_clear_command_counts() {
        // The first word became a part of the name.
        assert_eq!(
            agree("open notepad", "Come up a note pad.", &clear),
            "open notepad"
        );
        // Nobody said this.
        assert_eq!(agree("three", "I'm not sure.", &clear), "three");
        assert_eq!(agree("stop", "", &clear), "stop");
        assert_eq!(agree("", "Okay.", &clear), "");
    }
}
