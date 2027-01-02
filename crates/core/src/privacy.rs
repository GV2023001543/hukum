//! Private Mode and the one gate for every provider request (PRD section 15).
//!
//! M3 and M4 may only send a request with a `Permit`, and must get a new one
//! for every try, including model checks and retries. They must also turn
//! off redirects, because a redirect would skip this gate.

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use url::{Host, Url};

use crate::brain::services::{Id, Services, origin};
use crate::tongue::{self, Tongue};
use crate::types::{Error, Result};

pub struct Gate {
    private_mode: AtomicBool,
    /// The user agreed to send data to exactly these, such as
    /// `https://api.hcompany.ai`. Nothing else may ever be contacted.
    agreed: Mutex<BTreeSet<String>>,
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

/// The choices that are kept between runs. A damaged file means private.
/// Without a file, Private Mode is off, and still nothing is sent before the
/// user agreed to a service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choices {
    pub private_mode: bool,
    /// From versions with only one service. Now it is part of `services`.
    #[serde(default, rename = "cloud_consent", skip_serializing)]
    pub(crate) old_consent: bool,
    #[serde(default)]
    pub services: Services,
    #[serde(default = "default_hotkey")]
    pub hotkey: String,
    /// Listen for "Hukum" all the time.
    #[serde(default = "yes")]
    pub wake: bool,
    /// Answer with a voice when the user asked with their voice. Off until
    /// the user wants it. The old name was on by default, so it is not read.
    #[serde(default, rename = "talk_back")]
    pub speak: bool,
    /// The note after the installation was there. It comes only once.
    #[serde(default)]
    pub setup_seen: bool,
    /// Get missing model files without asking, until the user says no.
    #[serde(default = "yes")]
    pub get_models: bool,
    /// Do everything without a question. Only the user turns this on.
    #[serde(default)]
    pub never_ask: bool,
    /// Take pictures of the screen when a task or a question needs them.
    #[serde(default = "yes")]
    pub look: bool,
    /// The AI service works first, and the AI on this PC only without it.
    #[serde(default)]
    pub cloud_first: bool,
    /// Remember things about the user, on this computer only.
    #[serde(default = "yes")]
    pub memory: bool,
    /// Also notice things, and not only keep what the user says.
    #[serde(default = "yes")]
    pub learning: bool,
    /// Keep approved examples, to train a model on this computer with them.
    /// Only the user turns this on.
    #[serde(default)]
    pub adapt: bool,
    /// What the user speaks besides English. `None` until they choose: then
    /// Windows knows it.
    #[serde(default)]
    pub languages: Option<Vec<Tongue>>,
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
            private_mode: false,
            old_consent: false,
            services: Services::default(),
            hotkey: default_hotkey(),
            wake: true,
            speak: false,
            setup_seen: false,
            get_models: true,
            never_ask: false,
            look: true,
            cloud_first: false,
            memory: true,
            learning: true,
            adapt: false,
            languages: None,
        }
    }
}

impl Choices {
    /// What the user speaks besides English.
    pub fn tongues(&self) -> Vec<Tongue> {
        if !tongue::OFFERED {
            return Vec::new();
        }
        self.languages.clone().unwrap_or_else(tongue::of_this_pc)
    }

    /// `%LOCALAPPDATA%\Hukum\settings.json`
    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA")?;
        Some(Path::new(&base).join("Hukum").join("settings.json"))
    }

    pub fn load(path: &Path) -> Self {
        let mut choices: Self = match std::fs::read_to_string(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => Self::default(),
            read => read
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_else(|| Self {
                    private_mode: true,
                    ..Self::default()
                }),
        };
        if std::mem::take(&mut choices.old_consent) {
            choices.services.agree(Id::Holo);
        }
        choices
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let write = || -> std::io::Result<()> {
            let text = serde_json::to_string(self)?;
            write_atomic(path, text.as_bytes())
        };
        write().map_err(|_| Error::failed("the setting could not be saved. Try again."))
    }

    pub fn gate(&self) -> Gate {
        let gate = Gate::default();
        gate.set_private_mode(self.private_mode);
        gate.set_agreed(self.services.agreed_origins());
        gate
    }
}

impl Default for Gate {
    /// Private until the user decides otherwise.
    fn default() -> Self {
        Self {
            private_mode: AtomicBool::new(true),
            agreed: Mutex::default(),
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
    pub fn set_agreed(&self, origins: BTreeSet<String>) {
        *self.agreed.lock().unwrap_or_else(|p| p.into_inner()) = origins;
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
        if url.scheme() != "https" {
            return blocked("the AI provider address is not a secure one.");
        }
        let agreed = self.agreed.lock().unwrap_or_else(|p| p.into_inner());
        if !origin(url.as_str()).is_some_and(|origin| agreed.contains(&origin)) {
            return blocked("you have not agreed to send data to this AI service yet.");
        }
        Ok(Permit { url, cloud: true })
    }
}

/// Write beside `path` and swap it in, so a crash never leaves half a file.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder)?;
    }
    let mut name = path
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "missing file name"))?;
    name.push(".tmp");
    let temp = path.with_file_name(name);
    let write = || -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, path)
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

/// The models are public files. Getting them sends nothing about the user, so
/// it is allowed in Private Mode.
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
        gate.set_agreed(["https://api.hcompany.ai".to_string()].into());
        gate
    }

    #[test]
    fn private_mode_is_on_at_first() {
        let gate = Gate::default();
        assert!(gate.private_mode());
        assert!(gate.permit(CLOUD).is_err());
    }

    #[test]
    fn a_new_installation_has_the_wanted_settings() {
        let new = Choices::default();
        assert!(new.wake && new.look && new.get_models && new.memory && new.learning);
        assert!(!new.adapt, "training is only for who wants it");
        assert!(!new.speak && !new.private_mode && !new.never_ask && !new.setup_seen);
        // Private Mode is off, and still nothing leaves before the consent.
        for about in crate::brain::services::ALL.iter() {
            let local = about.id == Id::Ollama;
            assert_eq!(
                new.gate().permit(about.base).is_ok(),
                local,
                "{}",
                about.name
            );
        }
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
        let mut open = Choices {
            private_mode: false,
            hotkey: "F9".into(),
            ..Choices::default()
        };
        open.services.agree(Id::Holo);
        open.save(&path).unwrap();
        assert_eq!(Choices::load(&path), open);
        assert!(Choices::load(&path).gate().permit(CLOUD).is_ok());
        for damaged in [
            "",
            "{",
            r#"{"private_mode":false}"#,
            r#"{"private_mode":0}"#,
            r#"{"private_mode":false,"cloud_consent":true,"services":{"first":"unknown"}}"#,
        ] {
            std::fs::write(&path, damaged).unwrap();
            assert!(Choices::load(&path).gate().permit(CLOUD).is_err());
        }
        std::fs::write(&path, "{").unwrap();
        assert!(Choices::load(&path).private_mode);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn it_does_not_talk_back_unless_asked() {
        // A file from the version that answered with a voice.
        let old = r#"{"private_mode":false,"cloud_consent":true,"speak":true,"wake":true}"#;
        let old: Choices = serde_json::from_str(old).unwrap();
        assert!(!old.speak && old.wake && old.old_consent);
        let new = Choices { speak: true, ..old };
        let kept = serde_json::to_string(&new).unwrap();
        assert!(serde_json::from_str::<Choices>(&kept).unwrap().speak);
    }

    #[test]
    fn each_service_needs_its_own_consent() {
        let gate = open_gate();
        assert!(gate.permit(CLOUD).unwrap().is_cloud());
        for about in crate::brain::services::ALL.iter() {
            let agreed = matches!(about.id, Id::Holo | Id::Ollama);
            assert_eq!(gate.permit(about.base).is_ok(), agreed, "{}", about.name);
        }
        gate.set_agreed(BTreeSet::new());
        assert!(gate.permit(CLOUD).is_err());
    }

    #[test]
    fn the_consent_of_an_older_version_counts_for_its_service_only() {
        let folder = std::env::temp_dir().join(format!("hukum-old-{}", std::process::id()));
        let path = folder.join("settings.json");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&path, r#"{"private_mode":false,"cloud_consent":true}"#).unwrap();
        let choices = Choices::load(&path);
        assert_eq!(choices.services.first, Some(Id::Holo));
        assert!(choices.gate().permit(CLOUD).is_ok());
        assert!(choices.gate().permit("https://api.groq.com/").is_err());
        // Once taken back, it does not return.
        let mut choices = choices;
        choices.services.setups.clear();
        choices.save(&path).unwrap();
        assert!(Choices::load(&path).gate().permit(CLOUD).is_err());
        std::fs::remove_dir_all(&folder).unwrap();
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
