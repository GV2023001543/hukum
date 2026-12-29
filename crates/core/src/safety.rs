//! Risk rules (PRD section 14), decided only here. M1 has no approval
//! prompt yet, so it refuses High-risk actions. M2 adds the prompt.

use crate::commands::{KeyCombo, KeyRule};
use crate::types::{Control, Error, Focus, Result, WindowInfo};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Risk {
    Normal,
    High,
    Blocked,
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

const HIGH_CLICKS: &[&str] = &[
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
    "install",
    "uninstall",
    "sign out",
    "log out",
    "logout",
    "log off",
    "sign in",
    "log in",
    "shut down",
    "shutdown",
    "restart",
    "reset",
    "power off",
    "yes",
    "confirm",
    "allow",
    "agree",
    "accept",
    "accept all",
    "i agree",
    "transfer",
    "firewall",
    "real-time protection",
    "tamper protection",
    "windows security",
    "defender",
];

const PASSWORD_WORDS: &[&str] = &[
    "password",
    "passcode",
    "passphrase",
    "pin code",
    "cvv",
    "cvc",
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
fn is_launcher(window: &WindowInfo) -> bool {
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

pub fn click_risk(window: &WindowInfo, control: &Control) -> Risk {
    let shell_window = window.exe == "explorer.exe" || is_launcher(window);
    if control.is_password
        || has_any(&control.name, BLOCKED_CLICKS)
        || (shell_window && names_a_shell(&control.name))
    {
        return Risk::Blocked;
    }
    let security_app =
        window.exe == "sechealthui.exe" || has_any(&window.title, &["windows security"]);
    if has_any(&control.name, HIGH_CLICKS) || security_app {
        return Risk::High;
    }
    Risk::Normal
}

pub fn check_click(window: &WindowInfo, control: &Control) -> Result<()> {
    check_window(window)?;
    match click_risk(window, control) {
        Risk::Normal => Ok(()),
        Risk::High => Err(Error::refused(format!(
            "\"{}\" looks like a high-risk action. It needs your approval, which arrives in M2. \
             Please click it yourself.",
            control.name
        ))),
        Risk::Blocked => Err(Error::refused(format!(
            "Hukum never clicks \"{}\". Passwords, payments, captchas, administrator actions and \
             terminals are blocked. Please do it yourself.",
            control.name
        ))),
    }
}

/// May text go into the control that has the keyboard?
pub fn check_text_target(window: &WindowInfo, focus: &Focus) -> Result<()> {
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
    if !focus.is_text() {
        return Err(Error::failed(
            "no text box is selected. Click inside the text box first, then try again.",
        ));
    }
    Ok(())
}

pub fn check_keys(window: &WindowInfo, focus: Option<&Focus>, combo: &KeyCombo) -> Result<()> {
    check_window(window)?;
    let unknown = || {
        Error::refused(format!(
            "I cannot see which control would receive \"{}\". Click the right place first.",
            combo.label
        ))
    };
    match combo.rule {
        KeyRule::Anywhere => Ok(()),
        KeyRule::TextOnly => check_text_target(window, focus.ok_or_else(unknown)?),
        KeyRule::LineBreak => {
            let focus = focus.ok_or_else(unknown)?;
            if focus.multiline {
                return check_text_target(window, focus);
            }
            Err(Error::refused(
                "Enter here could open, send or submit something. That needs your approval, which \
                 arrives in M2. Please press Enter yourself.",
            ))
        }
        KeyRule::Activates => {
            let focus = focus.ok_or_else(unknown)?;
            if focus.is_text() {
                check_text_target(window, focus)
            } else {
                check_click(window, &focus.control)
            }
        }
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
            control: control(0, kind, name),
            ancestors: vec![],
            read_only: false,
            multiline: kind == "Document",
        }
    }
    fn refused(result: Result<()>) -> bool {
        matches!(result, Err(Error::Refused(_)))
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
    fn high_risk_names_are_refused() {
        for name in [
            "Send",
            "&Delete",
            "Delete (Ctrl+D)",
            "Post",
            "Submit form",
            "Uninstall",
            "Sign out",
            "Shut down",
            "Replace all",
            "Yes",
            "Don't save",
            "Don\u{2019}t save",
            "REMOVE…",
        ] {
            assert_eq!(
                click_risk(&notepad(), &control(0, "Button", name)),
                Risk::High,
                "{name}"
            );
            assert!(
                refused(check_click(&notepad(), &control(0, "Button", name))),
                "{name}"
            );
        }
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
                click_risk(&notepad(), &control(0, "Button", name)),
                Risk::Blocked,
                "{name}"
            );
        }
    }

    #[test]
    fn ordinary_names_are_allowed() {
        for name in [
            "Save",
            "File",
            "Seven",
            "Sender name",
            "Postcode",
            "New tab",
            "Display",
        ] {
            assert!(
                check_click(&notepad(), &control(0, "Button", name)).is_ok(),
                "{name}"
            );
        }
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
        assert!(check_keys(&notepad(), Some(&doc), &key("enter")).is_ok());
        assert!(refused(check_keys(&notepad(), Some(&edit), &key("enter"))));
        assert!(check_keys(&notepad(), Some(&edit), &key("delete")).is_ok());
        assert!(check_keys(&explorer(), Some(&file), &key("delete")).is_err());
        assert!(check_keys(&explorer(), Some(&file), &key("ctrl+z")).is_err());
        assert!(refused(check_keys(&explorer(), Some(&file), &key("enter"))));
        assert!(refused(check_keys(
            &notepad(),
            Some(&focus("Button", "Send")),
            &key("space")
        )));
        assert!(refused(check_keys(&notepad(), None, &key("space"))));
        assert!(check_keys(&notepad(), None, &key("down")).is_ok());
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
