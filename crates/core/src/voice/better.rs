//! A better speech model for the words after the name. It runs in an engine
//! of its own on this computer, so the sound never leaves it. If its files are
//! not here, or it takes too long, the quick model's text is used.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use base64::prelude::{BASE64_STANDARD, Engine as _};
use serde_json::{Value, json};

use super::{RATE, Said};
use crate::brain::net::{self, Net};
use crate::engine::{Connection, Engine};
use crate::privacy::Gate;
use crate::types::{Error, Result};

/// The model writes this before the text. Given to it, it keeps to English.
const ENGLISH: &str = "language English<asr_text>";
const TEXT: &str = "<asr_text>";
/// The quick model notices a word up to half a second late, and the name takes
/// half a second too.
const BEFORE: f32 = 1.0;
const TIMEOUT: Duration = Duration::from_secs(20);
/// For an engine that had to end because there was too little memory.
const WAIT: Duration = Duration::from_millis(1500);

/// A text that is on its way.
pub struct Reading(Receiver<Option<String>>);

impl Reading {
    /// `None`: not in time, or not at all.
    pub fn text(self, limit: Duration) -> Option<String> {
        self.0.recv_timeout(limit).ok().flatten()
    }
}

/// The request is the last part of the sound: `rest` of what was `said`.
pub fn read(engine: &Arc<Engine>, sound: &[f32], said: &Said, rest: &str) -> Reading {
    let begin = said.start_of(rest).unwrap_or_default() - BEFORE;
    let begin = (begin.max(0.0) * RATE as f32) as usize;
    let body = body(&wav(&sound[begin.min(sound.len())..]));
    let (answer, reading) = channel();
    let engine = Arc::clone(engine);
    std::thread::spawn(move || {
        let start = Instant::now();
        let text = engine.connection(WAIT).ok().and_then(|to| ask(&to, &body));
        if text.is_none() && start.elapsed() >= TIMEOUT {
            // It hangs. A fresh one is ready in two seconds.
            engine.restart();
        }
        let _ = answer.send(text);
    });
    Reading(reading)
}

/// "Open the calculator, please", by a computer voice. For a test.
const SAMPLE: &[u8] = include_bytes!("check.wav");

/// Does it understand a recording?
pub fn check(engine: &Arc<Engine>) -> Result<()> {
    let connection = engine.connection(WAIT)?;
    let text = ask(&connection, &body(SAMPLE));
    let text = text.ok_or_else(|| Error::failed("it does not answer."))?;
    if text.to_lowercase().contains("calculator") {
        Ok(())
    } else {
        Err(Error::failed(
            "it runs, but it did not understand a simple recording.",
        ))
    }
}

/// The first text after a start is slow, so the engine reads some silence.
pub fn warm_up(connection: &Connection) -> bool {
    ask(connection, &body(&wav(&[0.0; RATE as usize]))).is_some()
}

fn ask(to: &Connection, body: &Value) -> Option<String> {
    let net = Net::in_background(Arc::new(Gate::default()), TIMEOUT).ok()?;
    let address = format!("{}v1/chat/completions", to.base);
    let key = net::bearer(&to.key).ok()?;
    let answer = net.send(&address, Some(body), &[key], &mut || {}).ok()?;
    (answer.status == 200).then(|| text_in(&answer.body))?
}

fn body(wav: &[u8]) -> Value {
    let sound = json!({"data": BASE64_STANDARD.encode(wav), "format": "wav"});
    json!({
        "messages": [
            {"role": "user", "content": [{"type": "input_audio", "input_audio": sound}]},
            {"role": "assistant", "content": ENGLISH},
        ],
        "temperature": 0,
        "max_tokens": 160,
    })
}

fn text_in(reply: &str) -> Option<String> {
    let reply: Value = serde_json::from_str(reply).ok()?;
    let text = reply["choices"][0]["message"]["content"].as_str()?;
    let text = text.rsplit_once(TEXT).map_or(text, |(_, text)| text);
    Some(text.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// 16 kHz, one channel, 16 bits.
fn wav(sound: &[f32]) -> Vec<u8> {
    let size = sound.len() as u32 * 2;
    let mut file = Vec::with_capacity(size as usize + 44);
    file.extend(b"RIFF");
    file.extend((size + 36).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16_u32.to_le_bytes());
    file.extend([1_u16, 1].map(u16::to_le_bytes).concat());
    file.extend([RATE, RATE * 2].map(u32::to_le_bytes).concat());
    file.extend([2_u16, 16].map(u16::to_le_bytes).concat());
    file.extend(b"data");
    file.extend(size.to_le_bytes());
    for sample in sound {
        file.extend(((sample.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_words_are_taken_from_the_answer() {
        let reply = |text: &str| json!({"choices": [{"message": {"content": text}}]}).to_string();
        let text = text_in(&reply("language English<asr_text>Open\n Notepad. "));
        assert_eq!(text.as_deref(), Some("Open Notepad."));
        assert_eq!(text_in(&reply("Stop.")).as_deref(), Some("Stop."));
        assert_eq!(text_in("{}"), None);
        assert_eq!(text_in("<html>"), None);
    }

    #[test]
    fn a_sound_becomes_a_file() {
        let file = wav(&[0.0, 2.0, -1.0]);
        assert_eq!(file.len(), 50);
        assert_eq!(&file[..4], b"RIFF");
        assert_eq!(&file[24..28], &16_000_u32.to_le_bytes());
        assert_eq!(&file[46..48], &32767_i16.to_le_bytes(), "never too loud");
    }
}
