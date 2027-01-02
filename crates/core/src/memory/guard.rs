//! What may be remembered. Secrets never are, also if the user asks for it.
//! Very personal things need a click first.

use crate::intent::plain;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    Fine,
    /// Only after the user allowed it. The words say what it is about.
    Personal(&'static str),
    /// Never. The words say what it looks like.
    Secret(&'static str),
}

const SECRETS: &[(&str, &[&str])] = &[
    (
        "a password",
        &[
            "password",
            "passwords",
            "passcode",
            "passphrase",
            "pass word",
            "login details",
            "credentials",
        ],
    ),
    (
        "a PIN or a code",
        &[
            "pin code",
            "pin number",
            "otp",
            "one time code",
            "one-time code",
            "one time password",
            "verification code",
            "security code",
            "login code",
            "recovery code",
            "recovery codes",
            "recovery phrase",
            "seed phrase",
            "backup codes",
            "cvv",
            "cvc",
            "upi pin",
            "atm pin",
        ],
    ),
    (
        "a key",
        &[
            "api key",
            "api keys",
            "access key",
            "secret key",
            "private key",
            "licence key",
            "license key",
            "product key",
            "access token",
            "auth token",
            "api token",
            "bearer token",
            "refresh token",
            "client secret",
        ],
    ),
];

/// Beginnings of keys that companies hand out.
const KEYS: &[&str] = &[
    "sk-",
    "sk_",
    "pk_",
    "rk_",
    "ghp_",
    "gho_",
    "ghs_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xapp-",
    "akia",
    "asia",
    "aiza",
    "ya29.",
    "eyj",
    "gsk_",
    "hf_",
    "npm_",
    "dop_v1_",
    "-----begin",
];

const PERSONAL: &[(&str, &[&str])] = &[
    (
        "your health",
        &[
            "blood group",
            "blood type",
            "blood pressure",
            "blood sugar",
            "diabetes",
            "diabetic",
            "allergy",
            "allergies",
            "allergic",
            "asthma",
            "cancer",
            "hiv",
            "depression",
            "depressed",
            "anxiety",
            "therapy",
            "therapist",
            "psychiatrist",
            "medicine",
            "medicines",
            "medication",
            "prescription",
            "diagnosis",
            "diagnosed",
            "disease",
            "illness",
            "disability",
            "disabled",
            "pregnant",
            "pregnancy",
            "surgery",
            "epilepsy",
            "autism",
            "autistic",
            "adhd",
        ],
    ),
    (
        "your money",
        &[
            "salary",
            "income",
            "bank",
            "account number",
            "ifsc",
            "upi",
            "upi id",
            "loan",
            "loans",
            "debt",
            "debts",
            "credit score",
            "credit card",
            "debit card",
            "net worth",
            "mortgage",
        ],
    ),
    (
        "an official number",
        &[
            "aadhaar",
            "aadhar",
            "adhaar",
            "pan card",
            "pan number",
            "passport",
            "ssn",
            "social security",
            "driving licence",
            "driving license",
            "driver's license",
            "licence number",
            "license number",
            "voter id",
            "national id",
            "insurance number",
        ],
    ),
    (
        "where you live or how to reach you",
        &[
            "address",
            "i live at",
            "phone number",
            "mobile number",
            "contact number",
            "whatsapp number",
            "date of birth",
        ],
    ),
    (
        "your beliefs or who you are",
        &[
            "religion",
            "religious",
            "caste",
            "hindu",
            "muslim",
            "christian",
            "sikh",
            "buddhist",
            "jewish",
            "atheist",
            "politics",
            "political",
            "vote",
            "voted",
            "gay",
            "lesbian",
            "bisexual",
            "transgender",
            "sexual",
            "sexuality",
            "trade union",
            "ethnicity",
        ],
    ),
    (
        "the police or a court",
        &[
            "arrested",
            "convicted",
            "criminal record",
            "prison",
            "court case",
        ],
    ),
];

pub fn check(text: &str) -> Check {
    if let Some(what) = secret(text) {
        return Check::Secret(what);
    }
    let words = spaced(text);
    for (what, names) in PERSONAL {
        if names.iter().any(|name| has(&words, name)) {
            return Check::Personal(what);
        }
    }
    if text.split_whitespace().any(is_mail_address) {
        return Check::Personal("how to reach you");
    }
    if digits(text).iter().any(|number| number.len() >= 9) {
        return Check::Personal("a long number, such as a phone number");
    }
    Check::Fine
}

/// Never saved, whatever else the text says.
fn secret(text: &str) -> Option<&'static str> {
    if digits(text).iter().any(|number| is_card(number)) {
        return Some("a card number");
    }
    if text.split_whitespace().any(is_key) {
        return Some("a key");
    }
    // An app that keeps passwords is no password.
    let words = spaced(text).replace(" password manager ", " ");
    for (what, names) in SECRETS {
        if names.iter().any(|name| has(&words, name)) {
            return Some(what);
        }
    }
    // "My PIN is 4821" and "the door code is 4821", but not "area code 040".
    let places = [
        "postal code",
        "zip code",
        "pin code of",
        "area code",
        "country code",
        "project code",
        "colour code",
        "color code",
        "error code",
    ];
    let named = has(&words, "pin") || has(&words, "code") || has(&words, "codes");
    let short = |number: &String| (4..=8).contains(&number.len());
    let harmless = places.iter().any(|place| has(&words, place));
    (named && !harmless && digits(text).iter().any(short)).then_some("a PIN or a code")
}

/// Lower case, with a space around every word.
fn spaced(text: &str) -> String {
    let text = plain(text).replace(['(', ')', '"', '\u{201c}', '\u{201d}', '=', '/'], " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    format!(" {} ", words.join(" "))
}

fn has(words: &str, name: &str) -> bool {
    words.contains(&format!(" {name} "))
}

/// Numbers as a person writes them: "4111 1111 1111 1111" is one.
fn digits(text: &str) -> Vec<String> {
    let mut all = Vec::new();
    let mut number = String::new();
    let mut gap = 0;
    for letter in text.chars() {
        if letter.is_ascii_digit() {
            number.push(letter);
            gap = 0;
        } else if !number.is_empty() && gap == 0 && " -".contains(letter) {
            gap = 1;
        } else if !number.is_empty() {
            all.push(std::mem::take(&mut number));
            gap = 0;
        }
    }
    if !number.is_empty() {
        all.push(number);
    }
    all
}

/// The check digit that every payment card has.
fn is_card(number: &str) -> bool {
    if !(13..=19).contains(&number.len()) {
        return false;
    }
    let sum: u32 = number
        .bytes()
        .rev()
        .enumerate()
        .map(|(at, digit)| {
            let digit = u32::from(digit - b'0');
            match (at % 2, digit * 2) {
                (0, _) => digit,
                (_, double) if double > 9 => double - 9,
                (_, double) => double,
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

/// Also in the middle of a link.
fn is_key(word: &str) -> bool {
    looks_like_key(word)
        || word
            .split(['?', '&', '=', '/', ':', '#', ';'])
            .any(looks_like_key)
}

/// Long, without spaces, and letters mixed with digits.
fn looks_like_key(word: &str) -> bool {
    let word = word.trim_matches(|c: char| ",.!?;:\"'()".contains(c));
    let lower = word.to_lowercase();
    if word.len() >= 12 && KEYS.iter().any(|start| lower.starts_with(start)) {
        return true;
    }
    let plain = word
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_-+/=".contains(c));
    let count = |test: fn(&char) -> bool| word.chars().filter(test).count();
    word.len() >= 20
        && plain
        && count(char::is_ascii_digit) >= 3
        && count(char::is_ascii_alphabetic) >= 3
}

fn is_mail_address(word: &str) -> bool {
    word.split_once('@')
        .is_some_and(|(name, place)| !name.is_empty() && place.contains('.'))
}

/// What is private in a sentence becomes "…": text in quotes, links, mail
/// addresses, numbers, and everything after a word such as "type" or "saying",
/// because that is what the user writes to somebody.
pub fn outline(text: &str) -> String {
    const HIDES: &[&str] = &[
        "type", "write", "say", "saying", "says", "reply", "enter", "message", "that", "tell",
        "text", "dictate", "note",
    ];
    const HIDDEN: &str = "\u{2026}";
    let mut words: Vec<&str> = Vec::new();
    let mut quoted = false;
    for word in text.split_whitespace() {
        let opens = word.starts_with(['"', '\u{201c}']);
        let closes = word
            .trim_end_matches([',', '.'])
            .ends_with(['"', '\u{201d}']);
        let bare = word.trim_matches(|c: char| ",.!?;:\"".contains(c));
        let private = bare.contains("://")
            || bare.contains('@')
            || bare.chars().filter(char::is_ascii_digit).count() >= 3
            || is_key(bare);
        if opens || quoted || private {
            if words.last() != Some(&HIDDEN) {
                words.push(HIDDEN);
            }
            quoted = (opens || quoted) && !closes;
            continue;
        }
        words.push(word);
        if HIDES.contains(&bare.to_lowercase().as_str()) {
            words.push(HIDDEN);
            break;
        }
    }
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_never_remembered() {
        for text in [
            "my password is tiger",
            "remember my Wi-Fi password",
            "the passcode for the door",
            "my pin is 4821",
            "the door code is 482913",
            "my ATM PIN",
            "the OTP is 448210",
            "my card is 4111 1111 1111 1111",
            "4111-1111-1111-1111",
            "my key is sk-abcdefghijklmnop",
            "token ghp_0123456789abcdefghij",
            "use AIzaSyA1234567890abcdefg for maps",
            "a8f5f167f44f4964e6c998dee827110c",
            "my api key for Gemini",
            "the recovery phrase is apple tree",
            "open https://example.com/?t=ghp_0123456789abcdefghij",
        ] {
            assert!(matches!(check(text), Check::Secret(_)), "{text}");
        }
    }

    #[test]
    fn very_personal_things_need_a_click() {
        for (text, what) in [
            ("my blood group is O positive", "your health"),
            ("I am allergic to peanuts", "your health"),
            ("my salary comes on the first", "your money"),
            ("my Aadhaar number", "an official number"),
            (
                "my address is 12 Lake Road",
                "where you live or how to reach you",
            ),
            ("my email is a.b@example.com", "how to reach you"),
            (
                "call Ravi on 98480 22338",
                "a long number, such as a phone number",
            ),
            ("my religion", "your beliefs or who you are"),
        ] {
            assert_eq!(check(text), Check::Personal(what), "{text}");
        }
    }

    #[test]
    fn ordinary_things_are_fine() {
        for text in [
            "my manager is Priya",
            "my project is called Hukum",
            "I use a password manager",
            "pin Chrome to the taskbar",
            "my office is on floor 12",
            "the project code 2041 is for Apollo",
            "I like tea without sugar",
            "my daughter's birthday is 5 May 2019",
            "open Visual Studio Code and Chrome",
            "the code review is on Monday",
            "Microsoft Visual Studio 2022",
        ] {
            assert_eq!(check(text), Check::Fine, "{text}");
        }
    }

    #[test]
    fn an_outline_leaves_out_what_was_written() {
        for (text, left) in [
            (
                "open Notepad and type dear Ravi I am late",
                "open Notepad and type \u{2026}",
            ),
            ("type I am in hospital", "type \u{2026}"),
            (
                "send Ravi a message saying I am ill",
                "send Ravi a message \u{2026}",
            ),
            (
                "search for \"my secret plan\" in Word",
                "search for \u{2026} in Word",
            ),
            (
                "open https://example.com/a?token=1 in Edge",
                "open \u{2026} in Edge",
            ),
            (
                "open Settings and turn on Bluetooth",
                "open Settings and turn on Bluetooth",
            ),
            ("call 9848022338 now", "call \u{2026} now"),
        ] {
            assert_eq!(outline(text), left, "{text}");
        }
    }
}
