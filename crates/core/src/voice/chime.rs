//! Two short, soft tones: "I am listening" and "I am done listening". They
//! are made here, so there is no sound file.

use std::sync::OnceLock;

use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::core::PCWSTR;

const RATE: u32 = 44_100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chime {
    Awake,
    Closed,
}

/// Returns at once.
pub fn play(chime: Chime) {
    static SOUNDS: OnceLock<[Vec<u8>; 2]> = OnceLock::new();
    let [awake, closed] = SOUNDS.get_or_init(|| [make(&[659.3, 987.8]), make(&[784.0, 523.3])]);
    let sound = match chime {
        Chime::Awake => awake,
        Chime::Closed => closed,
    };
    // Windows reads the memory while it plays. It is never freed.
    unsafe {
        let _ = PlaySoundW(
            PCWSTR(sound.as_ptr().cast()),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

/// A small WAV file: each note fades in quickly and out slowly.
fn make(notes: &[f32]) -> Vec<u8> {
    let step = RATE as usize * 70 / 1000;
    let length = step * (notes.len() - 1) + RATE as usize * 260 / 1000;
    let mut sound = vec![0.0_f32; length];
    for (at, hertz) in notes.iter().enumerate() {
        for (i, out) in sound[at * step..].iter_mut().enumerate() {
            let time = i as f32 / RATE as f32;
            let fade = (time / 0.006).min(1.0) * (-time * 17.0).exp();
            let wave = (time * hertz * std::f32::consts::TAU).sin()
                + 0.18 * (time * hertz * 2.0 * std::f32::consts::TAU).sin();
            *out += wave * fade * 0.13;
        }
    }
    let data = sound.len() as u32 * 2;
    let mut file = Vec::with_capacity(44 + data as usize);
    file.extend(b"RIFF");
    file.extend((36 + data).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16_u32.to_le_bytes());
    file.extend(1_u16.to_le_bytes()); // plain samples
    file.extend(1_u16.to_le_bytes()); // one channel
    file.extend(RATE.to_le_bytes());
    file.extend((RATE * 2).to_le_bytes());
    file.extend(2_u16.to_le_bytes());
    file.extend(16_u16.to_le_bytes());
    file.extend(b"data");
    file.extend(data.to_le_bytes());
    for sample in sound {
        file.extend(((sample.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    file
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_chime_is_a_correct_and_quiet_wav_file() {
        let file = super::make(&[659.3, 987.8]);
        assert_eq!(&file[..4], b"RIFF");
        let size = u32::from_le_bytes(file[40..44].try_into().unwrap());
        assert_eq!(size as usize, file.len() - 44);
        let loudest = file[44..].as_chunks::<2>().0.iter();
        let loudest = loudest.map(|b| i16::from_le_bytes(*b).unsigned_abs()).max();
        assert!((2000..12_000).contains(&loudest.unwrap()));
    }
}
