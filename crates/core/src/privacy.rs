//! Private Mode and the one gate for every provider request (PRD section 15).
//!
//! M3 and M4 may only send a request with a `Permit`, and must get a new one
//! for every try, including model checks and retries. They must also turn
//! off redirects, because a redirect would skip this gate.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use url::{Host, Url};

use crate::types::{Error, Result};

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
            return blocked("Private Mode is on, so cloud AI is off.");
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
