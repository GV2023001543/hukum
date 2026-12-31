//! Spoken answers, with a voice that comes with Windows. Talking stops at
//! once when the user says something new.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use windows::Win32::Media::Speech::{
    IEnumSpObjectTokens, ISpObjectToken, ISpObjectTokenCategory, ISpVoice, SPF_ASYNC,
    SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK, SpObjectTokenCategory, SpVoice,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{HSTRING, PCWSTR, w};

use crate::tongue::Tongue;

/// Newer voices first.
const PLACES: [&str; 2] = [
    r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Speech_OneCore\Voices",
    r"HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\Speech\Voices",
];
/// The languages as Windows numbers them. English: India, then Great
/// Britain, then the USA.
fn numbers(language: Option<Tongue>) -> &'static [&'static str] {
    match language {
        None => &["4009", "809", "409"],
        Some(Tongue::Hindi) => &["439"],
        Some(Tongue::Telugu) => &["44a"],
    }
}
/// In letters.
const MOST: usize = 260;

enum Order {
    Say(String),
    Stop,
}

pub struct Mouth {
    orders: Sender<Order>,
    talking: Arc<AtomicBool>,
}

impl Mouth {
    pub fn new() -> Self {
        let (orders, inbox) = mpsc::channel();
        let talking = Arc::new(AtomicBool::new(false));
        let busy = Arc::clone(&talking);
        let _ = std::thread::Builder::new()
            .name("hukum-mouth".into())
            .spawn(move || run(&inbox, &busy));
        Self { orders, talking }
    }

    pub fn say(&self, text: &str) {
        let text = for_voice(text);
        if !text.is_empty() && self.orders.send(Order::Say(text)).is_ok() {
            self.talking.store(true, SeqCst);
        }
    }

    pub fn stop(&self) {
        let _ = self.orders.send(Order::Stop);
    }

    pub fn is_talking(&self) -> bool {
        self.talking.load(SeqCst)
    }
}

impl Default for Mouth {
    fn default() -> Self {
        Self::new()
    }
}

fn run(inbox: &mpsc::Receiver<Order>, busy: &AtomicBool) {
    let voice = unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance::<_, ISpVoice>(&SpVoice, None, CLSCTX_ALL)
    };
    let mut language = None;
    if let Ok(voice) = &voice {
        let _ = unsafe { voice.SetRate(1) };
        choose(voice, language);
    }
    loop {
        // While it talks, look often whether it is done.
        let wait = Duration::from_millis(if busy.load(SeqCst) { 40 } else { 3_600_000 });
        let order = match inbox.recv_timeout(wait) {
            Ok(order) => Some(order),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let Ok(voice) = &voice else {
            busy.store(false, SeqCst);
            continue;
        };
        let flags = (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0 | SPF_IS_NOT_XML.0) as u32;
        match order {
            Some(Order::Say(text)) => {
                let wanted = Tongue::of_most(&text);
                // Not every PC has a voice for each language, and the others
                // cannot read its letters.
                if wanted == language || choose(voice, wanted) || wanted.is_none() {
                    language = wanted;
                    let started = unsafe { voice.Speak(&HSTRING::from(text), flags, None) };
                    busy.store(started.is_ok(), SeqCst);
                } else {
                    busy.store(false, SeqCst);
                }
            }
            Some(Order::Stop) => {
                let _ = unsafe { voice.Speak(PCWSTR::null(), flags, None) };
                busy.store(false, SeqCst);
            }
            None => {
                if unsafe { voice.WaitUntilDone(0) }.is_ok() && is_done(voice) {
                    busy.store(false, SeqCst);
                }
            }
        }
    }
}

fn is_done(voice: &ISpVoice) -> bool {
    use windows::Win32::Media::Speech::{SPRS_DONE, SPVOICESTATUS};
    let mut status = SPVOICESTATUS::default();
    let known = unsafe { voice.GetStatus(&mut status, std::ptr::null_mut()) };
    known.is_err() || status.dwRunningState & SPRS_DONE.0 as u32 != 0
}

fn choose(voice: &ISpVoice, language: Option<Tongue>) -> bool {
    let all = numbers(language).iter();
    all.flat_map(|number| PLACES.map(|place| (place, number)))
        .filter_map(|(place, number)| find(place, number))
        .any(|token| unsafe { voice.SetVoice(&token) }.is_ok())
}

fn find(place: &str, language: &str) -> Option<ISpObjectToken> {
    unsafe {
        let category: ISpObjectTokenCategory =
            CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL).ok()?;
        category.SetId(&HSTRING::from(place), false).ok()?;
        let wanted = HSTRING::from(format!("Language={language}"));
        let voices: IEnumSpObjectTokens = category.EnumTokens(&wanted, w!("Gender=Female")).ok()?;
        let mut token = None;
        voices.Next(1, &mut token, None).ok()?;
        token
    }
}

/// What to say of an answer: its first sentences, without code and marks.
/// Never the name of Hukum, or it would call itself.
pub fn for_voice(text: &str) -> String {
    let mut plain = String::new();
    let mut in_code = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code || line.is_empty() || line.starts_with('|') {
            // Only what comes before a code block or a table.
            if !plain.is_empty() && (in_code || line.starts_with('|')) {
                break;
            }
            continue;
        }
        let line = line.trim_start_matches(['#', '-', '*', '>', ' ']);
        plain.push_str(line);
        if !line.ends_with(['.', '!', '?', ':', ',', '।']) {
            plain.push('.');
        }
        plain.push(' ');
    }
    let plain = plain.replace(['*', '`', '"', '_'], "");
    let words: Vec<&str> = plain
        .split_whitespace()
        .map(|word| match word {
            w if w.contains("://") => "the link",
            w => w,
        })
        .filter(|word| !word.to_lowercase().starts_with("hukum"))
        .collect();
    let mut out = String::new();
    for word in words {
        if out.chars().count() + word.chars().count() > MOST {
            // Stop at the end of a sentence, if there was one.
            if let Some(end) = out.rfind(['.', '!', '?', '।']) {
                out.truncate(end + out[end..].chars().next().map_or(0, char::len_utf8));
            }
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::for_voice;

    #[test]
    fn only_the_useful_part_is_spoken() {
        assert_eq!(for_voice("Notepad is open."), "Notepad is open.");
        assert_eq!(
            for_voice("Use **print**:\n```python\nprint(1)\n```\nDone."),
            "Use print:"
        );
        assert_eq!(for_voice("# Title\n- one\n- two"), "Title. one. two.");
        assert_eq!(for_voice("See https://x.org/a now."), "See the link now.");
        assert_eq!(for_voice("I am Hukum, hello."), "I am hello.");
        let long = "This is a sentence with several words in it. ".repeat(20);
        let spoken = for_voice(&long);
        assert!(spoken.len() <= 260 && spoken.ends_with("in it."));
        assert_eq!(for_voice("```\ncode\n```"), "");
        let long = "यह एक छोटा वाक्य है। ".repeat(30);
        let spoken = for_voice(&long);
        assert!((200..=260).contains(&spoken.chars().count()) && spoken.ends_with("है।"));
    }
}
