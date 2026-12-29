//! Questions for the user. The interface (terminal now, window in M5) only
//! shows them and passes on the answer. The core decides when to ask, when
//! a question expires and whether an answer still counts.

use std::sync::mpsc::Receiver;
use std::time::Duration;

use crate::types::WindowId;

/// An approval question expires after this long.
pub const APPROVAL_LIMIT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Question {
    /// Allow this one action?
    Approve(Request),
    /// The user took over. Go on?
    Resume,
}

/// Everything the user needs to decide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub app: String,
    pub window: String,
    /// For example `click "Send"`.
    pub action: String,
    pub reason: &'static str,
}

pub trait Prompt: Send {
    /// Show the question and return at once. Send `true` only if the user
    /// clearly said yes. Dropping the sender means no.
    fn ask(&mut self, question: &Question) -> Receiver<bool>;

    /// The question is over: answered, expired or stopped.
    fn close(&mut self, _expired: bool) {}

    /// Hukum's own window. Using it is not a takeover.
    fn window(&self) -> Option<WindowId> {
        None
    }
}

/// Says no to everything. Used when nobody can be asked.
pub struct NobodyToAsk;

impl Prompt for NobodyToAsk {
    fn ask(&mut self, _: &Question) -> Receiver<bool> {
        std::sync::mpsc::channel().1
    }
}
