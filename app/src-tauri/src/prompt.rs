//! Questions in the approval window. It shows them and passes on answers.
//! The core decides when to ask and whether an answer still counts.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use hukum_core::prompt::{Prompt, Question, Status};
use hukum_core::types::plain;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::frame::{self, Mark};
use crate::stage;

#[derive(Clone, Serialize)]
pub struct Shown {
    /// An answer must carry this number, so a late one cannot reach the
    /// next question.
    pub id: u64,
    pub kind: &'static str,
    app: String,
    window: String,
    action: String,
    pub why: String,
    /// "Always allow everything" would also cover this.
    may_always: bool,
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
        crate::asked(&self.app, &shown);
        *self.waiting.open() = Some((shown, reply));
        if let Some(ask) = self.app.get_webview_window("ask") {
            let _ = ask.emit_to("ask", "question", ());
            stage::appear(&self.app);
            stage::place_question(&self.app);
            stage::bring_front(&ask);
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
                may_always: !request.always_asked,
            },
            Question::Resume(why) => Shown {
                id: next_id(),
                kind: "resume",
                app: empty(),
                window: empty(),
                action: empty(),
                why: plain(why),
                may_always: false,
            },
            Question::Switch { why, next } => Shown {
                id: next_id(),
                kind: "switch",
                app: plain(&next.name),
                window: empty(),
                action: format!(
                    "Send this to {} instead? It uses {} {}.",
                    plain(&next.name),
                    plain(&next.model),
                    if next.cloud {
                        "in the cloud"
                    } else {
                        "on this PC"
                    }
                ),
                why: plain(why),
                may_always: false,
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
            may_always: false,
        };
        self.show(shown, Reply::Text(tx));
        rx
    }

    fn tell(&mut self, status: &Status) {
        let (kind, text) = match status {
            Status::Asking(who) => (
                if who.cloud { "sending" } else { "asking" },
                format!("Asking {}...", plain(&who.name)),
            ),
            Status::Waiting(time) => (
                "waiting",
                format!(
                    "The AI service is busy. Trying again in {} s",
                    time.as_secs().max(1)
                ),
            ),
            Status::Step(what) => ("step", plain(what)),
            Status::Meant(english) => ("step", format!("\u{201c}{}\u{201d}", plain(english))),
            Status::Looking(place) => return frame::look_at(&self.app, *place),
            Status::Pointing(place) => return frame::show(&self.app, Mark::Point, *place),
            Status::Showing { window, place } => {
                return frame::point_out(&self.app, *window, *place);
            }
        };
        stage::tell(
            &self.app,
            "status",
            serde_json::json!({"kind": kind, "text": text}),
        );
    }

    fn close(&mut self, _expired: bool) {
        self.waiting.dismiss();
        stage::show(&self.app, "ask", false);
        // Clear it, so the next question never shows old text.
        let _ = self.app.emit_to("ask", "question", ());
    }
}
