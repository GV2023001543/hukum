//! Questions in the terminal. This only shows them and passes on the answer.

use std::io::{BufRead, IsTerminal, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

use hukum_core::prompt::{Prompt, Question, Status, Who};
use hukum_core::types::{WindowId, plain};
use hukum_core::window;
use windows::Win32::System::Console::{FlushConsoleInputBuffer, GetStdHandle, STD_INPUT_HANDLE};

/// Who gets the next line. A newer question replaces an older one, so a late
/// answer can never reach a different question.
static NEXT_LINE: Mutex<Option<Sender<String>>> = Mutex::new(None);

pub fn ask_line(text: &str) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    *NEXT_LINE.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
    print!("{text}");
    let _ = std::io::stdout().flush();
    // One reader for the whole run: reading cannot be cancelled.
    static READER: OnceLock<()> = OnceLock::new();
    READER.get_or_init(|| {
        std::thread::spawn(|| {
            for line in std::io::stdin().lock().lines() {
                let Ok(line) = line else { break };
                if let Some(tx) = take_waiting() {
                    let _ = tx.send(line);
                }
            }
            // No more input: whoever is waiting gets "no answer".
            take_waiting();
        });
    });
    rx
}

fn take_waiting() -> Option<Sender<String>> {
    NEXT_LINE.lock().unwrap_or_else(|p| p.into_inner()).take()
}

/// Only the whole word counts, so a stray key is never a yes.
fn is_yes(line: &str) -> bool {
    line.trim().eq_ignore_ascii_case("yes")
}

/// A script must not be able to answer.
pub fn can_answer() -> bool {
    if !std::io::stdin().is_terminal() {
        println!("Nobody can answer here, so this counts as No. Use a normal terminal.");
        return false;
    }
    // Throw away keys pressed before the question was visible.
    unsafe {
        if let Ok(input) = GetStdHandle(STD_INPUT_HANDLE) {
            let _ = FlushConsoleInputBuffer(input);
        }
    }
    true
}

/// A yes or no question outside a task.
pub fn confirm(question: &str) -> bool {
    can_answer() && ask_line(question).recv().is_ok_and(|line| is_yes(&line))
}

pub fn describe(who: &Who) -> String {
    let place = if who.cloud { "cloud" } else { "this PC" };
    format!("{}, {} ({place})", who.name, who.model)
}

pub struct TerminalPrompt;

impl Prompt for TerminalPrompt {
    fn ask(&mut self, question: &Question) -> Receiver<bool> {
        let (tx, rx) = mpsc::channel();
        println!();
        match question {
            Question::Approve(request) => {
                println!("Hukum needs your approval:");
                println!("  App:    {} ({})", request.window, request.app);
                println!("  Action: {}", request.action);
                println!("  Why:    {}", request.reason);
            }
            Question::Resume(why) => println!("Paused: {}", plain(why)),
            Question::Switch { why, next } => {
                println!("{}", plain(why));
                println!("  Another one: {}", describe(next));
            }
        }
        if !can_answer() {
            return rx;
        }
        let line = ask_line(match question {
            Question::Approve(_) => "Allow once? Type yes and press Enter. Just Enter means No: ",
            Question::Resume(_) => "Go on? Type yes and press Enter. Just Enter means No: ",
            Question::Switch { .. } => {
                "Send this to it instead? Type yes and press Enter. Just Enter means No: "
            }
        });
        std::thread::spawn(move || {
            if let Ok(line) = line.recv() {
                let _ = tx.send(is_yes(&line));
            }
        });
        rx
    }

    fn ask_text(&mut self, question: &str) -> Receiver<String> {
        println!();
        println!("The AI asks: {}", plain(question));
        println!("Never type a password here.");
        if !can_answer() {
            return mpsc::channel().1;
        }
        ask_line("Your answer (just Enter stops the task): ")
    }

    fn tell(&mut self, status: &Status) {
        match status {
            Status::Asking(who) => println!("[AI] Asking {}...", describe(who)),
            Status::Waiting(time) => {
                println!(
                    "[AI] Waiting {} s, the service is busy.",
                    time.as_secs().max(1)
                );
            }
            Status::Step(what) => println!("  -> {}", plain(what)),
            Status::Looking(_) => println!("  Taking a picture of the screen..."),
            Status::Pointing(_) | Status::Showing { .. } => {}
            Status::Meant(english) => println!("  In English: {}", plain(english)),
        }
    }

    fn close(&mut self, expired: bool) {
        take_waiting();
        if expired {
            println!();
        }
    }

    fn window(&self) -> Option<WindowId> {
        window::terminal()
    }
}

#[cfg(test)]
mod tests {
    use super::is_yes;

    #[test]
    fn only_a_clear_yes_counts() {
        assert!(is_yes("yes") && is_yes(" YES\r\n"));
        for line in ["", "y", "no", "yes please", "yess", "ye", "allow"] {
            assert!(!is_yes(line), "{line}");
        }
    }
}
