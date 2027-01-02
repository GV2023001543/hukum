//! Turns text into one built-in command (PRD section 8). No AI, no guessing:
//! text that is not a known command is an error.

use crate::types::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    OpenApp(String),
    OpenFolder(Folder),
    OpenSettings(SettingsPage),
    OpenUrl(String),
    Click(String),
    /// Only valid right after "show numbers".
    ClickNumber(usize),
    Type(String),
    Press(KeyCombo),
    Scroll(Direction),
    /// To the top or the bottom.
    ScrollToEnd(Direction),
    Volume(Volume),
    Window(WindowChange),
    Search(String),
    ShowNumbers,
    /// Another window than the one in front, by its app.
    CloseApp(String),
    /// A document in Downloads, Documents or Desktop.
    OpenFile {
        name: String,
        place: Option<Folder>,
    },
    CreateFolder {
        name: String,
        place: Folder,
    },
    /// The project that is open in VS Code.
    RunProject,
    Time,
    Date,
    Battery,
    /// Hukum worked this out itself, such as a sum.
    Answer(String),
}

impl Command {
    /// A fixed word for logs. It never contains what the user wrote.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::OpenApp(_) => "open app",
            Self::OpenFolder(_) => "open folder",
            Self::OpenSettings(_) => "open settings",
            Self::OpenUrl(_) => "open web address",
            Self::Click(_) | Self::ClickNumber(_) => "click",
            Self::Type(_) => "type",
            Self::Press(_) => "press",
            Self::Scroll(_) | Self::ScrollToEnd(_) => "scroll",
            Self::Volume(_) => "volume",
            Self::Window(_) => "window",
            Self::Search(_) => "search",
            Self::ShowNumbers => "show numbers",
            Self::CloseApp(_) => "close app",
            Self::OpenFile { .. } => "open file",
            Self::CreateFolder { .. } => "create folder",
            Self::RunProject => "run project",
            Self::Time => "time",
            Self::Date => "date",
            Self::Battery => "battery",
            Self::Answer(_) => "sum",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Folder {
    Downloads,
    Documents,
    Desktop,
    Pictures,
    Music,
    Videos,
}

/// A page of Windows Settings. Opening one changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsPage {
    link: &'static str,
    label: &'static str,
}

impl SettingsPage {
    pub const BLUETOOTH: Self = Self::new("bluetooth", "Bluetooth");
    pub const WIFI: Self = Self::new("network-wifi", "Wi-Fi");
    pub const DISPLAY: Self = Self::new("display", "Display");

    const fn new(link: &'static str, label: &'static str) -> Self {
        Self { link, label }
    }
    pub fn link(self) -> String {
        format!("ms-settings:{}", self.link)
    }
    pub fn label(self) -> &'static str {
        self.label
    }

    /// The page that the user calls this, in lower case and without the word
    /// "settings".
    pub fn named(name: &str) -> Option<Self> {
        PAGES
            .iter()
            .find(|(_, names)| names.contains(&name))
            .map(|(page, _)| *page)
    }
}

/// Names from Microsoft's page "Launch Windows Settings", read on 1 January
/// 2027. Only pages that are in Windows 11.
const PAGES: &[(SettingsPage, &[&str])] = &[
    (SettingsPage::BLUETOOTH, &["bluetooth"]),
    (
        SettingsPage::WIFI,
        &["wifi", "wireless", "network", "internet"],
    ),
    (
        SettingsPage::DISPLAY,
        &["display", "screen", "monitor", "brightness"],
    ),
    (
        SettingsPage::new("sound", "Sound"),
        &["sound", "audio", "speaker", "speakers", "volume"],
    ),
    (
        SettingsPage::new("mousetouchpad", "Mouse"),
        &["mouse", "cursor"],
    ),
    (
        SettingsPage::new("devices-touchpad", "Touchpad"),
        &["touchpad", "trackpad"],
    ),
    (
        SettingsPage::new("typing", "Typing"),
        &["typing", "keyboard"],
    ),
    (
        SettingsPage::new("printers", "Printers"),
        &[
            "printer",
            "printers",
            "scanner",
            "printers and scanners",
            "printers & scanners",
        ],
    ),
    (
        SettingsPage::new("storagesense", "Storage"),
        &["storage", "disk space"],
    ),
    (
        SettingsPage::new("powersleep", "Power"),
        &[
            "power",
            "battery",
            "sleep",
            "power and battery",
            "power & battery",
            "power and sleep",
        ],
    ),
    (
        SettingsPage::new("notifications", "Notifications"),
        &["notification", "notifications"],
    ),
    (SettingsPage::new("clipboard", "Clipboard"), &["clipboard"]),
    (
        SettingsPage::new("multitasking", "Multitasking"),
        &["multitasking"],
    ),
    (
        SettingsPage::new("appsfeatures", "Installed apps"),
        &["apps", "app", "installed apps"],
    ),
    (
        SettingsPage::new("defaultapps", "Default apps"),
        &["default app", "default apps", "default browser"],
    ),
    (
        SettingsPage::new("startupapps", "Startup apps"),
        &["startup", "startup app", "startup apps"],
    ),
    (
        SettingsPage::new("dateandtime", "Date & time"),
        &[
            "date",
            "time",
            "clock",
            "date and time",
            "date & time",
            "time and date",
            "time zone",
        ],
    ),
    (
        SettingsPage::new("regionlanguage", "Language"),
        &[
            "language",
            "languages",
            "region",
            "language and region",
            "language & region",
        ],
    ),
    (
        SettingsPage::new("personalization", "Personalization"),
        &["personalization", "personalisation"],
    ),
    (
        SettingsPage::new("personalization-background", "Background"),
        &["background", "wallpaper", "desktop background"],
    ),
    (
        SettingsPage::new("personalization-colors", "Colors"),
        &["color", "colors", "colour", "colours", "dark mode"],
    ),
    (
        SettingsPage::new("lockscreen", "Lock screen"),
        &["lock screen"],
    ),
    (SettingsPage::new("themes", "Themes"), &["theme", "themes"]),
    (
        SettingsPage::new("personalization-start", "Start"),
        &["start", "start menu"],
    ),
    (SettingsPage::new("taskbar", "Taskbar"), &["taskbar"]),
    (SettingsPage::new("fonts", "Fonts"), &["font", "fonts"]),
    (SettingsPage::new("network-vpn", "VPN"), &["vpn"]),
    (
        SettingsPage::new("network-airplanemode", "Airplane mode"),
        &["airplane mode", "flight mode"],
    ),
    (
        SettingsPage::new("network-mobilehotspot", "Mobile hotspot"),
        &["hotspot", "mobile hotspot"],
    ),
    (
        SettingsPage::new("windowsupdate", "Windows Update"),
        &["update", "updates", "windows update", "windows updates"],
    ),
    (
        SettingsPage::new("easeofaccess-display", "Text size"),
        &["text size"],
    ),
    (
        SettingsPage::new("easeofaccess-magnifier", "Magnifier"),
        &["magnifier"],
    ),
    (
        SettingsPage::new("nightlight", "Night light"),
        &["night light"],
    ),
    (SettingsPage::new("camera", "Camera"), &["camera", "webcam"]),
    (
        SettingsPage::new("privacy-microphone", "Microphone"),
        &["microphone", "mic"],
    ),
    (
        SettingsPage::new("privacy-location", "Location"),
        &["location"],
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Volume {
    Up,
    Down,
    Mute,
    Unmute,
    /// 0 to 100 percent.
    To(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowChange {
    Minimize,
    Maximize,
    Close,
}

/// What must be true before a key combination may be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRule {
    /// Harmless anywhere, such as an arrow key.
    Anywhere,
    /// Edits text in a text box but can change files elsewhere.
    TextOnly,
    /// Enter: a line break in a document, but a submit almost anywhere else.
    LineBreak,
    /// Space: a character in a text box, but a click on a button.
    Activates,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyCombo {
    /// Clean name to show, for example "ctrl+s".
    pub label: String,
    /// Windows key codes, modifiers first.
    pub keys: Vec<u16>,
    pub rule: KeyRule,
}

const CTRL: u16 = 0x11;
const SHIFT: u16 = 0x10;
const ALT: u16 = 0x12;

/// The complete list. Anything not here is refused, which covers Win+R,
/// Win+X and every other Windows-key combination.
const ALLOWED: &[(&str, &[u16], KeyRule)] = &[
    ("tab", &[0x09], KeyRule::Anywhere),
    ("shift+tab", &[SHIFT, 0x09], KeyRule::Anywhere),
    ("esc", &[0x1B], KeyRule::Anywhere),
    ("up", &[0x26], KeyRule::Anywhere),
    ("down", &[0x28], KeyRule::Anywhere),
    ("left", &[0x25], KeyRule::Anywhere),
    ("right", &[0x27], KeyRule::Anywhere),
    ("home", &[0x24], KeyRule::Anywhere),
    ("end", &[0x23], KeyRule::Anywhere),
    ("pageup", &[0x21], KeyRule::Anywhere),
    ("pagedown", &[0x22], KeyRule::Anywhere),
    ("f5", &[0x74], KeyRule::Anywhere),
    ("ctrl+home", &[CTRL, 0x24], KeyRule::Anywhere),
    ("ctrl+end", &[CTRL, 0x23], KeyRule::Anywhere),
    ("ctrl+tab", &[CTRL, 0x09], KeyRule::Anywhere),
    ("ctrl+shift+tab", &[CTRL, SHIFT, 0x09], KeyRule::Anywhere),
    ("alt+left", &[ALT, 0x25], KeyRule::Anywhere),
    ("alt+right", &[ALT, 0x27], KeyRule::Anywhere),
    ("ctrl+a", &[CTRL, 0x41], KeyRule::Anywhere),
    ("ctrl+c", &[CTRL, 0x43], KeyRule::Anywhere),
    ("ctrl+f", &[CTRL, 0x46], KeyRule::Anywhere),
    ("ctrl+n", &[CTRL, 0x4E], KeyRule::Anywhere),
    ("ctrl+s", &[CTRL, 0x53], KeyRule::Anywhere),
    ("ctrl+t", &[CTRL, 0x54], KeyRule::Anywhere),
    ("ctrl+v", &[CTRL, 0x56], KeyRule::TextOnly),
    ("ctrl+x", &[CTRL, 0x58], KeyRule::TextOnly),
    ("ctrl+y", &[CTRL, 0x59], KeyRule::TextOnly),
    ("ctrl+z", &[CTRL, 0x5A], KeyRule::TextOnly),
    ("backspace", &[0x08], KeyRule::TextOnly),
    ("delete", &[0x2E], KeyRule::TextOnly),
    ("enter", &[0x0D], KeyRule::LineBreak),
    ("space", &[0x20], KeyRule::Activates),
];

pub fn parse_keys(text: &str) -> Result<KeyCombo> {
    let mut parts: Vec<String> = text
        .to_lowercase()
        .split(['+', ' '])
        .filter(|p| !p.is_empty())
        .map(|p| {
            match p {
                "control" => "ctrl",
                "escape" => "esc",
                "return" => "enter",
                "del" => "delete",
                "pgup" => "pageup",
                "pgdn" | "pgdown" => "pagedown",
                other => other,
            }
            .to_string()
        })
        .collect();
    let order = |p: &str| {
        ["ctrl", "alt", "shift"]
            .iter()
            .position(|m| *m == p)
            .unwrap_or(9)
    };
    parts.sort_by_key(|p| order(p));
    let label = parts.join("+");
    ALLOWED
        .iter()
        .find(|(name, ..)| *name == label)
        .map(|(name, keys, rule)| KeyCombo {
            label: (*name).to_string(),
            keys: keys.to_vec(),
            rule: *rule,
        })
        .ok_or_else(|| {
            let names: Vec<&str> = ALLOWED.iter().map(|a| a.0).collect();
            Error::refused(format!(
                "the keys \"{}\" are not on the allowed list. You can use: {}.",
                text.trim(),
                names.join(", ")
            ))
        })
}

/// Accept only http and https addresses with a plain host.
pub fn check_url(text: &str) -> Result<String> {
    let bad = || {
        Error::refused(
            "only normal http and https web addresses can be opened, such as https://example.com.",
        )
    };
    let url = text.trim();
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .ok_or_else(bad)?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_ok = host.starts_with(|c: char| c.is_ascii_alphanumeric())
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'));
    let text_ok = url.chars().all(|c| {
        !c.is_whitespace() && !c.is_control() && !matches!(c, '"' | '<' | '>' | '\\' | '`')
    });
    if host_ok && text_ok {
        Ok(url.to_string())
    } else {
        Err(bad())
    }
}

/// The search page address. Every byte that is not a plain letter or digit
/// is encoded, so words can never change the address itself.
pub fn search_url(words: &str) -> String {
    let mut url = String::from("https://www.google.com/search?q=");
    for byte in words.trim().bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                url.push(byte as char)
            }
            b' ' => url.push('+'),
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    url
}

pub fn parse(text: &str) -> Result<Command> {
    let trimmed = text.trim();
    let (verb, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((verb, rest)) => (verb.to_lowercase(), rest),
        None => (trimmed.to_lowercase(), ""),
    };
    let arg = rest.trim();
    let plain = arg
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let need = |example: &str| {
        Error::failed(format!(
            "\"{verb}\" needs something after it. Try: {example}"
        ))
    };

    Ok(match (verb.as_str(), plain.as_str()) {
        ("open", "") => return Err(need("open notepad")),
        ("open", "downloads" | "downloads folder") => Command::OpenFolder(Folder::Downloads),
        ("open", "documents" | "documents folder") => Command::OpenFolder(Folder::Documents),
        ("open", "desktop" | "desktop folder") => Command::OpenFolder(Folder::Desktop),
        ("open", "pictures" | "pictures folder") => Command::OpenFolder(Folder::Pictures),
        ("open", "videos" | "videos folder") => Command::OpenFolder(Folder::Videos),
        // "Open music" means an app.
        ("open", "music folder") => Command::OpenFolder(Folder::Music),
        ("open", "bluetooth" | "bluetooth settings") => {
            Command::OpenSettings(SettingsPage::BLUETOOTH)
        }
        ("open", "wifi" | "wi-fi" | "wifi settings" | "wi-fi settings") => {
            Command::OpenSettings(SettingsPage::WIFI)
        }
        ("open", "display" | "display settings") => Command::OpenSettings(SettingsPage::DISPLAY),
        ("open", p) if p.contains("://") => Command::OpenUrl(check_url(arg)?),
        ("open", _) => Command::OpenApp(arg.to_string()),
        ("click", "") => return Err(need("click Save")),
        ("click", p) if p.chars().all(|c| c.is_ascii_digit()) => Command::ClickNumber(
            p.parse()
                .map_err(|_| Error::failed("that number is too big."))?,
        ),
        ("click", _) => Command::Click(arg.to_string()),
        ("type", "") => return Err(need("type Hello")),
        // Keep the user's own spaces inside and at the end of the text.
        ("type", _) => Command::Type(rest.to_string()),
        ("press", "") => return Err(need("press ctrl+s")),
        // "press the Save button" is about the screen, not the keyboard.
        ("press", _) if names_a_control(arg) => return Err(need("click Save")),
        ("press", _) => Command::Press(parse_keys(arg)?),
        ("scroll", "up") => Command::Scroll(Direction::Up),
        ("scroll", "down") => Command::Scroll(Direction::Down),
        ("scroll", "to the top") => Command::ScrollToEnd(Direction::Up),
        ("scroll", "to the bottom") => Command::ScrollToEnd(Direction::Down),
        ("volume", "up") => Command::Volume(Volume::Up),
        ("volume", "down") => Command::Volume(Volume::Down),
        ("volume", "mute") | ("mute", "" | "volume") => Command::Volume(Volume::Mute),
        ("minimize" | "minimise", "" | "window") => Command::Window(WindowChange::Minimize),
        ("maximize" | "maximise", "" | "window") => Command::Window(WindowChange::Maximize),
        ("close", "window") => Command::Window(WindowChange::Close),
        ("search", "") => return Err(need("search weather")),
        ("search", _) => Command::Search(arg.to_string()),
        ("show", "numbers") => Command::ShowNumbers,
        _ => {
            return Err(Error::failed(format!(
                "I do not know the command \"{trimmed}\". Try: open notepad, click Save, \
                 type Hello, press ctrl+s, scroll down, volume up, minimize window, \
                 search weather, show numbers."
            )));
        }
    })
}

fn names_a_control(text: &str) -> bool {
    !text.contains('+')
        && text.split_whitespace().count() > 1
        && text
            .split_whitespace()
            .any(|word| ["button", "link", "checkbox", "tab"].contains(&word))
        && parse_keys(text).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_in_the_prd_table() {
        let cases = [
            ("open Notepad", Command::OpenApp("Notepad".into())),
            ("open downloads", Command::OpenFolder(Folder::Downloads)),
            ("Open  Documents", Command::OpenFolder(Folder::Documents)),
            ("open desktop", Command::OpenFolder(Folder::Desktop)),
            ("open pictures", Command::OpenFolder(Folder::Pictures)),
            ("open music folder", Command::OpenFolder(Folder::Music)),
            ("open music", Command::OpenApp("music".into())),
            (
                "open bluetooth settings",
                Command::OpenSettings(SettingsPage::BLUETOOTH),
            ),
            (
                "open wifi settings",
                Command::OpenSettings(SettingsPage::WIFI),
            ),
            (
                "open display settings",
                Command::OpenSettings(SettingsPage::DISPLAY),
            ),
            ("click Save As", Command::Click("Save As".into())),
            ("click 12", Command::ClickNumber(12)),
            ("type Hello  World", Command::Type("Hello  World".into())),
            ("scroll up", Command::Scroll(Direction::Up)),
            ("scroll down", Command::Scroll(Direction::Down)),
            ("volume up", Command::Volume(Volume::Up)),
            ("volume down", Command::Volume(Volume::Down)),
            ("volume mute", Command::Volume(Volume::Mute)),
            ("minimize window", Command::Window(WindowChange::Minimize)),
            ("maximize window", Command::Window(WindowChange::Maximize)),
            ("close window", Command::Window(WindowChange::Close)),
            (
                "search rust programming",
                Command::Search("rust programming".into()),
            ),
            ("show numbers", Command::ShowNumbers),
        ];
        for (text, want) in cases {
            assert_eq!(parse(text), Ok(want), "{text}");
        }
    }

    #[test]
    fn unknown_or_half_commands_are_errors() {
        for text in [
            "",
            "dance",
            "close",
            "close all",
            "scroll",
            "open",
            "click",
            "type",
            "volume 50",
        ] {
            assert!(matches!(parse(text), Err(Error::Failed(_))), "{text}");
        }
    }

    #[test]
    fn keys_work_in_any_order_or_style() {
        for text in ["ctrl+s", "Ctrl + S", "control s", "S+CTRL"] {
            assert_eq!(parse_keys(text).unwrap().label, "ctrl+s", "{text}");
        }
        assert_eq!(
            parse_keys("shift+ctrl+tab").unwrap().label,
            "ctrl+shift+tab"
        );
    }

    #[test]
    fn dangerous_keys_are_refused() {
        for text in [
            "win+r",
            "win+x",
            "windows+r",
            "win",
            "alt+f4",
            "ctrl+alt+delete",
            "ctrl+shift+esc",
            "shift+delete",
            "ctrl+enter",
            "ctrl+shift+enter",
            "ctrl+d",
            "",
            "+",
        ] {
            assert!(matches!(parse_keys(text), Err(Error::Refused(_))), "{text}");
        }
    }

    #[test]
    fn allowed_labels_are_in_the_order_the_parser_produces() {
        for (name, ..) in ALLOWED {
            assert_eq!(parse_keys(name).unwrap().label, *name);
        }
    }

    #[test]
    fn only_web_addresses_are_accepted() {
        for ok in [
            "https://example.com",
            "http://127.0.0.1:8000/a?b=c",
            "HTTPS://Wikipedia.org",
        ] {
            assert!(check_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "file:///C:/Windows/System32/cmd.exe",
            "javascript://alert(1)",
            "ms-settings:bluetooth",
            "https://",
            "https://user@evil.com",
            "https://a.com/\" --flag",
            "https://a.com\\b",
            "example.com",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        assert!(matches!(
            parse("open file://c:/x.bat"),
            Err(Error::Refused(_))
        ));
    }

    #[test]
    fn search_words_are_encoded() {
        assert_eq!(
            search_url("a&b=c #1 é"),
            "https://www.google.com/search?q=a%26b%3Dc+%231+%C3%A9"
        );
    }
}
