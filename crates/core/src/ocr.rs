//! Reads the words in a picture with the text recognition that comes with
//! Windows. It is quick, needs no model and no internet, and it knows the
//! exact place of every word, while a model only guesses places.

use std::sync::OnceLock;

use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::core::h;

use crate::capture::{self, Change, Shot};
use crate::types::{Bounds, plain};

/// Words that belong together, such as the name of a button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    /// On the screen.
    pub place: Bounds,
}

/// What stands in one row, from left to right, such as "Scale | 125%". Windows
/// gives the name of a setting and its value as two lines that are far apart.
/// Only rows with more than one part.
pub fn rows(lines: &[Line]) -> Vec<String> {
    let middle = |line: &Line| i32::midpoint(line.place.top, line.place.bottom);
    let high = |line: &Line| line.place.bottom - line.place.top;
    let mut sorted: Vec<&Line> = lines.iter().collect();
    sorted.sort_by_key(|line| middle(line));
    let mut rows: Vec<Vec<&Line>> = Vec::new();
    for line in sorted {
        let fits = |row: &Vec<&Line>| {
            let first = row[0];
            let near = (middle(line) - middle(first)) * 10 <= high(line).max(high(first)) * 6;
            let apart = |other: &&Line| {
                other.place.right <= line.place.left || line.place.right <= other.place.left
            };
            near && row.iter().all(apart)
        };
        match rows.iter_mut().rev().find(|row| fits(row)) {
            Some(row) => row.push(line),
            None => rows.push(vec![line]),
        }
    }
    rows.iter_mut()
        .filter(|row| row.len() > 1)
        .map(|row| {
            row.sort_by_key(|line| line.place.left);
            let texts: Vec<&str> = row.iter().map(|line| line.text.as_str()).collect();
            texts.join(" | ")
        })
        .collect()
}

/// The lines at a place or right beside it. The words on a button are smaller
/// than the button.
pub fn near(lines: &[Line], x: i32, y: i32) -> Vec<&Line> {
    let is_near = |line: &&Line| {
        let place = &line.place;
        let high = place.bottom - place.top;
        (place.left - high * 3 / 2..=place.right + high * 3 / 2).contains(&x)
            && (place.top - high..=place.bottom + high).contains(&y)
    };
    lines.iter().filter(is_near).collect()
}

/// One word in the picture that was read.
#[derive(Debug, Clone, PartialEq)]
struct Word {
    text: String,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

/// The letters on a screen are small for it, so it gets a larger picture.
const LARGER: u32 = 2;
/// Between two names there is more space than between two words, compared
/// with the height of the letters. Measured with menus and buttons that have
/// 12 to 22 pixels between them: all stay apart.
const GAP: f32 = 0.8;
/// Around a part that is read alone. Letters at the edge are not read well.
const MARGIN: i32 = 12;

/// Every word that can be seen, in reading order. Empty if Windows has no
/// text recognition for the languages of this user.
pub fn read(shot: &Shot) -> Vec<Line> {
    lines(shot, LARGER).unwrap_or_default()
}

/// The words in a later picture of the same place. Only the part that changed
/// is read again, which is much quicker for a small change.
pub fn again(old: &[Line], change: &Change, shot: &Shot) -> Vec<Line> {
    let Some(mut part) = change.place() else {
        return old.to_vec();
    };
    part = part.larger(MARGIN);
    // Whole lines, or half of the old words would stay.
    loop {
        let all = old
            .iter()
            .filter(|line| line.place.overlaps(&part))
            .fold(part, |all, line| all.with(&line.place.larger(MARGIN / 2)));
        if all == part {
            break;
        }
        part = all;
    }
    if part.area() * 2 > shot.region.area() {
        return read(shot);
    }
    let Some(new) = shot.crop(part) else {
        return read(shot);
    };
    let kept = old.iter().filter(|line| !line.place.overlaps(&part));
    let mut lines: Vec<Line> = kept.cloned().chain(read(&new)).collect();
    // From the top down, and from left to right in one row.
    lines.sort_by_key(|line| (line.place.center().1 / MARGIN, line.place.left));
    lines
}

fn engine() -> Option<&'static OcrEngine> {
    static ENGINE: OnceLock<Option<OcrEngine>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            OcrEngine::TryCreateFromUserProfileLanguages()
                .or_else(|_| {
                    let english = Language::CreateLanguage(h!("en-US"))?;
                    OcrEngine::TryCreateFromLanguage(&english)
                })
                .ok()
        })
        .as_ref()
}

fn lines(shot: &Shot, larger: u32) -> Option<Vec<Line>> {
    let engine = engine()?;
    let (pixels, width, height) = shot.pixels();
    if width == 0 || height == 0 {
        return None;
    }
    let most = OcrEngine::MaxImageDimension().ok()?;
    let larger = larger.min(most / width.max(height)).max(1);
    if width.max(height) > most {
        return None;
    }
    let gray: Vec<u8> = pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| ((77 * u32::from(p[0]) + 150 * u32::from(p[1]) + 29 * u32::from(p[2])) >> 8) as u8)
        .collect();
    let (wide, high) = (width * larger, height * larger);
    let gray = if larger == 1 {
        gray
    } else {
        capture::enlarge::<1, 1>(&gray, width, height, wide, high)
    };
    let words = words(engine, &gray, wide, high).ok()?;
    let region = shot.region;
    let across = f64::from(region.right - region.left) / f64::from(wide);
    let down = f64::from(region.bottom - region.top) / f64::from(high);
    let place = |x: f32, scale: f64, start: i32| start + (f64::from(x) * scale).round() as i32;
    let found = words.into_iter().flat_map(split).map(|line| Line {
        place: Bounds {
            left: place(line.left, across, region.left),
            top: place(line.top, down, region.top),
            right: place(line.right, across, region.left),
            bottom: place(line.bottom, down, region.top),
        },
        text: mend(&plain(&line.text)),
    });
    Some(found.filter(|line| !line.text.trim().is_empty()).collect())
}

fn words(
    engine: &OcrEngine,
    gray: &[u8],
    width: u32,
    height: u32,
) -> windows::core::Result<Vec<Vec<Word>>> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(gray)?;
    let picture = SoftwareBitmap::CreateCopyFromBuffer(
        &writer.DetachBuffer()?,
        BitmapPixelFormat::Gray8,
        width as i32,
        height as i32,
    )?;
    let result = engine.RecognizeAsync(&picture)?.join()?;
    let mut lines = Vec::new();
    for line in result.Lines()? {
        let mut words = Vec::new();
        for word in line.Words()? {
            let place = word.BoundingRect()?;
            words.push(Word {
                text: word.Text()?.to_string_lossy(),
                left: place.X,
                top: place.Y,
                right: place.X + place.Width,
                bottom: place.Y + place.Height,
            });
        }
        lines.push(words);
    }
    Ok(lines)
}

/// Seen often: a zero in "OK", and a one as the first word of a sentence.
fn mend(text: &str) -> String {
    let text = text.trim();
    let after_one = text.strip_prefix("1 ").unwrap_or_default();
    let next = after_one.split(' ').next().unwrap_or_default();
    let says_i = [
        "accept",
        "agree",
        "am",
        "confirm",
        "do",
        "have",
        "understand",
        "want",
    ];
    if ["0K", "0k", "Ok."].contains(&text) {
        "OK".into()
    } else if says_i.contains(&next) {
        format!("I {after_one}")
    } else {
        text.into()
    }
}

/// Windows makes one line of everything at the same height, such as all names
/// in a menu bar. Each of them is a place of its own.
fn split(words: Vec<Word>) -> Vec<Word> {
    let height = words
        .iter()
        .map(|w| w.bottom - w.top)
        .fold(0.0_f32, f32::max);
    let mut parts: Vec<Word> = Vec::new();
    for word in words {
        match parts.last_mut() {
            Some(last) if word.left - last.right <= height * GAP => {
                last.text += " ";
                last.text += &word.text;
                last.top = last.top.min(word.top);
                last.right = last.right.max(word.right);
                last.bottom = last.bottom.max(word.bottom);
            }
            _ => parts.push(word),
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, left: f32, right: f32) -> Word {
        Word {
            text: text.into(),
            left,
            top: 10.0,
            right,
            bottom: 26.0,
        }
    }

    #[test]
    fn a_setting_and_its_value_are_one_row() {
        let line = |text: &str, left: i32, top: i32, right: i32| Line {
            text: text.into(),
            place: Bounds {
                left,
                top,
                right,
                bottom: top + 20,
            },
        };
        let lines = [
            line("Scale", 590, 630, 640),
            line("Change the size of text", 590, 651, 900),
            line("125% (Recommended)", 1490, 638, 1670),
            line("Display resolution", 590, 719, 760),
        ];
        assert_eq!(rows(&lines), ["Scale | 125% (Recommended)"]);
    }

    #[test]
    fn names_next_to_each_other_stay_apart() {
        let line = vec![
            word("File", 10.0, 40.0),
            word("Edit", 60.0, 90.0),
            word("Save", 130.0, 160.0),
            word("As", 166.0, 180.0),
        ];
        let parts = split(line);
        let texts: Vec<&str> = parts.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(texts, ["File", "Edit", "Save As"]);
        assert_eq!((parts[2].left, parts[2].right), (130.0, 180.0));
        assert!(split(Vec::new()).is_empty());
    }

    #[test]
    fn the_words_on_a_button_are_near_all_of_it() {
        let pay = Line {
            text: "Pay now".into(),
            place: Bounds {
                left: 100,
                top: 100,
                right: 160,
                bottom: 116,
            },
        };
        let lines = [pay];
        assert_eq!(near(&lines, 130, 108).len(), 1);
        assert_eq!(near(&lines, 80, 90).len(), 1, "the edge of the button");
        assert!(near(&lines, 60, 108).is_empty());
        assert!(near(&lines, 130, 140).is_empty());
    }

    #[test]
    fn typical_mistakes_are_repaired() {
        assert_eq!(mend("0K"), "OK");
        assert_eq!(mend("1 agree to the terms"), "I agree to the terms");
        for right in ["OK", "1 item selected", "1 file", "10 KB", "Save As"] {
            assert_eq!(mend(right), right);
        }
    }

    /// HUKUM_OCR = a folder with pictures as "name-WIDTHxHEIGHT.rgba". Writes
    /// what was read next to them, for measuring.
    #[test]
    #[ignore = "for measuring"]
    fn read_pictures() {
        let folder = std::env::var("HUKUM_OCR").unwrap();
        for file in std::fs::read_dir(folder).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_none_or(|e| e != "rgba") {
                continue;
            }
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let (width, height) = name.rsplit_once('-').unwrap().1.split_once('x').unwrap();
            let (width, height) = (width.parse().unwrap(), height.parse().unwrap());
            let shot = capture::testing::picture(std::fs::read(&path).unwrap(), width, height);
            for larger in 1..=3 {
                let start = std::time::Instant::now();
                let lines = lines(&shot, larger).unwrap();
                let took = start.elapsed().as_millis();
                let all: Vec<_> = lines
                    .iter()
                    .map(|l| {
                        let p = l.place;
                        serde_json::json!([l.text, p.left, p.top, p.right, p.bottom])
                    })
                    .collect();
                println!("{name} x{larger}: {} lines in {took} ms", lines.len());
                let out = path.with_extension(format!("x{larger}.json"));
                std::fs::write(out, serde_json::json!(all).to_string()).unwrap();
            }
        }
    }
}
