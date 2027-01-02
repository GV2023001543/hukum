//! Which memories fit a question. Words are compared by their stem, by their
//! meaning (a short list) and by their letters, and rare words count more. It
//! needs no model of its own, takes no time, and works offline.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::intent::plain;

/// At least this much of the question has to be in a memory. "When do I fly"
/// is about the user, and "why is the sky blue" usually is not.
pub fn enough(question: &str) -> f64 {
    if is_personal(question) { 0.34 } else { 0.6 }
}

/// Does the user ask about themselves? "How do I boil an egg" is for everyone.
pub fn is_personal(question: &str) -> bool {
    const FOR_ALL: &[&str] = &[
        "how do i",
        "how can i",
        "how could i",
        "how should i",
        "how would i",
        "how do we",
        "how can we",
        "can you tell me",
        "tell me",
        "show me",
        "give me",
        "teach me",
        "help me",
        "explain to me",
        "read me",
    ];
    let mut words = format!(" {} ", plain(question).replace([',', '?', '!'], " "));
    for start in FOR_ALL {
        words = words.replace(&format!(" {start} "), " ");
    }
    words.split_whitespace().any(|word| {
        [
            "my", "mine", "our", "ours", "i", "i'm", "i've", "me", "we", "us", "myself",
        ]
        .contains(&word)
    })
}

const EMPTY: &[&str] = &[
    "a", "about", "all", "also", "am", "an", "and", "any", "are", "as", "at", "be", "been", "but",
    "by", "can", "could", "did", "do", "does", "for", "from", "had", "has", "have", "he", "her",
    "here", "hers", "him", "his", "how", "i", "i'm", "if", "in", "into", "is", "it", "its", "just",
    "know", "let", "may", "me", "mine", "my", "no", "not", "of", "on", "or", "our", "ours",
    "please", "remember", "remind", "said", "say", "she", "should", "so", "some", "tell", "than",
    "that", "the", "their", "them", "then", "there", "these", "they", "this", "those", "to",
    "told", "up", "us", "was", "we", "were", "what", "what's", "when", "where", "which", "who",
    "who's", "whom", "whose", "why", "will", "with", "would", "you", "your",
];

/// They are in many sentences, so they say little.
const WEAK: &[&str] = &[
    "call", "date", "day", "find", "get", "give", "go", "good", "great", "last", "make", "many",
    "much", "name", "need", "new", "now", "number", "often", "one", "place", "put", "see", "show",
    "take", "thing", "time", "today", "two", "use", "usual", "want", "way", "week", "year",
];

/// Words that mean nearly the same here. The first one stands for all.
const ALIKE: &[&[&str]] = &[
    &["manager", "boss", "supervisor"],
    &["spouse", "wife", "husband", "partner"],
    &["mother", "mom", "mum", "mummy", "amma"],
    &["father", "dad", "daddy", "papa", "nanna"],
    &["mail", "email", "e-mail", "inbox"],
    &["phone", "mobile", "cellphone", "smartphone"],
    &["job", "work", "employer", "company", "employed"],
    &["birthday", "born", "birth"],
    &["home", "house", "live", "apartment", "flat"],
    &["car", "vehicle"],
    &[
        "favourite",
        "favorite",
        "prefer",
        "preferred",
        "like",
        "love",
        "enjoy",
        "best",
    ],
    &["photo", "picture", "image", "pic"],
    &["movie", "film", "cinema"],
    &["song", "music", "track", "playlist"],
    &["document", "doc", "file", "paper"],
    &["app", "application", "program", "software"],
    &["computer", "pc", "laptop", "machine"],
    &["open", "start", "launch", "begin", "run"],
    &["close", "quit", "exit", "shut"],
    &["meeting", "standup", "meet"],
    &[
        "develop",
        "dev",
        "development",
        "developer",
        "coding",
        "programming",
        "code",
    ],
    &["environment", "setup", "workspace", "env"],
    &["food", "eat", "meal", "dish"],
    &["drink", "beverage"],
    &["teacher", "professor", "lecturer"],
    &["friend", "buddy", "pal"],
    &["college", "university", "campus"],
    &["holiday", "vacation", "trip"],
    &["colour", "color"],
];

/// The words that matter, each in its simplest form.
pub fn words(text: &str) -> Vec<String> {
    plain(text)
        .replace("wi-fi", "wifi")
        .replace("e-mail", "email")
        .split(|c: char| !c.is_alphanumeric() && c != '\'')
        .map(|word| word.trim_end_matches("'s").trim_matches('\''))
        .filter(|word| !word.is_empty() && !EMPTY.contains(word))
        .map(stem)
        .collect()
}

/// "Meetings" and "meeting" are the same word, and "working" is "work".
fn stem(word: &str) -> String {
    let long = word.chars().count();
    let cut = |end: &str, least: usize| {
        word.strip_suffix(end)
            .filter(|rest| long > least && rest.contains(|c: char| "aeiouy".contains(c)))
    };
    if let Some(rest) = cut("ies", 4) {
        return format!("{rest}y");
    }
    if let Some(rest) = cut("ing", 5).or_else(|| cut("ed", 4)) {
        // "running" is "run".
        let mut letters = rest.chars().rev();
        let (last, before) = (letters.next(), letters.next());
        let double = last == before && !matches!(last, Some('l' | 's' | 'e'));
        return rest[..rest.len() - usize::from(double)].to_string();
    }
    if word.ends_with("ss") || word.ends_with("us") || word.ends_with("is") {
        return word.to_string();
    }
    cut("s", 3).unwrap_or(word).to_string()
}

/// The first word of its list, or the word itself.
fn meaning(word: &str) -> &str {
    static FIRST: OnceLock<HashMap<String, &str>> = OnceLock::new();
    let first = FIRST.get_or_init(|| {
        let mut all = HashMap::new();
        for list in ALIKE {
            for word in *list {
                all.entry(stem(word)).or_insert(list[0]);
                all.entry(word.to_string()).or_insert(list[0]);
            }
        }
        all
    });
    first.get(word).copied().unwrap_or(word)
}

/// From 0 to 1: how much two words are the same.
fn same(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    if meaning(a) == meaning(b) {
        return 0.8;
    }
    let short = a.chars().count().min(b.chars().count());
    let near = strsim::normalized_damerau_levenshtein(a, b);
    if short >= 5 && near >= 0.8 {
        0.75 * near
    } else {
        0.0
    }
}

/// How much of `question` is in each of the `texts`, from 0 to 1.
pub fn rank(question: &str, texts: &[String]) -> Vec<f64> {
    let asked = words(question);
    let all: Vec<Vec<String>> = texts.iter().map(|text| words(text)).collect();
    if asked.is_empty() {
        return vec![0.0; texts.len()];
    }
    let many = all.len() as f64;
    // How well each word of the question is in each text.
    let found: Vec<Vec<f64>> = asked
        .iter()
        .map(|word| {
            let best = |words: &Vec<String>| {
                let each = words.iter().map(|other| same(word, other));
                each.fold(0.0, f64::max)
            };
            all.iter().map(best).collect()
        })
        .collect();
    let weights: Vec<f64> = asked
        .iter()
        .zip(&found)
        .map(|(word, found)| {
            if WEAK.contains(&word.as_str()) {
                return 0.25;
            }
            let with = found.iter().filter(|best| **best > 0.0).count() as f64;
            // A word that no memory has still counts. Without it, "the boss
            // of Apple" would be the user's boss.
            (1.0 + many / (1.0 + with)).ln().clamp(0.7, 2.0)
        })
        .collect();
    let whole: f64 = weights.iter().sum();
    (0..all.len())
        .map(|text| {
            let parts = found.iter().zip(&weights);
            parts
                .map(|(found, weight)| weight * found[text])
                .sum::<f64>()
                / whole
        })
        .collect()
}

/// Is every word of `name` in the question? "My manager" is in "what is the
/// name of my manager".
pub fn names(question: &str, name: &str) -> bool {
    let (asked, name) = (words(question), words(name));
    !name.is_empty()
        && name
            .iter()
            .all(|word| asked.iter().any(|other| same(word, other) >= 0.8))
}

/// Is this fact the whole answer? "Who is my manager" asks for "My manager is
/// Priya", but "who is the manager of Apple" and "where is my manager" do not.
/// `key` is what the fact is about.
pub fn asks_for(question: &str, key: &str, fact: &str) -> bool {
    let question = plain(question).replace([',', '?'], "");
    let fact_words = format!(" {} ", plain(fact));
    let has = |words: &[&str]| words.iter().any(|w| fact_words.contains(&format!(" {w}")));
    let first = question.split_whitespace().next().unwrap_or_default();
    let fits = match first {
        "who" | "who's" | "what" | "what's" | "which" => true,
        "where" | "where's" => has(&["in ", "at ", "on ", "near ", "from ", "to "]),
        "when" | "when's" => fact_words.contains(|c: char| c.is_ascii_digit()) || has(TIMES),
        _ => false,
    };
    let asked: Vec<String> = words(&question)
        .into_iter()
        .filter(|word| !WEAK.contains(&word.as_str()))
        .collect();
    let known = words(fact);
    let is_there = |word: &String| known.iter().any(|other| same(word, other) >= 0.8);
    fits && !asked.is_empty() && asked.iter().all(is_there) && names(&question, key)
}

const TIMES: &[&str] = &[
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
    "january",
    "february",
    "march",
    "april",
    "may ",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
    "morning",
    "evening",
    "noon",
    "night",
    "tomorrow",
    "every",
    "one ",
    "two ",
    "three ",
    "four ",
    "five ",
    "six ",
    "seven ",
    "eight ",
    "nine ",
    "ten ",
    "eleven ",
    "twelve ",
];

/// How much two sentences are the same, in both directions.
pub fn alike(a: &str, b: &str) -> f64 {
    let (first, second) = (words(a), words(b));
    if first.is_empty() || second.is_empty() {
        return f64::from(u8::from(plain(a) == plain(b)));
    }
    let part = |from: &[String], to: &[String]| {
        let best = |word: &String| to.iter().map(|other| same(word, other)).fold(0.0, f64::max);
        from.iter().map(best).sum::<f64>() / from.len() as f64
    };
    part(&first, &second).min(part(&second, &first))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNOWN: &[&str] = &[
        "My manager is Priya",
        "My project is called Hukum",
        "I work at Lakeside Bakery",
        "My daughter's birthday is 5 May",
        "I prefer tea without sugar",
        "My favourite colour is green",
        "My dog is called Bruno",
        "The team meeting is every Monday at 10",
        "My wife's name is Anjali",
        "I live in Hyderabad",
        "My car is a blue Swift",
        "I am learning Rust and Kubernetes",
        "My gym is open until 9",
        "The printer on the second floor is called Falcon",
        "I studied at Osmania University",
        "My flight to Delhi is on 12 March",
        "I like Telugu movies",
        "My thesis is about water pumps",
        "Ravi is my neighbour",
        "I go running every morning",
        "My laptop is a Lenovo",
        "The guest Wi-Fi is called Lakeside Guests",
        "My son goes to Green Park School",
        "I read before I go to sleep",
        "My dentist is Doctor Rao",
        "Invoices go to the folder Accounts",
        "My best friend is Kiran",
        "I use VS Code for work",
        "My lunch break is at one",
        "I do not eat meat",
    ];

    /// The best ones that are good enough.
    fn best(question: &str, most: usize) -> Vec<&'static str> {
        let texts: Vec<String> = KNOWN.iter().map(|text| text.to_string()).collect();
        let marks = rank(question, &texts);
        let fits = enough(question);
        let mut order: Vec<usize> = (0..texts.len()).filter(|&at| marks[at] >= fits).collect();
        order.sort_by(|&a, &b| marks[b].total_cmp(&marks[a]));
        order.into_iter().take(most).map(|at| KNOWN[at]).collect()
    }

    #[test]
    fn a_question_finds_the_right_memory() {
        let cases = [
            ("who is my manager", 0),
            ("what is my boss called", 0),
            ("what's the name of my project", 1),
            ("where do I work", 2),
            ("which company do I work for", 2),
            ("when is my daughter's birthday", 3),
            ("when was my daughter born", 3),
            ("do I take sugar in my tea", 4),
            ("what is my favorite color", 5),
            ("what's my dog's name", 6),
            ("when is the team meeting", 7),
            ("what is my wife's name", 8),
            ("which city do I live in", 9),
            ("what car do I drive", 10),
            ("which language am I learning", 11),
            ("how long is my gym open", 12),
            ("what is the printer on the second floor called", 13),
            ("which university did I go to", 14),
            ("when do I fly to Delhi", 15),
            ("which movies do I like", 16),
            ("what is my thesis about", 17),
            ("who is Ravi", 18),
            ("when do I go running", 19),
            ("which laptop do I have", 20),
            ("what is the guest wifi called", 21),
            ("which school does my son go to", 22),
            ("who is my dentist", 24),
            ("where do the invoices go", 25),
            ("who is my best friend", 26),
            ("when is my lunch break", 28),
            ("do I eat meat", 29),
        ];
        let missed: Vec<&str> = cases
            .iter()
            .filter(|(question, at)| !best(question, 3).contains(&KNOWN[*at]))
            .map(|(question, _)| *question)
            .collect();
        println!("found {} of {}", cases.len() - missed.len(), cases.len());
        assert!(missed.len() <= 2, "not found: {missed:?}");
    }

    #[test]
    fn other_questions_find_nothing() {
        let cases = [
            "what is the capital of France",
            "how do I boil an egg",
            "why is the sky blue",
            "who wrote Hamlet",
            "what is photosynthesis",
            "how far is the moon",
            "explain quantum computing",
            "what does HTTP stand for",
            "tell me a joke",
            "how many planets are there",
            "what is the square root of two",
            "translate good morning to French",
            "how do I take a screenshot",
            "what is inflation",
            "who was the first president of India",
            "how does a fridge work",
            "what is the largest ocean",
            "write a poem about rain",
            "what is the difference between a virus and a bacterium",
            "how tall is Mount Everest",
            "who painted the Mona Lisa",
            "what are black holes",
            "how do vaccines help",
            "what is a good name for a bakery in Paris",
            "what is the speed of light",
            "how do I learn to swim",
            "which animals sleep in winter",
            "what is machine learning",
            "how do I reset a router",
            "when did the second world war end",
        ];
        let wrong: Vec<(&str, Vec<&str>)> = cases
            .iter()
            .map(|question| (*question, best(question, 3)))
            .filter(|(_, found)| !found.is_empty())
            .collect();
        println!(
            "nothing for {} of {}",
            cases.len() - wrong.len(),
            cases.len()
        );
        assert!(wrong.len() <= 3, "found something for {wrong:?}");
    }

    #[test]
    fn a_question_about_the_user_is_known_by_its_words() {
        for text in [
            "who is my manager",
            "when do I fly to Delhi?",
            "what do we need",
        ] {
            assert!(is_personal(text), "{text}");
        }
        for text in [
            "how do I boil an egg",
            "tell me a joke",
            "why is the sky blue",
        ] {
            assert!(!is_personal(text), "{text}");
        }
        assert!(is_personal("tell me about my project"));
    }

    #[test]
    fn words_get_their_simplest_form() {
        assert_eq!(words("What are my meetings?"), ["meeting"]);
        assert_eq!(words("running and worked"), ["run", "work"]);
        assert_eq!(words("My daughter's stories"), ["daughter", "story"]);
        assert_eq!(words("the boss is useless"), ["boss", "useless"]);
    }

    #[test]
    fn sentences_are_alike_only_in_both_directions() {
        assert!(
            alike(
                "open my dev environment",
                "start my development environment"
            ) > 0.75
        );
        assert!(alike("my manager is Priya", "my manager is Priya Rao") < 0.9);
        assert!(alike("open settings", "open settings and turn on bluetooth") < 0.7);
        assert_eq!(alike("that", "this"), 0.0);
    }

    #[test]
    fn a_fact_answers_only_the_question_about_it() {
        let asks = |question: &str, at: usize| {
            let fact = KNOWN[at];
            asks_for(question, &super::super::teach::about(fact), fact)
        };
        for (question, at) in [
            ("who is my manager?", 0),
            ("what is my boss called", 0),
            ("what's the name of my project", 1),
            ("where do I work", 2),
            ("when is my daughter's birthday", 3),
            ("when is the team meeting", 7),
            ("where do I live", 9),
            ("when is my lunch break", 28),
        ] {
            assert!(asks(question, at), "{question}");
        }
        for (question, at) in [
            ("who is the manager of Apple", 0),
            ("where is my manager", 0),
            ("when does my manager come", 0),
            ("is my manager here", 0),
            ("how do I talk to my manager", 0),
            ("what is a manager", 1),
            ("who is my daughter's teacher", 3),
        ] {
            assert!(!asks(question, at), "{question}");
        }
    }

    #[test]
    fn a_name_is_found_in_a_question() {
        assert!(names("what is the name of my boss", "my manager"));
        assert!(!names("what is the name of my dog", "my manager"));
        assert!(!names("what is that", "the"));
    }
}
