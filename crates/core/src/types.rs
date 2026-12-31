//! Plain data shared by every module. Nothing here holds a UI Automation
//! object, so all of it can move freely between threads.

use std::fmt;
use std::time::Duration;

/// A window handle stored as a plain number.
pub type WindowId = isize;

pub type Result<T> = std::result::Result<T, Error>;

/// Text from apps, web pages or the AI, made safe to show in a terminal or a
/// question: no line breaks, colour codes or right-to-left tricks.
pub fn plain(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

/// Every message is shown to the user, so each one says what to do next.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// The user pressed Esc.
    #[error("Stopped. You pressed Esc.")]
    Stopped,
    /// The user clicked or typed outside Hukum.
    #[error("Paused: you used the mouse or keyboard, so I stopped. Run the command again.")]
    TakenOver,
    /// A safety rule said no.
    #[error("Refused: {0}")]
    Refused(String),
    /// Hukum needs the user before it can go on.
    #[error("Paused: {0}")]
    Paused(String),
    /// It was tried, or could not be tried, and did not work.
    #[error("Failed: {0}")]
    Failed(String),
}

impl Error {
    pub fn refused(message: impl Into<String>) -> Self {
        Self::Refused(message.into())
    }
    pub fn paused(message: impl Into<String>) -> Self {
        Self::Paused(message.into())
    }
    pub fn failed(message: impl Into<String>) -> Self {
        Self::Failed(message.into())
    }
}

/// Where a task is (PRD section 13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Idle,
    Planning,
    WaitingApproval,
    Acting,
    Verifying,
    Paused,
    Done,
    Failed,
    Stopped,
}

impl TaskState {
    pub const ALL: [Self; 9] = [
        Self::Idle,
        Self::Planning,
        Self::WaitingApproval,
        Self::Acting,
        Self::Verifying,
        Self::Paused,
        Self::Done,
        Self::Failed,
        Self::Stopped,
    ];

    /// Every allowed change. Note what is missing: nothing goes from Paused
    /// straight to Acting, because resuming needs a new look at the screen.
    pub fn can_become(self, next: Self) -> bool {
        use TaskState::*;
        match self {
            Idle => next == Planning,
            Planning => matches!(
                next,
                WaitingApproval | Acting | Paused | Done | Failed | Stopped
            ),
            WaitingApproval => matches!(next, Planning | Paused | Failed | Stopped),
            Acting => matches!(next, Verifying | Paused | Failed | Stopped),
            Verifying => matches!(next, Planning | Paused | Done | Failed | Stopped),
            Paused => matches!(next, Planning | Failed | Stopped | Idle),
            Done | Failed | Stopped => next == Idle,
        }
    }
}

/// How a command ended when nothing went wrong.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The expected change was seen.
    Done(String),
    /// The action was sent, but the change could not be confirmed.
    Unconfirmed(String),
    /// The name was not clear, so nothing was clicked.
    Choices {
        message: String,
        controls: Vec<Control>,
        /// The screen they belong to, so the user can pick one.
        snapshot: Box<Snapshot>,
    },
    /// Numbered controls for "show numbers".
    Numbers(Snapshot),
    /// An answer in words. Nothing was done on the screen.
    Answer(String),
}

/// Screen rectangle in physical pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Bounds {
    pub fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }
    pub fn center(&self) -> (i32, i32) {
        (
            self.left + (self.right - self.left) / 2,
            self.top + (self.bottom - self.top) / 2,
        )
    }
    pub fn area(&self) -> i64 {
        if self.is_empty() {
            return 0;
        }
        i64::from(self.right - self.left) * i64::from(self.bottom - self.top)
    }
    pub fn contains(&self, x: i32, y: i32) -> bool {
        (self.left..self.right).contains(&x) && (self.top..self.bottom).contains(&y)
    }
    pub fn overlaps(&self, other: &Bounds) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }
    /// With this much more on every side.
    pub fn larger(&self, by: i32) -> Self {
        Self {
            left: self.left - by,
            top: self.top - by,
            right: self.right + by,
            bottom: self.bottom + by,
        }
    }
    /// The smallest rectangle with both in it.
    pub fn with(&self, other: &Bounds) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
    /// True if both rectangles are in nearly the same place.
    pub fn is_near(&self, other: &Bounds, tolerance: i32) -> bool {
        (self.left - other.left).abs() <= tolerance
            && (self.top - other.top).abs() <= tolerance
            && (self.right - other.right).abs() <= tolerance
            && (self.bottom - other.bottom).abs() <= tolerance
    }
}

/// Belongs to exactly one snapshot, for example `s12-c3`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ControlId {
    pub snapshot: u64,
    pub index: usize,
}

impl fmt::Display for ControlId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "s{}-c{}", self.snapshot, self.index)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ability {
    Invoke,
    SetValue,
    Toggle,
    Select,
    Expand,
    Scroll,
}

impl fmt::Display for Ability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Invoke => "click",
            Self::SetValue => "set value",
            Self::Toggle => "toggle",
            Self::Select => "select",
            Self::Expand => "expand",
            Self::Scroll => "scroll",
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Control {
    pub id: ControlId,
    /// Index of the nearest control above this one in the same snapshot.
    pub parent: Option<usize>,
    pub name: String,
    /// UI Automation type, for example `Button`.
    pub kind: String,
    pub enabled: bool,
    pub visible: bool,
    pub bounds: Bounds,
    pub abilities: Vec<Ability>,
    pub is_password: bool,
    pub focused: bool,
    pub automation_id: String,
    pub class_name: String,
    pub framework: String,
    /// Toggle, selection and expand state. Used only to notice changes.
    pub state: String,
}

impl Control {
    pub fn can(&self, ability: Ability) -> bool {
        self.abilities.contains(&ability)
    }

    /// Something a person would click, as opposed to plain text or layout.
    pub fn is_clickable(&self) -> bool {
        // File Explorer shows each cell of a file row as a read-only text box.
        if self.class_name == "UIProperty" {
            return false;
        }
        // A document you can write in, such as Notepad's. Web pages are
        // documents too, but clicking a whole page means nothing.
        if self.kind == "Document" {
            return self.framework != "Chrome";
        }
        self.can(Ability::Invoke)
            || self.can(Ability::Toggle)
            || self.can(Ability::Select)
            || self.can(Ability::Expand)
            || matches!(
                self.kind.as_str(),
                "Button"
                    | "SplitButton"
                    | "Hyperlink"
                    | "MenuItem"
                    | "TabItem"
                    | "CheckBox"
                    | "RadioButton"
                    | "ComboBox"
                    | "Edit"
                    | "ListItem"
                    | "TreeItem"
                    | "DataItem"
            )
    }

    /// Worth showing in a list.
    pub fn is_useful(&self) -> bool {
        self.visible && !self.name.trim().is_empty() && self.is_clickable()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: WindowId,
    pub pid: u32,
    pub title: String,
    pub class_name: String,
    /// Lower-case file name, for example `notepad.exe`.
    pub exe: String,
    /// True if it runs as administrator or that cannot be ruled out.
    pub elevated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub id: u64,
    pub window: WindowInfo,
    pub controls: Vec<Control>,
    /// False if reading stopped early because of the time limit.
    pub complete: bool,
    pub took: Duration,
}

impl Snapshot {
    /// Useful controls, in reading order. "show numbers" uses this order.
    pub fn useful(&self) -> Vec<&Control> {
        self.controls.iter().filter(|c| c.is_useful()).collect()
    }
}

/// The control that has the keyboard, plus what is around it.
#[derive(Debug, Clone, PartialEq)]
pub struct Focus {
    pub control: Control,
    /// Windows' own number for it. Empty if the app gives none.
    pub element: Vec<i32>,
    /// Name, class and automation ID of each control above it.
    pub ancestors: Vec<String>,
    pub read_only: bool,
    /// The app accepts line breaks here as text.
    pub multiline: bool,
}

impl Focus {
    pub fn is_text(&self) -> bool {
        !self.read_only && matches!(self.control.kind.as_str(), "Edit" | "Document" | "ComboBox")
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub fn control(index: usize, kind: &str, name: &str) -> Control {
        let abilities = match kind {
            "Button" | "MenuItem" | "Hyperlink" => vec![Ability::Invoke],
            "CheckBox" => vec![Ability::Toggle],
            "ListItem" | "TabItem" => vec![Ability::Select],
            "Edit" => vec![Ability::SetValue],
            _ => vec![],
        };
        let top = index as i32 * 30;
        Control {
            id: ControlId { snapshot: 1, index },
            parent: None,
            name: name.into(),
            kind: kind.into(),
            enabled: true,
            visible: true,
            bounds: Bounds {
                left: 0,
                top,
                right: 100,
                bottom: top + 20,
            },
            abilities,
            is_password: false,
            focused: false,
            automation_id: String::new(),
            class_name: String::new(),
            framework: "XAML".into(),
            state: String::new(),
        }
    }

    pub fn window(exe: &str, class: &str, title: &str) -> WindowInfo {
        WindowInfo {
            id: 1,
            pid: 1,
            title: title.into(),
            class_name: class.into(),
            exe: exe.into(),
            elevated: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_these_state_changes_are_allowed() {
        use TaskState::*;
        let allowed = [
            (Idle, Planning),
            (Planning, WaitingApproval),
            (Planning, Acting),
            (Planning, Paused),
            (Planning, Done),
            (Planning, Failed),
            (Planning, Stopped),
            (WaitingApproval, Planning),
            (WaitingApproval, Paused),
            (WaitingApproval, Failed),
            (WaitingApproval, Stopped),
            (Acting, Verifying),
            (Acting, Paused),
            (Acting, Failed),
            (Acting, Stopped),
            (Verifying, Planning),
            (Verifying, Paused),
            (Verifying, Done),
            (Verifying, Failed),
            (Verifying, Stopped),
            (Paused, Planning),
            (Paused, Failed),
            (Paused, Stopped),
            (Paused, Idle),
            (Done, Idle),
            (Failed, Idle),
            (Stopped, Idle),
        ];
        for from in TaskState::ALL {
            for to in TaskState::ALL {
                let want = allowed.contains(&(from, to));
                assert_eq!(from.can_become(to), want, "{from:?} -> {to:?}");
            }
        }
    }

    #[test]
    fn control_id_names_its_snapshot() {
        assert_eq!(
            ControlId {
                snapshot: 12,
                index: 3
            }
            .to_string(),
            "s12-c3"
        );
    }

    #[test]
    fn center_works_on_a_monitor_left_of_the_main_one() {
        let b = Bounds {
            left: -200,
            top: 10,
            right: -100,
            bottom: 30,
        };
        assert_eq!(b.center(), (-150, 20));
        assert!(!b.is_empty());
    }
}
