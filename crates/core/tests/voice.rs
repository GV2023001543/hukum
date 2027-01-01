//! Speaks with the voices that come with Windows, without playing the sound,
//! and sends it through the whole voice pipeline. Needs the speech model:
//!
//!   cargo test -p hukum-core --features voice --test voice -- --ignored --nocapture

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use hukum_core::intent::{Sounded, after_name, clean, without_name, without_others};
use hukum_core::tongue::Tongue;
use hukum_core::voice::{Ear, Event, Listener, Mouth, RATE, Start, better, is_whole};

/// What to say: an SSML text for each file name.
fn speak(name: &str, texts: &[(String, String)]) -> BTreeMap<String, Vec<f32>> {
    let folder = std::env::temp_dir().join(format!("hukum-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut script = String::from(
        "\u{feff}Add-Type -AssemblyName System.Speech
$f = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, 'Sixteen', 'Mono')
$s = New-Object System.Speech.Synthesis.SpeechSynthesizer
$v = @($s.GetInstalledVoices() | ? { $_.VoiceInfo.Culture.Name -like 'en-*' } | % { $_.VoiceInfo.Name })
function Save($file, $voice, $rate, $text) {
  $s.SelectVoice($v[$voice % $v.Count]); $s.Rate = $rate
  $s.SetOutputToWaveFile($file, $f)
  $s.SpeakSsml('<speak version=\"1.0\" xmlns=\"http://www.w3.org/2001/10/synthesis\" xml:lang=\"en-US\">' + $text + '</speak>')
}\n",
    );
    for (file, text) in texts {
        // The name starts with the voice and the speed: "0+1 ...".
        let voice = &file[..1];
        let rate = file[1..].split(' ').next().unwrap().replace('+', "");
        let path = folder.join(format!("{file}.wav"));
        script += &format!(
            "Save '{}' {voice} {rate} '{}'\n",
            path.display(),
            text.replace('\'', "''")
        );
    }
    script += "$s.Dispose()\n";
    let file = folder.join("speak.ps1");
    std::fs::write(&file, script).unwrap();
    let done = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&file)
        .status()
        .unwrap();
    assert!(done.success(), "Windows could not speak");
    let sounds = texts
        .iter()
        .map(|(file, _)| {
            let bytes = std::fs::read(folder.join(format!("{file}.wav"))).unwrap();
            let start = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
            let sound = bytes[start..].as_chunks::<2>().0.iter();
            let sound = sound.map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0);
            (file.clone(), sound.collect())
        })
        .collect();
    std::fs::remove_dir_all(folder).unwrap();
    sounds
}

/// The small models that come with Hukum.
fn voice_files() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../app/src-tauri/voice")
}

const APPS: [&str; 4] = ["Notepad", "Calculator", "Google Chrome", "Settings"];

/// Reads what Hukum offers.
struct Reader(Ear);

/// The engine of the better speech model, for HUKUM_BETTER.
type Hearing = std::sync::Arc<hukum_core::engine::Engine>;

fn hearing() -> Hearing {
    use hukum_core::engine::{Engine, State};
    use hukum_core::voice::better;
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../app/src-tauri/engine");
    let engine = Engine::start_hearing(
        folder,
        hukum_core::models::hearing,
        Box::new(better::warm_up),
    );
    let start = Instant::now();
    while engine.status().state != State::Ready {
        let status = engine.status();
        assert!(start.elapsed() < Duration::from_secs(40), "{status:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
    println!("  ready after {:.1} s", start.elapsed().as_secs_f32());
    std::sync::Arc::new(engine)
}

fn offered() -> &'static [Tongue] {
    if hukum_core::tongue::OFFERED {
        &Tongue::ALL
    } else {
        &[]
    }
}

impl Reader {
    fn new() -> Self {
        Self(Ear::new(&voice_files(), offered()).unwrap())
    }

    fn read(&self, sound: &[f32], start: Start) -> String {
        self.0
            .recognize(sound, start, &APPS)
            .unwrap_or_default()
            .text
    }
}

fn listener() -> Listener {
    let mut listener = Listener::new(&voice_files()).unwrap();
    listener.set_by_name(true);
    listener
}

/// Quiet hiss, like a real microphone. Always the same.
struct Hiss(u32, [f32; 3]);

impl Hiss {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        let white = (self.0 as f32 / u32::MAX as f32) * 2.0 - 1.0;
        // Rooms and fans are louder at the low end ("pink" noise).
        let [a, b, c] = &mut self.1;
        *a = 0.99765 * *a + white * 0.0990460;
        *b = 0.96300 * *b + white * 0.2965164;
        *c = 0.57000 * *c + white * 1.0526913;
        (*a + *b + *c + white * 0.1848) * 0.3
    }

    fn room(&mut self, seconds: f32, noise: f32) -> Vec<f32> {
        let count = (RATE as f32 * seconds) as usize;
        (0..count).map(|_| self.next() * noise).collect()
    }

    fn over(&mut self, sound: &[f32], loudness: f32, noise: f32) -> Vec<f32> {
        sound
            .iter()
            .map(|s| s * loudness + self.next() * noise)
            .collect()
    }
}

/// The name in several accents: the first two are how it is said in India.
const SOUNDS: [&str; 3] = ["hʊkʊm", "huːkəm", "hʊkəm"];

fn name(sound: usize) -> String {
    format!(
        "<phoneme alphabet=\"ipa\" ph=\"{}\">Hukum</phoneme>",
        SOUNDS[sound]
    )
}

#[derive(Default)]
struct Run {
    woke: bool,
    sounded: Option<Sounded>,
    /// Seconds after the end of the speech.
    heard_after: f32,
    request: Option<Vec<f32>>,
    quiet: bool,
}

fn run(listener: &mut Listener, sound: &[f32], speech_end: usize) -> Run {
    let mut run = Run::default();
    for (at, piece) in sound.chunks(480).enumerate() {
        for event in listener.feed(piece) {
            match event {
                Event::Woke => run.woke = true,
                Event::Name(sounded) => run.sounded = Some(sounded),
                Event::Heard(request) => {
                    let now = (at + 1) * 480;
                    run.heard_after = (now as f32 - speech_end as f32) / RATE as f32;
                    run.request = Some(request);
                }
                Event::Quiet => run.quiet = true,
                Event::Maybe(_) => {}
            }
        }
    }
    run
}

#[test]
#[ignore = "needs the speech model"]
fn hukum_and_a_request() {
    let requests = [
        "open notepad",
        "open VS Code and run my project",
        "what time is it",
        "set the volume to thirty percent",
        "who wrote Romeo and Juliet",
        "search for the weather in Delhi",
    ];
    let mut texts = Vec::new();
    for voice in 0..2 {
        for rate in [-1, 2] {
            for sound in 0..SOUNDS.len() {
                for (at, request) in requests.iter().enumerate() {
                    let pause = if at % 2 == 0 { "," } else { "" };
                    texts.push((
                        format!("{voice}{rate:+} {sound} {at}"),
                        format!("{}{pause} {request}.", name(sound)),
                    ));
                }
            }
        }
    }
    let sounds = speak("requests", &texts);
    let ear = Reader::new();
    let mut listener = listener();
    let mut hiss = Hiss(7, [0.0; 3]);
    let (mut woke, mut sure, mut named, mut right) = (0, 0, 0, 0);
    let (mut ends, mut times) = (Vec::new(), Vec::new());
    for (at, (file, speech)) in sounds.iter().enumerate() {
        // From a quiet room to a noisy one, and from loud to far away.
        // Every request meets every kind.
        let noise = [0.0008, 0.004, 0.012][(at + at / 6) % 3];
        let loudness = [1.0, 0.45, 0.25][(at / 3 + at / 18) % 3];
        let mut sound = hiss.room(1.2, noise);
        sound.extend(hiss.over(speech, loudness, noise));
        let speech_end = sound.len();
        sound.extend(hiss.room(2.0, noise));
        let result = run(&mut listener, &sound, speech_end);
        woke += usize::from(result.woke);
        sure += usize::from(result.sounded == Some(Sounded::Surely));
        let wanted = requests[file[5..].trim().parse::<usize>().unwrap()];
        let Some(request) = result.request else {
            println!(
                "  not heard: {file} noise {noise} loudness {loudness} (woke {}), {wanted}",
                result.woke
            );
            let _ = listener.finish(false);
            continue;
        };
        ends.push(result.heard_after);
        let began = Instant::now();
        let start = Start::Name(result.sounded.unwrap());
        let text = ear.read(&request, start);
        times.push(began.elapsed().as_millis());
        let rest = start.rest(&text);
        named += usize::from(rest.is_some());
        let same = rest.is_some_and(|rest| simple(rest) == simple(wanted));
        right += usize::from(same);
        if !same {
            println!("  {file} noise {noise} loudness {loudness}: {text}");
        }
    }
    ends.sort_by(f32::total_cmp);
    times.sort_unstable();
    println!(
        "  {} requests: woke {woke} (sure at once {sure}), name in the text {named}, all words right {right}\n  \
         end noticed {:.2} s after the last word (slowest {:.2}), text after {} ms (slowest {})",
        sounds.len(),
        ends[ends.len() / 2],
        ends.last().unwrap(),
        times[times.len() / 2],
        times.last().unwrap()
    );
    assert!(woke * 100 >= sounds.len() * 80 && named * 100 >= woke * 95);
}

#[test]
#[ignore = "needs the speech model"]
fn other_talk_does_not_wake_it() {
    let sentences = [
        "The hook came off the wall yesterday.",
        "I was looking for a cook book in the kitchen.",
        "He took him to the airport in the morning.",
        "Who can come to the meeting tomorrow afternoon?",
        "The document says that the outcome is good.",
        "You could come over and look at my new computer.",
        "She had a hookah and some coffee in the garden.",
        "Book him a ticket for the next train please.",
        "The vacuum cleaner is broken and the room is dirty.",
        "Please open the window and close the door.",
        "Hook them up with the new account today.",
        "A good company can become great with time.",
        "I hope you can hear me, hello, how come you are late?",
        "The human brain is the most complex organ we know.",
        "Look, um, I think we should talk about the budget.",
        "Open Notepad and search for the weather in Mumbai.",
        "Welcome back to the show. Today we cook a simple meal.",
        "Good morning. Can you send me the report before noon?",
        "The hokey cokey was popular with the whole community.",
        "Hakuna matata, what a wonderful phrase.",
    ];
    let mut texts = Vec::new();
    for voice in 0..2 {
        for rate in [-1, 2] {
            for (at, text) in sentences.iter().enumerate() {
                texts.push((format!("{voice}{rate:+} {at}"), (*text).to_string()));
            }
        }
    }
    let sounds = speak("talk", &texts);
    let ear = Reader::new();
    let mut listener = listener();
    let mut hiss = Hiss(11, [0.0; 3]);
    let (mut looked, mut sure, mut acted, mut seconds) = (0, 0, 0, 0.0);
    for (file, speech) in &sounds {
        let mut sound = hiss.room(0.8, 0.002);
        sound.extend(speech);
        let speech_end = sound.len();
        sound.extend(hiss.room(1.5, 0.002));
        seconds += sound.len() as f32 / RATE as f32;
        let result = run(&mut listener, &sound, speech_end);
        looked += usize::from(result.woke);
        sure += usize::from(result.sounded == Some(Sounded::Surely));
        if let Some(request) = result.request.or_else(|| match listener.finish(true) {
            Some(Event::Heard(request)) => Some(request),
            _ => None,
        }) {
            let start = Start::Name(result.sounded.unwrap());
            let text = ear.read(&request, start);
            let passed = start.rest(&text).is_some();
            acted += usize::from(passed);
            println!(
                "  {} {file}: {text}",
                if passed { "WRONG" } else { "stopped" }
            );
        }
    }
    println!(
        "  {} sentences, {seconds:.0} s of speech: {looked} sounded like the name ({sure} very \
         much), {acted} got through",
        sounds.len()
    );
    assert!(acted <= 1);
}

#[test]
#[ignore = "needs the voice files"]
fn pauses_buttons_and_silence() {
    let texts = [
        ("0+0 name".to_string(), name(1)),
        ("0+0 request".to_string(), "open notepad".to_string()),
        (
            "0+0 two".to_string(),
            format!(
                "{}, open notepad <break time=\"500ms\"/> and turn the volume up",
                name(1)
            ),
        ),
        ("0+0 stop".to_string(), format!("{}, stop", name(1))),
        (
            "0+0 talk".to_string(),
            format!(
                "This is a long story about a little town near the sea {} stop",
                name(1)
            ),
        ),
    ];
    let sounds = speak("pauses", &texts);
    let get = |name: &str| &sounds[&format!("0+0 {name}")];
    let mut hiss = Hiss(3, [0.0; 3]);
    let mut listener = listener();
    let mut play = |listener: &mut Listener, parts: &[(&str, f32)]| {
        let mut sound = hiss.room(1.0, 0.001);
        for (part, pause) in parts {
            sound.extend(get(part));
            sound.extend(hiss.room(*pause, 0.001));
        }
        run(listener, &sound, 0)
    };

    // The name, time to think, then the request.
    let result = play(&mut listener, &[("name", 3.0), ("request", 1.5)]);
    assert!(result.woke && result.request.is_some_and(|r| r.len() > RATE as usize * 4));

    // A short pause inside a request does not cut it.
    let result = play(&mut listener, &[("two", 1.5)]);
    let length = result.request.unwrap().len();
    assert!(
        length > get("two").len(),
        "{length} of {}",
        get("two").len()
    );

    // Only the name: it gives up, and wakes again later.
    let result = play(&mut listener, &[("name", 8.0)]);
    println!(
        "  only the name: quiet {}, request {}",
        result.quiet,
        result.request.is_some()
    );
    assert!(result.woke && (result.quiet || result.request.is_some()));
    assert!(play(&mut listener, &[("stop", 1.5)]).request.is_some());

    // The button works without the name.
    listener.start();
    let result = play(&mut listener, &[("request", 1.5)]);
    assert!(!result.woke && result.request.is_some());

    // Without a pause before the name, because others talk or Hukum does.
    assert!(play(&mut listener, &[("talk", 1.5)]).woke);

    // Off means off.
    listener.set_by_name(false);
    assert!(!play(&mut listener, &[("stop", 1.5)]).woke);
}

/// Ordinary talk and television in the room.
#[test]
#[ignore = "needs the voice files"]
fn ordinary_talk_is_left_alone() {
    let sentences = [
        "We moved to a new flat last summer and the children like the school.",
        "The train leaves at half past seven, so we should be there a little earlier.",
        "Could you pass me the salt? Thank you, this soup is really good.",
        "In other news, the government presented the budget for next year.",
        "My brother works at a hospital and often comes home very late.",
        "The match ended two to one after a goal in the last minute.",
        "I will call you back in ten minutes, I am still in a meeting.",
        "Rain is expected in the north, while the south stays dry and warm.",
        "She bought three shirts, a pair of shoes and a book about gardens.",
        "What do you think about the new design? I find the colours too dark.",
        "How are you today? Have you had your lunch already?",
        "Here is the plan for tomorrow. First we visit the museum.",
        "He has been learning the guitar for two years now.",
        "Who told you that? I had no idea they were leaving.",
        "Her keys were on the kitchen table the whole time.",
        "Half of the team is on holiday, so the release has to wait.",
        "This machine makes coffee, tea and hot milk at the same time.",
        "Please remember to water the plants while we are away.",
        "The doctor said that he should sleep more and walk every day.",
        "Let us watch the film on Friday when everybody is at home.",
    ];
    let mut texts = Vec::new();
    for voice in 0..2 {
        for rate in [-1, 2] {
            for (at, text) in sentences.iter().enumerate() {
                texts.push((format!("{voice}{rate:+} {at}"), (*text).to_string()));
            }
        }
    }
    let sounds = speak("ordinary", &texts);
    let mut listener = listener();
    let mut hiss = Hiss(13, [0.0; 3]);
    let (mut woke, mut sure, mut seconds) = (0, 0, 0.0);
    for (file, speech) in &sounds {
        let mut sound = hiss.room(0.8, 0.004);
        sound.extend(hiss.over(speech, 0.7, 0.004));
        sound.extend(hiss.room(0.8, 0.004));
        seconds += sound.len() as f32 / RATE as f32;
        let result = run(&mut listener, &sound, 0);
        sure += usize::from(result.sounded == Some(Sounded::Surely));
        if result.woke {
            woke += 1;
            println!("  sounded like the name: {file}");
        }
        let _ = listener.finish(false);
    }
    println!("  {seconds:.0} s of ordinary talk: {woke} sounded like the name ({sure} very much)");
    assert!(woke <= 2);
}

/// How much of one processor core the always-on part needs.
#[test]
#[ignore = "needs the voice files"]
fn cost_of_listening() {
    let texts = [(
        "0+0 a".to_string(),
        "This is a normal sentence that somebody says near the computer.".to_string(),
    )];
    let speech = speak("cost", &texts).pop_first().unwrap().1;
    let mut hiss = Hiss(5, [0.0; 3]);
    let mut listener = listener();
    let mut measure = |what: &str, sound: Vec<f32>| {
        let start = Instant::now();
        run(&mut listener, &sound, 0);
        let length = sound.len() as f32 / RATE as f32;
        let part = start.elapsed().as_secs_f32() / length * 100.0;
        println!("  {what}: {part:.2} % of one core");
        part
    };
    let quiet = measure("silence", hiss.room(60.0, 0.002));
    let talk = measure("speech all the time", speech.repeat(15));
    assert!(quiet < 6.0 && talk < 25.0);
}

/// Memory and time that the languages need.
#[test]
#[ignore = "needs the speech models"]
fn cost_of_languages() {
    let memory = || {
        let filter = format!("PID eq {}", std::process::id());
        let list = Command::new("tasklist")
            .args(["/fo", "csv", "/nh", "/fi", &filter])
            .output()
            .unwrap();
        let list = String::from_utf8_lossy(&list.stdout).into_owned();
        let last = list.trim().trim_matches('"').rsplit("\",\"").next();
        let digits = |text: &str| {
            text.chars()
                .filter(char::is_ascii_digit)
                .collect::<String>()
        };
        last.map_or(0, |text| digits(text).parse::<usize>().unwrap_or(0)) / 1024
    };
    let texts = [(
        "0+0 a".to_string(),
        format!("{}, search for the weather in Delhi", name(0)),
    )];
    let speech = speak("languages", &texts).pop_first().unwrap().1;
    for tongues in [&[][..], &[Tongue::Telugu], &Tongue::ALL] {
        let (before, start) = (memory(), Instant::now());
        let ear = Reader(Ear::new(&voice_files(), tongues).unwrap());
        let loaded = start.elapsed();
        ear.read(&speech, Start::Button);
        let used = memory().saturating_sub(before);
        let mut times = [1, 5].map(|count| {
            let sound = speech.repeat(count);
            let start = Instant::now();
            (0..5).for_each(|_| drop(ear.read(&sound, Start::Button)));
            (sound.len() as f32 / RATE as f32, start.elapsed() / 5)
        });
        times.reverse();
        println!("  English and {tongues:?}: loaded in {loaded:?}, {used} MB, read {times:?}");
        assert!(times[1].1 < Duration::from_millis(600));
    }
}

/// Talks quietly for a moment, then is stopped.
#[test]
#[ignore = "speaks through the loudspeaker"]
fn the_mouth_can_be_stopped() {
    let mouth = Mouth::new();
    mouth.say("This is a test of a longer sentence, which will be stopped before it is over.");
    std::thread::sleep(Duration::from_millis(1200));
    assert!(mouth.is_talking());
    let start = Instant::now();
    mouth.stop();
    while mouth.is_talking() {
        std::thread::sleep(Duration::from_millis(1));
    }
    println!("  silent after {} ms", start.elapsed().as_millis());
    assert!(start.elapsed() < Duration::from_millis(150));
    mouth.say("Done.");
    let start = Instant::now();
    while mouth.is_talking() && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!mouth.is_talking());
}

/// Numbers only: how loud the room and speech arrive, and how often something
/// sounds like the name. Nothing is saved, and no words are shown.
#[test]
#[ignore = "uses the microphone"]
fn what_the_microphone_delivers() {
    let mut mic = hukum_core::voice::Mic::open().unwrap();
    let mut listener = listener();
    let ear = Reader::new();
    let mut levels: Vec<f32> = Vec::new();
    let (mut speech, mut steps) = (0, 0);
    let (mut sounded, mut passed) = (Sounded::Perhaps, 0);
    let began = Instant::now();
    let long = std::env::var("HUKUM_SECONDS").map_or(60, |s| s.parse().unwrap());
    while began.elapsed() < Duration::from_secs(long) {
        let sound = mic.read().unwrap();
        levels.extend(sound.chunks(RATE as usize / 50).map(|part| {
            let power = part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32;
            20.0 * power.sqrt().max(1e-7).log10()
        }));
        for event in listener.feed(&sound) {
            match event {
                Event::Woke => sounded = Sounded::Perhaps,
                Event::Name(more) => sounded = more,
                Event::Maybe(part) | Event::Heard(part) => {
                    let start = Start::Name(sounded);
                    let text = ear.read(&part, start);
                    let rest = start.rest(&text);
                    passed += usize::from(rest.is_some());
                    println!(
                        "  at {} s: {sounded:?}, {} words, name written {}, accepted {}",
                        began.elapsed().as_secs(),
                        text.split_whitespace().count(),
                        without_name(&text).is_some(),
                        rest.is_some()
                    );
                }
                Event::Quiet => {}
            }
        }
        steps += 1;
        speech += usize::from(listener.is_speech());
    }
    levels.sort_by(f32::total_cmp);
    let at = |part: usize| levels[(levels.len() - 1) * part / 100];
    println!(
        "  level in dB: 5 % {:.0}, half {:.0}, 95 % {:.0}, loudest {:.0}; speech {} % of the time, {passed} accepted",
        at(5),
        at(50),
        at(95),
        at(100),
        speech * 100 / steps
    );
}

fn wav(path: &std::path::Path) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap();
    let sound = bytes[44..].as_chunks::<2>().0.iter();
    sound
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
        .collect()
}

/// What is said in the scenes.
const REQUESTS: [&str; 12] = [
    "open notepad",
    "what time is it",
    "open the calculator",
    "search for the weather in Delhi",
    "which planet is the biggest",
    "turn the volume up",
    "open youtube",
    "play some music",
    "close this window",
    "take a screenshot",
    "open my downloads",
    "how much battery is left",
];

/// Only the words count.
fn simple(text: &str) -> String {
    let text = clean(text).to_lowercase().replace("thirty percent", "30%");
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// What the app makes of a sound.
#[derive(Default)]
struct Heard {
    woke: usize,
    sure: usize,
    /// All texts, to look into a problem.
    texts: Vec<String>,
    /// What got through, without the name, and at which sample.
    requests: Vec<(String, usize)>,
}

fn in_the_app(ear: &Reader, sound: &[f32], hearing: Option<&Hearing>) -> Heard {
    let mut listener = listener();
    let mut heard = Heard::default();
    let mut start = Start::Name(Sounded::Perhaps);
    // The first text comes a moment later: was it the name, and is there a
    // whole request? Then it goes on or is forgotten.
    let mut decision: Option<(usize, usize, Start, Option<bool>, bool)> = None;
    for (at, piece) in sound.chunks(480).enumerate() {
        if let Some((when, which, was, named, whole)) = decision
            && at * 480 >= when
        {
            decision = None;
            if which == heard.woke && listener.is_hearing() {
                if start.is_open() && named == Some(true) {
                    listener.confirm();
                    start = Start::Confirmed;
                } else if start.is_open() && was == start && named.is_some() {
                    let _ = listener.finish(false);
                }
                if whole {
                    listener.has_words();
                }
            }
        }
        for event in listener.feed(piece) {
            match event {
                Event::Woke => {
                    heard.woke += 1;
                    start = Start::Name(Sounded::Perhaps);
                }
                Event::Maybe(request) => {
                    let text = ear.read(&request, start);
                    let when = at * 480 + RATE as usize * 2 / 10;
                    let rest = start.rest(&text);
                    let whole = rest.is_some_and(|rest| is_whole(rest, &APPS));
                    // Not known yet: "Hukum, and".
                    let named =
                        (rest.is_some() || !start.may_clear_up(&text)).then_some(rest.is_some());
                    decision = Some((when, heard.woke, start, named, whole));
                    heard.texts.push(format!("{start:?} maybe: {text}"));
                }
                Event::Name(now) => {
                    start = Start::Name(now);
                    heard.sure += usize::from(now == Sounded::Surely);
                }
                Event::Heard(request) => {
                    let said = ear.0.recognize(&request, start, &APPS).unwrap_or_default();
                    let text = start.request(&said.text, &APPS, |rest| {
                        let reading = better::read(hearing?, &request, &said, rest);
                        reading.text(Duration::from_secs(20))
                    });
                    heard
                        .texts
                        .push(format!("{start:?}: {} = {text:?}", said.text));
                    heard.requests.extend(text.map(|text| (text, at * 480)));
                }
                Event::Quiet => {}
            }
        }
    }
    heard
}

/// Do something with every file, on two threads: the speech model alone uses
/// half of the processor.
fn with_all<T: Send>(files: Vec<T>, work: impl Fn(&Reader, T) + Sync) {
    let todo = std::sync::Mutex::new(files);
    std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                let ear = Reader::new();
                loop {
                    let Some(next) = todo.lock().unwrap().pop() else {
                        break;
                    };
                    work(&ear, next);
                }
            });
        }
    });
}

/// Recorded or mixed scenes, such as many voices with other people talking
/// in the room. HUKUM_SCENES is a folder with files such as
/// `pos_talk10_<voice>_<request>_<end of speech in samples>.wav` and `neg_1.wav`.
#[test]
#[ignore = "needs a folder with scenes"]
fn scenes() {
    use std::sync::Mutex;
    let folder = PathBuf::from(std::env::var("HUKUM_SCENES").expect("HUKUM_SCENES"));
    let files = std::fs::read_dir(folder)
        .unwrap()
        .map(|f| f.unwrap().path());
    let mut files: Vec<PathBuf> = files.collect();
    files.sort();
    // Every third one is enough to compare.
    let every: usize = std::env::var("HUKUM_EVERY").map_or(1, |n| n.parse().unwrap());
    let mut files: Vec<PathBuf> = files.into_iter().step_by(every).collect();
    files.reverse();
    // For each kind: scenes, woke, sure, name in the text, seconds to the end,
    // all words right.
    type Row = (usize, usize, usize, usize, Vec<f32>, usize);
    let rows: Mutex<BTreeMap<String, Row>> = Mutex::default();
    with_all(files, |ear, path| {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let parts: Vec<&str> = name.split('_').collect();
        let end = parts.last().unwrap().parse().unwrap_or(0);
        let positive = parts[0] == "pos";
        let wanted = positive.then(|| {
            let number: usize = parts[parts.len() - 2].parse().unwrap();
            REQUESTS[number]
        });
        let heard = in_the_app(ear, &wav(&path), None);
        let right = heard.requests.iter().any(|(rest, _)| {
            let rest = simple(without_others(rest, &|_| true));
            wanted.is_some_and(|w| rest == simple(w))
        });
        if !right {
            println!("  {name}: woke {} {:?}", heard.woke, heard.texts);
        }
        let kind = if positive { parts[1] } else { "neg" };
        let mut rows = rows.lock().unwrap();
        let row = rows.entry(kind.to_string()).or_default();
        row.0 += 1;
        if positive {
            row.1 += usize::from(heard.woke > 0);
            row.2 += usize::from(heard.sure > 0);
            row.3 += usize::from(!heard.requests.is_empty());
            row.5 += usize::from(right);
            let first = heard.requests.first();
            row.4
                .extend(first.map(|(_, at)| (*at as f32 - end as f32) / RATE as f32));
        } else {
            row.1 += heard.woke;
            row.2 += heard.sure;
            row.3 += heard.requests.len();
        }
    });
    for (kind, (count, woke, sure, named, mut after, right)) in rows.into_inner().unwrap() {
        after.sort_by(f32::total_cmp);
        let late = after.get(after.len() / 2).copied().unwrap_or_default();
        println!(
            "RESULT {kind}: {count} scenes, woke {woke}, sure {sure}, named {named}, words right {right}, done {late:.1} s after the words"
        );
    }
}

/// Recordings of requests that begin with the name, or of other talk, in any
/// language. HUKUM_LIST has lines of file, language and request, or "talk".
/// What was heard goes to the file HUKUM_OUT, for the test in `tongues.rs`.
#[test]
#[ignore = "needs a list of recordings"]
fn recordings() {
    use std::sync::Mutex;
    let list = std::fs::read_to_string(std::env::var("HUKUM_LIST").expect("HUKUM_LIST"));
    let list = list.unwrap();
    let files: Vec<Vec<&str>> = list.lines().map(|l| l.split('\t').collect()).collect();
    // With both speech models, as in the app. It needs the downloaded one.
    let better = std::env::var("HUKUM_BETTER").is_ok().then(hearing);
    // For each language: recordings, seconds, woke, sure, got through.
    let rows: Mutex<BTreeMap<String, [f32; 5]>> = Mutex::default();
    let (out, ends) = (Mutex::new(Vec::new()), Mutex::new(Vec::new()));
    with_all(files, |ear, line| {
        let (language, request) = (line[1], line[2]);
        let speech = wav(line[0].as_ref());
        let mut hiss = Hiss(17, [0.0; 3]);
        // Hukum listens all the time. The name finder needs 2 seconds to begin.
        let mut sound = hiss.room(3.0, 0.002);
        sound.extend(hiss.over(&speech, 0.6, 0.002));
        let end = sound.len();
        sound.extend(hiss.room(2.0, 0.002));
        let heard = in_the_app(ear, &sound, better.as_ref());
        let is_talk = request == "talk";
        let row = &mut rows.lock().unwrap();
        let row = row.entry(language.to_string()).or_default();
        row[0] += 1.0;
        row[1] += sound.len() as f32 / RATE as f32;
        row[2] += heard.woke as f32;
        row[3] += heard.sure as f32;
        row[4] += heard.requests.len() as f32;
        if is_talk != heard.requests.is_empty() || std::env::var("HUKUM_SHOW").is_ok() {
            println!("  {language} {request}: {} {:?}", heard.woke, heard.texts);
        }
        let first = heard.requests.first();
        if let Some((_, at)) = first {
            let after = (*at as f32 - end as f32) / RATE as f32;
            ends.lock().unwrap().push(after);
        }
        let text = first.map_or("", |(text, _)| text);
        let line = format!("{language}\t{request}\t{text}");
        out.lock().unwrap().push(line);
    });
    for (language, [count, seconds, woke, sure, passed]) in rows.into_inner().unwrap() {
        println!(
            "RESULT {language}: {count} recordings, {:.0} minutes, woke {woke}, sure {sure}, got through {passed}",
            seconds / 60.0
        );
    }
    let mut ends = ends.into_inner().unwrap();
    ends.sort_by(f32::total_cmp);
    if let Some(middle) = ends.get(ends.len() / 2) {
        println!("  heard {middle:.2} s after the last word");
    }
    if let Ok(file) = std::env::var("HUKUM_OUT") {
        std::fs::write(file, out.into_inner().unwrap().join("\n")).unwrap();
    }
}

/// Speech to text alone, for requests that were cut out: HUKUM_CUTS.
#[test]
#[ignore = "needs a folder of recordings"]
fn texts() {
    let folder = PathBuf::from(std::env::var("HUKUM_CUTS").expect("HUKUM_CUTS"));
    let files_in = std::fs::read_dir(folder)
        .unwrap()
        .map(|f| f.unwrap().path());
    let mut paths: Vec<PathBuf> = files_in.collect();
    paths.sort();
    let show = std::env::var("HUKUM_SHOW").is_ok();
    let ear = Reader::new();
    for degree in [Sounded::Perhaps, Sounded::Likely, Sounded::Surely] {
        let mut rows: BTreeMap<String, (usize, usize, usize, usize)> = BTreeMap::new();
        let start = Instant::now();
        for path in &paths {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let parts: Vec<&str> = name.split('_').collect();
            let wanted = simple(REQUESTS[parts[parts.len() - 2].parse::<usize>().unwrap()]);
            let text = ear.read(&wav(path), Start::Name(degree));
            let named = after_name(&text, Sounded::Likely);
            let strict = after_name(&text, Sounded::Perhaps).is_some();
            let sure = after_name(&text, Sounded::Surely);
            let right = sure.is_some_and(|rest| simple(without_others(rest, &|_| true)) == wanted);
            if show {
                println!("  {name}: {text} | {named:?} {right}");
            }
            let row = rows.entry(parts[1].to_string()).or_default();
            row.0 += 1;
            row.1 += usize::from(strict);
            row.2 += usize::from(named.is_some());
            row.3 += usize::from(right);
        }
        let took = start.elapsed().as_secs_f32() / paths.len() as f32 * 1000.0;
        let cells = rows
            .iter()
            .map(|(k, r)| format!("{k} {}: {} {} {}", r.0, r.1, r.2, r.3));
        println!(
            "RESULT {degree:?} {took:4.0} ms | {}",
            cells.collect::<Vec<_>>().join(" | ")
        );
    }
}

/// The scores of the name finder alone, for one recording: HUKUM_SCENE.
#[test]
#[ignore = "needs a recording"]
fn scores() {
    let mut finder = hukum_core::voice::name::NameFinder::new(&voice_files()).unwrap();
    let sound = wav(std::env::var("HUKUM_SCENE").expect("HUKUM_SCENE").as_ref());
    let start = Instant::now();
    let scores: Vec<f32> = sound.chunks(1280).filter_map(|p| finder.feed(p)).collect();
    let part = start.elapsed().as_secs_f32() / (sound.len() as f32 / RATE as f32) * 100.0;
    println!("  {part:.2} % of one core, {} scores", scores.len());
    println!("  {:.3?}", &scores[20..scores.len().min(50)]);
    // When something happens, and how loud everything is meanwhile.
    let mut listener = listener();
    for (at, piece) in sound.chunks(512).enumerate() {
        for event in listener.feed(piece) {
            let what = match event {
                Event::Maybe(sound) => format!("maybe, {:.1} s", sound.len() as f32 / 16000.0),
                Event::Heard(sound) => format!("heard, {:.1} s", sound.len() as f32 / 16000.0),
                other => format!("{other:?}"),
            };
            println!("  {:.2} s: {what}", (at + 1) as f32 * 0.032);
        }
        if at % 8 == 7 && listener.is_hearing() {
            println!(
                "  {:.2} s: {}",
                (at + 1) as f32 * 0.032,
                listener.levels_now()
            );
        }
    }
}

/// Where requests get lost: the best score of the name finder, and what the
/// speech model reads in the whole recording. Same list as `recordings`.
#[test]
#[ignore = "needs a list of recordings"]
fn where_it_breaks() {
    use hukum_core::voice::name::NameFinder;
    let list = std::fs::read_to_string(std::env::var("HUKUM_LIST").expect("HUKUM_LIST"));
    let list = list.unwrap();
    let files: Vec<Vec<&str>> = list.lines().map(|l| l.split('\t').collect()).collect();
    let out = std::sync::Mutex::new(Vec::new());
    with_all(files, |ear, line| {
        let speech = wav(line[0].as_ref());
        let mut hiss = Hiss(17, [0.0; 3]);
        let mut sound = hiss.room(2.0, 0.002);
        sound.extend(hiss.over(&speech, 0.6, 0.002));
        sound.extend(hiss.room(0.6, 0.002));
        let mut finder = NameFinder::new(&voice_files()).unwrap();
        let scores = sound.chunks(1280).filter_map(|p| finder.feed(p));
        let best = scores.fold(0.0, f32::max);
        let text = ear.read(
            &sound[RATE as usize * 3 / 2..],
            Start::Name(Sounded::Perhaps),
        );
        let plain = ear.read(&sound[RATE as usize * 3 / 2..], Start::Button);
        let row = format!(
            "{}\t{}\t{best:.3}\t{text}\t{plain}\t{}",
            line[1], line[2], line[0]
        );
        // HUKUM_CUTS: what comes after the name, for another speech model.
        if let Ok(folder) = std::env::var("HUKUM_CUTS") {
            let from = &sound[RATE as usize * 3 / 2..];
            let early = std::env::var("HUKUM_EARLY").map_or(0.3, |n| n.parse().unwrap());
            let start = Start::Name(Sounded::Surely);
            let said = ear.0.recognize(from, start, &APPS).unwrap_or_default();
            let begin = start.rest(&said.text).and_then(|rest| said.start_of(rest));
            let begin = begin.map_or(0, |at| ((at - early).max(0.0) * RATE as f32) as usize);
            let name = line[0].rsplit(['/', '\\']).next().unwrap();
            let data = from[begin.min(from.len())..]
                .iter()
                .flat_map(|s| ((s * 32767.0) as i16).to_le_bytes());
            let data: Vec<u8> = data.collect();
            let size = data.len() as u32;
            let mut file = Vec::from(*b"RIFF");
            file.extend((size + 36).to_le_bytes());
            file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\x3e\0\0\0\x7d\0\0\x02\0\x10\0data");
            file.extend(size.to_le_bytes());
            file.extend(data);
            std::fs::write(PathBuf::from(folder).join(name), file).unwrap();
        }
        out.lock().unwrap().push(row);
    });
    let out = out.into_inner().unwrap().join("\n");
    std::fs::write(std::env::var("HUKUM_OUT").unwrap(), out).unwrap();
}

/// Joins the texts of both speech models. HUKUM_BOTH has lines of file, kind,
/// request, text of the quick model with the name, text of the better one.
#[test]
#[ignore = "needs a file with texts"]
fn two_models() {
    let all = std::fs::read_to_string(std::env::var("HUKUM_BOTH").unwrap()).unwrap();
    let rows = all.lines().map(|line| {
        let part: Vec<&str> = line.split('\t').collect();
        let quick = Start::Name(Sounded::Surely)
            .rest(part[3])
            .unwrap_or(part[3]);
        let clear = |text: &str| hukum_core::tongue::is_clear(text, &APPS);
        let text = hukum_core::voice::agree(quick, part[4], &clear);
        format!("{}\t{}\t{text}", part[1], part[2])
    });
    let rows: Vec<String> = rows.collect();
    std::fs::write(std::env::var("HUKUM_OUT").unwrap(), rows.join("\n")).unwrap();
}

/// Both speech models together, as in the app. Same list as `recordings`,
/// where the requests begin with the name.
#[test]
#[ignore = "needs the downloaded speech model and a list of recordings"]
fn better_words() {
    use hukum_core::voice::agree;
    let engine = hearing();
    let list = std::fs::read_to_string(std::env::var("HUKUM_LIST").expect("HUKUM_LIST"));
    let list = list.unwrap();
    let ear = Reader::new();
    let (mut rows, mut times, mut pairs) = (Vec::new(), Vec::new(), Vec::new());
    for line in list.lines() {
        let line: Vec<&str> = line.split('\t').collect();
        let mut hiss = Hiss(17, [0.0; 3]);
        let mut sound = hiss.room(0.5, 0.002);
        sound.extend(hiss.over(&wav(line[0].as_ref()), 0.6, 0.002));
        sound.extend(hiss.room(0.5, 0.002));
        let begin = Start::Name(Sounded::Surely);
        let said = ear.0.recognize(&sound, begin, &APPS).unwrap_or_default();
        let clear = |text: &str| hukum_core::voice::is_clear(text, &APPS);
        let Some(rest) = begin.rest(&said.text) else {
            rows.push(format!("{}\t{}\t", line[1], line[2]));
            continue;
        };
        let start = Instant::now();
        let text = better::read(&engine, &sound, &said, rest).text(Duration::from_secs(5));
        times.push(start.elapsed());
        let heard = text.as_deref().unwrap_or_default();
        let (kind, wanted) = (line[1], line[2]);
        pairs.push(format!("x\t{kind}\t{wanted}\tHukum, {rest}\t{heard}"));
        let text = text.map_or(rest.to_string(), |text| agree(rest, &text, &clear));
        rows.push(format!("{}\t{}\t{text}", line[1], line[2]));
    }
    times.sort();
    println!(
        "  median {:.0?}, 95 % {:.0?}, slowest {:.0?}, memory {} MB",
        times[times.len() / 2],
        times[times.len() * 95 / 100],
        times.last().unwrap(),
        engine.status().memory
    );
    std::fs::write(std::env::var("HUKUM_OUT").unwrap(), rows.join("\n")).unwrap();
    // For `two_models`, which is much quicker.
    if let Ok(file) = std::env::var("HUKUM_PAIRS") {
        std::fs::write(file, pairs.join("\n")).unwrap();
    }
}
