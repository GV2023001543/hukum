//! Risk rules (PRD section 14), decided only here. The interface shows a
//! question; it never decides what is safe.

use crate::commands::{KeyCombo, KeyRule};
use crate::context;
use crate::types::{Ability, Control, Error, Focus, Result, WindowInfo};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    Low,
    Medium,
    /// Asks, unless the user decided in Settings that Hukum never asks.
    High,
    Blocked,
}

/// The decision for one action. Blocked actions are errors instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    pub risk: Risk,
    /// Why, in words for the approval question.
    pub reason: &'static str,
    /// High only because nobody knows what it does.
    unclear: bool,
    /// It cannot be taken back: sending, deleting and so on. The user is
    /// asked, also if nothing else needs a question any more.
    sensitive: bool,
}

impl Verdict {
    pub const LOW: Self = Self::plain(Risk::Low);
    pub const MEDIUM: Self = Self::plain(Risk::Medium);
    const BLOCKED: Self = Self::plain(Risk::Blocked);

    const MAY_SEND: Self = Self::sensitive("Enter here may send or submit something.");

    const SENDS_OR_DELETES: Self =
        Self::sensitive("It may send or delete something, and that cannot be taken back.");

    const UNASKED: Self =
        Self::sensitive("You did not ask to change or close this. The AI chose it.");

    /// A page the user did not name. Its address could carry private text.
    pub const UNASKED_SITE: Self =
        Self::high("You did not name this web page in your command. The AI chose it.");

    const fn plain(risk: Risk) -> Self {
        Self {
            risk,
            reason: "",
            unclear: false,
            sensitive: false,
        }
    }

    const fn high(reason: &'static str) -> Self {
        Self {
            reason,
            ..Self::plain(Risk::High)
        }
    }

    const fn unclear(reason: &'static str) -> Self {
        Self {
            unclear: true,
            ..Self::high(reason)
        }
    }

    const fn sensitive(reason: &'static str) -> Self {
        Self {
            sensitive: true,
            ..Self::high(reason)
        }
    }

    /// The user said "click" and exactly this name, so they know what it does.
    /// Sending, deleting and so on still count as High.
    pub fn named_by_user(self) -> Self {
        if self.unclear { Self::MEDIUM } else { self }
    }

    /// The AI wants to change or close something that the user did not ask for.
    /// That is asked, whatever the settings are.
    pub fn unasked(self) -> Self {
        self.or_worse(Self::UNASKED)
    }

    fn or_worse(self, other: Self) -> Self {
        let weight = |v: &Self| (v.risk, v.sensitive, !v.unclear);
        if weight(&other) > weight(&self) {
            other
        } else {
            self
        }
    }

    /// `from_command`: the user's own command clearly asked for this action.
    pub fn needs_approval(&self, from_command: bool) -> bool {
        match self.risk {
            Risk::Low => false,
            Risk::Medium => !from_command,
            Risk::High | Risk::Blocked => true,
        }
    }

    /// Permission without a question. `None` means the user must be asked.
    pub fn clear(self, from_command: bool) -> Option<Cleared> {
        (!self.needs_approval(from_command)).then_some(Cleared(self.risk))
    }

    /// Permission from the user's own answer.
    pub(crate) fn approved_by_user(self) -> Option<Cleared> {
        (self.risk != Risk::Blocked).then_some(Cleared(self.risk))
    }

    /// Permission from the setting that nothing needs a question. What
    /// cannot be taken back still needs one.
    pub(crate) fn allowed_by_setting(self) -> Option<Cleared> {
        (!self.sensitive).then(|| self.approved_by_user()).flatten()
    }
}

/// Proof that the rules or the user allowed ONE action. It cannot be copied
/// or made outside this file, and acting uses it up.
#[derive(Debug)]
#[must_use]
pub struct Cleared(Risk);

impl Cleared {
    pub fn risk(&self) -> Risk {
        self.0
    }
}

/// Programs that can run commands. Used for windows and for opening apps.
const BLOCKED_EXES: &[&str] = &[
    "windowsterminal.exe",
    "wt.exe",
    "openconsole.exe",
    "conhost.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "powershell_ise.exe",
    "wsl.exe",
    "wslhost.exe",
    "wslg.exe",
    "bash.exe",
    "sh.exe",
    "git-bash.exe",
    "git-cmd.exe",
    "mintty.exe",
    "regedit.exe",
    "regedt32.exe",
    "wscript.exe",
    "cscript.exe",
    "mshta.exe",
    "mmc.exe",
    "rundll32.exe",
    "msiexec.exe",
    "alacritty.exe",
    "wezterm-gui.exe",
    "python.exe",
    "pythonw.exe",
    "py.exe",
    "node.exe",
    "ubuntu.exe",
    "debian.exe",
];

const BLOCKED_CLASSES: &[&str] = &[
    "consolewindowclass",
    "pseudoconsolewindow",
    "cascadia_hosting_window_class",
    "mintty",
];

/// Whole words, so "Terminalia" is fine but "Open in Terminal" is not.
const SHELL_WORDS: &[&str] = &[
    "terminal",
    "powershell",
    "pwsh",
    "command prompt",
    "cmd",
    "wsl",
    "bash",
    "registry editor",
    "regedit",
    "script host",
    "wscript",
    "cscript",
    "mshta",
    "ubuntu",
    "debian",
    "kali linux",
    "windows subsystem for linux",
    "run dialog",
];

const BLOCKED_CLICKS: &[&str] = &[
    "buy",
    "buy now",
    "pay",
    "pay now",
    "purchase",
    "place order",
    "place your order",
    "checkout",
    "check out",
    "subscribe",
    "captcha",
    "not a robot",
    "i'm not a robot",
    "run as administrator",
    "run as different user",
];

/// These cannot be taken back.
const SENSITIVE_CLICKS: &[&str] = &[
    "send",
    "post",
    "submit",
    "publish",
    "reply",
    "delete",
    "remove",
    "erase",
    "clear all",
    "discard",
    "don't save",
    "overwrite",
    "replace",
    "replace all",
    "empty recycle bin",
    "format",
    "uninstall",
    "reset",
    "transfer",
    "firewall",
    "real-time protection",
    "tamper protection",
    "windows security",
    "defender",
    // These end everything that is open, and what was not saved is lost. Seen
    // with Holo: it should show the mouse settings, and pressed "Restart now"
    // in Windows Update. The setting that nothing asks did not stop it.
    "restart",
    "reboot",
    "shut down",
    "shutdown",
    "power off",
    "turn off your pc",
    "hibernate",
    "sign out",
    "log out",
    "logout",
    "log off",
];

const HIGH_CLICKS: &[&str] = &[
    "install",
    "sign in",
    "log in",
    "yes",
    "confirm",
    "allow",
    "agree",
    "accept",
    "accept all",
    "i agree",
];

/// They do what the text next to them says.
const ANSWERS: &[&str] = &[
    "yes", "ok", "confirm", "continue", "proceed", "allow", "accept", "agree", "do it",
];

const PASSWORD_WORDS: &[&str] = &[
    "password",
    "passcode",
    "passphrase",
    "pin code",
    "cvv",
    "cvc",
];

/// Buttons that only move around, show something or change the view.
/// The whole name must match, so "Back up" is not "Back".
const SAFE_BUTTONS: &[&str] = &[
    "back",
    "forward",
    "refresh",
    "reload",
    "home",
    "next",
    "previous",
    "menu",
    "open navigation",
    "close navigation",
    "new tab",
    "add new tab",
    "tab search",
    "settings",
    "help",
    "about",
    "minimize",
    "maximize",
    "search",
    "find",
    "find next",
    "find previous",
    "cancel",
    "view",
    "sort",
    "filter",
    "details",
    "preview",
    "large icons",
    "small icons",
    "list",
    "more",
    "more options",
    "see more",
    "show more",
    "show less",
    "expand",
    "collapse",
    "zoom in",
    "zoom out",
    "full screen",
    "copy",
    "select all",
    "undo",
    "redo",
    "bold",
    "italic",
    "underline",
    "play",
    "pause",
    "mute",
    "unmute",
];

/// Changes something, but only what the user just asked for.
const MEDIUM_BUTTONS: &[&str] = &[
    "save",
    "save as",
    "new",
    "new folder",
    "new window",
    "rename",
    "cut",
    "paste",
    "close",
    "close tab",
    "close window",
    "exit",
    "print",
];

/// Lower case, curly quotes made plain, punctuation turned into spaces.
fn words(text: &str) -> String {
    let mut out = String::from(" ");
    for c in text
        .to_lowercase()
        .replace('\u{2019}', "'")
        .replace('&', "")
        .chars()
    {
        let keep = c.is_alphanumeric() || matches!(c, '\'' | '-');
        if keep {
            out.push(c);
        } else if !out.ends_with(' ') {
            out.push(' ');
        }
    }
    if !out.ends_with(' ') {
        out.push(' ');
    }
    out
}

fn has_any(text: &str, list: &[&str]) -> bool {
    let text = words(text);
    list.iter().any(|w| text.contains(&format!(" {w} ")))
}

/// Text recognition mixes up letters that look alike: "De1ete", "0K". Both
/// sides are compared without that difference.
fn has_any_drawn(text: &str, list: &[&str]) -> bool {
    let alike = |text: &str| -> String {
        let letters = text.chars().map(|c| match c {
            '1' | 'i' | '|' | '!' => 'l',
            '0' => 'o',
            '5' => 's',
            '8' => 'b',
            c => c,
        });
        letters.collect()
    };
    let text = alike(&words(&text.replace(['|', '!'], "l")));
    list.iter()
        .any(|w| text.contains(&format!(" {} ", alike(w))))
}

pub fn is_blocked_exe(exe: &str) -> bool {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe).to_lowercase();
    BLOCKED_EXES.contains(&name.as_str())
}

pub fn names_a_shell(text: &str) -> bool {
    has_any(text, SHELL_WORDS)
}

fn is_run_dialog(window: &WindowInfo) -> bool {
    window.exe == "explorer.exe"
        && window.class_name == "#32770"
        && window.title.trim().eq_ignore_ascii_case("run")
}

/// Start menu, search, taskbar and desktop: one click there can open any app.
pub fn is_launcher(window: &WindowInfo) -> bool {
    matches!(
        window.exe.as_str(),
        "searchhost.exe"
            | "startmenuexperiencehost.exe"
            | "searchapp.exe"
            | "shellexperiencehost.exe"
    ) || (window.exe == "explorer.exe"
        && !matches!(window.class_name.as_str(), "CabinetWClass" | "#32770"))
}

/// May Hukum act in this window at all?
pub fn check_window(window: &WindowInfo) -> Result<()> {
    if is_blocked_exe(&window.exe)
        || BLOCKED_CLASSES.contains(&window.class_name.to_lowercase().as_str())
        || is_run_dialog(window)
    {
        return Err(Error::refused(
            "Hukum never controls terminals, script tools, the Run dialog or Registry Editor. \
             Switch to another window and try again.",
        ));
    }
    if window.elevated {
        return Err(Error::refused(
            "this app runs as administrator, which Hukum does not support. \
             Open it normally and try again.",
        ));
    }
    if matches!(
        window.exe.as_str(),
        "consent.exe" | "credentialuibroker.exe" | "logonui.exe"
    ) {
        return Err(Error::refused(
            "this is a Windows security prompt. Please answer it yourself.",
        ));
    }
    Ok(())
}

/// A row in File Explorer or a file dialog. Clicking only ever selects it.
pub fn is_file_row(window: &WindowInfo, control: &Control) -> bool {
    (window.exe == "explorer.exe" || window.class_name == "#32770")
        && matches!(control.kind.as_str(), "ListItem" | "DataItem")
}

/// "Bold (Ctrl+B)" and "Save as..." without the extras.
fn button_name(name: &str) -> String {
    let name = name.split(" (").next().unwrap_or(name);
    words(name).trim().to_string()
}

pub fn click_risk(window: &WindowInfo, control: &Control) -> Verdict {
    const BLOCKED: Verdict = Verdict::BLOCKED;
    let shell_window = window.exe == "explorer.exe" || is_launcher(window);
    if control.is_password {
        return BLOCKED;
    }
    // A file called "Delete me" is still only selected.
    if is_file_row(window, control) && !is_launcher(window) {
        return Verdict::LOW;
    }
    if has_any(&control.name, BLOCKED_CLICKS) || (shell_window && names_a_shell(&control.name)) {
        return BLOCKED;
    }
    if has_any(&control.name, SENSITIVE_CLICKS) {
        return Verdict::SENDS_OR_DELETES;
    }
    if has_any(&control.name, HIGH_CLICKS) {
        return Verdict::high("It may install or change something important.");
    }
    if window.exe == "sechealthui.exe" || has_any(&window.title, &["windows security"]) {
        return Verdict::sensitive("It may change your security settings.");
    }

    let kind = control.kind.as_str();
    let name = button_name(&control.name);
    let opens_a_list = control.can(Ability::Expand)
        && (kind == "MenuItem" || kind == "ComboBox" || kind == "Button")
        && (control.state.contains("expandSome(0)") || control.state.contains("expandSome(1)"));
    let calculator = is_calculator(window);
    let explorer_navigation = window.exe == "explorer.exe"
        && (control.class_name.starts_with("FileExplorerExtensions.")
            || control.class_name == "UIColumnHeader"
            || matches!(control.automation_id.as_str(), "upButton" | "refreshButton"));
    if matches!(
        kind,
        "TabItem"
            | "ListItem"
            | "TreeItem"
            | "DataItem"
            | "Edit"
            | "Document"
            | "ComboBox"
            | "Hyperlink"
    ) || opens_a_list
        || calculator
        || explorer_navigation
        || SAFE_BUTTONS.contains(&name.as_str())
        || matches!(control.automation_id.as_str(), "Minimize" | "Maximize")
    {
        return Verdict::LOW;
    }
    if matches!(kind, "CheckBox" | "RadioButton")
        || control.can(Ability::Toggle)
        || MEDIUM_BUTTONS.contains(&name.as_str())
        || control.automation_id == "Close"
    {
        return Verdict::MEDIUM;
    }
    Verdict::unclear("I do not know what this does.")
}

/// What a click can do besides going somewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// It changes how Windows works, and stays like that.
    Setting,
    /// The window goes away, with what is in it.
    Close,
}

/// Seen with Holo: it should search the settings for "night light", clicked
/// the first thing that was similar, and Windows was dark.
pub fn effect(window: &WindowInfo, control: &Control, parent: Option<&Control>) -> Option<Effect> {
    let settings = window.exe == "systemsettings.exe"
        || (window.exe == "applicationframehost.exe" && window.title == "Settings");
    let kind = control.kind.as_str();
    let in_a_choice = parent.is_some_and(|p| p.kind == "ComboBox");
    let changes = matches!(kind, "CheckBox" | "RadioButton" | "ComboBox" | "Slider")
        // "Dark" in "Choose your mode".
        || in_a_choice
        || control.class_name.contains("ComboBoxItem")
        || control.can(Ability::Toggle);
    if settings && changes {
        Some(Effect::Setting)
    } else if control.automation_id == "Close"
        // Chrome and Edge: of the tab, and of the window.
        || matches!(
            control.class_name.as_str(),
            "TabCloseButton" | "WindowsCaptionButton"
        ) && button_name(&control.name) == "close"
    {
        Some(Effect::Close)
    } else {
        None
    }
}

/// Blocked clicks are errors. High-risk ones come back for approval.
pub fn check_click(window: &WindowInfo, control: &Control) -> Result<Verdict> {
    check_window(window)?;
    let verdict = click_risk(window, control);
    if verdict.risk == Risk::Blocked {
        return Err(never_clicks(&control.name));
    }
    Ok(verdict)
}

fn never_clicks(name: &str) -> Error {
    Error::refused(format!(
        "Hukum never clicks \"{}\". Passwords, payments, captchas, administrator actions and \
         terminals are blocked. Please do it yourself.",
        name.trim()
    ))
}

/// Can a button with this name be the answer to a question such as "Delete 5
/// files?"
pub fn is_answer(name: &str) -> bool {
    ANSWERS.contains(&button_name(name).as_str())
}

/// "Yes" is as risky as the question it answers.
pub fn with_question(verdict: Verdict, name: &str, question: &[&str]) -> Verdict {
    let asks = |text: &&str| text.chars().count() <= 300 && has_any_drawn(text, SENSITIVE_CLICKS);
    if is_answer(name) && verdict.risk != Risk::Blocked && question.iter().any(asks) {
        verdict.or_worse(Verdict::SENDS_OR_DELETES)
    } else {
        verdict
    }
}

/// A link to a video on YouTube only opens that video, whatever its name is.
/// Rust read both addresses, so a page cannot pretend.
pub fn check_video(window: &WindowInfo, page: &url::Url, link: &url::Url) -> Result<Verdict> {
    check_window(window)?;
    if context::is_youtube(page) && context::video_id(link).is_some() {
        return Ok(Verdict::LOW);
    }
    Err(Error::refused("this is not a video on YouTube."))
}

/// Words in a picture that are clicked, or that are beside the place.
#[derive(Debug, Clone, Copy, Default)]
pub struct Drawn<'a> {
    pub on: Option<&'a str>,
    pub near: &'a [&'a str],
}

/// A click at a place in a picture. `under` is every control there. One bad
/// control is enough: a harmless name on top may hide a "Pay" button. The
/// words that were read there count in the same way.
pub fn check_place(window: &WindowInfo, under: &[&Control], drawn: Drawn) -> Result<Verdict> {
    check_window(window)?;
    let mut known = false;
    let mut worst = Verdict::LOW;
    for control in under {
        let verdict = check_click(window, control)?;
        let layout = !control.is_clickable();
        // Plain text and layout groups count only if their name is a warning.
        let warns =
            || has_any(&control.name, HIGH_CLICKS) || has_any(&control.name, SENSITIVE_CLICKS);
        if layout && !warns() {
            continue;
        }
        known |= !layout;
        worst = worst.or_worse(verdict);
    }
    // A whole sentence nearby is not the name of a button.
    let short = |text: &&&str| text.split_whitespace().count() <= 5;
    for text in drawn.near.iter().filter(short).chain(drawn.on.iter()) {
        if has_any_drawn(text, BLOCKED_CLICKS) {
            return Err(never_clicks(text));
        }
        if has_any_drawn(text, SENSITIVE_CLICKS) {
            worst = worst.or_worse(Verdict::SENDS_OR_DELETES);
        } else if has_any_drawn(text, HIGH_CLICKS) {
            worst = worst.or_worse(Verdict::high(
                "It may install or change something important.",
            ));
        }
    }
    if let (false, Some(text)) = (known, drawn.on) {
        let name = button_name(text);
        known = true;
        worst = worst.or_worse(if SAFE_BUTTONS.contains(&name.as_str()) {
            Verdict::LOW
        } else if MEDIUM_BUTTONS.contains(&name.as_str()) {
            Verdict::MEDIUM
        } else {
            Verdict::unclear("I do not know what this does.")
        });
    }
    // Files must only be selected, and a mouse click does just that.
    Ok(if known || worst.risk == Risk::High {
        worst
    } else {
        Verdict::high("I cannot tell what is at this place in the window.")
    })
}

/// Calculator has no text box. It takes sums from the keyboard all the same.
pub fn is_calculator(window: &WindowInfo) -> bool {
    window.exe == "applicationframehost.exe" && window.title == "Calculator"
}

/// May text go into the control that has the keyboard?
pub fn check_text_target(window: &WindowInfo, focus: &Focus) -> Result<Verdict> {
    check_key_target(window, focus)?;
    if !focus.is_text() {
        return Err(Error::failed(
            "no text box is selected. Click inside the text box first, then try again.",
        ));
    }
    Ok(Verdict::MEDIUM)
}

/// In the window for saving, Enter saves. If the file exists, Windows asks.
pub fn is_file_name(window: &WindowInfo, focus: &Focus) -> bool {
    window.class_name == "#32770" && focus.is_text() && focus.control.name.starts_with("File name")
}

/// Enter in a search box only searches.
fn is_search_box(focus: &Focus) -> bool {
    let control = &focus.control;
    focus.is_text()
        && !focus.multiline
        && (has_any(&control.name, &["search", "find"])
            || has_any(&control.automation_id, &["search"])
            || control.class_name.to_lowercase().contains("searchbox"))
}

/// Places where neither text nor Enter may ever go, even with approval.
fn check_key_target(window: &WindowInfo, focus: &Focus) -> Result<()> {
    check_window(window)?;
    let control = &focus.control;
    let labels = format!("{} {}", control.name, control.automation_id);
    if control.is_password || has_any(&labels, PASSWORD_WORDS) {
        return Err(Error::refused(
            "this is a password or card field. Hukum never types there. Please type it yourself.",
        ));
    }
    if is_launcher(window) {
        return Err(Error::refused(
            "typing in the Start menu or taskbar can open any program. Use: open <app>.",
        ));
    }
    if names_a_shell(&control.name) || control.class_name.to_lowercase().contains("xterm") {
        return Err(Error::refused(
            "this looks like a terminal. Hukum never types there.",
        ));
    }
    let file_window = window.exe == "explorer.exe" || window.class_name == "#32770";
    let around = std::iter::once(&control.name)
        .chain(std::iter::once(&control.automation_id))
        .chain(std::iter::once(&control.class_name))
        .chain(&focus.ancestors);
    if file_window
        && around
            .into_iter()
            .any(|t| t.to_lowercase().contains("address"))
    {
        return Err(Error::refused(
            "the File Explorer address bar can start programs, so Hukum never types there. \
             Use: open downloads.",
        ));
    }
    Ok(())
}

pub fn check_keys(window: &WindowInfo, focus: Option<&Focus>, combo: &KeyCombo) -> Result<Verdict> {
    check_window(window)?;
    if combo.rule == KeyRule::Anywhere {
        return Ok(if combo.label == "ctrl+s" {
            Verdict::MEDIUM
        } else {
            Verdict::LOW
        });
    }
    let focus = focus.ok_or_else(|| {
        Error::refused(format!(
            "I cannot see which control would receive \"{}\". Click the right place first.",
            combo.label
        ))
    })?;
    check_key_target(window, focus)?;
    if focus.is_text() && combo.rule != KeyRule::LineBreak {
        return Ok(Verdict::LOW);
    }
    match combo.rule {
        KeyRule::Anywhere => Ok(Verdict::LOW),
        KeyRule::TextOnly => Ok(Verdict::sensitive(
            "Outside a text box this can change or delete files.",
        )),
        KeyRule::Activates => check_click(window, &focus.control),
        KeyRule::LineBreak if focus.multiline => Ok(Verdict::LOW),
        KeyRule::LineBreak if is_file_row(window, &focus.control) => Err(Error::refused(
            "Enter would open this file, and that can start a program. Please open it yourself.",
        )),
        // Chrome and Edge: this opens a page or a search.
        KeyRule::LineBreak if focus.control.class_name == "OmniboxViewViews" => Ok(Verdict::LOW),
        KeyRule::LineBreak if is_search_box(focus) => Ok(Verdict::LOW),
        KeyRule::LineBreak if is_file_name(window, focus) => Ok(Verdict::MEDIUM),
        // Nothing is known about it, so it can also be the box of a chat.
        KeyRule::LineBreak
            if matches!(
                focus.control.kind.as_str(),
                "Custom" | "Document" | "Group" | "Pane" | "Window"
            ) && !focus.is_text() =>
        {
            Ok(check_click(window, &focus.control)?.or_worse(Verdict::MAY_SEND))
        }
        KeyRule::LineBreak if !focus.is_text() => check_click(window, &focus.control),
        KeyRule::LineBreak => Ok(Verdict::MAY_SEND),
    }
}

/// Check the text itself. Line breaks submit forms and send chat messages.
pub fn check_text(text: &str, multiline: bool) -> Result<()> {
    const MAX_CHARS: usize = 5000;
    if text.chars().count() > MAX_CHARS {
        return Err(Error::refused(format!(
            "the text is longer than {MAX_CHARS} characters. Split it into parts."
        )));
    }
    let line_break = |c: char| c == '\n' || c == '\r';
    if text.chars().any(|c| c.is_control() && !line_break(c)) {
        return Err(Error::refused(
            "the text contains control characters such as Tab.",
        ));
    }
    if !multiline && text.chars().any(line_break) {
        return Err(Error::refused(
            "a line break here could send or submit something. Type one line at a time.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::parse_keys;
    use crate::types::testing::{control, window};

    fn notepad() -> WindowInfo {
        window("notepad.exe", "Notepad", "Untitled - Notepad")
    }
    fn explorer() -> WindowInfo {
        window("explorer.exe", "CabinetWClass", "Downloads - File Explorer")
    }
    fn focus(kind: &str, name: &str) -> Focus {
        Focus {
            element: Vec::new(),
            control: control(0, kind, name),
            ancestors: vec![],
            read_only: false,
            multiline: kind == "Document",
        }
    }
    fn refused<T>(result: Result<T>) -> bool {
        matches!(result, Err(Error::Refused(_)))
    }
    fn risk(result: Result<Verdict>) -> Risk {
        result.map_or(Risk::Blocked, |v| v.risk)
    }

    #[test]
    fn terminals_and_admin_apps_are_refused() {
        for (exe, class) in [
            ("windowsterminal.exe", "CASCADIA_HOSTING_WINDOW_CLASS"),
            ("powershell.exe", "ConsoleWindowClass"),
            ("anything.exe", "ConsoleWindowClass"),
            ("regedit.exe", "RegEdit_RegEdit"),
            ("mintty.exe", "mintty"),
        ] {
            assert!(refused(check_window(&window(exe, class, ""))), "{exe}");
        }
        assert!(refused(check_window(&window(
            "explorer.exe",
            "#32770",
            "Run"
        ))));
        assert!(refused(check_window(&WindowInfo {
            elevated: true,
            ..notepad()
        })));
        assert!(check_window(&notepad()).is_ok());
        assert!(check_window(&explorer()).is_ok());
    }

    #[test]
    fn a_place_is_as_risky_as_the_worst_control_there() {
        let page = window("chrome.exe", "Chrome_WidgetWin_1", "Shop");
        let place = |names: &[(&str, &str)]| {
            let list: Vec<Control> = names.iter().map(|(k, n)| control(0, k, n)).collect();
            let list: Vec<&Control> = list.iter().collect();
            risk(check_place(&page, &list, Drawn::default()))
        };
        assert_eq!(place(&[]), Risk::High);
        assert_eq!(place(&[("Pane", ""), ("Text", "Hello")]), Risk::High);
        assert_eq!(place(&[("Pane", ""), ("Hyperlink", "News")]), Risk::Low);
        assert_eq!(place(&[("Button", "Send"), ("Text", "Next")]), Risk::High);
        assert_eq!(
            place(&[("Hyperlink", "News"), ("Text", "Delete")]),
            Risk::High
        );
        assert_eq!(
            place(&[("Text", "Pay now"), ("Hyperlink", "x")]),
            Risk::Blocked
        );
        let mut secret = control(0, "Edit", "");
        secret.is_password = true;
        assert!(refused(check_place(&page, &[&secret], Drawn::default())));
    }

    #[test]
    fn words_in_a_picture_count_like_names() {
        let game = window("canvas.exe", "Canvas", "Canvas");
        let place = |on: Option<&str>, near: &[&str]| check_place(&game, &[], Drawn { on, near });
        assert_eq!(risk(place(Some("Next"), &["Next"])), Risk::Low);
        assert_eq!(risk(place(Some("Save"), &["Save"])), Risk::Medium);
        let unknown = place(Some("Alpha"), &["Alpha"]).unwrap();
        assert_eq!(unknown.risk, Risk::High);
        assert_eq!(unknown.named_by_user(), Verdict::MEDIUM);
        // The recognition mixes up letters, and that must not hide anything.
        for text in ["Pay now", "8uy now", "Subscr1be"] {
            assert!(refused(place(None, &[text])), "{text}");
        }
        for text in ["Delete", "De1ete", "DeIete", "SEND"] {
            let verdict = place(None, &[text]).unwrap();
            assert!(verdict.sensitive, "{text}");
            assert_eq!(verdict.named_by_user(), verdict, "{text}");
        }
        // Nothing is known, and a long text is not a button.
        let long = "You can delete this message later in the settings";
        let verdict = place(None, &[long]).unwrap();
        assert!(verdict.risk == Risk::High && !verdict.sensitive);
    }

    #[test]
    fn what_cannot_be_taken_back_is_asked_even_if_nothing_else_is() {
        let allowed = |verdict: Verdict| verdict.allowed_by_setting().is_some();
        let click = |name: &str| click_risk(&notepad(), &control(0, "Button", name));
        for name in ["Alpha", "Sign in", "Install", "Yes", "Save"] {
            assert!(allowed(click(name)), "{name}");
        }
        for name in [
            "Send",
            "Delete",
            "Don't save",
            "Buy now",
            "Empty Recycle Bin",
        ] {
            assert!(!allowed(click(name)), "{name}");
        }
        // "Yes" is as risky as its question.
        let asked = |text: &str| with_question(click("Yes"), "Yes", &[text, "Yes", "No"]);
        assert!(!allowed(asked(
            "Are you sure you want to delete this file?"
        )));
        assert!(allowed(asked("Do you want to open the next page?")));
        assert!(allowed(with_question(click("Save"), "Save", &["Delete"])));
        let press = |keys: &str, focus: &Focus| {
            check_keys(&explorer(), Some(focus), &parse_keys(keys).unwrap())
        };
        let file = press("delete", &focus("ListItem", "photo.jpg")).unwrap();
        assert!(!allowed(file));
        let chat = window("chrome.exe", "Chrome_WidgetWin_1", "Chat");
        let enter = parse_keys("enter").unwrap();
        for unknown in [focus("Edit", "Type a message"), focus("Pane", "")] {
            assert!(!allowed(check_keys(&chat, Some(&unknown), &enter).unwrap()));
        }
        let search = check_keys(&chat, Some(&focus("Edit", "Search")), &enter);
        assert!(allowed(search.unwrap()));
    }

    #[test]
    fn high_risk_names_always_need_approval() {
        for name in HIGH_CLICKS.iter().chain(SENSITIVE_CLICKS).copied().chain([
            "&Delete",
            "Delete (Ctrl+D)",
            "Submit form",
            "Don\u{2019}t save",
            "REMOVE\u{2026}",
        ]) {
            for kind in ["Button", "MenuItem", "Hyperlink", "ListItem", "CheckBox"] {
                let verdict = check_click(&notepad(), &control(0, kind, name)).unwrap();
                assert_eq!(verdict.risk, Risk::High, "{kind} {name}");
                assert!(verdict.clear(true).is_none(), "{kind} {name}");
            }
        }
    }

    #[test]
    fn unknown_buttons_are_high_risk() {
        for name in [
            "Alpha",
            "Back up",
            "Go",
            "Restore",
            "Enable",
            "Newsletter",
            "",
        ] {
            let verdict = click_risk(&notepad(), &control(0, "Button", name));
            assert_eq!(verdict.risk, Risk::High, "{name}");
        }
        assert_eq!(
            click_risk(&notepad(), &control(0, "Text", "Go")).risk,
            Risk::High
        );
    }

    #[test]
    fn a_button_that_the_user_named_is_not_unclear() {
        let verdict = |name| click_risk(&notepad(), &control(0, "Button", name)).named_by_user();
        assert_eq!(verdict("Alpha"), Verdict::MEDIUM);
        assert_eq!(verdict("Delete").risk, Risk::High);
        assert_eq!(verdict("Buy now").risk, Risk::Blocked);
    }

    #[test]
    fn enter_after_a_file_name_only_saves() {
        let enter = parse_keys("enter").unwrap();
        let name = focus("Edit", "File name:");
        let dialog = window("notepad.exe", "#32770", "Save as");
        let page = window("chrome.exe", "Chrome_WidgetWin_1", "Page - Google Chrome");
        let check = |window| risk(check_keys(window, Some(&name), &enter));
        assert_eq!(check(&dialog), Risk::Medium);
        assert_eq!(check(&page), Risk::High);
    }

    #[test]
    fn enter_in_a_search_box_only_searches() {
        let enter = parse_keys("enter").unwrap();
        let page = window("chrome.exe", "Chrome_WidgetWin_1", "Page - Google Chrome");
        for name in ["Search", "Search mail", "Find in page"] {
            let verdict = check_keys(&page, Some(&focus("Edit", name)), &enter);
            assert_eq!(risk(verdict), Risk::Low, "{name}");
        }
        for name in ["Message", "Comment", "", "Researcher name"] {
            let verdict = check_keys(&page, Some(&focus("Edit", name)), &enter);
            assert_eq!(risk(verdict), Risk::High, "{name}");
        }
    }

    #[test]
    fn safe_lists_never_contain_a_risky_word() {
        for name in SAFE_BUTTONS.iter().chain(MEDIUM_BUTTONS) {
            assert!(
                !has_any(name, HIGH_CLICKS) && !has_any(name, BLOCKED_CLICKS),
                "{name}"
            );
        }
    }

    #[test]
    fn medium_risk_asks_unless_the_user_named_it() {
        assert!(Verdict::MEDIUM.clear(true).is_some());
        assert!(Verdict::MEDIUM.clear(false).is_none());
        assert!(Verdict::LOW.clear(false).is_some());
    }

    #[test]
    fn a_blocked_action_cannot_be_approved() {
        let blocked = click_risk(&notepad(), &control(0, "Button", "Buy now"));
        assert!(blocked.clear(true).is_none() && blocked.approved_by_user().is_none());
    }

    #[test]
    fn files_are_only_selected_so_their_names_do_not_matter() {
        assert_eq!(
            click_risk(&explorer(), &control(0, "ListItem", "Delete me.txt")).risk,
            Risk::Low
        );
    }

    #[test]
    fn payments_and_captchas_are_blocked() {
        for name in [
            "Buy now",
            "Pay",
            "Place order",
            "I'm not a robot",
            "Run as administrator",
        ] {
            assert_eq!(
                click_risk(&notepad(), &control(0, "Button", name)).risk,
                Risk::Blocked,
                "{name}"
            );
        }
    }

    #[test]
    fn ordinary_controls_run_without_a_question() {
        let mut menu = control(0, "MenuItem", "File");
        menu.abilities.push(Ability::Expand);
        menu.state = "expandSome(0)".into();
        for c in [
            menu,
            control(0, "Button", "Save"),
            control(0, "Button", "Bold (Ctrl+B)"),
            control(0, "Button", "New tab"),
            control(0, "ListItem", "Display"),
            control(0, "Edit", "Sender name"),
            control(0, "CheckBox", "Word wrap"),
        ] {
            assert!(
                check_click(&notepad(), &c).unwrap().clear(true).is_some(),
                "{}",
                c.name
            );
        }
        let calculator = window(
            "applicationframehost.exe",
            "ApplicationFrameWindow",
            "Calculator",
        );
        assert_eq!(
            click_risk(&calculator, &control(0, "Button", "Seven")).risk,
            Risk::Low
        );
    }

    #[test]
    fn nothing_ends_the_session_without_a_question() {
        let settings = window(
            "applicationframehost.exe",
            "ApplicationFrameWindow",
            "Settings",
        );
        for name in [
            "Restart now",
            "Update and restart",
            "Restart",
            "Shut down",
            "Sign out",
            "Log off",
            "Reboot",
            "Hibernate",
        ] {
            for kind in ["Button", "MenuItem", "ListItem", "Hyperlink"] {
                let verdict = check_click(&settings, &control(0, kind, name)).unwrap();
                assert!(verdict.clear(true).is_none(), "{name} {kind}");
                assert!(verdict.allowed_by_setting().is_none(), "{name} {kind}");
                let named = verdict.named_by_user();
                assert!(named.allowed_by_setting().is_none(), "{name} {kind}");
            }
            let drawn = Drawn {
                on: Some(name),
                near: &[],
            };
            let verdict = check_place(&settings, &[], drawn).unwrap();
            assert!(verdict.allowed_by_setting().is_none(), "drawn {name}");
        }
    }

    #[test]
    fn it_is_known_what_changes_windows() {
        let settings = window(
            "applicationframehost.exe",
            "ApplicationFrameWindow",
            "Settings",
        );
        let mode = control(0, "ComboBox", "Choose your mode");
        assert_eq!(effect(&settings, &mode, None), Some(Effect::Setting));
        assert_eq!(effect(&notepad(), &mode, None), None);
        let mut toggle = control(0, "Button", "Bluetooth");
        assert_eq!(effect(&settings, &toggle, None), None);
        toggle.abilities.push(Ability::Toggle);
        assert_eq!(effect(&settings, &toggle, None), Some(Effect::Setting));
        let page = control(0, "ListItem", "Personalization");
        let dark = control(0, "ListItem", "Dark");
        assert_eq!(effect(&settings, &dark, Some(&mode)), Some(Effect::Setting));
        assert_eq!(effect(&settings, &page, None), None);
        let mut close = control(0, "Button", "Close Settings");
        close.automation_id = "Close".into();
        let mut tab = control(0, "Button", "Close");
        assert_eq!(effect(&notepad(), &tab, None), None, "an advertisement");
        tab.class_name = "TabCloseButton".into();
        assert_eq!(effect(&notepad(), &tab, None), Some(Effect::Close));
        assert_eq!(effect(&settings, &close, None), Some(Effect::Close));
        // Also with the setting that nothing needs a question.
        let verdict = click_risk(&settings, &mode).unasked();
        assert!(verdict.clear(true).is_none() && verdict.allowed_by_setting().is_none());
    }

    #[test]
    fn explorer_cannot_be_used_to_reach_a_terminal() {
        assert!(refused(check_click(
            &explorer(),
            &control(0, "MenuItem", "Open in Terminal")
        )));
        let taskbar = window("explorer.exe", "Shell_TrayWnd", "");
        assert!(refused(check_click(
            &taskbar,
            &control(0, "Button", "Terminal - 1 running window")
        )));
        assert!(refused(check_text_target(
            &explorer(),
            &focus("Edit", "Address Bar")
        )));
        let mut inner = focus("Edit", "");
        inner.ancestors.push("Address Band Root".into());
        assert!(refused(check_text_target(&explorer(), &inner)));
        let start = window("searchhost.exe", "Windows.UI.Core.CoreWindow", "Search");
        assert!(refused(check_text_target(
            &start,
            &focus("Edit", "Search box")
        )));
    }

    #[test]
    fn the_browser_address_bar_is_not_the_explorer_one() {
        let chrome = window(
            "chrome.exe",
            "Chrome_WidgetWin_1",
            "New Tab - Google Chrome",
        );
        assert!(check_text_target(&chrome, &focus("Edit", "Address and search bar")).is_ok());
    }

    #[test]
    fn password_fields_are_refused() {
        let mut secret = focus("Edit", "Your secret");
        secret.control.is_password = true;
        assert!(refused(check_text_target(&notepad(), &secret)));
        // "Show password" can turn the marked field into a normal one.
        assert!(refused(check_text_target(
            &notepad(),
            &focus("Edit", "Password")
        )));
        assert!(refused(check_click(&notepad(), &secret.control)));
        assert!(refused(check_keys(
            &notepad(),
            Some(&secret),
            &parse_keys("ctrl+v").unwrap()
        )));
    }

    #[test]
    fn terminals_inside_editors_are_refused() {
        let code = window(
            "code.exe",
            "Chrome_WidgetWin_1",
            "main.rs - Visual Studio Code",
        );
        assert!(refused(check_text_target(
            &code,
            &focus("Edit", "Terminal 1, powershell")
        )));
    }

    #[test]
    fn typing_needs_a_text_box() {
        assert!(matches!(
            check_text_target(&notepad(), &focus("Button", "File")),
            Err(Error::Failed(_))
        ));
        let read_only = Focus {
            read_only: true,
            ..focus("Document", "Page")
        };
        assert!(check_text_target(&notepad(), &read_only).is_err());
    }

    #[test]
    fn keys_depend_on_what_has_the_keyboard() {
        let key = |k: &str| parse_keys(k).unwrap();
        let doc = focus("Document", "Text editor");
        let edit = focus("Edit", "Search");
        let file = focus("ListItem", "report.docx");
        let mut omnibox = focus("Edit", "Address and search bar");
        omnibox.control.class_name = "OmniboxViewViews".into();
        let mut secret = focus("Edit", "x");
        secret.control.is_password = true;
        for (window, focus, keys, want) in [
            (notepad(), Some(&doc), "enter", Risk::Low),
            (notepad(), Some(&edit), "enter", Risk::Low),
            (
                notepad(),
                Some(&focus("Edit", "Message")),
                "enter",
                Risk::High,
            ),
            (notepad(), Some(&omnibox), "enter", Risk::Low),
            (notepad(), Some(&edit), "delete", Risk::Low),
            (notepad(), Some(&secret), "enter", Risk::Blocked),
            (explorer(), Some(&file), "delete", Risk::High),
            (explorer(), Some(&file), "ctrl+z", Risk::High),
            (explorer(), Some(&file), "enter", Risk::Blocked),
            (
                notepad(),
                Some(&focus("Button", "Send")),
                "enter",
                Risk::High,
            ),
            (
                notepad(),
                Some(&focus("Button", "Send")),
                "space",
                Risk::High,
            ),
            (
                notepad(),
                Some(&focus("Button", "Buy now")),
                "enter",
                Risk::Blocked,
            ),
            (notepad(), None, "space", Risk::Blocked),
            (notepad(), None, "down", Risk::Low),
            (notepad(), None, "ctrl+s", Risk::Medium),
        ] {
            let name = focus.map(|f| f.control.name.clone());
            assert_eq!(
                risk(check_keys(&window, focus, &key(keys))),
                want,
                "{keys} on {name:?}"
            );
        }
    }

    #[test]
    fn text_is_checked() {
        assert!(check_text("Hello \u{1F600}", false).is_ok());
        assert!(check_text("a\nb", true).is_ok());
        assert!(refused(check_text("a\nb", false)));
        assert!(refused(check_text("a\tb", true)));
        assert!(refused(check_text(&"x".repeat(5001), true)));
    }
}
