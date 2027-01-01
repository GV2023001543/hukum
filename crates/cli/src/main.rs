//! hukum-cli: try every Hukum command from a terminal.

mod terminal;

use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use hukum_core::brain::{
    Brain,
    accounts::{Book, MAIN},
    local::{self, Local},
    remote::{Chain, Remote},
    services::{self, ALL, Id},
};
use hukum_core::commands::{self, Command};
use hukum_core::engine::Engine;
use hukum_core::history::History;
use hukum_core::keys::{self, Key};
use hukum_core::privacy::Choices;
use hukum_core::prompt::{Prompt, Status};
use hukum_core::types::{Control, Error, Outcome, Result, Snapshot};
use hukum_core::{Agent, Brains, log, stop};
use std::path::PathBuf;
use std::sync::Arc;

use terminal::TerminalPrompt;

/// You say it. Your PC does it.
#[derive(Parser)]
#[command(name = "hukum-cli", version, about)]
struct Cli {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    /// List the controls Hukum can use in the window in front
    List {
        #[command(flatten)]
        wait: Wait,
    },
    /// Click a control by name
    Click {
        name: String,
        #[command(flatten)]
        wait: Wait,
    },
    /// Type text into the selected text box
    Type {
        text: String,
        #[command(flatten)]
        wait: Wait,
    },
    /// Turn Private Mode on or off. While it is on, nothing goes to the cloud
    Private { change: Switch },
    /// Check the AI on this computer, or show how to set it up
    Local,
    /// List the AI services, which one is chosen and what is ready
    Services,
    /// The key of an AI service, kept in Windows Credential Manager
    Key {
        change: KeyChange,
        /// holo, gemini, groq, openai, anthropic, openrouter or custom
        #[arg(long, default_value = "holo", value_parser = service)]
        service: Id,
    },
    /// Run any command or goal, such as "open downloads"
    Run {
        command: String,
        #[command(flatten)]
        wait: Wait,
    },
}

fn service(name: &str) -> std::result::Result<Id, String> {
    name.parse()
        .ok()
        .filter(|id: &Id| id.takes_key())
        .ok_or_else(|| "there is no service with this name that uses a key".into())
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Switch {
    On,
    Off,
    Status,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum KeyChange {
    Set,
    Test,
    Delete,
}

#[derive(clap::Args)]
struct Wait {
    /// Seconds to wait first, so you can switch to another window
    #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u64).range(0..=60))]
    delay: u64,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    log::start();
    match start(cli) {
        Ok(code) => code,
        Err(error) => {
            println!("{error}");
            ExitCode::from(match error {
                Error::Failed(_) => 1,
                Error::Refused(_) => 3,
                Error::Paused(_) | Error::TakenOver => 4,
                Error::Stopped => 5,
            })
        }
    }
}

fn start(cli: Cli) -> Result<ExitCode> {
    // Find mistakes in the command before the countdown.
    let (command, wait) = match cli.action {
        Action::Private { change } => return private(change),
        Action::Key { change, service } => return key(change, service),
        Action::Services => return list_services(),
        Action::Local => {
            Local::new(engine())?.ready()?;
            println!("Done. The local AI is ready. It works without the internet.");
            return Ok(ExitCode::SUCCESS);
        }
        Action::Run { command, wait } => return run(&command, wait),
        Action::List { wait } => (None, wait),
        Action::Click { name, wait } => (Some(commands::parse(&format!("click {name}"))?), wait),
        Action::Type { text, wait } => (Some(Command::Type(text)), wait),
    };
    let mut agent = Agent::with_prompt(Box::new(TerminalPrompt))?;
    let _task = stop::begin_task()?;
    countdown(wait.delay)?;

    let Some(command) = command else {
        let snapshot = agent.list(None)?;
        print_snapshot(&snapshot);
        return Ok(ExitCode::SUCCESS);
    };
    let outcome = agent.run(&command, None)?;
    Ok(report(&agent, &outcome))
}

fn run(text: &str, wait: Wait) -> Result<ExitCode> {
    let choices = choices().1;
    let sight = Engine::start_seeing(
        Engine::folder(),
        hukum_core::models::seeing,
        Box::new(local::warm_up_sight),
    );
    let mut local = Local::with_sight(engine(), Arc::new(sight))?;
    let mut others = Chain::new(&choices, &Arc::new(choices.gate()))?;
    let mut agent = Agent::with_prompt(Box::new(TerminalPrompt))?;
    agent.may_look = Arc::new(choices.look.into());
    let _task = stop::begin_task()?;
    countdown(wait.delay)?;
    let brains = Brains {
        local: Some(&mut local),
        cloud: others.as_mut().map(|chain| chain as &mut dyn Brain),
        cloud_first: choices.cloud_first,
        ..Brains::default()
    };
    let result = agent.handle(text, None, brains);
    save_history(&agent);
    let outcome = result?;
    if let Outcome::Numbers(snapshot) = &outcome {
        print_snapshot(snapshot);
        return pick(&mut agent, snapshot);
    }
    Ok(report(&agent, &outcome))
}

fn engine() -> Arc<Engine> {
    let warm_up = Box::new(local::warm_up);
    let pick = hukum_core::models::usable;
    Arc::new(Engine::start(Engine::folder(), pick, warm_up))
}

/// The task itself is over, so a problem here only gets a note.
fn save_history(agent: &Agent) {
    let saved = History::default_path()
        .ok_or(())
        .and_then(|path| History::open(&path).map_err(drop))
        .and_then(|history| history.add(&agent.summary).map_err(drop));
    if saved.is_err() {
        println!("(The history could not be saved.)");
    }
}

fn choices() -> (Option<PathBuf>, Choices) {
    let path = Choices::default_path();
    let choices = path.as_deref().map(Choices::load).unwrap_or_default();
    (path, choices)
}

fn private(change: Switch) -> Result<ExitCode> {
    let (path, mut choices) = choices();
    let path = path.ok_or_else(|| Error::failed("Windows did not say where to save settings."))?;
    match change {
        Switch::Status => {}
        Switch::On => {
            choices.private_mode = true;
            choices.save(&path)?;
        }
        Switch::Off => {
            let all = &choices.services;
            let first = all.first.filter(|&id| !all.is_local(id) && !all.agreed(id));
            if let Some(id) = first {
                println!("{}\n", services::consent(id, all.base(id)));
                if !terminal::confirm("Allow this? Type yes and press Enter: ") {
                    println!("Nothing was changed. Private Mode stays on.");
                    return Ok(ExitCode::from(3));
                }
                choices.services.agree(id);
            }
            choices.private_mode = false;
            choices.save(&path)?;
        }
    }
    println!(
        "Private Mode is {}.",
        if choices.private_mode {
            "on. Hukum sends nothing to the cloud"
        } else {
            "off. Hukum may use the services you agreed to"
        }
    );
    Ok(ExitCode::SUCCESS)
}

fn list_services() -> Result<ExitCode> {
    let all = choices().1.services;
    for about in &ALL {
        let id = about.id;
        let state = if id.takes_key() && id.needs_key() && keys::load(id)?.is_none() {
            "no key"
        } else if all.base(id).is_empty() {
            "not set up"
        } else if all.checked(id).is_none() {
            "not tested"
        } else if !all.is_local(id) && !all.agreed(id) {
            "no consent"
        } else {
            "ready"
        };
        let role = match Some(id) {
            id if id == all.first => ", used first",
            id if id == all.then => ", used if the first one does not answer",
            _ => "",
        };
        let place = if all.is_local(id) { "this PC" } else { "cloud" };
        println!("{} [{place}] {}: {state}{role}", about.name, all.model(id));
        if id == Id::Holo && !all.accounts.is_empty() {
            let more = all.accounts.iter().map(|a| (a.id, a.name.as_str()));
            for (number, name) in std::iter::once((MAIN, all.first_key_name())).chain(more) {
                let health = Book::shared().health(number);
                println!(
                    "  {name}: {} {} requests and {} tokens today",
                    health.text, health.requests_today, health.tokens_today
                );
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn key(change: KeyChange, id: Id) -> Result<ExitCode> {
    let name = id.about().name;
    match change {
        KeyChange::Set => {
            if !terminal::can_answer() {
                return Ok(ExitCode::from(3));
            }
            let text =
                rpassword::prompt_password("Paste the key and press Enter (it stays hidden): ")
                    .map_err(|_| {
                        Error::failed("the key could not be read. Use a normal terminal.")
                    })?;
            keys::save(id, &Key::new(&text)?)?;
            println!("Saved the key for {name} in Windows Credential Manager.");
        }
        KeyChange::Test => {
            let (path, mut choices) = choices();
            let gate = Arc::new(choices.gate());
            let mut remote = Remote::new(id, &choices.services, gate)?
                .ok_or_else(|| Error::failed(format!("{name} has no key or no address yet.")))?;
            let _task = stop::begin_task()?;
            let mut tell = |status: Status| TerminalPrompt.tell(&status);
            let able = remote.check(&mut tell)?;
            choices.services.setups.entry(id).or_default().checked = Some(able);
            if let Some(path) = path {
                choices.save(&path)?;
            }
            let word = |yes| if yes { "yes" } else { "no" };
            println!("Done. {name} works.");
            println!("  Fixed answer format: {}", word(able.structured));
            println!("  Function calls:      {}", word(able.functions));
            println!("  Pictures:            {}", word(able.sees.is_some()));
        }
        KeyChange::Delete => {
            let found = keys::delete(id)?;
            println!(
                "{}",
                if found {
                    "The key was deleted."
                } else {
                    "No key was saved."
                }
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn countdown(seconds: u64) -> Result<()> {
    for left in (1..=seconds).rev() {
        println!("Switch to the window you want. Starting in {left}... (Esc stops)");
        stop::sleep(Duration::from_secs(1))?;
    }
    Ok(())
}

fn report(agent: &Agent, outcome: &Outcome) -> ExitCode {
    let code = match outcome {
        Outcome::Done(message) => {
            println!("Done. {message}");
            0
        }
        Outcome::Answer(text) => {
            println!("{text}");
            0
        }
        Outcome::Unconfirmed(message) => {
            println!("Not confirmed. {message}");
            2
        }
        Outcome::Choices {
            message, controls, ..
        } => {
            println!("{message}");
            for (i, control) in controls.iter().enumerate() {
                print_control(i + 1, control);
            }
            println!("Use the full name, or \"show numbers\" to pick one.");
            6
        }
        Outcome::Numbers(_) => 0,
    };
    let ms = |t: Duration| t.as_millis();
    println!(
        "(action {} ms, check {} ms)",
        ms(agent.timing.act),
        ms(agent.timing.check)
    );
    ExitCode::from(code)
}

fn print_control(number: usize, control: &Control) {
    let off = if control.enabled { "" } else { " (greyed out)" };
    println!(
        "{number:>4}. {} [{}]{off}",
        control.name.trim(),
        control.kind
    );
}

fn print_snapshot(snapshot: &Snapshot) {
    println!(
        "Window: {} ({})",
        snapshot.window.title, snapshot.window.exe
    );
    let useful = snapshot.useful();
    for (i, control) in useful.iter().enumerate() {
        print_control(i + 1, control);
    }
    let part = if snapshot.complete {
        ""
    } else {
        " The window was slow, so this list is partial."
    };
    println!(
        "{} controls, read in {} ms.{part}",
        useful.len(),
        snapshot.took.as_millis()
    );
}

/// Numbers belong to this one snapshot, so ask in the same run.
fn pick(agent: &mut Agent, snapshot: &Snapshot) -> Result<ExitCode> {
    let answer = terminal::ask_line("Number to click (Enter to cancel): ");
    let line = loop {
        stop::check()?;
        // Esc must also work while waiting here.
        match answer.recv_timeout(Duration::from_millis(20)) {
            Ok(line) => break line,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break String::new(),
        }
    };
    let text = line.trim().trim_start_matches("click ").trim();
    if text.is_empty() {
        println!("Nothing was clicked.");
        return Ok(ExitCode::SUCCESS);
    }
    let useful = snapshot.useful();
    let control = text
        .parse::<usize>()
        .ok()
        .and_then(|n| useful.get(n.checked_sub(1)?).copied())
        .ok_or_else(|| Error::Failed(format!("there is no number \"{text}\" in the list.")))?;
    let outcome = agent.click_listed(snapshot, control)?;
    Ok(report(agent, &outcome))
}
