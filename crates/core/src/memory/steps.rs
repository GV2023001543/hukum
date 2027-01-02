//! Steps are kept as commands in words: "open Visual Studio Code". Each time
//! they are read again by the same rules as a request, so the usual checks
//! apply to them. There is no way to keep a place on the screen or a text.

use super::teach::parts;
use crate::commands::{Command, Direction, Folder, Volume, WindowChange};
use crate::intent::{self, AppExists, plain};

/// The command in words, if it may be part of a workflow.
pub fn words(command: &Command) -> Option<String> {
    let place = |folder: &Folder| match folder {
        Folder::Music => "music folder".to_string(),
        other => format!("{other:?}"),
    };
    Some(match command {
        Command::OpenApp(name) => format!("open {name}"),
        Command::CloseApp(name) => format!("close {name}"),
        Command::OpenFolder(folder) => format!("open {}", place(folder)),
        Command::OpenSettings(page) => format!("open {} settings", page.label()),
        Command::OpenUrl(url) => format!("open {url}"),
        Command::OpenFile { name, place: None } => format!("open the file {name}"),
        Command::OpenFile {
            name,
            place: Some(folder),
        } => format!("open the file {name} in {}", place(folder)),
        Command::Search(what) => format!("search for {what}"),
        Command::Click(name) => format!("click {name}"),
        Command::Press(keys) => format!("press {}", keys.label),
        Command::Scroll(Direction::Up) => "scroll up".into(),
        Command::Scroll(Direction::Down) => "scroll down".into(),
        Command::ScrollToEnd(Direction::Up) => "scroll to the top".into(),
        Command::ScrollToEnd(Direction::Down) => "scroll to the bottom".into(),
        Command::Volume(Volume::Up) => "volume up".into(),
        Command::Volume(Volume::Down) => "volume down".into(),
        Command::Volume(Volume::Mute) => "mute".into(),
        Command::Volume(Volume::Unmute) => "unmute".into(),
        Command::Volume(Volume::To(level)) => format!("set the volume to {level}"),
        Command::Window(WindowChange::Minimize) => "minimize window".into(),
        Command::Window(WindowChange::Maximize) => "maximize window".into(),
        Command::Window(WindowChange::Close) => "close window".into(),
        Command::RunProject => "run my project".into(),
        // Typed text is private, a number belongs to one list, and a folder
        // can be made only once.
        Command::Type(_)
        | Command::ClickNumber(_)
        | Command::ShowNumbers
        | Command::CreateFolder { .. }
        | Command::Time
        | Command::Date
        | Command::Battery
        | Command::Answer(_) => return None,
    })
}

/// It starts something, and does not depend on the step before.
pub fn is_independent(command: &Command) -> bool {
    matches!(
        command,
        Command::OpenApp(_)
            | Command::OpenFolder(_)
            | Command::OpenSettings(_)
            | Command::OpenUrl(_)
            | Command::OpenFile { .. }
            | Command::Volume(_)
    )
}

/// What an app name leads to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// With its full name.
    App(String),
    /// Hukum never opens it, such as a terminal.
    Blocked,
    Unknown,
}

/// One part of what the user said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Step(String),
    Blocked(String),
    Unknown(String),
}

/// "VS Code, Chrome and PowerShell", "open VS Code and turn the sound off":
/// the steps, and what cannot be one.
pub fn read(text: &str, app: AppExists, find: &dyn Fn(&str) -> Found) -> Vec<Part> {
    // The rules know the whole sentence, such as "open Bits and Bobs".
    let whole = intent::sure(text, app).filter(|list| {
        list.iter().all(|command| match command {
            Command::OpenApp(name) => matches!(find(name), Found::App(_)),
            _ => true,
        })
    });
    if let Some(list) = whole {
        let steps: Option<Vec<Part>> = list
            .iter()
            .map(|command| match command {
                Command::OpenApp(name) => match find(name) {
                    Found::App(full) => Some(Part::Step(format!("open {full}"))),
                    _ => None,
                },
                other => words(other).map(Part::Step),
            })
            .collect();
        if let Some(steps) = steps {
            return steps;
        }
    }
    let mut all = Vec::new();
    for part in parts(text) {
        match one(&part, app, find) {
            Part::Unknown(_) => match several(&part, find) {
                Some(more) => all.extend(more),
                None => all.push(Part::Unknown(part)),
            },
            known => all.push(known),
        }
    }
    all.dedup();
    all
}

fn one(part: &str, app: AppExists, find: &dyn Fn(&str) -> Found) -> Part {
    match find(part) {
        Found::App(full) => return Part::Step(format!("open {full}")),
        Found::Blocked => return Part::Blocked(part.to_string()),
        Found::Unknown => {}
    }
    // A folder, a website, a page of Settings, or another command.
    for text in [format!("open {part}"), part.to_string()] {
        let list = intent::sure(&text, app).unwrap_or_default();
        if let [command] = &list[..] {
            let step = match command {
                Command::OpenApp(name) => {
                    intent::site(name).map(|(_, address)| format!("open {address}"))
                }
                other => words(other),
            };
            if let Some(step) = step {
                return Part::Step(step);
            }
        }
    }
    Part::Unknown(part.to_string())
}

/// Spoken lists often have no commas: "VS Code Chrome". Only if every word
/// belongs to a name.
fn several(part: &str, find: &dyn Fn(&str) -> Found) -> Option<Vec<Part>> {
    let words: Vec<&str> = part.split_whitespace().collect();
    if !(2..=12).contains(&words.len()) {
        return None;
    }
    let (mut all, mut at) = (Vec::new(), 0);
    while at < words.len() {
        let most = (words.len() - at).min(4);
        let (found, used) = (1..=most).rev().find_map(|count| {
            let name = words[at..at + count].join(" ");
            match find(&name) {
                Found::App(full) => Some((Part::Step(format!("open {full}")), count)),
                Found::Blocked => Some((Part::Blocked(name), count)),
                Found::Unknown => None,
            }
        })?;
        all.push(found);
        at += used;
    }
    Some(all)
}

/// "VS Code, Chrome and Spotify".
pub fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [only] => only.clone(),
        [all @ .., last] => format!("{} and {last}", all.join(", ")),
    }
}

/// A step for people: "Visual Studio Code" for "open Visual Studio Code".
pub fn shown(step: &str) -> String {
    opens(step).unwrap_or(step).to_string()
}

/// What a step opens.
pub fn opens(step: &str) -> Option<&str> {
    let rest = intent::after(step, "open").map(str::trim);
    rest.filter(|rest| !rest.is_empty())
}

/// "open Notepad and Paint", or "open Notepad, mute and scroll down".
pub fn in_words(steps: &[String]) -> String {
    let opened: Option<Vec<String>> = steps
        .iter()
        .map(|step| opens(step).map(str::to_string))
        .collect();
    match opened {
        Some(names) if !names.is_empty() => format!("open {}", listed(&names)),
        _ => listed(steps),
    }
}

/// Do two steps do the same?
pub fn is_same(a: &str, b: &str) -> bool {
    plain(a) == plain(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{SettingsPage, parse_keys};

    const APPS: &[(&str, &str)] = &[
        ("vs code", "Visual Studio Code"),
        ("visual studio code", "Visual Studio Code"),
        ("chrome", "Google Chrome"),
        ("google chrome", "Google Chrome"),
        ("spotify", "Spotify"),
    ];

    fn find(name: &str) -> Found {
        let name = plain(name);
        if ["powershell", "terminal"].contains(&name.as_str()) {
            return Found::Blocked;
        }
        APPS.iter()
            .find(|(short, _)| *short == name)
            .map_or(Found::Unknown, |(_, full)| Found::App(full.to_string()))
    }

    fn app(name: &str) -> bool {
        matches!(find(name), Found::App(_))
    }

    fn step(text: &str) -> Part {
        Part::Step(text.into())
    }

    #[test]
    fn every_step_is_read_back_as_the_same_command() {
        let commands = [
            Command::OpenApp("Visual Studio Code".into()),
            Command::CloseApp("Spotify".into()),
            Command::OpenFolder(Folder::Downloads),
            Command::OpenFolder(Folder::Documents),
            Command::OpenFolder(Folder::Desktop),
            Command::OpenFolder(Folder::Pictures),
            Command::OpenFolder(Folder::Music),
            Command::OpenFolder(Folder::Videos),
            Command::OpenSettings(SettingsPage::BLUETOOTH),
            Command::OpenSettings(SettingsPage::WIFI),
            Command::OpenSettings(SettingsPage::DISPLAY),
            Command::OpenSettings(SettingsPage::named("sound").unwrap()),
            Command::OpenSettings(SettingsPage::named("storage").unwrap()),
            Command::OpenSettings(SettingsPage::named("installed apps").unwrap()),
            Command::OpenUrl("https://github.com/".into()),
            Command::OpenFile {
                name: "budget 2026.xlsx".into(),
                place: Some(Folder::Documents),
            },
            Command::OpenFile {
                name: "notes.txt".into(),
                place: None,
            },
            Command::Search("weather in Pune".into()),
            Command::Click("Save As".into()),
            Command::Press(parse_keys("ctrl+s").unwrap()),
            Command::Press(parse_keys("alt+left").unwrap()),
            Command::Scroll(Direction::Up),
            Command::Scroll(Direction::Down),
            Command::ScrollToEnd(Direction::Up),
            Command::ScrollToEnd(Direction::Down),
            Command::Volume(Volume::Up),
            Command::Volume(Volume::Down),
            Command::Volume(Volume::Mute),
            Command::Volume(Volume::Unmute),
            Command::Volume(Volume::To(30)),
            Command::Window(WindowChange::Minimize),
            Command::Window(WindowChange::Maximize),
            Command::Window(WindowChange::Close),
            Command::RunProject,
        ];
        for command in commands {
            let words = words(&command).unwrap();
            assert_eq!(intent::sure(&words, &app), Some(vec![command]), "{words}");
        }
    }

    #[test]
    fn typed_text_is_never_a_step() {
        assert_eq!(words(&Command::Type("my secret".into())), None);
        assert_eq!(words(&Command::ClickNumber(3)), None);
    }

    #[test]
    fn the_users_list_becomes_steps() {
        assert_eq!(
            read("Open VS Code, Chrome and PowerShell.", &app, &find),
            [
                step("open Visual Studio Code"),
                step("open Google Chrome"),
                Part::Blocked("PowerShell".into()),
            ]
        );
        // A spoken list without commas.
        assert_eq!(
            read("VS Code Chrome and Spotify", &app, &find),
            [
                step("open Visual Studio Code"),
                step("open Google Chrome"),
                step("open Spotify"),
            ]
        );
        assert_eq!(
            read("VS Code, the downloads folder and GitHub", &app, &find),
            [
                step("open Visual Studio Code"),
                step("open Downloads"),
                step("open https://github.com/"),
            ]
        );
        assert_eq!(
            read("Chrome and blender", &app, &find),
            [step("open Google Chrome"), Part::Unknown("blender".into())]
        );
        assert_eq!(
            read("open Chrome and set the volume to 30", &app, &find),
            [step("open Google Chrome"), step("set the volume to 30")]
        );
    }

    #[test]
    fn names_are_shown_like_a_person_says_them() {
        let names = |list: &[&str]| listed(&list.iter().map(|n| n.to_string()).collect::<Vec<_>>());
        assert_eq!(names(&["a"]), "a");
        assert_eq!(names(&["a", "b", "c"]), "a, b and c");
        assert_eq!(shown("open Spotify"), "Spotify");
        assert_eq!(shown("mute"), "mute");
    }
}
