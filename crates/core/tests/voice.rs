//! Speaks with the voices that come with Windows, without playing the sound,
//! and sends it through the whole voice pipeline. Needs the speech model:
//!
//!   cargo test -p hukum-core --features voice --test voice -- --ignored --nocapture

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use hukum_core::intent::{
    Sounded, after_confirmed_name, after_name, clean, without_name, without_others,
};
use hukum_core::voice::{Ear, Event, Listener, Mouth, RATE};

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
    let ear = Ear::new(&voice_files()).unwrap();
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
        let text = ear.recognize(&request, result.sounded).unwrap_or_default();
        times.push(began.elapsed().as_millis());
        let rest = after_name(&text, result.sounded.unwrap());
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
    let ear = Ear::new(&voice_files()).unwrap();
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
            let text = ear.recognize(&request, result.sounded).unwrap_or_default();
            let passed = after_name(&text, result.sounded.unwrap()).is_some();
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
    let ear = Ear::new(&voice_files()).unwrap();
    let mut levels: Vec<f32> = Vec::new();
    let (mut speech, mut steps) = (0, 0);
    let (mut sounded, mut passed) = (Sounded::Perhaps, 0);
    let start = Instant::now();
    let long = std::env::var("HUKUM_SECONDS").map_or(60, |s| s.parse().unwrap());
    while start.elapsed() < Duration::from_secs(long) {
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
                    let text = ear.recognize(&part, Some(sounded)).unwrap_or_default();
                    let rest = after_name(&text, sounded);
                    passed += usize::from(rest.is_some());
                    println!(
                        "  at {} s: {sounded:?}, {} words, name written {}, accepted {}",
                        start.elapsed().as_secs(),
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
    let todo = Mutex::new(files);
    // For each kind: scenes, woke, sure, name in the text, seconds to the end,
    // all words right.
    type Row = (usize, usize, usize, usize, Vec<f32>, usize);
    let rows: Mutex<BTreeMap<String, Row>> = Mutex::default();
    std::thread::scope(|scope| {
        // The speech model alone uses half of the processor.
        for _ in 0..2 {
            scope.spawn(|| {
                let ear = Ear::new(&voice_files()).unwrap();
                loop {
                    let Some(path) = todo.lock().unwrap().pop() else {
                        break;
                    };
                    let name = path.file_stem().unwrap().to_string_lossy().into_owned();
                    let parts: Vec<&str> = name.split('_').collect();
                    let sound = wav(&path);
                    let end = parts.last().unwrap().parse().unwrap_or(0);
                    let positive = parts[0] == "pos";
                    let wanted = positive.then(|| {
                        let number: usize = parts[parts.len() - 2].parse().unwrap();
                        REQUESTS[number]
                    });
                    let mut listener = listener();
                    let (mut woke, mut sure, mut texts, mut after) = (0, 0, vec![], None);
                    let (mut sounded, mut passed) = (Sounded::Perhaps, 0);
                    // As in the app: the text of an unsure request comes a
                    // moment later, and then it goes on or is forgotten.
                    let mut decision: Option<(usize, usize, Sounded, bool)> = None;
                    let (mut right, mut confirmed) = (false, false);
                    for (at, piece) in sound.chunks(480).enumerate() {
                        if let Some((when, which, was, yes)) = decision
                            && at * 480 >= when
                        {
                            decision = None;
                            let open = sounded < Sounded::Surely && which == woke;
                            if open && yes && listener.is_hearing() {
                                listener.confirm();
                                sounded = Sounded::Surely;
                                confirmed = true;
                            } else if open && !yes && was == sounded {
                                let _ = listener.finish(false);
                            }
                        }
                        for event in listener.feed(piece) {
                            match event {
                                Event::Woke => {
                                    woke += 1;
                                    sounded = Sounded::Perhaps;
                                    confirmed = false;
                                }
                                Event::Maybe(request) if sounded < Sounded::Surely => {
                                    let text =
                                        ear.recognize(&request, Some(sounded)).unwrap_or_default();
                                    let yes = after_name(&text, sounded).is_some();
                                    let when = at * 480 + RATE as usize * 2 / 10;
                                    decision = Some((when, woke, sounded, yes));
                                    texts.push((sounded, format!("maybe: {text}")));
                                }
                                Event::Name(now) => {
                                    sounded = now;
                                    sure += usize::from(now == Sounded::Surely);
                                }
                                Event::Heard(request) => {
                                    let degree = if confirmed { Sounded::Likely } else { sounded };
                                    let text =
                                        ear.recognize(&request, Some(degree)).unwrap_or_default();
                                    let rest = if confirmed {
                                        after_confirmed_name(&text)
                                    } else {
                                        after_name(&text, sounded)
                                    };
                                    if let Some(rest) = rest {
                                        let rest = simple(without_others(rest, &|_| true));
                                        right |= wanted.is_some_and(|w| rest == simple(w));
                                        passed += 1;
                                        let now = (at * 480) as f32 - end as f32;
                                        after = after.or(Some(now / RATE as f32));
                                    }
                                    texts.push((sounded, text));
                                }
                                _ => {}
                            }
                        }
                    }
                    if !positive || !right {
                        println!("  {name}: woke {woke} {texts:?}");
                    }
                    let kind = if positive { parts[1] } else { "neg" };
                    let mut rows = rows.lock().unwrap();
                    let row = rows.entry(kind.to_string()).or_default();
                    row.0 += 1;
                    if positive {
                        row.1 += usize::from(woke > 0);
                        row.2 += usize::from(sure > 0);
                        row.3 += usize::from(after.is_some());
                        row.5 += usize::from(right);
                        row.4.extend(after);
                    } else {
                        row.1 += woke;
                        row.2 += sure;
                        row.3 += passed;
                    }
                }
            });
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
    let ear = Ear::new(&voice_files()).unwrap();
    for degree in [Sounded::Perhaps, Sounded::Likely, Sounded::Surely] {
        let mut rows: BTreeMap<String, (usize, usize, usize, usize)> = BTreeMap::new();
        let start = Instant::now();
        for path in &paths {
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            let parts: Vec<&str> = name.split('_').collect();
            let wanted = simple(REQUESTS[parts[parts.len() - 2].parse::<usize>().unwrap()]);
            let text = ear.recognize(&wav(path), Some(degree)).unwrap_or_default();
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
