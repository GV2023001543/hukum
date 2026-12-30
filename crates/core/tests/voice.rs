//! Speaks commands with the voices that come with Windows and checks what
//! is recognized. Needs the speech model, so it is ignored by default:
//! cargo test --release -p hukum-core --features voice --test voice -- --ignored --nocapture

use std::process::Command;
use std::time::Instant;

use hukum_core::commands::parse;
use hukum_core::voice::Ear;

const COMMANDS: [&str; 10] = [
    "open notepad",
    "open downloads",
    "open bluetooth settings",
    "click save",
    "type hello",
    "scroll down",
    "volume up",
    "minimize window",
    "search weather in delhi",
    "show numbers",
];

/// 16 kHz mono sound of a Windows voice, made without playing it.
fn speak(text: &str, voice: usize) -> Vec<f32> {
    let file = std::env::temp_dir().join(format!("hukum-voice-{}.wav", std::process::id()));
    let script = format!(
        "Add-Type -AssemblyName System.Speech; \
         $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
         $v = @($s.GetInstalledVoices() | ? {{ $_.VoiceInfo.Culture.Name -like 'en-*' }}); \
         $s.SelectVoice($v[{voice} % $v.Count].VoiceInfo.Name); \
         $f = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, 'Sixteen', 'Mono'); \
         $s.SetOutputToWaveFile('{}', $f); $s.Speak('{text}'); $s.Dispose()",
        file.display()
    );
    let done = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .status()
        .unwrap();
    assert!(done.success(), "Windows could not speak");
    let bytes = std::fs::read(&file).unwrap();
    std::fs::remove_file(&file).unwrap();
    let start = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
    bytes[start..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect()
}

#[test]
#[ignore = "needs the speech model"]
fn ten_spoken_commands() {
    let began = Instant::now();
    let ear = Ear::new().unwrap();
    println!("model loaded in {} ms", began.elapsed().as_millis());
    for voice in 0..2 {
        let (mut right, mut times) = (0, Vec::new());
        for command in COMMANDS {
            let sound = speak(command, voice);
            let began = Instant::now();
            let heard = ear.recognize(&sound).unwrap_or_else(|e| e.to_string());
            times.push(began.elapsed().as_millis());
            // What counts is that Hukum would do the same thing.
            let same = parse(&heard).ok().map(|c| format!("{c:?}").to_lowercase())
                == parse(command).ok().map(|c| format!("{c:?}").to_lowercase());
            right += u32::from(same);
            println!(
                "{} {command:28} heard: {heard}",
                if same { "ok  " } else { "FAIL" }
            );
        }
        times.sort_unstable();
        println!(
            "voice {voice}: {right} of 10, median {} ms, slowest {} ms",
            times[4], times[9]
        );
        assert!(right >= 9);
    }
}
