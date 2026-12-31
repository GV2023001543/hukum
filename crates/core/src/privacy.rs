//! Private Mode and the one gate for every provider request (PRD section 15).
//!
//! M3 and M4 may only send a request with a `Permit`, and must get a new one
//! for every try, including model checks and retries. They must also turn
//! off redirects, because a redirect would skip this gate.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use url::{Host, Url};

use crate::types::{Error, Result};

/// Shown before cloud AI is turned on for the first time.
pub const CONSENT: &str = "\
To do tasks with several steps, Hukum sends this to H Company's cloud AI:
  - your command and your answers to its questions
  - the name and title of the window it works in
  - up to 50 names from that window, and the text in its text boxes
  - the last 5 actions and their results
  - sometimes a picture of that window
This can include private text that is visible in the window.
Password fields are never read or sent. Other windows are never sent.
Hukum does not save any of this. H Company says it does not store it either.
Websites and apps that you open yourself still use the internet.";

/// The only cloud address Hukum may ever contact.
const CLOUD_HOST: &str = "api.hcompany.ai";

pub struct Gate {
    private_mode: AtomicBool,
    cloud_consent: AtomicBool,
}

/// Permission for ONE request to ONE address. It cannot be copied.
#[derive(Debug)]
#[must_use]
pub struct Permit {
    url: Url,
    cloud: bool,
}

impl Permit {
    /// Uses up the permit.
    pub fn into_url(self) -> Url {
        self.url
    }
    /// True if data leaves this computer. The app must then show its icon.
    pub fn is_cloud(&self) -> bool {
        self.cloud
    }
}

/// The choices that are kept between runs. A missing or damaged file
/// means private.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choices {
    pub private_mode: bool,
    pub cloud_consent: bool,
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
    /// Listen for "Hukum" all the time.
    #[serde(default = "yes")]
    pub wake: bool,
    /// Answer with a voice when the user asked with their voice. Off until
    /// the user wants it. The old name was on by default, so it is not read.
    #[serde(default, rename = "talk_back")]
    pub speak: bool,
    /// The user saw the setup window and does not need it again.
    #[serde(default)]
    pub setup_seen: bool,
    /// Get missing model files without asking, until the user says no.
    #[serde(default = "yes")]
    pub get_models: bool,
    /// Do everything without a question. Only the user turns this on.
    #[serde(default)]
    pub never_ask: bool,
}

fn yes() -> bool {
    true
}

fn default_hotkey() -> String {
    "Ctrl+Alt+Space".into()
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            private_mode: true,
            cloud_consent: false,
            hotkey: default_hotkey(),
            wake: true,
            speak: false,
            setup_seen: false,
            get_models: true,
            never_ask: false,
        }
    }
}

impl Choices {
    /// `%LOCALAPPDATA%\Hukum\settings.json`
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA")?;
        Some(Path::new(&base).join("Hukum").join("settings.json"))
    }

    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let write = || -> std::io::Result<()> {
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::write(path, serde_json::to_string(self)?)
        };
        write().map_err(|_| Error::failed("the setting could not be saved. Try again."))
    }

    pub fn gate(&self) -> Gate {
        let gate = Gate::default();
        gate.set_private_mode(self.private_mode);
        gate.set_cloud_consent(self.cloud_consent);
        gate
    }
}

impl Default for Gate {
    /// Private until the user decides otherwise.
    fn default() -> Self {
        Self {
            private_mode: AtomicBool::new(true),
            cloud_consent: AtomicBool::new(false),
        }
    }
}

impl Gate {
    pub fn set_private_mode(&self, on: bool) {
        self.private_mode.store(on, SeqCst);
    }
    pub fn private_mode(&self) -> bool {
        self.private_mode.load(SeqCst)
    }
    /// Only after the user saw the list of what may be sent.
    pub fn set_cloud_consent(&self, given: bool) {
        self.cloud_consent.store(given, SeqCst);
    }

    pub fn permit(&self, address: &str) -> Result<Permit> {
        let blocked = |why: &str| Err(Error::refused(format!("{why} Nothing was sent.")));
        let Ok(url) = Url::parse(address) else {
            return blocked("the AI provider address is not valid.");
        };
        if !url.username().is_empty() || url.password().is_some() {
            return blocked("the AI provider address contains a user name.");
        }
        // Exactly 127.0.0.1. The name "localhost" could point elsewhere.
        if url.host() == Some(Host::Ipv4(std::net::Ipv4Addr::LOCALHOST)) {
            if matches!(url.scheme(), "http" | "https") {
                return Ok(Permit { url, cloud: false });
            }
            return blocked("the local AI address is not a web address.");
        }
        if self.private_mode() {
            return blocked(
                "this needs the cloud AI, but Private Mode is on. You can turn it off in Settings or with: hukum-cli private off.",
            );
        }
        if !self.cloud_consent.load(SeqCst) {
            return blocked("you have not agreed to use cloud AI yet.");
        }
        let known = url.scheme() == "https"
            && url.host_str() == Some(CLOUD_HOST)
            && url.port_or_known_default() == Some(443);
        if !known {
            return blocked("this is not the known cloud AI address.");
        }
        Ok(Permit { url, cloud: true })
    }
}

/// The models are public files. Getting them sends nothing about the user, so
/// it is allowed in Private Mode, but only after they click Download.
pub(crate) fn may_download(url: &Url) -> bool {
    let known = |host: &str| host == "huggingface.co" || host.ends_with(".hf.co");
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && url.username().is_empty()
        && url.host_str().is_some_and(known)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLOUD: &str = "https://api.hcompany.ai/v1/chat/completions";
    const LOCAL: &str = "http://127.0.0.1:11434/api/chat";

    fn open_gate() -> Gate {
        let gate = Gate::default();
        gate.set_private_mode(false);
        gate.set_cloud_consent(true);
        gate
    }

    #[test]
    fn private_mode_is_on_at_first() {
        let gate = Gate::default();
        assert!(gate.private_mode());
        assert!(gate.permit(CLOUD).is_err());
    }

    #[test]
    fn private_mode_blocks_everything_but_this_computer() {
        let gate = open_gate();
        gate.set_private_mode(true);
        for address in [
            CLOUD,
            "https://api.hcompany.ai/v1/models",
            "https://example.com/",
            "http://localhost:11434/api/chat",
            "http://127.0.0.1.evil.com/",
            "http://127.0.0.1@evil.com/",
            "http://evil.com/#127.0.0.1",
            "http://evil.com\\@127.0.0.1/",
            "http://127.0.0.2/",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://192.168.1.5/",
            "file://127.0.0.1/c$/x",
            "",
        ] {
            assert!(gate.permit(address).is_err(), "{address}");
        }
        let permit = gate.permit(LOCAL).unwrap();
        assert!(!permit.is_cloud());
        assert_eq!(permit.into_url().as_str(), LOCAL);
    }

    #[test]
    fn a_damaged_settings_file_means_private() {
        let folder = std::env::temp_dir().join(format!("hukum-choices-{}", std::process::id()));
        let path = folder.join("settings.json");
        assert_eq!(Choices::load(&path), Choices::default());
        let open = Choices {
            private_mode: false,
            cloud_consent: true,
            hotkey: "F9".into(),
            ..Choices::default()
        };
        open.save(&path).unwrap();
        assert_eq!(Choices::load(&path), open);
        assert!(Choices::load(&path).gate().permit(CLOUD).is_ok());
        for damaged in ["", "{", "{\"private_mode\":false}", "{\"private_mode\":0}"] {
            std::fs::write(&path, damaged).unwrap();
            assert!(Choices::load(&path).gate().permit(CLOUD).is_err());
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn it_does_not_talk_back_unless_asked() {
        // A file from the version that answered with a voice.
        let old = r#"{"private_mode":false,"cloud_consent":true,"speak":true,"wake":true}"#;
        let old: Choices = serde_json::from_str(old).unwrap();
        assert!(!old.speak && old.wake && old.cloud_consent);
        let new = Choices { speak: true, ..old };
        let kept = serde_json::to_string(&new).unwrap();
        assert!(serde_json::from_str::<Choices>(&kept).unwrap().speak);
    }

    #[test]
    fn cloud_needs_consent() {
        let gate = open_gate();
        assert!(gate.permit(CLOUD).unwrap().is_cloud());
        gate.set_cloud_consent(false);
        assert!(gate.permit(CLOUD).is_err());
    }

    #[test]
    fn only_the_known_cloud_address_is_allowed() {
        let gate = open_gate();
        for address in [
            "http://api.hcompany.ai/v1/",
            "https://api.hcompany.ai.evil.com/",
            "https://evil.com/api.hcompany.ai",
            "https://api.hcompany.ai:8443/",
            "https://key@api.hcompany.ai/",
        ] {
            assert!(gate.permit(address).is_err(), "{address}");
        }
    }

    #[test]
    fn turning_private_mode_on_stops_the_next_try() {
        let gate = open_gate();
        let _ = gate.permit(CLOUD).unwrap();
        gate.set_private_mode(true);
        assert!(gate.permit(CLOUD).is_err());
    }
}
