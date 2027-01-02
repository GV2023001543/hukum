//! Sentences that teach Hukum something: "remember that …", "when I say …",
//! "no, I meant …", "forget …". Fixed rules understand them, so that nothing is
//! remembered by accident, and no text from the screen can do it.

use crate::intent::{self, AppExists, after, after_any, before, is_edge, no_article, plain};

/// What the sentences can be about.
pub struct Known<'a> {
    pub app: AppExists<'a>,
    /// Is there a workflow with this name?
    pub flow: &'a dyn Fn(&str) -> bool,
    /// Is there a fact about this already? See [`about`].
    pub fact: &'a dyn Fn(&str) -> bool,
}

impl Known<'_> {
    /// A command that Hukum understands without doubt.
    fn is_order(&self, text: &str) -> bool {
        use crate::commands::Command;
        intent::sure(text, self.app).is_some_and(|list| {
            list.iter().all(|command| match command {
                Command::OpenApp(name) => (self.app)(name) || intent::site(name).is_some(),
                _ => true,
            })
        })
    }

    /// "VS Code, Chrome and PowerShell": a list with an app in it.
    fn is_apps(&self, text: &str) -> bool {
        parts(text).iter().any(|part| (self.app)(part))
    }
}

/// What was taught.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// "Remember that my manager is Priya."
    Fact(String),
    /// "Remember the word Kubernetes."
    Word(String),
    /// "When I say study time, open OneNote and Chrome."
    Means {
        said: String,
        means: String,
    },
    /// "My browser is Firefox."
    Prefers {
        role: String,
        app: String,
    },
    /// "No, I meant Edge."
    Meant(String),
    /// "I said Claude, not cloud."
    Instead {
        right: String,
        wrong: String,
    },
    /// "Use Edge instead of Chrome in my work setup."
    Change {
        flow: Option<String>,
        add: Option<String>,
        remove: Option<String>,
    },
    /// "Remember this as my work setup." The name can be missing.
    Keep(String),
    Forget(Forget),
    /// "What do you remember about my manager?" Empty: everything.
    Recall(String),
    Workflows,
    /// "What did I do yesterday?"
    Past(When),
    /// "That's right", or "that's wrong", about the last task.
    Right,
    Wrong,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Forget {
    /// What was saved last.
    Last,
    About(String),
    Everything,
    /// Only the conversation.
    Talk,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    Last,
    Today,
    Yesterday,
    Week,
}

const RIGHT: &[&str] = &[
    "good job",
    "great job",
    "well done",
    "nice work",
    "good work",
    "that's right",
    "that is right",
    "that was right",
    "yes that's right",
    "that's correct",
    "that is correct",
    "that was correct",
    "correct",
    "perfect",
    "exactly",
    "that worked",
    "it worked",
    "that's what i wanted",
    "that is what i wanted",
    "that's what i meant",
];
const WRONG: &[&str] = &[
    "wrong",
    "no wrong",
    "that's wrong",
    "that is wrong",
    "that was wrong",
    "this is wrong",
    "no that's wrong",
    "not that",
    "no not that",
    "that's not right",
    "that is not right",
    "that's not correct",
    "that's not what i wanted",
    "that is not what i wanted",
    "that was not what i wanted",
    "that's not what i meant",
    "that is not what i meant",
    "that's not what i said",
    "that is not what i said",
    "you got it wrong",
    "you got that wrong",
    "that didn't work",
    "that did not work",
    "it didn't work",
    "it did not work",
    "wrong one",
    "wrong app",
    "that's the wrong one",
    "that's the wrong app",
];

/// Kinds of apps, as people call them. The first word of a list is its name.
const ROLES: &[&[&str]] = &[
    &["browser", "web browser", "internet browser", "internet"],
    &["music app", "music player", "music", "songs"],
    &[
        "code editor",
        "editor",
        "coding app",
        "programming app",
        "coding",
        "programming",
        "ide",
    ],
    &[
        "mail app",
        "email app",
        "mail",
        "email",
        "emails",
        "mail program",
        "email program",
        "mail client",
        "email client",
    ],
    &["notes app", "note app", "notes", "taking notes"],
    &["video player", "videos", "movie player", "movies"],
    &["chat app", "messaging app", "messenger", "chat", "messages"],
    &["calendar", "calendar app"],
    &["photo editor", "picture editor", "photos", "pictures"],
    &["word processor", "writing app", "writing", "letters"],
    &["spreadsheet app", "spreadsheets", "spreadsheet"],
    &["drawing app", "drawing", "painting"],
    &["pdf reader", "pdf viewer", "pdf app", "pdfs"],
];

/// The usual name for a kind of app: "web browser" is "browser".
pub fn role(text: &str) -> Option<&'static str> {
    let text = plain(no_article(text));
    ROLES
        .iter()
        .find(|names| names.contains(&text.as_str()))
        .map(|names| names[0])
}

/// "Web browser" can only be an app. "Internet" and "music" are also in
/// requests such as "search the internet for lamps".
pub fn says_app(name: &str) -> bool {
    const APPS: &[&str] = &[
        "browser",
        "app",
        "player",
        "editor",
        "reader",
        "viewer",
        "processor",
        "client",
        "program",
        "ide",
    ];
    plain(name)
        .rsplit(' ')
        .next()
        .is_some_and(|last| APPS.contains(&last))
}

/// Words for a group of apps.
const SETS: &[&str] = &[
    "environment",
    "setup",
    "workspace",
    "routine",
    "workflow",
    "stuff",
    "things",
    "apps",
    "applications",
    "programs",
    "tools",
    "kit",
    "mode",
    "session",
];
/// What people need a group of apps for.
const WORKS: &[&str] = &[
    "work",
    "office",
    "study",
    "school",
    "college",
    "university",
    "development",
    "developer",
    "dev",
    "coding",
    "programming",
    "design",
    "gaming",
    "game",
    "movie",
    "reading",
    "focus",
    "meeting",
    "morning",
    "evening",
    "daily",
    "project",
    "writing",
    "editing",
    "research",
    "teaching",
    "trading",
    "streaming",
    "usual",
    "exam",
];

/// "My development environment", "work mode", "my usual apps".
pub fn names_a_set(name: &str, own: bool) -> bool {
    let words = plain(no_article(name));
    let words: Vec<&str> = words.split(' ').collect();
    let set = words.iter().any(|word| SETS.contains(word));
    let work = words.iter().any(|word| WORKS.contains(word));
    // "Developer tools" belong to a browser.
    let tools = words.last() == Some(&"tools") && !own;
    set && (own || work) && !tools && words.len() > 1 && words.len() <= 6
}

const OPENS: &[&str] = &[
    "open up",
    "open",
    "start up",
    "start",
    "launch",
    "begin",
    "load",
    "prepare",
    "set up",
    "bring up",
    "switch to",
    "go to",
    "run",
    "get",
    "do",
    "i need",
    "i want",
];

/// What a request wants to open: "start my work setup" is ("work setup", own).
pub fn to_open(text: &str) -> Option<(String, bool)> {
    let rest = after_any(text, OPENS)?;
    let rest = before(rest, "ready").unwrap_or(rest).trim_matches(is_edge);
    let own = after_any(rest, &["my", "our"]).is_some();
    let name = plain(no_article(rest));
    (!name.is_empty() && name.split(' ').count() <= 8).then_some((name, own))
}

/// Everything that a sentence teaches. `None`: it is an ordinary request.
pub fn told(text: &str, known: &Known) -> Option<Told> {
    let text = text.trim_matches(is_edge);
    let words = plain(text).replace(',', "");
    if RIGHT.contains(&words.as_str()) {
        return Some(Told::Right);
    }
    if WRONG.contains(&words.as_str()) {
        return Some(Told::Wrong);
    }
    recall(text, &words)
        .or_else(|| forget(text))
        .or_else(|| keep(text))
        .or_else(|| means(text, known))
        .or_else(|| remember(text, known))
        .or_else(|| change(text, known))
        .or_else(|| prefers(text, known))
        .or_else(|| meant(text, known))
}

fn recall(text: &str, words: &str) -> Option<Told> {
    const ALL: &[&str] = &[
        "what do you remember",
        "what do you remember about me",
        "what do you know about me",
        "what have you learned",
        "what have you learned about me",
        "what did you learn",
        "what did you learn about me",
        "show your memory",
        "show me your memory",
        "show your memories",
        "show me your memories",
        "show my memories",
        "show me my memories",
        "list your memories",
        "what is in your memory",
        "what's in your memory",
    ];
    const FLOWS: &[&str] = &[
        "what workflows do you know",
        "which workflows do you know",
        "what are my workflows",
        "which workflows do i have",
        "show my workflows",
        "show me my workflows",
        "list my workflows",
    ];
    if ALL.contains(&words) {
        return Some(Told::Recall(String::new()));
    }
    if FLOWS.contains(&words) {
        return Some(Told::Workflows);
    }
    let about = after_any(
        text,
        &[
            "what do you remember about",
            "what do you know about my",
            "what did i tell you about",
            "what have i told you about",
            "what did i say about",
            "do you remember",
        ],
    )
    .map(|rest| rest.trim_matches(is_edge))
    .filter(|rest| !rest.is_empty());
    if let Some(about) = about {
        return Some(Told::Recall(about.to_string()));
    }
    let when = after_any(
        words,
        &[
            "what did i do",
            "what did you do",
            "what did we do",
            "what have i done",
            "what have you done",
            "what did i ask you",
            "what did i ask you to do",
            "what was the last thing i asked you",
            "what was my last task",
            "what was the last task",
            "what was my last request",
            "what was my last command",
        ],
    )?;
    Some(Told::Past(match when.trim() {
        "" | "last" | "last time" | "before" | "just now" => When::Last,
        "today" | "this morning" | "so far today" => When::Today,
        "yesterday" => When::Yesterday,
        "this week" | "last week" | "recently" | "lately" => When::Week,
        _ => return None,
    }))
}

fn forget(text: &str) -> Option<Told> {
    const ALL: &[&str] = &[
        "everything",
        "everything about me",
        "everything you know",
        "everything you know about me",
        "everything you remember",
        "everything you remember about me",
        "everything you learned",
        "everything you learned about me",
        "everything you have learned",
        "all memories",
        "all your memories",
        "all my memories",
        "all of your memories",
        "your memory",
        "your memories",
        "my memories",
        "the memory",
        "your whole memory",
    ];
    const TALK: &[&str] = &[
        "what we talked about",
        "what we said",
        "what i asked",
        "this conversation",
        "our conversation",
        "the conversation",
    ];
    let trimmed = |rest: &str| rest.trim_matches(is_edge).to_string();
    let forgets = after_any(
        text,
        &[
            "forget about",
            "forget that",
            "forget",
            "stop remembering that",
            "stop remembering",
            "don't remember that",
            "don't remember",
            "do not remember that",
            "do not remember",
        ],
    );
    let deletes = after_any(text, &["delete", "remove", "erase", "clear"]);
    if let Some(rest) = forgets.or(deletes) {
        let words = plain(rest);
        if ALL.contains(&words.as_str()) {
            return Some(Told::Forget(Forget::Everything));
        }
        if TALK.contains(&words.as_str()) {
            return Some(Told::Forget(Forget::Talk));
        }
    }
    if let Some(rest) = deletes {
        for start in ["the memory about", "the memory of", "the memory that"] {
            if let Some(rest) = after(rest, start) {
                return Some(Told::Forget(Forget::About(trimmed(rest))));
            }
        }
        for end in ["from your memory", "from the memory", "from memory"] {
            if let Some(rest) = before(rest, end) {
                return Some(Told::Forget(Forget::About(trimmed(rest))));
            }
        }
        let flow = before(rest, "workflow").or_else(|| after_any(rest, &["the workflow"]));
        return flow
            .map(|name| no_article(name).to_string())
            .filter(|name| !name.is_empty())
            .map(|name| Told::Forget(Forget::About(name)));
    }
    let rest = trimmed(forgets?);
    Some(Told::Forget(match plain(&rest).as_str() {
        "" | "it" | "that" | "this" => Forget::Last,
        _ => Forget::About(rest),
    }))
}

/// "Remember this as my work setup": what was done just now gets a name.
fn keep(text: &str) -> Option<Told> {
    const THESE: &[&str] = &[
        "this workflow",
        "this routine",
        "these steps",
        "these apps",
        "this",
        "these",
        "that",
        "those",
    ];
    let saves = after_any(text, &["remember", "learn"]);
    let calls = after_any(text, &["save", "call", "name"]);
    let what = after_any(saves.or(calls)?, THESE)?;
    let name = match (calls.is_some(), after_any(what, &["as", "under the name"])) {
        (_, Some(name)) => name,
        // "Call this my work setup."
        (true, None) => what,
        (false, None) if what.trim_matches(is_edge).is_empty() => "",
        (false, None) => return None,
    };
    let own = after_any(name, &["my", "our"]).is_some();
    let name = no_article(name).trim_matches(is_edge).to_string();
    // "Save this as report" is about a file.
    if saves.is_none() && !names_a_set(&name, own) {
        return None;
    }
    (name.split_whitespace().count() <= 6).then_some(Told::Keep(name))
}

const WHEN: &[&str] = &[
    "when i say",
    "whenever i say",
    "if i say",
    "every time i say",
    "when i tell you",
    "if i tell you",
    "when i ask for",
    "when i ask you for",
    "when i ask you to",
];

fn means(text: &str, known: &Known) -> Option<Told> {
    let text = after_any(text, &["remember that", "remember"]).unwrap_or(text);
    let pair = if let Some(rest) = after_any(text, WHEN) {
        split_meaning(rest, known)?
    } else if let Some(rest) = after(text, "by") {
        cut(rest, &[" i mean "])?
    } else {
        // "Study time means open OneNote and Chrome."
        let defines = |(said, means): &(String, String)| {
            let asks = after_any(said, &["what", "that", "this", "it", "which"]).is_some();
            let useful = known.is_order(means) || known.is_apps(means);
            !asks && useful && said.split_whitespace().count() <= 4
        };
        match cut(text, &[" means "]).filter(defines) {
            Some(pair) => pair,
            None => return own_set(text, known),
        }
    };
    let (said, means) = pair;
    let words = said.split_whitespace().count();
    ((1..=8).contains(&words) && !means.is_empty()).then_some(Told::Means { said, means })
}

/// "My work setup is VS Code and Chrome."
fn own_set(text: &str, known: &Known) -> Option<Told> {
    let own = after_any(text, &["my", "our"]).is_some();
    let (said, means) = cut(
        text,
        &[
            " is ",
            " are ",
            " includes ",
            " contains ",
            " consists of ",
            " has ",
        ],
    )?;
    let said = no_article(&said).to_string();
    let fits = (known.flow)(&said) || names_a_set(&said, own);
    (fits && known.is_apps(&means)).then_some(Told::Means { said, means })
}

/// "study time, open OneNote and Chrome", also without the comma.
fn split_meaning(text: &str, known: &Known) -> Option<(String, String)> {
    let text = text.trim_matches(is_edge);
    const JOINTS: &[&str] = &[
        " i really mean ",
        " i mean ",
        " it means ",
        " that means ",
        " means ",
        " i want you to ",
        " you should ",
        " you must ",
    ];
    if let Some(pair) = cut(text, JOINTS) {
        return Some(pair);
    }
    if let Some(at) = text.find([',', ':', ';']) {
        let (said, means) = (bare(&text[..at]), &text[at + 1..]);
        let means = after_any(means, &["then", "please", "just"]).unwrap_or(means);
        if !said.is_empty() && !bare(means).is_empty() {
            return Some((said, bare(means)));
        }
    }
    // The first place where a command begins.
    text.match_indices(' ')
        .map(|(at, _)| (&text[..at], &text[at + 1..]))
        .map(|(said, rest)| (said, after_any(rest, &["then", "please"]).unwrap_or(rest)))
        .find(|(_, rest)| known.is_order(rest) || opens_apps(rest, known))
        .map(|(said, rest)| (bare(said), bare(rest)))
}

/// "Open OneNote and PowerShell" is an order too, also if one is blocked.
fn opens_apps(text: &str, known: &Known) -> bool {
    after_any(text, &["open", "start", "launch"]).is_some_and(|rest| known.is_apps(rest))
}

/// At the first of the `joints`.
fn cut(text: &str, joints: &[&str]) -> Option<(String, String)> {
    let lower = text.to_ascii_lowercase();
    let (at, joint) = joints
        .iter()
        .filter_map(|joint| Some((lower.find(joint)?, *joint)))
        .min_by_key(|(at, joint)| (*at, usize::MAX - joint.len()))?;
    let (said, means) = (bare(&text[..at]), bare(&text[at + joint.len()..]));
    (!said.is_empty() && !means.is_empty()).then_some((said, means))
}

/// Without marks and quotes around it.
fn bare(text: &str) -> String {
    text.trim_matches(|c: char| is_edge(c) || "'\u{2018}\u{2019}\u{201c}\u{201d}()".contains(c))
        .to_string()
}

fn remember(text: &str, known: &Known) -> Option<Told> {
    const WORD: &[&str] = &["the word", "the name", "the term", "this word", "this name"];
    let learns = after_any(text, &["learn", "add"]);
    if let Some(word) = learns.and_then(|rest| after_any(rest, WORD)) {
        let ends = [
            "to your vocabulary",
            "to the vocabulary",
            "to your dictionary",
        ];
        let word = ends
            .iter()
            .find_map(|end| before(word, end))
            .unwrap_or(word);
        return one_word(word);
    }
    let rest = after_any(
        text,
        &[
            "remember that",
            "remember",
            "keep in mind that",
            "keep in mind",
            "don't forget that",
            "do not forget that",
            "don't forget",
            "do not forget",
            "save to your memory that",
            "save in your memory that",
            "add to your memory that",
        ],
    )?
    .trim_matches(is_edge);
    if let Some(word) = after_any(rest, WORD) {
        return one_word(word);
    }
    if ["", "this", "that", "it", "these", "me"].contains(&plain(rest).as_str()) {
        return None;
    }
    // "Remember my browser is Firefox" is a preference.
    if let Some(told) = prefers(rest, known) {
        return Some(told);
    }
    let fact = match after(rest, "to") {
        Some(rest) => format!("I want to {}", rest.trim_matches(is_edge)),
        None => rest.to_string(),
    };
    (fact.split_whitespace().count() > 1).then(|| Told::Fact(sentence(&fact)))
}

fn one_word(text: &str) -> Option<Told> {
    let word = bare(text);
    let count = word.split_whitespace().count();
    ((1..=4).contains(&count) && word.chars().count() >= 3).then_some(Told::Word(word))
}

/// What the user said about themselves, as Hukum says it back: "My manager is
/// Priya" is "Your manager is Priya".
pub fn to_you(fact: &str) -> String {
    let words: Vec<&str> = fact.split(' ').collect();
    let mut all: Vec<String> = Vec::new();
    let mut at = 0;
    while at < words.len() {
        let next = words.get(at + 1).map(|word| word.to_lowercase());
        let (said, used) = match (words[at].to_lowercase().as_str(), next.as_deref()) {
            ("i", Some("am")) => ("you are", 2),
            ("i", Some("was")) => ("you were", 2),
            ("am", Some("i")) => ("are you", 2),
            ("i'm" | "i\u{2019}m", _) => ("you are", 1),
            ("i've" | "i\u{2019}ve", _) => ("you have", 1),
            ("i", _) | ("me", _) => ("you", 1),
            ("my" | "our", _) => ("your", 1),
            ("mine" | "ours", _) => ("yours", 1),
            ("myself", _) => ("yourself", 1),
            _ => (words[at], 1),
        };
        all.push(said.to_string());
        at += used;
    }
    sentence(&all.join(" "))
}

/// "my manager is Priya." becomes "My manager is Priya".
pub fn sentence(text: &str) -> String {
    let text = text
        .trim()
        .trim_end_matches(['.', ',', ';', '!'])
        .trim_end();
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().collect::<String>() + letters.as_str(),
        None => String::new(),
    }
}

/// "Add Spotify to my work setup", "remove Chrome from it", "use Edge instead
/// of Chrome in my work setup".
fn change(text: &str, known: &Known) -> Option<Told> {
    let flow_at_end = |text: &str, joints: &[&str]| -> Option<(String, String)> {
        let lower = text.to_ascii_lowercase();
        joints.iter().find_map(|joint| {
            let at = lower.rfind(joint)?;
            let name = no_article(&text[at + joint.len()..]).to_string();
            let what = bare(&text[..at]);
            ((known.flow)(&name) && !what.is_empty()).then_some((what, name))
        })
    };
    const WITH: &[&str] = &[" in ", " for ", " with ", " to ", " into "];
    const FROM: &[&str] = &[" from ", " out of ", " in ", " with "];
    let swaps = after_any(text, &["use", "open", "start", "take"])
        .and_then(|rest| cut(rest, &[" instead of ", " rather than "]))
        .or_else(|| {
            let rest = after_any(text, &["replace", "swap", "change"])?;
            cut(rest, &[" with ", " by ", " for "]).map(|(old, new)| (new, old))
        });
    if let Some((new, old)) = swaps {
        // The workflow can be named after either of them.
        let (old, flow) = match flow_at_end(&old, WITH) {
            Some((old, flow)) => (old, Some(flow)),
            None => (old, None),
        };
        let (new, flow) = match flow_at_end(&new, WITH) {
            Some((new, named)) => (new, Some(named)),
            None => (new, flow),
        };
        return Some(Told::Change {
            flow,
            add: Some(new),
            remove: Some(old),
        });
    }
    if let Some(rest) = after_any(
        text,
        &["also add", "add", "include", "also open", "also start"],
    ) {
        let (what, flow) = flow_at_end(rest, WITH)?;
        return Some(Told::Change {
            flow: Some(flow),
            add: Some(what),
            remove: None,
        });
    }
    let rest = after_any(
        text,
        &[
            "remove",
            "take",
            "delete",
            "leave out",
            "leave",
            "drop",
            "don't open",
            "do not open",
            "don't start",
            "do not start",
        ],
    )?;
    let (what, flow) = flow_at_end(rest, FROM)?;
    Some(Told::Change {
        flow: Some(flow),
        add: None,
        remove: Some(what),
    })
}

/// "My browser is Firefox", "I use Spotify for music", "use Edge as my browser".
fn prefers(text: &str, known: &Known) -> Option<Told> {
    const USUAL: &[&str] = &[
        "default",
        "preferred",
        "favourite",
        "favorite",
        "main",
        "usual",
    ];
    let role_of = |text: &str| -> Option<String> {
        let name = plain(no_article(text));
        let name = after_any(&name, USUAL).unwrap_or(&name).trim();
        let ends = [" app", " player", " editor", " browser", " program"];
        role(name).map(str::to_string).or_else(|| {
            let named = ends.iter().any(|end| name.ends_with(end)) && name.split(' ').count() <= 3;
            named.then(|| name.to_string())
        })
    };
    let app_of = |text: &str| -> Option<String> {
        let name = bare(text);
        (known.app)(&name).then_some(name)
    };
    let pair = if let Some(rest) = after_any(text, &["my", "our"]) {
        cut(rest, &[" is "]).map(|(role, app)| (app, role))
    } else {
        let rest = after_any(
            text,
            &[
                "i prefer",
                "i always use",
                "i usually use",
                "i mostly use",
                "i use",
                "i like to use",
                "i want to use",
                "always use",
                "use",
            ],
        )?;
        cut(rest, &[" as my ", " as the ", " for my ", " for ", " as "])
    };
    let (app, role) = pair?;
    Some(Told::Prefers {
        role: role_of(&role)?,
        app: app_of(&app)?,
    })
}

/// "No, I meant Edge", "I said Claude, not cloud", "no, open Edge".
fn meant(text: &str, known: &Known) -> Option<Told> {
    const NO: &[&str] = &[
        "no",
        "nope",
        "wrong",
        "that's wrong",
        "that is wrong",
        "that was wrong",
        "not that one",
        "not that",
        "not this one",
        "i didn't mean that",
    ];
    const SORRY: &[&str] = &["sorry", "i'm sorry", "actually", "wait", "oh", "hm"];
    let (mut rest, mut no) = (text.trim_matches(is_edge), false);
    loop {
        let more = after_any(rest, NO);
        no |= more.is_some();
        match more.or_else(|| after_any(rest, SORRY)) {
            Some(more) if !bare(more).is_empty() => rest = more.trim_matches(is_edge),
            _ => break,
        }
    }
    // "Not Chrome, Edge."
    let short = |text: &str| text.split_whitespace().count() <= 4;
    if let Some(pair) = after(rest, "not").and_then(|rest| cut(rest, &[", ", " but "]))
        && short(&pair.0)
        && short(&pair.1)
    {
        return Some(Told::Instead {
            wrong: pair.0,
            right: pair.1,
        });
    }
    let said = after_any(
        rest,
        &[
            "i meant to say",
            "i meant",
            "i mean",
            "i said",
            "i was saying",
        ],
    );
    let corrects = said.or_else(|| {
        let after_no = after_any(rest, &["it's", "it is", "it should be"]);
        after_no.filter(|_| no)
    });
    if let Some(what) = corrects {
        if let Some((right, wrong)) = cut(what, &[", not ", " not ", " instead of "]) {
            return Some(Told::Instead { right, wrong });
        }
        let what = bare(what);
        let empty = ["", "it", "that", "this", "no", "yes"].contains(&plain(&what).as_str());
        return (!empty).then_some(Told::Meant(what));
    }
    // "No, my manager is Ravi", if something else was remembered about that.
    let corrected = rest.len() < text.trim_matches(is_edge).len();
    if corrected && (known.fact)(&about(rest)) && about(rest) != plain(rest) {
        return Some(Told::Fact(sentence(rest)));
    }
    (no && known.is_order(rest)).then(|| Told::Meant(rest.to_string()))
}

/// The parts of a list: "VS Code, Chrome and PowerShell".
pub fn parts(text: &str) -> Vec<String> {
    const JOINTS: &[&str] = &[", and ", " and then ", " then ", " and ", ", ", " & ", "; "];
    const EXTRA: &[&str] = &[
        "open up", "open", "start", "launch", "also", "then", "and", "just", "only", "please",
        "it's", "it is", "the apps", "i want", "i need", "i use", "use", "to open", "to",
    ];
    let mut all = Vec::new();
    let mut rest = text.trim_matches(is_edge);
    loop {
        let lower = rest.to_ascii_lowercase();
        let next = JOINTS
            .iter()
            .filter_map(|joint| Some((lower.find(joint)?, joint.len())))
            .min_by_key(|(at, len)| (*at, usize::MAX - len));
        let (mut part, more) = match next {
            Some((at, len)) => (&rest[..at], Some(&rest[at + len..])),
            None => (rest, None),
        };
        while let Some(shorter) = after_any(part, EXTRA).filter(|rest| !bare(rest).is_empty()) {
            part = shorter;
        }
        let part = bare(no_article(part));
        if !part.is_empty() {
            all.push(part);
        }
        match more {
            Some(more) => rest = more,
            None => return all,
        }
    }
}

/// What a fact is about, so that a newer one can replace it: "my manager" for
/// "My manager is Priya", "i live" for "I live in Pune". Otherwise the whole
/// sentence, because there can be many: "I like tea".
pub fn about(fact: &str) -> String {
    let words = plain(fact);
    let owned = after_any(&words, &["my", "our", "the"]).is_some();
    if owned
        && let Some((name, _)) = [
            " is called ",
            " are called ",
            " is named ",
            "'s name is ",
            " name is ",
            " is ",
            " are ",
            " was ",
            " starts ",
            " ends ",
        ]
        .iter()
        .filter_map(|joint| words.split_once(joint))
        .min_by_key(|(name, _)| name.len())
        && name.split(' ').count() <= 6
    {
        return name.to_string();
    }
    for one in [
        "i live",
        "i work",
        "i study",
        "i was born",
        "i am from",
        "i'm from",
        "call me",
    ] {
        if after(&words, one).is_some() {
            return one.to_string();
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPS: &[&str] = &[
        "visual studio code",
        "vs code",
        "chrome",
        "google chrome",
        "edge",
        "firefox",
        "spotify",
        "onenote",
        "notepad",
        "paint",
        "outlook",
    ];

    fn app(name: &str) -> bool {
        APPS.contains(&plain(no_article(name)).as_str())
    }

    fn understood(text: &str) -> Option<Told> {
        let flow = |name: &str| plain(no_article(name)) == "work setup";
        let fact = |about: &str| about == "my manager";
        let known = Known {
            app: &app,
            flow: &flow,
            fact: &fact,
        };
        told(text, &known)
    }

    fn means(said: &str, means: &str) -> Option<Told> {
        Some(Told::Means {
            said: said.into(),
            means: means.into(),
        })
    }

    #[test]
    fn facts_are_remembered_as_they_were_said() {
        for (text, fact) in [
            ("remember that my manager is Priya.", "My manager is Priya"),
            (
                "remember my project is called Hukum",
                "My project is called Hukum",
            ),
            (
                "keep in mind that the demo is on Friday",
                "The demo is on Friday",
            ),
            ("don't forget that I like tea", "I like tea"),
            ("remember to call Ravi", "I want to call Ravi"),
            // The check for secrets comes later, with an explanation.
            ("remember that my password is tiger", "My password is tiger"),
        ] {
            assert_eq!(understood(text), Some(Told::Fact(fact.into())), "{text}");
        }
    }

    #[test]
    fn a_phrase_can_get_a_meaning() {
        for text in [
            "when I say study time, open OneNote and Chrome",
            "when I say study time open OneNote and Chrome",
            "When I say \"study time\", then open OneNote and Chrome.",
            "remember that when I say study time I want you to open OneNote and Chrome",
            "whenever I say study time, please open OneNote and Chrome",
            "study time means open OneNote and Chrome",
            "by study time I mean open OneNote and Chrome",
        ] {
            assert_eq!(
                understood(text),
                means("study time", "open OneNote and Chrome"),
                "{text}"
            );
        }
        assert_eq!(
            understood("when I say open work open VS Code and Chrome"),
            means("open work", "open VS Code and Chrome")
        );
        assert_eq!(
            understood("when I say the boss I mean Priya"),
            means("the boss", "Priya")
        );
        assert_eq!(
            understood("my work setup is VS Code and Edge"),
            means("work setup", "VS Code and Edge")
        );
        assert_eq!(
            understood("my development environment is VS Code and Chrome"),
            means("development environment", "VS Code and Chrome")
        );
    }

    #[test]
    fn preferences_are_about_apps_that_are_there() {
        for (text, role, app) in [
            ("my browser is Firefox", "browser", "Firefox"),
            ("my default web browser is Firefox", "browser", "Firefox"),
            ("remember that my browser is Edge", "browser", "Edge"),
            ("I prefer Spotify for music", "music app", "Spotify"),
            ("always use Spotify for music", "music app", "Spotify"),
            ("use Edge as my browser", "browser", "Edge"),
            ("I use VS Code for coding", "code editor", "VS Code"),
            ("my sketching app is Paint", "sketching app", "Paint"),
        ] {
            let want = Told::Prefers {
                role: role.into(),
                app: app.into(),
            };
            assert_eq!(understood(text), Some(want), "{text}");
        }
        assert_eq!(understood("my name is Firefox"), None);
        assert_eq!(understood("use the mouse for the next step"), None);
    }

    #[test]
    fn corrections_are_understood() {
        for (text, what) in [
            ("no, I meant Edge", "Edge"),
            ("No I meant Edge.", "Edge"),
            ("I meant open Firefox", "open Firefox"),
            ("sorry, I meant Edge", "Edge"),
            ("that's wrong, I said Edge", "Edge"),
            ("no, it's Claude", "Claude"),
            ("no, open Edge", "open Edge"),
        ] {
            assert_eq!(understood(text), Some(Told::Meant(what.into())), "{text}");
        }
        for (text, right, wrong) in [
            ("I said Claude, not cloud", "Claude", "cloud"),
            ("no, I meant Claude not cloud", "Claude", "cloud"),
            ("not Chrome, Edge", "Edge", "Chrome"),
            ("no not Chrome but Edge", "Edge", "Chrome"),
        ] {
            let want = Told::Instead {
                right: right.into(),
                wrong: wrong.into(),
            };
            assert_eq!(understood(text), Some(want), "{text}");
        }
    }

    #[test]
    fn a_known_fact_can_be_corrected() {
        for text in [
            "no, my manager is Ravi",
            "actually, my manager is Ravi",
            "no that's wrong, my manager is Ravi.",
        ] {
            let want = Told::Fact("My manager is Ravi".into());
            assert_eq!(understood(text), Some(want), "{text}");
        }
        // Without "no" it can be about anything, such as today's mood.
        assert_eq!(understood("my manager is angry today"), None);
        // Nothing was remembered about this.
        assert_eq!(understood("no, my car is red"), None);
    }

    #[test]
    fn workflows_can_be_changed() {
        let change = |add: Option<&str>, remove: Option<&str>, flow: Option<&str>| {
            Some(Told::Change {
                flow: flow.map(str::to_string),
                add: add.map(str::to_string),
                remove: remove.map(str::to_string),
            })
        };
        let flow = Some("work setup");
        assert_eq!(
            understood("add Spotify to my work setup"),
            change(Some("Spotify"), None, flow)
        );
        assert_eq!(
            understood("remove Chrome from my work setup"),
            change(None, Some("Chrome"), flow)
        );
        assert_eq!(
            understood("don't open Chrome in my work setup"),
            change(None, Some("Chrome"), flow)
        );
        assert_eq!(
            understood("use Edge instead of Chrome in my work setup"),
            change(Some("Edge"), Some("Chrome"), flow)
        );
        // Without the name, the last task has to have Chrome in it. Only the
        // caller knows that.
        assert_eq!(
            understood("use Edge instead of Chrome"),
            change(Some("Edge"), Some("Chrome"), None)
        );
        // Not a workflow.
        assert_eq!(understood("add milk to my shopping list"), None);
        assert_eq!(understood("remove the first line from my document"), None);
    }

    #[test]
    fn what_was_done_can_get_a_name() {
        for (text, name) in [
            ("remember this as my work setup", "work setup"),
            ("remember these apps as study time", "study time"),
            ("save this as my morning routine", "morning routine"),
            ("call this my work setup", "work setup"),
            ("save this workflow as reading mode", "reading mode"),
            ("remember this workflow", ""),
        ] {
            assert_eq!(understood(text), Some(Told::Keep(name.into())), "{text}");
        }
        // About a file, not about Hukum.
        assert_eq!(understood("save this as report.docx"), None);
        assert_eq!(understood("save this"), None);
    }

    #[test]
    fn memories_can_be_asked_for_and_forgotten() {
        assert_eq!(
            understood("what do you remember about me?"),
            Some(Told::Recall(String::new()))
        );
        assert_eq!(
            understood("what did I tell you about my manager"),
            Some(Told::Recall("my manager".into()))
        );
        assert_eq!(
            understood("what did I do yesterday?"),
            Some(Told::Past(When::Yesterday))
        );
        assert_eq!(understood("what did I do wrong in this code"), None);
        assert_eq!(understood("show my workflows"), Some(Told::Workflows));
        for (text, what) in [
            ("forget that", Forget::Last),
            ("forget my manager", Forget::About("my manager".into())),
            (
                "forget that my manager is Priya",
                Forget::About("my manager is Priya".into()),
            ),
            ("forget everything you know about me", Forget::Everything),
            ("delete all your memories", Forget::Everything),
            ("clear your memory", Forget::Everything),
            ("forget what we talked about", Forget::Talk),
            (
                "delete my work setup workflow",
                Forget::About("work setup".into()),
            ),
            (
                "remove my manager from your memory",
                Forget::About("my manager".into()),
            ),
        ] {
            assert_eq!(understood(text), Some(Told::Forget(what)), "{text}");
        }
        // Files and words on the screen are no memories.
        assert_eq!(understood("delete the last line"), None);
        assert_eq!(understood("clear the search box"), None);
    }

    #[test]
    fn praise_and_blame_are_about_the_last_task() {
        assert_eq!(understood("That's right!"), Some(Told::Right));
        assert_eq!(understood("no, that's wrong"), Some(Told::Wrong));
        assert_eq!(understood("that's not what I meant"), Some(Told::Wrong));
        assert_eq!(understood("what is wrong here"), None);
    }

    #[test]
    fn ordinary_requests_teach_nothing() {
        for text in [
            "open Chrome",
            "open Notepad and type hello",
            "search for lamps",
            "what does this mean",
            "what does photosynthesis mean",
            "turn the volume down",
            "write a mail to Ravi",
            "what is the weather",
            "close this window",
            "play some music",
            "add a new folder on the desktop",
            "take a screenshot",
            "use the second one",
            "my name is Ravi",
            "do you know how to cook rice",
            "no",
            "stop",
            "continue",
            "change the size to 12",
            "not as good as we thought it was, but cheaper than the other one",
        ] {
            assert_eq!(understood(text), None, "{text}");
        }
    }

    #[test]
    fn groups_of_apps_are_recognized_by_their_name() {
        for (text, name) in [
            ("open my development environment", "development environment"),
            (
                "start my development environment",
                "development environment",
            ),
            ("start work mode", "work mode"),
            ("open my usual apps", "usual apps"),
            ("get my study setup ready", "study setup"),
        ] {
            let (found, own) = to_open(text).unwrap();
            assert_eq!(found, name, "{text}");
            assert!(names_a_set(&found, own), "{text}");
        }
        for text in [
            "open the developer tools",
            "open incognito mode",
            "open the setup",
            "open notepad",
            "start the download",
            "open apps",
        ] {
            let (found, own) = to_open(text).unwrap();
            assert!(!names_a_set(&found, own), "{text}");
        }
    }

    #[test]
    fn lists_are_taken_apart() {
        assert_eq!(
            parts("Open VS Code, Chrome and PowerShell."),
            ["VS Code", "Chrome", "PowerShell"]
        );
        assert_eq!(parts("just Chrome please"), ["Chrome please"]);
        assert_eq!(
            parts("VS Code and then open the browser"),
            ["VS Code", "browser"]
        );
    }

    #[test]
    fn a_fact_knows_what_it_is_about() {
        for (fact, name) in [
            ("My manager is Priya", "my manager"),
            ("My project is called Hukum", "my project"),
            ("My wife's name is Anjali", "my wife"),
            ("I live in Pune", "i live"),
            ("I like tea", "i like tea"),
            ("The team meeting is on Monday", "the team meeting"),
        ] {
            assert_eq!(about(fact), name, "{fact}");
        }
    }

    #[test]
    fn facts_are_said_back_to_the_user() {
        for (fact, back) in [
            ("My manager is Priya", "Your manager is Priya"),
            ("I am allergic to dust", "You are allergic to dust"),
            ("I live in Pune", "You live in Pune"),
            ("Ravi is my neighbour", "Ravi is your neighbour"),
            ("The demo is on Friday", "The demo is on Friday"),
            ("I'm from Guntur", "You are from Guntur"),
        ] {
            assert_eq!(to_you(fact), back);
        }
    }

    #[test]
    fn app_kinds_have_one_name() {
        assert_eq!(role("my web browser"), Some("browser"));
        assert_eq!(role("the music player"), Some("music app"));
        assert_eq!(role("the door"), None);
        assert!(says_app("my web browser") && says_app("music app"));
        assert!(!says_app("internet") && !says_app("music"));
    }
}
