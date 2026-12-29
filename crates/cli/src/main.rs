//! hukum-cli: try every Hukum command from a terminal.

use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use hukum_core::commands::{self, Command};
use hukum_core::types::{Control, Error, Outcome, Result, Snapshot};
use hukum_core::{Agent, stop};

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
    /// Run any built-in command, such as "open downloads"
    Run {
        command: String,
        #[command(flatten)]
        wait: Wait,
    },
}

#[derive(clap::Args)]
struct Wait {
    /// Seconds to wait first, so you can switch to another window
    #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u64).range(0..=60))]
    delay: u64,
}

fn main() -> ExitCode {
    match start(Cli::parse()) {
        Ok(code) => code,
        Err(error) => {
            println!("{error}");
            ExitCode::from(match error {
                Error::Failed(_) => 1,
                Error::Refused(_) => 3,
                Error::Paused(_) => 4,
                Error::Stopped => 5,
            })
        }
    }
}

fn start(cli: Cli) -> Result<ExitCode> {
    // Find mistakes in the command before the countdown.
    let (command, wait) = match cli.action {
        Action::List { wait } => (None, wait),
        Action::Click { name, wait } => (Some(commands::parse(&format!("click {name}"))?), wait),
        Action::Type { text, wait } => (Some(Command::Type(text)), wait),
        Action::Run { command, wait } => (Some(commands::parse(&command)?), wait),
    };
    let mut agent = Agent::new()?;
    let _task = stop::begin_task()?;
    countdown(wait.delay)?;

    let Some(command) = command else {
        let snapshot = agent.list(None)?;
        print_snapshot(&snapshot);
        return Ok(ExitCode::SUCCESS);
    };
    let outcome = agent.run(&command, None)?;
    if let Outcome::Numbers(snapshot) = &outcome {
        print_snapshot(snapshot);
        return pick(&mut agent, snapshot);
    }
    Ok(report(&agent, &outcome))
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
        Outcome::Unconfirmed(message) => {
            println!("Not confirmed. {message}");
            2
        }
        Outcome::Choices { message, controls } => {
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
    print!("Number to click (Enter to cancel): ");
    let _ = std::io::stdout().flush();
    // Read on another thread, so Esc also works while waiting here.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
        let _ = tx.send(line);
    });
    let line = loop {
        stop::check()?;
        if let Ok(line) = rx.recv_timeout(Duration::from_millis(20)) {
            break line;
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
