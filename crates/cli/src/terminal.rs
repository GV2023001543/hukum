//! Questions in the terminal. This only shows them and passes on the answer.

use std::io::{BufRead, IsTerminal, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

use hukum_core::prompt::{Prompt, Question};
use hukum_core::types::WindowId;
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
            Question::Resume => {
                println!("Paused: you used the mouse or keyboard in another window.");
            }
        }
        // A script must not be able to answer.
        if !std::io::stdin().is_terminal() {
            println!("Nobody can answer here, so this counts as No. Use a normal terminal.");
            return rx;
        }
        // Throw away keys pressed before the question was visible.
        unsafe {
            if let Ok(input) = GetStdHandle(STD_INPUT_HANDLE) {
                let _ = FlushConsoleInputBuffer(input);
            }
        }
        let line = ask_line(match question {
            Question::Approve(_) => "Allow once? Type yes and press Enter. Just Enter means No: ",
            Question::Resume => "Go on? Type yes and press Enter. Just Enter means No: ",
        });
        std::thread::spawn(move || {
            if let Ok(line) = line.recv() {
                let _ = tx.send(is_yes(&line));
            }
        });
        rx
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
