//! Added for Hukum, not a part of TinyASR: sound that is known to be one request.

use alloc::string::String;
use alloc::vec::Vec;

use crate::session::TAIL;
use crate::text::{show_quotes, units, words};
use crate::{Models, Word};

/// Words that become more likely, with their scores ([`crate::DEFAULT_CONTEXT_SCORE`]).
pub struct Expected<'a> {
    pub names: &'a [&'a str],
    /// The score of the names until one of them was heard, and after that.
    pub once: f32,
    pub again: f32,
    pub words: &'a [(&'a str, f32)],
}

impl Models {
    /// Only for [`Self::decode`]: without a VAD.
    #[cfg(feature = "std")]
    pub fn for_requests(asr: &std::path::Path) -> Result<Models, &'static str> {
        Ok(Models { asr: crate::model::Model::from_file(asr)?, vad: crate::vad::Vad::none(), para: None, exec: None })
    }

    /// All of `pcm` (at most 20 s) as one piece. [`crate::Transcription`] asks the VAD first, which finds nothing in
    /// quiet or noisy speech; here the caller knows that somebody spoke.
    pub fn decode(&self, pcm: &[f32], lang: &str, beam: usize, expected: &Expected) -> Result<Vec<Word>, String> {
        let lang = self.one_lang(lang)?;
        let mut audio = pcm.to_vec();
        audio.resize(pcm.len() + TAIL, 0.0);
        let info = &self.asr.langs[lang];
        let graph = self.asr.build_names(lang, expected);
        let tokens = self.with_threads(|| match self.asr.encode_audio(&audio, lang) {
            Some((enc, frames)) => self.asr.search(&enc, frames, lang, beam, false, graph.as_ref()),
            None => Vec::new(),
        });
        let words = units(words(&self.asr.pieces, &tokens, 0.0), info.units);
        Ok(words.into_iter().map(|w| Word { text: show_quotes(w.w, info), start: w.t as f32, end: w.te as f32, join: w.join }).collect())
    }
}
