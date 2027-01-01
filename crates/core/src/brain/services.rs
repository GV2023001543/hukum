//! The AI services the user can choose from, and what they set up for each
//! one. Checked against the official docs on 31 December 2026.
//!
//! Keys are not part of this. They live in Windows Credential Manager only.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use url::{Host, Url};

use super::accounts::Account;
use crate::types::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Id {
    Holo,
    Gemini,
    Groq,
    OpenAi,
    Anthropic,
    OpenRouter,
    Ollama,
    Custom,
}

/// What Hukum knows about a service before the user sets it up.
pub struct About {
    pub id: Id,
    pub name: &'static str,
    /// Who gets the data.
    pub company: &'static str,
    /// Ends with a slash. Empty: the user gives it.
    pub base: &'static str,
    /// Empty: the user chooses.
    pub model: &'static str,
    /// Where to get a key, without https://. Empty: it needs none.
    pub key_page: &'static str,
    /// The name of the key in Windows Credential Manager.
    pub key_name: &'static str,
    /// What the company does with the data, in its own words.
    pub data: &'static str,
}

pub static ALL: [About; 8] = [
    About {
        id: Id::Holo,
        name: "H Company Holo",
        company: "H Company",
        base: "https://api.hcompany.ai/v1/",
        model: "holo3-1-35b-a3b",
        key_page: "platform.hcompany.ai/?product=modelsapi",
        // Keys of earlier versions have this name.
        key_name: "H Company API key",
        data: "H Company says it does not store it.",
    },
    About {
        id: Id::Gemini,
        name: "Google Gemini",
        company: "Google",
        base: "https://generativelanguage.googleapis.com/v1beta/openai/",
        model: "gemini-3.5-flash-lite",
        key_page: "aistudio.google.com/apikey",
        key_name: "Google Gemini API key",
        data: "With a free key, Google may use it to improve its products, and people may read \
               it. With a paid key, Google says it does not.",
    },
    About {
        id: Id::Groq,
        name: "Groq",
        company: "Groq",
        base: "https://api.groq.com/openai/v1/",
        model: "qwen/qwen3.8-27b",
        key_page: "console.groq.com/keys",
        key_name: "Groq API key",
        data: "Groq says it does not keep it, except for up to 30 days to look into errors or \
               abuse.",
    },
    About {
        id: Id::OpenAi,
        name: "OpenAI",
        company: "OpenAI",
        base: "https://api.openai.com/v1/",
        model: "gpt-6.2-sol",
        key_page: "platform.openai.com/api-keys",
        key_name: "OpenAI API key",
        data: "OpenAI says it does not train on it, and keeps it for up to 30 days to look for \
               abuse.",
    },
    About {
        id: Id::Anthropic,
        name: "Anthropic Claude",
        company: "Anthropic",
        base: "https://api.anthropic.com/v1/",
        model: "claude-opus-5-6",
        key_page: "platform.claude.com/settings/keys",
        key_name: "Anthropic API key",
        data: "Anthropic says it does not train on it by default, and keeps it for up to 30 \
               days, or longer if it breaks its rules.",
    },
    About {
        id: Id::OpenRouter,
        name: "OpenRouter",
        company: "OpenRouter",
        base: "https://openrouter.ai/api/v1/",
        model: "",
        key_page: "openrouter.ai/settings/keys",
        key_name: "OpenRouter API key",
        data: "OpenRouter passes it on to a company that runs the model you choose. Hukum asks \
               for companies that do not collect it.",
    },
    About {
        id: Id::Ollama,
        name: "Ollama",
        company: "Ollama on this PC",
        base: "http://127.0.0.1:11434/",
        model: "",
        key_page: "",
        key_name: "",
        data: "It stays on this PC. Hukum refuses Ollama models that run in the cloud.",
    },
    About {
        id: Id::Custom,
        name: "Other service",
        company: "this service",
        base: "",
        model: "",
        key_page: "",
        key_name: "API key of the other service",
        data: "Hukum does not know what this service does with it. Read its privacy rules.",
    },
];

impl std::str::FromStr for Id {
    type Err = Error;

    /// The short name, as in the settings file.
    fn from_str(name: &str) -> Result<Self> {
        serde_json::from_value(name.trim().to_lowercase().into())
            .map_err(|_| Error::failed("there is no AI service with this name."))
    }
}

impl Id {
    pub fn about(self) -> &'static About {
        ALL.iter()
            .find(|about| about.id == self)
            .expect("every service is in the list")
    }

    /// The page where the user makes a key.
    pub fn key_link(self) -> Option<String> {
        let page = self.about().key_page;
        (!page.is_empty()).then(|| format!("https://{page}"))
    }

    /// Its key can be left out only here.
    pub fn needs_key(self) -> bool {
        !matches!(self, Id::Ollama | Id::Custom)
    }

    pub fn takes_key(self) -> bool {
        self != Id::Ollama
    }
}

/// How a model says where something is in a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Places {
    /// 0 to 1000, the same as Hukum.
    Thousand,
    Pixels,
}

/// What a model was seen to do in the test. Nothing here is a guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    /// Answers in a given JSON format.
    pub structured: bool,
    /// Can call a function.
    pub functions: bool,
    /// Finds things in a picture. `None`: it never gets one.
    pub sees: Option<Places>,
}

/// What the user set up for one service.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    /// Empty: the usual one.
    pub model: String,
    /// Only for the user's own address.
    pub base: String,
    /// The address that the user agreed to send data to.
    pub agreed: String,
    pub checked: Option<Checked>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Services {
    pub setups: BTreeMap<Id, Setup>,
    /// Who helps if the AI on this PC cannot do it.
    pub first: Option<Id>,
    /// Who goes on, without a question, if the first one does not answer.
    pub then: Option<Id>,
    /// What the user calls the first key for H Company. Empty: nothing yet.
    pub key_name: String,
    /// Further keys for H Company, in the order in which they help.
    pub accounts: Vec<Account>,
}

impl Default for Services {
    fn default() -> Self {
        Self {
            setups: BTreeMap::new(),
            first: Some(Id::Holo),
            then: None,
            key_name: String::new(),
            accounts: Vec::new(),
        }
    }
}

/// `https://host` or `https://host:port`, the part that decides who gets it.
pub fn origin(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    url.has_host().then(|| url.origin().ascii_serialization())
}

fn is_this_pc(url: &Url) -> bool {
    url.host() == Some(Host::Ipv4(std::net::Ipv4Addr::LOCALHOST))
}

/// The user's own address, tidied up.
pub fn check_base(text: &str) -> Result<String> {
    let bad = |why: &str| Err(Error::failed(why));
    let Ok(mut url) = Url::parse(text.trim()) else {
        return bad("that is not a web address. It looks like https://example.com/v1");
    };
    if url.host_str() == Some("localhost") && url.set_host(Some("127.0.0.1")).is_err() {
        return bad("that is not a web address. It looks like http://127.0.0.1:8080/v1");
    }
    if !url.has_host() || !matches!(url.scheme(), "http" | "https") {
        return bad("the address must start with https://");
    }
    if url.scheme() == "http" && !is_this_pc(&url) {
        return bad(
            "only a program on this PC may use http://. Everything else needs https://, or \
             others could read what is sent.",
        );
    }
    if !url.username().is_empty() || url.password().is_some() {
        return bad("the address must not contain a name or a password. Use the key field.");
    }
    if url.query().is_some() || url.fragment().is_some() {
        return bad("the address must not contain ? or #. Use the key field for a key.");
    }
    let path = url.path().trim_end_matches('/');
    let path = path.strip_suffix("/chat/completions").unwrap_or(path);
    let path = format!("{path}/");
    url.set_path(&path);
    Ok(url.into())
}

impl Services {
    fn setup(&self, id: Id) -> Option<&Setup> {
        self.setups.get(&id)
    }

    pub fn model(&self, id: Id) -> &str {
        self.setup(id)
            .map(|setup| setup.model.as_str())
            .filter(|model| !model.is_empty())
            .unwrap_or(id.about().model)
    }

    pub fn base(&self, id: Id) -> &str {
        match (id, self.setup(id)) {
            (Id::Custom, Some(setup)) => &setup.base,
            _ => id.about().base,
        }
    }

    /// Does its data stay on this PC?
    pub fn is_local(&self, id: Id) -> bool {
        Url::parse(self.base(id)).is_ok_and(|url| is_this_pc(&url))
    }

    pub fn first_key_name(&self) -> &str {
        match self.key_name.as_str() {
            "" => "First key",
            name => name,
        }
    }

    /// Did the user agree to send data to exactly this address?
    pub fn agreed(&self, id: Id) -> bool {
        let here = origin(self.base(id));
        here.is_some() && self.setup(id).map(|setup| setup.agreed.clone()) == here
    }

    pub fn agree(&mut self, id: Id) {
        if let Some(here) = origin(self.base(id)) {
            self.setups.entry(id).or_default().agreed = here;
        }
    }

    /// Every cloud address that may be used.
    pub fn agreed_origins(&self) -> BTreeSet<String> {
        ALL.iter()
            .filter(|about| self.agreed(about.id))
            .filter_map(|about| origin(self.base(about.id)))
            .collect()
    }

    pub fn checked(&self, id: Id) -> Option<Checked> {
        let known = Checked {
            structured: true,
            functions: false,
            sees: Some(Places::Thousand),
        };
        let tested = self.setup(id).and_then(|setup| setup.checked);
        // Tested with real tasks before this list existed.
        let usual = id == Id::Holo && self.model(id) == id.about().model;
        tested.or(usual.then_some(known))
    }

    /// Another model or address has to be tested again. Another address also
    /// needs a new consent. Returns true if the key belongs to an old address.
    pub fn set(&mut self, id: Id, model: &str, base: &str) -> Result<bool> {
        let model = model.trim();
        let ok = model.len() <= 200 && model.chars().all(|c| c.is_ascii_graphic());
        if !ok {
            return Err(Error::failed("that is not the name of a model."));
        }
        let base = match id {
            Id::Custom => check_base(base)?,
            _ => String::new(),
        };
        let before = (self.model(id).to_string(), origin(self.base(id)));
        let setup = self.setups.entry(id).or_default();
        let new_address = setup.base != base;
        setup.model = model.into();
        setup.base = base;
        let after = (self.model(id).to_string(), origin(self.base(id)));
        let moved = before.1.is_some() && before.1 != after.1;
        let setup = self.setups.entry(id).or_default();
        if new_address || before.0 != after.0 {
            setup.checked = None;
        }
        if moved {
            setup.agreed.clear();
        }
        if setup.checked.is_none() && id != Id::Holo {
            // Nobody may be asked before the test.
            self.first = self.first.filter(|first| *first != id);
            self.then = self.then.filter(|then| *then != id);
        }
        Ok(moved)
    }

    /// Forgets the model, the address and the consent. Nobody asks it any more.
    pub fn remove(&mut self, id: Id) {
        self.setups.remove(&id);
        if id == Id::Holo {
            self.key_name.clear();
            self.accounts.clear();
        }
        self.first = self.first.filter(|first| *first != id);
        self.then = self.then.filter(|then| self.first.is_some() && *then != id);
    }

    pub fn choose(&mut self, first: Option<Id>, then: Option<Id>) -> Result<()> {
        for id in [first, then].into_iter().flatten() {
            if self.checked(id).is_none() {
                return Err(Error::failed(format!(
                    "{} is not tested yet. Press Test first.",
                    id.about().name
                )));
            }
        }
        self.first = first;
        self.then = then.filter(|then| first.is_some() && first != Some(*then));
        Ok(())
    }
}

/// The user reads this before anything is sent to a service.
pub fn consent(id: Id, base: &str) -> String {
    let about = id.about();
    let company = match (id, origin(base)) {
        (Id::Custom, Some(origin)) => origin,
        _ => about.company.into(),
    };
    format!(
        "\
To do tasks with several steps, Hukum sends this to {company}:
  - your command, your answers, and your last questions to this service
  - the name and title of the window it works in
  - up to 50 names from that window, and the text in its text boxes
  - the last 5 actions and their results
  - sometimes a picture of that window
This can include private text that is visible in the window.
Password fields are never read or sent. Other windows are never sent.
Hukum does not save any of this. {}
Websites and apps that you open yourself still use the internet.",
        about.data
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEES: Checked = Checked {
        structured: true,
        functions: true,
        sees: Some(Places::Pixels),
    };

    #[test]
    fn every_known_address_is_safe() {
        for about in &ALL {
            assert!(std::ptr::eq(about.id.about(), about));
            if about.id == Id::Custom {
                continue;
            }
            assert_eq!(check_base(about.base).unwrap(), about.base);
            assert_eq!(
                about.base.starts_with("https://"),
                about.id != Id::Ollama,
                "{}",
                about.name
            );
            assert_eq!(about.id.needs_key(), !about.key_page.is_empty());
            if let Some(link) = about.id.key_link() {
                assert!(crate::commands::check_url(&link).is_ok(), "{link}");
            }
        }
    }

    #[test]
    fn own_addresses_are_checked() {
        for (text, wanted) in [
            (" https://example.com/v1 ", "https://example.com/v1/"),
            (
                "https://example.com/v1/chat/completions",
                "https://example.com/v1/",
            ),
            ("http://localhost:8080/v1/", "http://127.0.0.1:8080/v1/"),
            ("http://127.0.0.1:1234", "http://127.0.0.1:1234/"),
        ] {
            assert_eq!(check_base(text).unwrap(), wanted);
        }
        for text in [
            "",
            "example.com",
            "http://example.com/v1",
            "http://192.168.1.5:8080/",
            "http://127.0.0.1.evil.com/",
            "https://me:secret@example.com/",
            "https://example.com/?key=1",
            "ftp://127.0.0.1/",
            "file:///c:/x",
        ] {
            assert!(check_base(text).is_err(), "{text}");
        }
    }

    #[test]
    fn a_new_address_needs_a_new_consent_and_a_new_test() {
        let mut all = Services::default();
        all.set(Id::Custom, "m", "https://one.example/v1").unwrap();
        all.agree(Id::Custom);
        all.setups.get_mut(&Id::Custom).unwrap().checked = Some(SEES);
        all.choose(Some(Id::Custom), None).unwrap();
        assert!(all.agreed(Id::Custom) && !all.agreed(Id::Gemini));
        // The same again changes nothing.
        assert!(!all.set(Id::Custom, "m", "https://one.example/v1/").unwrap());
        assert!(all.agreed(Id::Custom) && all.checked(Id::Custom).is_some());
        // Another model: the same company, but nobody knows what it can do.
        assert!(!all.set(Id::Custom, "n", "https://one.example/v1").unwrap());
        assert!(all.agreed(Id::Custom) && all.checked(Id::Custom).is_none());
        assert_eq!(all.first, None);
        // Another company.
        assert!(all.set(Id::Custom, "n", "https://two.example/v1").unwrap());
        assert!(!all.agreed(Id::Custom) && all.agreed_origins().is_empty());
    }

    #[test]
    fn only_tested_services_can_be_chosen() {
        let mut all = Services::default();
        assert_eq!(all.first, Some(Id::Holo));
        assert!(all.choose(Some(Id::Gemini), None).is_err());
        all.setups.entry(Id::Gemini).or_default().checked = Some(SEES);
        all.choose(Some(Id::Gemini), Some(Id::Holo)).unwrap();
        assert_eq!((all.first, all.then), (Some(Id::Gemini), Some(Id::Holo)));
        // The same one twice is no fallback, and neither is one alone.
        all.choose(Some(Id::Holo), Some(Id::Holo)).unwrap();
        assert_eq!(all.then, None);
        all.choose(None, Some(Id::Holo)).unwrap();
        assert_eq!((all.first, all.then), (None, None));
    }

    #[test]
    fn consent_names_who_gets_the_data() {
        assert!(consent(Id::Gemini, "").contains("sends this to Google:"));
        let own = consent(Id::Custom, "https://one.example/v1/");
        assert!(own.contains("sends this to https://one.example:"));
        assert_eq!(serde_json::to_string(&Id::OpenAi).unwrap(), "\"openai\"");
        assert_eq!("OpenAI".parse::<Id>().unwrap(), Id::OpenAi);
        assert!("other".parse::<Id>().is_err());
    }

    #[test]
    fn a_removed_service_is_not_asked_and_has_no_consent() {
        let mut all = Services::default();
        for id in [Id::Gemini, Id::Groq] {
            all.agree(id);
            all.setups.entry(id).or_default().checked = Some(SEES);
        }
        all.choose(Some(Id::Gemini), Some(Id::Groq)).unwrap();
        all.remove(Id::Gemini);
        assert_eq!((all.first, all.then), (None, None));
        assert!(!all.agreed(Id::Gemini) && all.checked(Id::Gemini).is_none());
        // The other one stays as it was.
        assert!(all.agreed(Id::Groq) && all.checked(Id::Groq).is_some());

        all.choose(Some(Id::Groq), Some(Id::Holo)).unwrap();
        all.remove(Id::Holo);
        assert_eq!((all.first, all.then), (Some(Id::Groq), None));
    }
}
