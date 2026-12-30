//! Questions in the approval window. It shows them and passes on answers.
//! The core decides when to ask and whether an answer still counts.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use hukum_core::prompt::{Prompt, Question, Status};
use hukum_core::types::plain;
use hukum_core::window;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Serialize)]
pub struct Shown {
    /// An answer must carry this number, so a late one cannot reach the
    /// next question.
    id: u64,
    kind: &'static str,
    app: String,
    window: String,
    action: String,
    why: String,
}

enum Reply {
    YesNo(Sender<bool>),
    Text(Sender<String>),
}

#[derive(Default)]
pub struct Waiting(Mutex<Option<(Shown, Reply)>>);

impl Waiting {
    fn open(&self) -> std::sync::MutexGuard<'_, Option<(Shown, Reply)>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn shown(&self) -> Option<Shown> {
        self.open().as_ref().map(|(shown, _)| shown.clone())
    }

    fn take(&self, id: u64) -> Option<Reply> {
        let mut waiting = self.open();
        if waiting.as_ref().is_some_and(|(shown, _)| shown.id == id) {
            return waiting.take().map(|(_, reply)| reply);
        }
        None
    }

    pub fn answer(&self, id: u64, yes: bool) {
        // Dropping a text question means "no answer".
        if let Some(Reply::YesNo(tx)) = self.take(id) {
            let _ = tx.send(yes);
        }
    }

    pub fn answer_text(&self, id: u64, text: String) {
        if let Some(Reply::Text(tx)) = self.take(id) {
            let _ = tx.send(text);
        }
    }

    /// The window was closed: that is a No.
    pub fn dismiss(&self) {
        self.open().take();
    }
}

pub struct AppPrompt {
    pub app: AppHandle,
    pub waiting: Arc<Waiting>,
}

impl AppPrompt {
    fn show(&self, shown: Shown, reply: Reply) {
        *self.waiting.open() = Some((shown, reply));
        if let Some(ask) = self.app.get_webview_window("ask") {
            let _ = ask.emit_to("ask", "question", ());
            let _ = ask.center();
            let _ = ask.show();
            if let Ok(handle) = ask.hwnd() {
                let _ = window::activate(handle.0 as isize);
            }
            let _ = ask.set_focus();
        }
    }
}

fn next_id() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, SeqCst) + 1
}

impl Prompt for AppPrompt {
    fn ask(&mut self, question: &Question) -> Receiver<bool> {
        let (tx, rx) = mpsc::channel();
        let empty = String::new;
        let shown = match question {
            Question::Approve(request) => Shown {
                id: next_id(),
                kind: "approve",
                app: plain(&request.app),
                window: plain(&request.window),
                action: plain(&request.action),
                why: request.reason.into(),
            },
            Question::Resume(why) => Shown {
                id: next_id(),
                kind: "resume",
                app: empty(),
                window: empty(),
                action: empty(),
                why: plain(why),
            },
        };
        self.show(shown, Reply::YesNo(tx));
        rx
    }

    fn ask_text(&mut self, question: &str) -> Receiver<String> {
        let (tx, rx) = mpsc::channel();
        let shown = Shown {
            id: next_id(),
            kind: "text",
            app: String::new(),
            window: String::new(),
            action: String::new(),
            why: plain(question),
        };
        self.show(shown, Reply::Text(tx));
        rx
    }

    fn tell(&mut self, status: &Status) {
        let (kind, text) = match status {
            Status::Sending => ("sending", String::new()),
            Status::Waiting(time) => (
                "waiting",
                format!(
                    "The AI service is busy. Trying again in {} s",
                    time.as_secs().max(1)
                ),
            ),
            Status::Step(what) => ("step", plain(what)),
        };
        let _ = self.app.emit_to(
            "bar",
            "status",
            serde_json::json!({"kind": kind, "text": text}),
        );
    }

    fn close(&mut self, _expired: bool) {
        self.waiting.dismiss();
        if let Some(ask) = self.app.get_webview_window("ask") {
            let _ = ask.hide();
            // Clear it, so the next question never shows old text.
            let _ = ask.emit_to("ask", "question", ());
        }
    }
}
