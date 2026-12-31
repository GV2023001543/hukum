//! Finds the word "Hukum" in running sound. Three small networks work one
//! after the other: sound to a picture of its pitches, the picture to a
//! description of what is said (both made by others for any speech), and a
//! last one that knows only "Hukum". `voice-training` shows how that one
//! was made: from about 1000 voices, with other people talking around them.

use std::collections::VecDeque;
use std::path::Path;

use super::net::Net;

/// It works in pieces of 80 ms and sees 30 ms from before.
pub const PIECE: usize = 1280;
const BEFORE: usize = 480;
/// Pitches, and pictures each 10 ms.
const PITCHES: usize = 32;
const PICTURES: usize = 76;
const PER_PIECE: usize = PIECE / 160;
/// Numbers in a description, and how many descriptions the last one sees.
const WIDTH: usize = 96;
const DEPTH: usize = 16;

pub struct NameFinder {
    pitches: Net,
    describe: Net,
    judge: Net,
    left: Vec<f32>,
    before: [f32; BEFORE],
    pictures: VecDeque<f32>,
    descriptions: VecDeque<f32>,
}

impl NameFinder {
    pub fn new(folder: &Path) -> Option<Self> {
        Some(Self {
            pitches: Net::load(&folder.join("pitches.onnx"), "input", "output")?,
            describe: Net::load(&folder.join("describe.onnx"), "input_1", "conv2d_19")?,
            judge: Net::load(&folder.join("hukum.onnx"), "input", "output")?,
            left: Vec::new(),
            before: [0.0; BEFORE],
            pictures: VecDeque::new(),
            descriptions: VecDeque::new(),
        })
    }

    /// Forget what was said.
    pub fn clear(&mut self) {
        self.descriptions.clear();
    }

    /// 16 kHz sound. For every 80 ms: how sure is it, from 0 to 1, that
    /// somebody just said the name?
    pub fn feed(&mut self, sound: &[f32]) -> Option<f32> {
        self.left.extend_from_slice(sound);
        let mut best = None;
        while self.left.len() >= PIECE {
            let piece: Vec<f32> = self.left.drain(..PIECE).collect();
            if let Some(score) = self.piece(&piece) {
                best = Some(score.max(best.unwrap_or(0.0)));
            }
        }
        best
    }

    fn piece(&mut self, piece: &[f32]) -> Option<f32> {
        // These networks were made for 16 bit sound.
        let mut sound: Vec<f32> = self
            .before
            .iter()
            .chain(piece)
            .map(|s| s * 32767.0)
            .collect();
        self.before.copy_from_slice(&piece[PIECE - BEFORE..]);
        let shape = [1, sound.len() as i64];
        let picture = self.pitches.run(&mut sound, &shape)?;
        debug_assert_eq!(picture.len(), PER_PIECE * PITCHES);
        self.pictures.extend(picture.iter().map(|p| p / 10.0 + 2.0));
        let extra = self.pictures.len().saturating_sub(PICTURES * PITCHES);
        self.pictures.drain(..extra);
        if self.pictures.len() < PICTURES * PITCHES {
            return None;
        }
        let mut pictures: Vec<f32> = self.pictures.iter().copied().collect();
        let shape = [1, PICTURES as i64, PITCHES as i64, 1];
        let description = self.describe.run(&mut pictures, &shape)?;
        self.descriptions.extend(description);
        let extra = self.descriptions.len().saturating_sub(DEPTH * WIDTH);
        self.descriptions.drain(..extra);
        if self.descriptions.len() < DEPTH * WIDTH {
            return None;
        }
        let mut all: Vec<f32> = self.descriptions.iter().copied().collect();
        let shape = [1, DEPTH as i64, WIDTH as i64];
        self.judge.run(&mut all, &shape)?.first().copied()
    }
}
