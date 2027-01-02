//! Apps from the Windows Start menu, and opening things (PRD section 11).
//! Nothing here ever builds a command line.

use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    ASSOCF_NONE, ASSOCSTR_APPID, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW, BHID_EnumItems,
    FOLDERID_AppsFolder, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music,
    FOLDERID_Pictures, FOLDERID_Videos, IEnumShellItems, IShellItem, IShellItem2, KF_FLAG_DEFAULT,
    SHGetKnownFolderItem, SHGetKnownFolderPath, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
    ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, Interface, PWSTR, w};

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::commands::{Folder, SettingsPage, check_url};
use crate::router::{self, Match};
use crate::safety;
use crate::types::{Error, Result, WindowId};
use crate::window;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub name: String,
    /// Windows' own ID for the Start menu entry.
    pub id: String,
    /// The program a shortcut points to, if it is a shortcut.
    pub target: Option<String>,
}

impl App {
    /// Terminals, script hosts, Registry Editor, the Run dialog, and
    /// shortcuts to scripts.
    pub fn is_blocked(&self) -> bool {
        let script = |path: &str| {
            let ext = path.rsplit('.').next().unwrap_or("").to_lowercase();
            matches!(
                ext.as_str(),
                "bat"
                    | "cmd"
                    | "ps1"
                    | "vbs"
                    | "vbe"
                    | "js"
                    | "jse"
                    | "wsf"
                    | "wsh"
                    | "hta"
                    | "msc"
                    | "reg"
                    | "py"
                    | "sh"
            )
        };
        router::normalize(&self.name) == "run"
            || self.id.to_lowercase().contains("rundialog")
            || safety::names_a_shell(&self.name)
            || safety::is_blocked_exe(&self.id)
            || self
                .target
                .as_deref()
                .is_some_and(|t| safety::is_blocked_exe(t) || script(t))
    }

    fn is_uninstaller(&self) -> bool {
        router::normalize(&self.name)
            .split(' ')
            .any(|w| w.starts_with("uninstall"))
    }

    /// Does this open window belong to the app?
    pub fn owns(&self, id: WindowId) -> bool {
        if self.id == "Microsoft.Windows.Explorer" {
            return window::describe(id).is_ok_and(|w| w.class_name == "CabinetWClass");
        }
        let same = |a: Option<String>, b: &str| a.is_some_and(|a| a.eq_ignore_ascii_case(b));
        same(window::app_id(id), &self.id)
            || self
                .target
                .as_deref()
                .is_some_and(|t| same(window::exe_path(id), t))
    }
}

/// "the calculator app for me, please" is "calculator".
fn plain_name(name: &str) -> String {
    let mut words: Vec<&str> = name
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|word| !word.is_empty())
        .collect();
    let is = |word: Option<&&str>, any: &[&str]| {
        word.is_some_and(|w| any.contains(&w.to_lowercase().as_str()))
    };
    while words.len() > 1 && is(words.last(), &["app", "application", "please", "me", "for"]) {
        words.pop();
    }
    while words.len() > 1 && is(words.first(), &["the", "my"]) {
        words.remove(0);
    }
    words.join(" ")
}

/// Short names that people use for apps with another name in the Start menu.
const SHORT_NAMES: &[(&str, &str)] = &[
    ("vs code", "Visual Studio Code"),
    ("vscode", "Visual Studio Code"),
    ("v s code", "Visual Studio Code"),
    ("visual code", "Visual Studio Code"),
    ("explorer", "File Explorer"),
    ("files", "File Explorer"),
    ("edge", "Microsoft Edge"),
    ("teams", "Microsoft Teams"),
    ("calc", "Calculator"),
    ("whats app", "WhatsApp"),
    ("note pad", "Notepad"),
];

/// "crome" is one word of "Google Chrome", heard or typed a little wrong.
/// Only if no other app has such a word.
fn misheard(query: &str, names: &[&str]) -> Option<usize> {
    const LETTERS: usize = 5;
    if query.contains(' ') || query.chars().count() < LETTERS {
        return None;
    }
    let near = |name: &str| {
        router::normalize(name).split(' ').any(|word| {
            word.chars().count() >= LETTERS
                && strsim::normalized_damerau_levenshtein(query, word) >= 0.8
        })
    };
    let mut found = (0..names.len()).filter(|&i| near(names[i]));
    found.next().filter(|_| found.next().is_none())
}

/// Worth asking about: the name has the words, or looks much like them.
fn is_near(query: &str, name: &str) -> bool {
    name.starts_with(query)
        || format!(" {name} ").contains(&format!(" {query} "))
        || strsim::normalized_damerau_levenshtein(query, name) >= 0.75
}

/// The apps that [`choose`] would ask about: "Chrome" can be two of them.
pub fn near<'a>(query: &str, apps: &'a [App]) -> Vec<&'a App> {
    let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
    let Match::Many(list) = router::match_name(&plain_name(query), &names) else {
        return Vec::new();
    };
    let plain = router::normalize(&plain_name(query));
    list.iter()
        .map(|&i| &apps[i])
        .filter(|app| !app.is_blocked() && !app.is_uninstaller())
        .filter(|app| is_near(&plain, &router::normalize(&app.name)))
        .collect()
}

/// The app that Windows starts for a link, a mail or a song. `role` is one of
/// the names in teach.rs.
pub fn default_for<'a>(role: &str, apps: &'a [App]) -> Option<&'a App> {
    let what = match role {
        "browser" => w!("https"),
        "mail app" => w!("mailto"),
        "music app" => w!(".mp3"),
        "video player" => w!(".mp4"),
        "pdf reader" => w!(".pdf"),
        "word processor" => w!(".docx"),
        "spreadsheet app" => w!(".xlsx"),
        _ => return None,
    };
    let ask = |part| {
        let mut text = [0u16; 512];
        let mut len = text.len() as u32;
        let to = Some(PWSTR(text.as_mut_ptr()));
        unsafe { AssocQueryStringW(ASSOCF_NONE, part, what, None, to, &mut len) }
            .ok()
            .ok()?;
        let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
        Some(String::from_utf16_lossy(&text[..end])).filter(|text| !text.is_empty())
    };
    let by_id =
        ask(ASSOCSTR_APPID).and_then(|id| apps.iter().find(|app| app.id.eq_ignore_ascii_case(&id)));
    by_id
        .or_else(|| choose(&ask(ASSOCSTR_FRIENDLYAPPNAME)?, apps).ok())
        .filter(|app| !app.is_blocked())
}

/// Choose one app by name, or explain why not.
pub fn choose<'a>(query: &str, apps: &'a [App]) -> Result<&'a App> {
    // "calculator app", unless an app really has that name.
    let short = plain_name(query);
    let is_name = |name: &str| {
        apps.iter()
            .any(|a| router::normalize(&a.name) == router::normalize(name))
    };
    let query = if is_name(query) { query } else { &short };
    let plain = router::normalize(query);
    let known = SHORT_NAMES.iter().find(|(short, _)| *short == plain);
    if let Some((_, full)) = known
        && !apps.iter().any(|a| router::normalize(&a.name) == plain)
        && apps.iter().any(|a| a.name.eq_ignore_ascii_case(full))
    {
        return choose(full, apps);
    }
    let is_path = query.contains(['\\', '/', ':'])
        || [
            ".exe", ".bat", ".cmd", ".ps1", ".com", ".vbs", ".js", ".msi", ".lnk", ".scr",
        ]
        .iter()
        .any(|ext| plain.ends_with(ext));
    if is_path {
        return Err(Error::refused(
            "programs and scripts cannot be opened by file name or path. Use the name shown in \
             the Start menu, such as: open notepad.",
        ));
    }
    let blocked = || {
        Error::refused(format!(
            "\"{}\" is blocked. Hukum never opens terminals, script tools, the Run dialog or \
             Registry Editor.",
            query.trim()
        ))
    };
    if safety::names_a_shell(query) || plain == "run" {
        return Err(blocked());
    }

    let unknown = || {
        Error::failed(format!(
            "no app called \"{}\" is in the Start menu. Check the name there.",
            query.trim()
        ))
    };

    let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
    let mut found = router::match_name(query, &names);
    if !matches!(found, Match::One(_)) {
        // "chrome" should find "Google Chrome", if that is the only one.
        let word = format!(" {plain} ");
        let mut whole = (0..apps.len())
            .filter(|&i| format!(" {} ", router::normalize(names[i])).contains(&word));
        if let (Some(only), None) = (whole.next(), whole.next()) {
            found = Match::One(only);
        } else if let Some(only) = misheard(&plain, &names) {
            found = Match::One(only);
        }
    }
    match found {
        Match::One(i) if apps[i].is_blocked() => Err(blocked()),
        Match::One(i) if apps[i].is_uninstaller() => Err(Error::refused(format!(
            "\"{}\" removes a program. Please open it yourself.",
            apps[i].name
        ))),
        Match::One(i) => Ok(&apps[i]),
        Match::Many(list) => {
            let names: Vec<&str> = list
                .iter()
                .filter(|&&i| !apps[i].is_blocked())
                .map(|&i| names[i])
                .collect();
            if names.is_empty() {
                return Err(blocked());
            }
            // "Photos" is no help for "WhatsApp". Without a good suggestion
            // the AI gets the request, and may know a website.
            let names: Vec<&str> = names
                .into_iter()
                .filter(|name| is_near(&plain, &router::normalize(name)))
                .collect();
            if names.is_empty() {
                return Err(unknown());
            }
            Err(Error::paused(format!(
                "\"{}\" is not clear. Did you mean: {}? Use the full name.",
                query.trim(),
                names.join(", ")
            )))
        }
        Match::None => Err(unknown()),
    }
}

/// Copy a string Windows allocated, then free it.
unsafe fn take(text: PWSTR) -> Option<String> {
    let copy = unsafe { text.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(text.0.cast())) };
    copy
}

/// Shell calls want their own COM thread type, separate from UI Automation.
fn on_shell_thread<T: Send>(work: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| unsafe {
                let ready = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
                let result = work();
                if ready {
                    CoUninitialize();
                }
                result
            })
            .join()
            .unwrap_or_else(|_| Err(Error::failed("Windows could not do that. Try again.")))
    })
}

/// New programs appear in the list after this time at the latest.
const FRESH: Duration = Duration::from_secs(60);

/// The Start menu, read again only after some time.
pub fn known() -> Result<Arc<Vec<App>>> {
    static KNOWN: Mutex<Option<(Instant, Arc<Vec<App>>)>> = Mutex::new(None);
    let known = || KNOWN.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((time, list)) = &*known()
        && time.elapsed() < FRESH
    {
        return Ok(Arc::clone(list));
    }
    let list = Arc::new(list()?);
    *known() = Some((Instant::now(), Arc::clone(&list)));
    Ok(list)
}

pub fn list() -> Result<Vec<App>> {
    on_shell_thread(|| unsafe {
        let failed = |_| Error::failed("the Start menu app list could not be read. Try again.");
        let folder: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None).map_err(failed)?;
        let items: IEnumShellItems = folder
            .BindToHandler(None, &BHID_EnumItems)
            .map_err(failed)?;
        let mut apps = Vec::new();
        loop {
            let mut item = [None];
            // At the end this returns S_FALSE and leaves the item empty.
            let _ = items.Next(&mut item, None);
            let [Some(item)] = item else { break };
            let name = item
                .GetDisplayName(SIGDN_NORMALDISPLAY)
                .ok()
                .and_then(|t| take(t));
            let id = item
                .GetDisplayName(SIGDN_PARENTRELATIVEPARSING)
                .ok()
                .and_then(|t| take(t));
            let (Some(name), Some(id)) = (name, id) else {
                continue;
            };
            let target = item
                .cast::<IShellItem2>()
                .and_then(|i| i.GetString(&PKEY_Link_TargetParsingPath))
                .ok()
                .and_then(|t| take(t))
                .filter(|t| !t.is_empty());
            apps.push(App { name, id, target });
        }
        Ok(apps)
    })
}

/// `what` must come from this file or `check_url`, never from raw user text.
fn launch(what: String) -> Result<()> {
    on_shell_thread(move || {
        let what = HSTRING::from(what);
        let code = unsafe { ShellExecuteW(None, w!("open"), &what, None, None, SW_SHOWNORMAL) };
        // Windows documents values above 32 as success.
        if code.0 as isize > 32 {
            Ok(())
        } else {
            Err(Error::failed(
                "Windows could not open it. Try opening it yourself.",
            ))
        }
    })
}

pub fn launch_app(app: &App) -> Result<()> {
    if app.is_blocked() {
        return Err(Error::refused("this app is blocked."));
    }
    launch(format!("shell:AppsFolder\\{}", app.id))
}

pub fn launch_url(url: &str) -> Result<()> {
    launch(check_url(url)?)
}

pub fn launch_settings(page: SettingsPage) -> Result<()> {
    launch(page.link())
}

/// Where the user allows apps to use the microphone.
pub fn launch_microphone_settings() -> Result<()> {
    launch("ms-settings:privacy-microphone".into())
}

pub fn folder_path(folder: Folder) -> Result<std::path::PathBuf> {
    let id = match folder {
        Folder::Downloads => &FOLDERID_Downloads,
        Folder::Documents => &FOLDERID_Documents,
        Folder::Desktop => &FOLDERID_Desktop,
        Folder::Pictures => &FOLDERID_Pictures,
        Folder::Music => &FOLDERID_Music,
        Folder::Videos => &FOLDERID_Videos,
    };
    let path = unsafe {
        SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None)
            .ok()
            .and_then(|t| take(t))
    }
    .ok_or_else(|| Error::failed("Windows does not know where that folder is."))?;
    Ok(path.into())
}

/// Opens the folder and returns its name, as shown in the window title.
pub fn launch_folder(folder: Folder) -> Result<String> {
    let path = folder_path(folder)?;
    let name = path.file_name().unwrap_or(path.as_os_str());
    let name = name.to_string_lossy().into_owned();
    launch(path.to_string_lossy().into_owned())?;
    Ok(name)
}

/// Only for a path that `files::find` returned.
pub fn launch_document(path: &std::path::Path) -> Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let fits = match path.is_dir() {
        true => !name.contains('{'),
        false => path.is_file() && crate::files::is_document(&name),
    };
    if !fits {
        return Err(Error::refused("only documents can be opened by name."));
    }
    launch(path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extra_words_around_an_app_name_are_dropped() {
        assert_eq!(
            plain_name("the calculator app for me, please"),
            "calculator"
        );
        assert_eq!(plain_name("Notepad"), "Notepad");
        assert_eq!(plain_name("the powershell app"), "powershell");
    }

    fn app(name: &str, id: &str, target: Option<&str>) -> App {
        App {
            name: name.into(),
            id: id.into(),
            target: target.map(Into::into),
        }
    }

    fn apps() -> Vec<App> {
        vec![
            app(
                "Notepad",
                "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App",
                None,
            ),
            app(
                "Google Chrome",
                "Chrome",
                Some(r"C:\Program Files\Google\Chrome\chrome.exe"),
            ),
            app(
                "Calculator",
                "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App",
                None,
            ),
            app(
                "Terminal",
                "Microsoft.WindowsTerminal_8wekyb3d8bbwe!App",
                None,
            ),
            app("Command Prompt", r"{1AC1}\cmd.exe", None),
            app("Registry Editor", r"{F38B}\regedit.exe", None),
            app("Run", "Microsoft.Windows.Shell.RunDialog", None),
            app("Handy Helper", "x", Some(r"C:\Windows\System32\cmd.exe")),
            app("Nightly Job", "y", Some(r"C:\jobs\night.ps1")),
            app("Uninstall Foo", "z", Some(r"C:\Foo\unins000.exe")),
        ]
    }

    #[test]
    fn finds_normal_apps() {
        let apps = apps();
        for (query, name) in [
            ("notepad", "Notepad"),
            ("Chrome", "Google Chrome"),
            ("google chrome", "Google Chrome"),
            ("calc", "Calculator"),
            ("calcualtor", "Calculator"),
            ("the calculator app for me", "Calculator"),
        ] {
            assert_eq!(choose(query, &apps).unwrap().name, name, "{query}");
        }
    }

    #[test]
    fn small_mistakes_are_understood_and_nonsense_is_not_suggested() {
        let mut apps = apps();
        for name in [
            "Photos",
            "Clock",
            "Family",
            "Sound Recorder",
            "Steps Recorder",
            "Git GUI",
        ] {
            apps.push(app(name, name, None));
        }
        for query in ["crome", "chrom", "krome", "open crome"] {
            let found = choose(query, &apps).ok().map(|a| a.name.as_str());
            let wanted = (!query.contains(' ') && query != "krome").then_some("Google Chrome");
            assert_eq!(found, wanted, "{query}");
        }
        for query in ["whats", "slack", "mail", "spotify", "git hub"] {
            assert!(
                matches!(choose(query, &apps), Err(Error::Failed(_))),
                "{query}"
            );
        }
        let Err(Error::Paused(why)) = choose("recorder", &apps) else {
            panic!("two recorders")
        };
        assert!(
            why.contains("Sound Recorder, Steps Recorder")
                || why.contains("Steps Recorder, Sound Recorder")
        );
        assert!(!why.contains("Registry"));
    }

    #[test]
    fn blocked_apps_are_refused_by_any_name() {
        let apps = apps();
        for query in [
            "terminal",
            "powershell",
            "windows powershell",
            "cmd",
            "command prompt",
            "wsl",
            "run",
            "regedit",
            "registry editor",
            "Handy Helper",
            "nightly job",
            "uninstall foo",
            "termin",
            r"C:\Windows\notepad.exe",
            "notepad.exe",
            "evil.bat",
            "shell:startup",
        ] {
            assert!(
                matches!(choose(query, &apps), Err(Error::Refused(_))),
                "{query}"
            );
        }
    }

    #[test]
    fn unknown_apps_are_not_guessed() {
        assert!(matches!(
            choose("photoshop", &apps()),
            Err(Error::Failed(_))
        ));
    }
}
