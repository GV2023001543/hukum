//! Telugu and Hindi requests must mean the same as English ones.

use hukum_core::commands::Command;
use hukum_core::context::{self, Wish};
use hukum_core::{intent, tongue};

const APPS: &[&str] = &[
    "notepad",
    "google chrome",
    "chrome",
    "calculator",
    "whatsapp",
    "vs code",
    "settings",
];

type Meaning = (Option<Wish>, Option<Vec<Command>>);

/// What Hukum would do. "Stop" and such words are the same as text.
fn meaning(text: &str) -> Result<Meaning, String> {
    let exists = |name: &str| APPS.contains(&name.to_lowercase().as_str());
    let found = (context::wish(text, &exists), intent::sure(text, &exists));
    match found {
        (None, None) => Err(text.into()),
        found => Ok(found),
    }
}

fn is_right(text: &str, want: &str) -> bool {
    let english = tongue::english(text, APPS);
    english.is_some_and(|english| meaning(&english) == meaning(want))
}

#[test]
fn written_requests_mean_the_same_in_every_language() {
    let all: serde_json::Value = serde_json::from_str(include_str!("tongues.json")).unwrap();
    let mut wrong = Vec::new();
    for (language, cases) in all.as_object().unwrap() {
        for case in cases.as_array().unwrap() {
            let (text, want) = (case[0].as_str().unwrap(), case[1].as_str().unwrap());
            if !is_right(text, want) {
                let got = tongue::english(text, APPS);
                wrong.push(format!("{language}: {text}: {got:?}, not {want}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Texts from real speech recognition: lines of language, request, text.
///   HUKUM_HEARD=file cargo test -p hukum-core --test tongues -- --ignored --nocapture
#[test]
#[ignore = "needs a file with recognized texts"]
fn heard_requests() {
    let file = std::env::var("HUKUM_HEARD").unwrap();
    let all: serde_json::Value = serde_json::from_str(include_str!("tongues.json")).unwrap();
    let (mut right, mut unknown, mut wrong, mut count) = (0, 0, 0, 0);
    for line in std::fs::read_to_string(file).unwrap().lines() {
        let mut part = line.split('\t');
        let (language, said, heard) = (
            part.next().unwrap(),
            part.next().unwrap(),
            part.next().unwrap_or(""),
        );
        let cases = all[language].as_array().unwrap();
        let Some(case) = cases.iter().find(|case| case[0] == said) else {
            let english = tongue::english(heard, APPS).unwrap_or_default();
            println!("  {said}: {heard} -> {english}");
            continue;
        };
        let want = case[1].as_str().unwrap();
        count += 1;
        match tongue::english(heard, APPS) {
            _ if is_right(heard, want) => right += 1,
            None => {
                unknown += 1;
                println!("  ? {want}: {heard}");
            }
            Some(english) => {
                wrong += 1;
                println!("  X {want}: {heard} -> {english}");
            }
        }
    }
    println!("  {right} of {count} right, {unknown} for the local AI, {wrong} different");
}

/// Recordings, read by the speech model of every language. Is the right one
/// chosen? Lines of kind, request, the numbers of the language finder for
/// English, Hindi and Telugu, and the three texts.
///   HUKUM_READINGS=file cargo test -p hukum-core --test tongues -- --ignored --nocapture
#[test]
#[ignore = "needs a file with recognized texts"]
fn the_language_of_a_recording() {
    use hukum_core::tongue::Tongue;
    use std::collections::BTreeMap;
    let file = std::env::var("HUKUM_READINGS").unwrap();
    let all: serde_json::Value = serde_json::from_str(include_str!("tongues.json")).unwrap();
    // How many, in the right language, and understood as they were meant.
    let mut kinds: BTreeMap<String, [usize; 3]> = BTreeMap::new();
    let mut read = 0;
    for line in std::fs::read_to_string(file).unwrap().lines() {
        let part: Vec<&str> = line.split('\t').collect();
        let likely = |at: usize| part[at].parse::<f32>().unwrap();
        let languages = [None, Some(Tongue::Hindi), Some(Tongue::Telugu)];
        let (kind, said) = (part[0], part[1]);
        let code = kind.split('-').next().unwrap();
        let heard = [0, 1, 2].map(|at| (languages[at], likely(at + 2)));
        let chosen = tongue::best(&heard, APPS, |tongue| {
            read += 1;
            part[5 + languages.iter().position(|t| *t == tongue).unwrap()].into()
        });
        let is_right_one = Tongue::of(&chosen).map_or("en", Tongue::code) == code;
        let want = all[code]
            .as_array()
            .and_then(|cases| cases.iter().find(|case| case[0] == said))
            .map_or(said, |case| case[1].as_str().unwrap());
        let text = tongue::english(&chosen, APPS).unwrap_or_else(|| {
            let rest = intent::without_name(&chosen);
            rest.unwrap_or(&chosen).to_string()
        });
        let same = meaning(&text) == meaning(want)
            || text.to_lowercase() == want.to_lowercase().trim_matches('?');
        let count = kinds.entry(kind.into()).or_default();
        count[0] += 1;
        count[1] += usize::from(is_right_one);
        count[2] += usize::from(same);
        if !is_right_one {
            println!(
                "  {kind} {} | {want} | {} | en {:.2} hi {:.2} te {:.2}",
                if same { "same" } else { "DIFFERENT" },
                chosen,
                likely(2),
                likely(3),
                likely(4)
            );
        }
    }
    for (kind, [count, right, same]) in kinds {
        println!("  {kind}: {count}, right language {right}, understood {same}");
    }
    println!("  {read} texts were needed");
}
