//! Whole conversations. The apps are only names here, and nothing happens on
//! the screen.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};

use super::testing::StandIn;
use super::*;
use crate::agent::Brains;
use crate::brain::{Brain, Talk, View};
use crate::intent::Sorted;
use crate::memory::Memories;
use crate::memory::learn::Learner;
use crate::memory::testing::empty;
use crate::prompt::{Prompt, Question, Status, Who};

const APPS: &[&str] = &[
    "Visual Studio Code",
    "Google Chrome",
    "Microsoft Edge",
    "Firefox",
    "Notepad",
    "Paint",
    "Spotify",
    "Claude",
    "Outlook",
    "Windows PowerShell",
];

/// What happens around Hukum.
#[derive(Default)]
struct World {
    did: Vec<String>,
    /// What the user answers, the next one first. Nobody answers after that.
    answers: VecDeque<String>,
    says_yes: bool,
    asked: Vec<String>,
    /// These apps do not start.
    broken: Vec<&'static str>,
    /// What an AI was asked: the one on this PC, or a service.
    local: Vec<Talk>,
    service: Vec<Talk>,
}

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<World>>);

impl Shared {
    fn with<T>(&self, work: impl FnOnce(&mut World) -> T) -> T {
        work(&mut self.0.lock().unwrap())
    }
}

impl Prompt for Shared {
    fn ask(&mut self, question: &Question) -> Receiver<bool> {
        let (answer, receiver) = channel();
        self.with(|world| {
            if let Question::Approve(request) = question {
                world.asked.push(request.action.clone());
            }
            answer.send(world.says_yes).unwrap();
        });
        receiver
    }

    fn ask_text(&mut self, question: &str) -> Receiver<String> {
        let (sender, receiver) = channel();
        self.with(|world| {
            world.asked.push(question.to_string());
            if let Some(answer) = world.answers.pop_front() {
                sender.send(answer).unwrap();
            }
        });
        receiver
    }
}

/// An AI that only answers questions.
struct Ai {
    world: Shared,
    cloud: bool,
}

impl Brain for Ai {
    fn ready(&self) -> Result<()> {
        Ok(())
    }
    fn next(&mut self, _: &View, _: &mut dyn FnMut(Status)) -> Result<String> {
        Err(Error::failed("not here."))
    }
    fn sort(&mut self, _: &str) -> Result<Sorted> {
        Ok(Sorted {
            label: "chat".into(),
            detail: String::new(),
        })
    }
    fn answer(&mut self, talk: &Talk, _: &mut dyn FnMut(Status)) -> Result<String> {
        self.world.with(|world| match self.cloud {
            true => world.service.push(talk.clone()),
            false => world.local.push(talk.clone()),
        });
        Ok("from the AI".into())
    }
    fn who(&self) -> Who {
        Who {
            name: if self.cloud { "a service" } else { "this PC" }.into(),
            model: "m".into(),
            cloud: self.cloud,
        }
    }
}

struct Pc {
    agent: Agent,
    world: Shared,
}

impl Pc {
    fn new(memories: Memories) -> Self {
        let world = Shared::default();
        let mut agent = Agent::with_prompt(Box::new(world.clone())).unwrap();
        agent.learner = Learner::here(memories.clone());
        agent.memories = memories;
        let apps = APPS.iter().map(|name| App {
            name: name.to_string(),
            id: name.to_string(),
            target: None,
        });
        let pc = world.clone();
        agent.stand_in = Some(StandIn {
            apps: Arc::new(apps.collect()),
            act: Box::new(move |command| {
                if *command == Command::Time {
                    return Ok(Outcome::Answer("It is late.".into()));
                }
                let words = steps::words(command).unwrap_or_else(|| command.kind().into());
                let broken =
                    |world: &mut World| world.broken.iter().any(|name| words.ends_with(name));
                if pc.with(broken) {
                    return Err(failed("it does not start."));
                }
                pc.with(|world| world.did.push(words.clone()));
                Ok(Outcome::Done(format!("Did: {words}.")))
            }),
        });
        Self { agent, world }
    }

    fn hears(&mut self, text: &str, by_voice: bool, service_first: bool) -> String {
        let (mut local, mut service) = (
            Ai {
                world: self.world.clone(),
                cloud: false,
            },
            Ai {
                world: self.world.clone(),
                cloud: true,
            },
        );
        let brains = Brains {
            local: Some(&mut local),
            cloud: Some(&mut service),
            cloud_first: service_first,
            ..Brains::default()
        };
        self.agent.by_voice = by_voice;
        // No real window is the target.
        match self.agent.handle(text, Some(0), brains) {
            Ok(Outcome::Done(text) | Outcome::Unconfirmed(text) | Outcome::Answer(text)) => text,
            Ok(other) => panic!("{other:?}"),
            Err(error) => format!("! {error}"),
        }
    }

    /// Typed in the bar.
    fn says(&mut self, text: &str) -> String {
        self.hears(text, false, false)
    }

    fn speaks(&mut self, text: &str) -> String {
        self.hears(text, true, false)
    }

    fn answers(&self, answer: &str) {
        self.world
            .with(|world| world.answers.push_back(answer.into()));
    }

    /// What was done since the last look.
    fn did(&self) -> Vec<String> {
        self.world.with(|world| std::mem::take(&mut world.did))
    }

    fn was_asked(&self) -> Vec<String> {
        self.world.with(|world| std::mem::take(&mut world.asked))
    }

    fn known(&self, kind: Kind) -> Vec<String> {
        let all = self.agent.memories.active(kind);
        all.iter().map(memory::shown).collect()
    }
}

struct File(PathBuf);

impl File {
    fn new(name: &str) -> Self {
        let name = format!("hukum-{name}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }
    fn open(&self) -> Memories {
        Memories::open(&self.0.join("memory.db"))
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const CODE: &str = "open Visual Studio Code";
const CHROME: &str = "open Google Chrome";
const EDGE: &str = "open Microsoft Edge";

#[test]
fn the_development_environment_is_asked_for_once() {
    let mut pc = Pc::new(empty());
    pc.answers("Open VS Code, Chrome and PowerShell.");
    let said = pc.says("Hukum, open my development environment.");
    assert!(pc.was_asked()[0].contains("your development environment"));
    assert_eq!(pc.did(), [CODE, CHROME]);
    assert!(said.contains("PowerShell is left out"), "{said}");
    assert!(said.contains("Next time just say"), "{said}");

    let said = pc.says("Hukum, start my development environment.");
    assert_eq!(pc.did(), [CODE, CHROME]);
    assert!(pc.was_asked().is_empty());
    assert!(!said.contains("left out"), "{said}");

    // Another wish replaces the old one. There are never two of them.
    let said = pc.says("use Edge instead of Chrome in my development environment");
    assert!(said.contains("Changed"), "{said}");
    assert!(pc.did().is_empty());
    pc.says("open my development environment");
    assert_eq!(pc.did(), [CODE, EDGE]);
    assert_eq!(pc.known(Kind::Workflow).len(), 1);
}

#[test]
fn a_workflow_can_be_corrected_right_after_it_ran() {
    let mut pc = Pc::new(empty());
    let said = pc.says("my work setup is VS Code and Edge");
    assert!(said.contains("When you say"), "{said}");
    pc.says("open my work setup");
    pc.did();
    let said = pc.says("no, not Edge, Chrome");
    assert_eq!(pc.did(), [CHROME], "{said}");
    assert!(said.contains("Changed"), "{said}");
    pc.says("start my work setup");
    assert_eq!(pc.did(), [CODE, CHROME]);
    pc.says("add Spotify to my work setup");
    pc.says("remove VS Code from my work setup");
    pc.says("open my work setup");
    assert_eq!(pc.did(), [CHROME, "open Spotify"]);
    let said = pc.says("remove Paint from my work setup");
    assert!(said.contains("is not in"), "{said}");
    let said = pc.says("what workflows do you know");
    assert!(said.contains("open Google Chrome and Spotify"), "{said}");
}

#[test]
fn everything_is_still_there_after_a_restart() {
    let file = File::new("restart");
    let mut pc = Pc::new(file.open());
    pc.says("remember that my manager is Priya");
    pc.says("my browser is Firefox");
    pc.says("when I say study time, open Notepad and Chrome");
    drop(pc);
    let mut pc = Pc::new(file.open());
    assert_eq!(pc.says("who is my manager?"), "Your manager is Priya.");
    pc.says("open my browser");
    pc.says("study time");
    assert_eq!(pc.did(), ["open Firefox", "open Notepad", CHROME]);
    assert!(
        pc.world
            .with(|w| w.local.is_empty() && w.service.is_empty())
    );
}

#[test]
fn a_changed_preference_replaces_the_old_one() {
    let mut pc = Pc::new(empty());
    pc.says("my browser is Firefox");
    let said = pc.says("my browser is Edge");
    assert!(said.contains("not Firefox any more"), "{said}");
    pc.says("open the browser");
    assert_eq!(pc.did(), [EDGE]);
    assert_eq!(pc.known(Kind::Name), ["Your browser is Microsoft Edge"]);
    // A workflow with "my browser" in it follows.
    pc.says("when I say morning routine, open my browser and Outlook");
    pc.says("use Firefox as my browser");
    pc.says("morning routine");
    assert_eq!(pc.did(), ["open Firefox", "open Outlook"]);
    let said = pc.says("open my web browser");
    assert!(said.starts_with("Did:"), "{said}");
}

#[test]
fn a_fact_can_be_corrected_asked_for_and_deleted() {
    let mut pc = Pc::new(empty());
    let said = pc.says("remember that my manager is Priya");
    assert_eq!(said, "I will remember: Your manager is Priya.");
    let said = pc.says("no, my manager is Ravi");
    assert!(
        said.contains("Your manager is Ravi. Before, it was: Your manager is Priya"),
        "{said}"
    );
    assert_eq!(pc.says("who is my manager"), "Your manager is Ravi.");
    assert_eq!(pc.known(Kind::Fact).len(), 1);
    let said = pc.says("what do you remember about my manager?");
    assert_eq!(said, "Your manager is Ravi.");
    let said = pc.says("forget my manager");
    assert_eq!(said, "Forgotten: Your manager is Ravi.");
    assert!(pc.known(Kind::Fact).is_empty());
    // Now only an AI can answer.
    assert_eq!(pc.says("who is my manager"), "from the AI");
    let said = pc.says("forget my manager");
    assert!(
        said.contains("I remember nothing about your manager"),
        "{said}"
    );
}

#[test]
fn forget_that_means_what_was_saved_last() {
    let mut pc = Pc::new(empty());
    pc.says("remember that I like tea");
    pc.says("remember that my car is red");
    let said = pc.says("forget that");
    assert_eq!(said, "Forgotten: Your car is red.");
    let said = pc.says("forget that");
    assert!(said.contains("nothing new to forget"), "{said}");
    assert_eq!(pc.known(Kind::Fact), ["You like tea"]);
    // All of it needs a click.
    let said = pc.says("forget everything about me");
    assert!(said.contains("nothing was deleted"), "{said}");
    pc.world.with(|world| world.says_yes = true);
    assert_eq!(
        pc.says("forget everything about me"),
        "Everything is forgotten."
    );
    assert!(pc.agent.memories.all().is_empty());
}

#[test]
fn secrets_are_refused_and_personal_things_need_a_yes() {
    let mut pc = Pc::new(empty());
    let said = pc.says("remember that my password is tiger123");
    assert!(said.contains("never remembers passwords"), "{said}");
    assert!(pc.was_asked().is_empty());
    let said = pc.says("remember that I am allergic to peanuts");
    assert!(said.contains("did not allow it"), "{said}");
    assert!(pc.agent.memories.all().is_empty());
    // Also if the user wants no questions.
    pc.agent
        .never_ask
        .store(true, std::sync::atomic::Ordering::SeqCst);
    pc.world.with(|world| world.says_yes = true);
    pc.was_asked();
    pc.says("remember that I am allergic to peanuts");
    assert_eq!(pc.was_asked(), ["remember: I am allergic to peanuts"]);
    assert_eq!(pc.known(Kind::Fact), ["You are allergic to peanuts"]);
}

#[test]
fn a_misheard_name_is_learned_from_the_correction() {
    let mut pc = Pc::new(empty());
    let said = pc.speaks("open cloud");
    assert!(pc.did().is_empty(), "{said}");
    let said = pc.speaks("no, I meant Claude");
    assert_eq!(pc.did(), ["open Claude"]);
    assert!(
        said.contains("Next time I will understand Claude"),
        "{said}"
    );
    pc.speaks("open cloud");
    assert_eq!(pc.did(), ["open Claude"]);
    // The ordinary word stays what it is.
    pc.speaks("what is cloud computing");
    let asked = pc
        .world
        .with(|world| world.local.last().unwrap().question.clone());
    assert_eq!(asked, "what is cloud computing");
    // Typed words are never repaired.
    let said = pc.says("open cloud");
    assert!(pc.did().is_empty(), "{said}");
}

#[test]
fn a_correction_can_name_both_words() {
    let mut pc = Pc::new(empty());
    pc.speaks("open paint");
    pc.did();
    let said = pc.speaks("I said Spotify, not paint");
    assert_eq!(pc.did(), ["open Spotify"], "{said}");
    // Paint stays Paint: that was no wrong word.
    pc.speaks("open paint");
    assert_eq!(pc.did(), ["open Paint"]);
    let said = pc.speaks("I said Claude, not Claude");
    assert!(said.contains("the same word twice"), "{said}");
}

#[test]
fn a_sentence_in_the_users_own_way_is_learned() {
    let mut pc = Pc::new(empty());
    pc.speaks("Chrome open chey");
    pc.did();
    let said = pc.speaks("I meant open Chrome");
    assert_eq!(pc.did(), [CHROME], "{said}");
    assert!(said.contains("I will remember"), "{said}");
    // The same way of saying it works for every app.
    pc.speaks("Spotify open chey");
    assert_eq!(pc.did(), ["open Spotify"]);
    // Also in letters that Hukum does not read yet.
    let telugu = "క్రోమ్ తెరువు";
    assert!(pc.says(telugu).contains("only English"));
    pc.says("I meant open Chrome");
    pc.did();
    pc.says(telugu);
    assert_eq!(pc.did(), [CHROME]);
}

#[test]
fn a_new_wish_is_not_a_lesson() {
    let mut pc = Pc::new(empty());
    pc.says("open notepad");
    let said = pc.says("no, open Paint");
    assert_eq!(pc.did(), ["open Notepad", "open Paint"]);
    assert!(!said.contains("remember"), "{said}");
    pc.says("open notepad");
    assert_eq!(pc.did(), ["open Notepad"]);
    // Nothing was said before, so it is just a request.
    let mut pc = Pc::new(empty());
    pc.says("no, open Paint");
    assert_eq!(pc.did(), ["open Paint"]);
}

#[test]
fn short_words_mean_the_last_request() {
    let mut pc = Pc::new(empty());
    pc.says("open Notepad");
    pc.says("do that again");
    pc.says("close Spotify");
    pc.says("open it again");
    assert_eq!(
        pc.did(),
        [
            "open Notepad",
            "open Notepad",
            "close Spotify",
            "open Spotify"
        ]
    );
    pc.says("who is Ada Lovelace");
    pc.says("search for her");
    assert_eq!(pc.did(), ["search for Ada Lovelace"]);
}

#[test]
fn what_stopped_goes_on_when_the_user_says_so() {
    let file = File::new("pending");
    let mut pc = Pc::new(file.open());
    pc.world.with(|world| world.broken = vec!["Google Chrome"]);
    let said = pc.says("open Notepad and Chrome and Paint");
    assert!(said.contains("Then it stopped"), "{said}");
    assert_eq!(pc.did(), ["open Notepad"]);
    // A question does not end it.
    pc.says("what time is it");
    pc.world.with(|world| world.broken.clear());
    pc.did();
    drop(pc);
    // Nothing goes on by itself after a restart.
    let mut pc = Pc::new(file.open());
    assert!(pc.did().is_empty());
    pc.says("continue");
    assert_eq!(pc.did(), [CHROME, "open Paint"]);
    // It is done now.
    pc.says("continue");
    assert!(pc.did().is_empty());
}

#[test]
fn a_workflow_does_what_is_possible() {
    let mut pc = Pc::new(empty());
    pc.says("when I say work mode, open Chrome and VS Code and Outlook");
    pc.world.with(|world| world.broken = vec!["Google Chrome"]);
    let said = pc.says("work mode");
    assert_eq!(pc.did(), [CODE, "open Outlook"]);
    assert!(said.contains("I could not open Google Chrome"), "{said}");
    pc.world.with(|world| world.broken.clear());
    pc.says("continue");
    assert_eq!(pc.did(), [CHROME]);
    // An app that is gone is named, with a way to change it.
    let apps = pc.agent.apps().unwrap();
    let left = apps.iter().filter(|app| app.name != "Outlook").cloned();
    let left = Arc::new(left.collect::<Vec<_>>());
    pc.agent.stand_in.as_mut().unwrap().apps = left;
    let said = pc.says("start work mode");
    assert_eq!(pc.did(), [CHROME, CODE]);
    assert!(said.contains("I did not find Outlook"), "{said}");
}

#[test]
fn these_apps_can_get_a_name() {
    let mut pc = Pc::new(empty());
    pc.says("open Notepad");
    pc.says("open Spotify");
    let said = pc.says("remember these apps as my evening routine");
    assert!(said.contains("open Notepad and Spotify"), "{said}");
    pc.did();
    pc.says("start my evening routine");
    assert_eq!(pc.did(), ["open Notepad", "open Spotify"]);
    // Without a name, Hukum asks for it.
    pc.says("open Paint and Notepad");
    pc.answers("drawing time");
    pc.says("remember this");
    pc.did();
    pc.says("drawing time");
    assert_eq!(pc.did(), ["open Paint", "open Notepad"]);
}

#[test]
fn a_service_never_gets_what_was_remembered() {
    let mut pc = Pc::new(empty());
    pc.says("remember that my manager is Priya");
    pc.says("when I say the boss I mean Priya");
    // The user wants a service first, but only the AI here knows the facts.
    pc.hears("what could I give my manager for a birthday", false, true);
    let (local, service) = pc.world.with(|w| (w.local.clone(), w.service.clone()));
    assert_eq!(local[0].known, ["My manager is Priya"]);
    assert!(service.is_empty());
    // Nothing that fits: the service answers as usual, without any facts.
    pc.hears("explain how rain is made", false, true);
    let service = pc.world.with(|w| w.service.clone());
    assert_eq!(service.len(), 1);
    assert!(service[0].known.is_empty());
    // A service that the user names gets the user's own words.
    pc.says("ask the cloud AI what the boss could like");
    let service = pc.world.with(|w| w.service.clone());
    assert!(service[1].question.contains("the boss") && service[1].known.is_empty());
}

#[test]
fn names_get_into_requests_but_not_into_texts() {
    let mut pc = Pc::new(empty());
    let said = pc.says("when I say the boss I mean Priya");
    assert!(said.contains("means Priya now"), "{said}");
    pc.says("search for the boss");
    assert_eq!(pc.did(), ["search for Priya"]);
    pc.says("type I like the boss");
    assert_eq!(pc.did(), ["type"]);
    assert_eq!(
        pc.agent.working.last.as_ref().unwrap().commands,
        [Command::Type("I like the boss".into())]
    );
}

#[test]
fn without_a_memory_everything_works_as_before() {
    for memories in [Memories::none(), {
        let off = empty();
        off.set(false, false);
        off
    }] {
        let mut pc = Pc::new(memories);
        pc.says("open Notepad");
        pc.says("do that again");
        assert_eq!(pc.did(), ["open Notepad", "open Notepad"]);
        let said = pc.says("remember that my manager is Priya");
        assert!(said.contains("the memory is off"), "{said}");
        pc.answers("Chrome");
        pc.says("open my development environment");
        assert!(pc.was_asked().is_empty());
        assert_eq!(pc.says("who is my manager"), "from the AI");
        pc.speaks("open cloud");
        pc.speaks("no, I meant Claude");
        assert_eq!(pc.did(), ["open Claude"]);
    }
}

#[test]
fn a_broken_file_does_not_stop_hukum() {
    let file = File::new("broken");
    std::fs::write(file.0.join("memory.db"), "no database. ".repeat(999)).unwrap();
    let mut pc = Pc::new(file.open());
    pc.says("open Notepad");
    assert_eq!(pc.did(), ["open Notepad"]);
    let said = pc.says("remember that I like tea");
    assert!(said.contains("damaged"), "{said}");
}

#[test]
fn stop_and_yes_never_get_another_meaning() {
    let mut pc = Pc::new(empty());
    for text in [
        "when I say stop, open Notepad",
        "when I say yes, open Notepad",
    ] {
        let said = pc.says(text);
        assert!(said.contains("always means the same"), "{said}");
    }
    assert!(pc.agent.memories.all().is_empty());
}

#[test]
fn nothing_is_kept_if_the_user_says_no() {
    let mut pc = Pc::new(empty());
    pc.answers("no");
    let said = pc.says("open my study setup");
    assert!(said.contains("Nothing was opened or saved"), "{said}");
    // An app that is not there: nothing is guessed.
    pc.answers("Chrome and Blender");
    let said = pc.says("open my study setup");
    assert!(
        said.contains("Blender") && said.contains("nothing was saved"),
        "{said}"
    );
    assert!(pc.did().is_empty() && pc.known(Kind::Workflow).is_empty());
    // Nobody answers.
    let said = pc.says("open my study setup");
    assert!(said.contains("when I say study setup, open"), "{said}");
}

#[test]
fn an_app_for_something_is_asked_for_once() {
    let mut pc = Pc::new(empty());
    pc.answers("it's Paint");
    let said = pc.says("open my sketching app");
    // It is no kind of app that Hukum knows, so nothing was asked.
    assert!(pc.was_asked().is_empty(), "{said}");
    pc.says("my sketching app is Paint");
    pc.says("open my sketching app");
    assert_eq!(pc.did(), ["open Paint"]);
}

#[test]
fn hukum_can_tell_what_was_done() {
    let mut pc = Pc::new(empty());
    assert!(pc.says("what did I do today").contains("no tasks"));
    pc.says("open Notepad");
    pc.says("open Paint");
    pc.world.with(|world| world.broken.push("Spotify"));
    pc.says("open Spotify");
    let today = pc.says("what did I do today");
    assert_eq!(
        today,
        "Today: open Spotify (it did not work); open Paint; open Notepad."
    );
    assert!(pc.says("what did I do yesterday").contains("no tasks"));
    assert!(
        pc.says("what did I do last")
            .contains("open Spotify. It was not done")
    );
    // After a restart too.
    let mut later = Pc::new(pc.agent.memories.clone());
    assert!(
        later
            .says("what did I do last")
            .contains("open Spotify (it did not work)")
    );
}

#[test]
fn that_was_right_and_that_was_wrong() {
    let mut pc = Pc::new(empty());
    pc.says("when I say drawing, open Paint");
    pc.says("drawing");
    assert!(pc.says("that's right").starts_with("Good. I will"));
    pc.did();
    // Something else was meant, so the sentence after it is a correction.
    pc.speaks("open Firefox");
    assert!(pc.says("that's wrong").contains("no, I meant Edge"));
    pc.speaks("no, I meant Notepad");
    assert_eq!(pc.did(), ["open Firefox", "open Notepad"]);
    let tasks = pc.agent.memories.all();
    let task = tasks
        .iter()
        .find(|task| task.text == "open Firefox")
        .unwrap();
    assert_eq!((task.good, task.bad), (0, 1));
    // Without a request before it, it is no feedback.
    let mut new = Pc::new(empty());
    assert_eq!(new.says("perfect"), "from the AI");
}

#[test]
fn the_words_that_the_user_changes_in_the_bar_teach_at_once() {
    let mut pc = Pc::new(empty());
    pc.speaks("open clod");
    pc.did();
    pc.agent.heard = Some("open clod".into());
    assert!(
        pc.says("open Claude")
            .contains("Next time I will understand Claude")
    );
    assert_eq!(pc.did(), ["open Claude"]);
    pc.speaks("open clod");
    assert_eq!(pc.did(), ["open Claude"]);
    // Another wish is no correction.
    for said in ["open Paint", "what is the weather in Pune"] {
        let mut other = Pc::new(empty());
        other.speaks("open Notepad");
        other.agent.heard = Some("open Notepad".into());
        other.says(said);
        let all = other.agent.memories.all();
        assert!(
            all.iter()
                .all(|i| !matches!(i.kind, Kind::Word | Kind::Name | Kind::Phrase)),
            "{said}"
        );
    }
    // What was typed by hand was never misheard.
    let mut typed = Pc::new(empty());
    typed.says("open clod");
    typed.agent.heard = Some("open clod".into());
    typed.says("open Claude");
    assert!(
        typed
            .agent
            .memories
            .all()
            .iter()
            .all(|item| item.kind != Kind::Word)
    );
}

#[test]
fn a_second_try_teaches_a_word_from_the_second_time_on() {
    let mut pc = Pc::new(empty());
    for _ in 0..2 {
        assert!(pc.speaks("open clod").starts_with('!') || pc.did().is_empty());
        pc.speaks("open Claude");
        pc.did();
    }
    pc.speaks("open clod");
    assert_eq!(pc.did(), ["open Claude"]);
}

#[test]
fn apps_that_are_used_together_are_offered_once() {
    let memories = empty();
    let mut pc = Pc::new(memories.clone());
    let mut at = memory::now();
    for _ in 0..3 {
        for app in ["Notepad", "Paint"] {
            let answer = pc.says(&format!("open {app}"));
            assert!(!answer.contains("together"), "{answer}");
        }
        at += 24 * 60 * 60;
        pc.agent.learner.rest(at);
    }
    let offer = pc.says("open Notepad");
    assert!(
        offer.contains("You often open Notepad and Paint together"),
        "{offer}"
    );
    pc.did();
    assert_eq!(
        pc.says("remember this as my art setup"),
        "When you say \u{201c}art setup\u{201d}, I will open Notepad and Paint."
    );
    assert!(memories.suggestions().is_empty());
    assert!(!pc.says("open my art setup").contains("together"));
    assert_eq!(pc.did(), ["open Notepad", "open Paint"]);
}

#[test]
fn a_task_never_needs_the_learning() {
    let mut pc = Pc::new(empty());
    pc.agent.learner = Learner::none();
    pc.says("open Notepad");
    assert_eq!(pc.did(), ["open Notepad"]);
}
