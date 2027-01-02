//! The English dictionary that is part of Windows. It says which words are
//! ordinary ones, so that they are never taken for one of the user's names.
//! It works offline, and nothing is ever added to it.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Globalization::{ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{HSTRING, h};

/// Most words come again and again.
fn known() -> &'static Mutex<HashMap<String, bool>> {
    static KNOWN: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    KNOWN.get_or_init(Mutex::default)
}

fn dictionary() -> Option<ISpellChecker> {
    unsafe {
        // Fine if this thread has done it already, in either way.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: ISpellCheckerFactory =
            CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        [h!("en-US"), h!("en-GB"), h!("en-IN")]
            .into_iter()
            .find(|language| {
                factory
                    .IsSupported(*language)
                    .is_ok_and(|yes| yes.as_bool())
            })
            .and_then(|language| factory.CreateSpellChecker(language).ok())
    }
}

/// Which of the words are English? `None`: this Windows has no English
/// dictionary.
pub fn are_english(words: &[&str]) -> Option<Vec<bool>> {
    let mut known = known().lock().ok()?;
    if known.len() > 20_000 {
        known.clear();
    }
    let mut checker = None;
    let mut all = Vec::with_capacity(words.len());
    for word in words {
        let word = word.to_lowercase();
        if let Some(&found) = known.get(&word) {
            all.push(found);
            continue;
        }
        if checker.is_none() {
            checker = Some(dictionary()?);
        }
        let mistakes = unsafe { checker.as_ref()?.Check(&HSTRING::from(word.as_str())) }.ok()?;
        let mut first = None;
        let _ = unsafe { mistakes.Next(&mut first) };
        known.insert(word, first.is_none());
        all.push(first.is_none());
    }
    Some(all)
}
