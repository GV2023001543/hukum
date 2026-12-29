//! Runs one built-in command: read, match, check safety, act, verify.
//! M3 turns this into the full agent loop.

use std::time::{Duration, Instant};

use crate::apps;
use crate::commands::{
    Command, Direction, KeyCombo, SettingsPage, Volume, WindowChange, search_url,
};
use crate::input;
use crate::router::{self, Match};
use crate::safety;
use crate::screen::{Clicked, Screen, Scrolled};
use crate::stop;
use crate::types::{
    Ability, Control, Error, Focus, Outcome, Result, Snapshot, WindowId, WindowInfo,
};
use crate::verify;
use crate::window;

/// Wait up to this long for the expected change.
const SETTLE_LIMIT: Duration = Duration::from_secs(3);
/// Keep looking this long for a control that is not there yet.
const LOOK_AGAIN_LIMIT: Duration = Duration::from_millis(700);
/// Starting an app is slower than clicking.
const OPEN_LIMIT: Duration = Duration::from_secs(10);

/// How long the last command took.
#[derive(Debug, Clone, Copy, Default)]
pub struct Timing {
    /// From the start until the action was sent.
    pub act: Duration,
    /// Checking the result afterwards.
    pub check: Duration,
}

pub struct Agent {
    screen: Screen,
    started: Instant,
    sent: Option<Instant>,
    pub timing: Timing,
}

impl Agent {
    pub fn new() -> Result<Self> {
        window::use_real_pixels();
        Ok(Self {
            screen: Screen::new()?,
            started: Instant::now(),
            sent: None,
            timing: Timing::default(),
        })
    }

    /// Run one command. `target` is the window to act in; `None` means the
    /// window in front. Call `stop::begin_task` first so that Esc works.
    pub fn run(&mut self, command: &Command, target: Option<WindowId>) -> Result<Outcome> {
        self.timed(|agent| agent.dispatch(command, target))
    }

    /// Click a control the user picked from a numbered list.
    pub fn click_listed(&mut self, snapshot: &Snapshot, control: &Control) -> Result<Outcome> {
        self.timed(|agent| {
            // The user was typing in Hukum's own window, so go back first.
            safety::check_click(&snapshot.window, control)?;
            window::activate(snapshot.window.id)?;
            agent.click_control(snapshot, control)
        })
    }

    pub fn list(&mut self, target: Option<WindowId>) -> Result<Snapshot> {
        self.timed(|agent| {
            let target = agent.target(target)?;
            agent.screen.read(target.id)
        })
    }

    fn timed<T>(&mut self, work: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.started = Instant::now();
        self.sent = None;
        let result = stop::check().and_then(|()| work(self));
        let end = Instant::now();
        let sent = self.sent.unwrap_or(end);
        self.timing = Timing {
            act: sent - self.started,
            check: end - sent,
        };
        // An Esc during the last wait still counts.
        result.and_then(|value| stop::check().map(|()| value))
    }

    fn mark_sent(&mut self) {
        self.sent = Some(Instant::now());
    }

    fn dispatch(&mut self, command: &Command, target: Option<WindowId>) -> Result<Outcome> {
        match command {
            Command::OpenApp(name) => self.open_app(name),
            Command::OpenFolder(folder) => {
                let name = apps::launch_folder(*folder)?;
                self.mark_sent();
                self.await_front(&format!("{name} folder"), |w| {
                    w.class_name == "CabinetWClass" && w.title.starts_with(&name)
                })
            }
            Command::OpenSettings(page) => self.open_settings(*page),
            Command::OpenUrl(url) => {
                apps::launch_url(url)?;
                self.mark_sent();
                Ok(Outcome::Unconfirmed(format!(
                    "I asked your browser to open {url}."
                )))
            }
            Command::Search(words) => self.search(words),
            Command::Volume(change) => self.volume(*change),
            Command::ClickNumber(_) => Err(Error::failed(
                "numbers only work right after a list. Use: show numbers, then type the number.",
            )),
            Command::Click(name) => {
                let target = self.target(target)?;
                self.click_name(&target, name)
            }
            Command::Type(text) => {
                let target = self.target(target)?;
                self.type_text(&target, text)
            }
            Command::Press(combo) => {
                let target = self.target(target)?;
                self.press(&target, combo)
            }
            Command::Scroll(direction) => {
                let target = self.target(target)?;
                self.scroll(&target, *direction)
            }
            Command::Window(change) => {
                let target = self.target(target)?;
                self.change_window(&target, *change)
            }
            Command::ShowNumbers => {
                let target = self.target(target)?;
                Ok(Outcome::Numbers(self.screen.read(target.id)?))
            }
        }
    }

    fn target(&self, target: Option<WindowId>) -> Result<WindowInfo> {
        let id = target.or_else(window::foreground).ok_or_else(|| {
            Error::failed("no window is in front. Click the window you want and try again.")
        })?;
        let info = window::describe(id)?;
        safety::check_window(&info)?;
        Ok(info)
    }

    /// The last check before acting: Esc, same window, and in front.
    fn confirm_target(&self, target: &WindowInfo) -> Result<()> {
        stop::check()?;
        if !window::exists(target.id) {
            return Err(Error::paused(
                "the target window closed. Open it and try again.",
            ));
        }
        if !window::in_front(target.id) {
            return Err(Error::paused(format!(
                "another window came to the front, so nothing more was sent to \"{}\". \
                 Go back to it and try again.",
                target.title
            )));
        }
        Ok(())
    }

    // ----- Clicking -----

    fn click_name(&mut self, target: &WindowInfo, name: &str) -> Result<Outcome> {
        let mut snapshot = self.screen.read(target.id)?;
        // The window may still be drawing. Looking again is harmless.
        let end = Instant::now() + LOOK_AGAIN_LIMIT;
        while router::match_control(name, &snapshot.controls) == Match::None && Instant::now() < end
        {
            stop::sleep(Duration::from_millis(100))?;
            snapshot = self.screen.read(target.id)?;
        }
        match router::match_control(name, &snapshot.controls) {
            // A partly read window may hide a second control with this name.
            Match::One(i) if !snapshot.complete => Ok(Outcome::Choices {
                message: format!(
                    "The window was too slow to read completely, so I cannot be sure about \
                     \"{name}\". Nothing was clicked."
                ),
                controls: vec![snapshot.controls[i].clone()],
            }),
            Match::One(i) => self.click_control(&snapshot, &snapshot.controls[i]),
            Match::Many(found) => Ok(Outcome::Choices {
                message: format!("\"{name}\" is not clear. Nothing was clicked."),
                controls: found
                    .into_iter()
                    .map(|i| snapshot.controls[i].clone())
                    .collect(),
            }),
            Match::None => Err(Error::failed(format!(
                "I cannot see \"{name}\" in \"{}\". Use \"show numbers\" to see what is there.",
                target.title
            ))),
        }
    }

    fn click_control(&mut self, before: &Snapshot, control: &Control) -> Result<Outcome> {
        let target = &before.window;
        safety::check_click(target, control)?;
        self.confirm_target(target)?;
        let name = &control.name;
        let already = control.state.contains("selected");
        let how = self.screen.click(control, target)?;
        if let Clicked::NeedsMouse(x, y) = how {
            self.confirm_target(target)?;
            if !window::is_at_point(target.id, x, y) {
                return Err(Error::failed(format!(
                    "another window covers \"{name}\". Move it away and try again."
                )));
            }
            input::click_at(x, y)?;
        }
        self.mark_sent();

        if how == Clicked::Focused {
            let id = target.id;
            let screen = &mut self.screen;
            let found = stop::wait_for(SETTLE_LIMIT, || {
                Ok(screen
                    .focus(id)?
                    .filter(|f| f.control.name == control.name)
                    .map(|_| ()))
            })?;
            return Ok(match found {
                Some(()) => Outcome::Done(format!("\"{name}\" is selected and ready for typing.")),
                None => unconfirmed_click(name),
            });
        }

        let changed = self.wait_for_change(before, |after| match how {
            // These have one exact expected result.
            Clicked::Sent(Ability::Toggle | Ability::Expand) => {
                verify::find_again(control, after).is_none_or(|c| c.state != control.state)
            }
            Clicked::Sent(Ability::Select) => {
                verify::find_again(control, after).is_none_or(|c| c.state.contains("selected"))
            }
            _ => verify::screen_changed(before, after),
        })?;
        Ok(if changed {
            let note = if already && how == Clicked::Sent(Ability::Select) {
                "was already selected"
            } else {
                "was clicked and the window responded"
            };
            Outcome::Done(format!("\"{name}\" {note}."))
        } else {
            unconfirmed_click(name)
        })
    }

    /// Take new snapshots until `test` passes. A closed window or a new
    /// dialog also counts as the change.
    fn wait_for_change(
        &mut self,
        before: &Snapshot,
        test: impl Fn(&Snapshot) -> bool,
    ) -> Result<bool> {
        let id = before.window.id;
        let front = window::foreground();
        let screen = &mut self.screen;
        let found = stop::wait_for(SETTLE_LIMIT, || {
            if !window::is_open(id) {
                return Ok(Some(()));
            }
            let now = window::foreground();
            if now != front && now.is_some_and(|w| w != id && window::belongs_to(w, id)) {
                return Ok(Some(()));
            }
            let after = screen.read(id)?;
            // A partly read window always looks different, so it proves nothing.
            Ok((after.complete == before.complete && test(&after)).then_some(()))
        })?;
        Ok(found.is_some())
    }

    // ----- Keyboard -----

    fn focused(&mut self, target: &WindowInfo) -> Result<Option<Focus>> {
        self.confirm_target(target)?;
        self.screen.focus(target.id)
    }

    fn type_text(&mut self, target: &WindowInfo, text: &str) -> Result<Outcome> {
        let focus = self.focused(target)?.ok_or_else(|| {
            Error::failed("no text box is selected. Click inside the text box and try again.")
        })?;
        safety::check_text_target(target, &focus)?;
        safety::check_text(text, focus.multiline)?;
        let before = self.screen.focused_text(target.id)?;
        self.confirm_target(target)?;

        if !self.screen.set_empty_text(target.id, text)? {
            let id = target.id;
            input::type_text(text, || {
                if window::in_front(id) {
                    Ok(())
                } else {
                    Err(Error::paused(
                        "another window came to the front while typing, so I stopped. \
                         Part of the text may be there.",
                    ))
                }
            })?;
        }
        self.mark_sent();

        let Some(before) = before else {
            return Ok(Outcome::Unconfirmed(
                "The text was sent, but this app does not let me read it back.".into(),
            ));
        };
        let id = target.id;
        let screen = &mut self.screen;
        let found = stop::wait_for(SETTLE_LIMIT, || {
            let after = screen.focused_text(id)?;
            Ok(after
                .filter(|after| verify::text_was_added(&before, after, text))
                .map(|_| ()))
        })?;
        Ok(match found {
            Some(()) => Outcome::Done("The text is there.".into()),
            None => Outcome::Unconfirmed(
                "The text was sent, but I cannot see it. Please check before typing it again."
                    .into(),
            ),
        })
    }

    fn press(&mut self, target: &WindowInfo, combo: &KeyCombo) -> Result<Outcome> {
        let focus = self.focused(target)?;
        safety::check_keys(target, focus.as_ref(), combo)?;
        let before = self.screen.read(target.id)?;
        let text = self.screen.focused_text(target.id)?;
        // Reading took time, so make sure the keyboard has not moved.
        let still = self.focused(target)?;
        if focus.as_ref().map(|f| (&f.control.name, &f.control.kind))
            != still.as_ref().map(|f| (&f.control.name, &f.control.kind))
        {
            return Err(Error::paused("the selected control changed. Try again."));
        }
        input::press(&combo.keys)?;
        self.mark_sent();

        let id = target.id;
        let label = &combo.label;
        let screen = &mut self.screen;
        let front = window::foreground();
        let changed = stop::wait_for(SETTLE_LIMIT, || {
            if window::foreground() != front || screen.focused_text(id)? != text {
                return Ok(Some(()));
            }
            Ok(verify::screen_changed(&before, &screen.read(id)?).then_some(()))
        })?;
        Ok(match changed {
            Some(()) => Outcome::Done(format!("{label} was pressed and the window responded.")),
            None => Outcome::Unconfirmed(format!(
                "{label} was pressed, but I saw no change. That can be normal, for example \
                 after copying."
            )),
        })
    }

    // ----- Scrolling and windows -----

    fn scroll(&mut self, target: &WindowInfo, direction: Direction) -> Result<Outcome> {
        let word = if direction == Direction::Up {
            "up"
        } else {
            "down"
        };
        let before = self.screen.read(target.id)?;
        self.confirm_target(target)?;
        match self.screen.scroll(&before, direction)? {
            Scrolled::Moved => {
                self.mark_sent();
                return Ok(Outcome::Done(format!("Scrolled {word}.")));
            }
            Scrolled::AtEnd => {
                let end = if direction == Direction::Up {
                    "top"
                } else {
                    "bottom"
                };
                return Ok(Outcome::Done(format!("Already at the {end}.")));
            }
            Scrolled::Sent => {}
            Scrolled::NeedsWheel => {
                let (x, y) = window::bounds(target.id).center();
                self.confirm_target(target)?;
                if !window::is_at_point(target.id, x, y) {
                    return Err(Error::failed(
                        "another window covers the middle of this one.",
                    ));
                }
                input::wheel_at(x, y, direction)?;
            }
        }
        self.mark_sent();
        Ok(
            if self.wait_for_change(&before, |after| verify::screen_changed(&before, after))? {
                Outcome::Done(format!("Scrolled {word}."))
            } else {
                Outcome::Unconfirmed(format!(
                    "I tried to scroll {word} but saw no change. It may already be at the end."
                ))
            },
        )
    }

    fn change_window(&mut self, target: &WindowInfo, change: WindowChange) -> Result<Outcome> {
        // The desktop and taskbar are windows too. Closing the desktop would
        // open the Windows shut-down box.
        if matches!(
            target.class_name.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
        ) {
            return Err(Error::refused(
                "that is the desktop or taskbar. Click the window you want first.",
            ));
        }
        let id = target.id;
        let dialogs = window::owned_by(id).len();
        window::request(id, change)?;
        self.mark_sent();
        let mut asked = false;
        let done = stop::wait_for(SETTLE_LIMIT, || {
            let done = match change {
                WindowChange::Minimize => window::is_minimized(id),
                WindowChange::Maximize => window::is_maximized(id),
                WindowChange::Close => !window::is_open(id),
            };
            asked = change == WindowChange::Close && window::owned_by(id).len() > dialogs;
            Ok((done || asked).then_some(()))
        })?;
        let word = match change {
            WindowChange::Minimize => "minimized",
            WindowChange::Maximize => "maximized",
            WindowChange::Close => "closed",
        };
        match (done, change) {
            (Some(()), _) if !asked => {
                Ok(Outcome::Done(format!("\"{}\" is {word}.", target.title)))
            }
            (_, WindowChange::Close) => Err(Error::paused(format!(
                "\"{}\" is still open. It may be asking about unsaved work. \
                 Please answer it yourself.",
                target.title
            ))),
            _ => Err(Error::failed(format!(
                "the window could not be {word}. Try it yourself."
            ))),
        }
    }

    // ----- Opening -----

    fn open_app(&mut self, name: &str) -> Result<Outcome> {
        let apps = apps::list()?;
        let app = apps::choose(name, &apps)?;
        if let Some(open) = window::list().into_iter().find(|&id| app.owns(id)) {
            window::activate(open)?;
            self.mark_sent();
            return Ok(Outcome::Done(format!(
                "{} was already open. It is in front now.",
                app.name
            )));
        }
        stop::check()?;
        apps::launch_app(app)?;
        self.mark_sent();
        let found = stop::wait_for(OPEN_LIMIT, || {
            Ok(window::list().into_iter().find(|&id| app.owns(id)))
        })?;
        let Some(id) = found else {
            return Ok(Outcome::Unconfirmed(format!(
                "I asked Windows to open {}, but I cannot see its window yet.",
                app.name
            )));
        };
        window::activate(id)?;
        Ok(Outcome::Done(format!("{} is open.", app.name)))
    }

    fn open_settings(&mut self, page: SettingsPage) -> Result<Outcome> {
        apps::launch_settings(page)?;
        self.mark_sent();
        let label = page.label();
        self.await_front(&format!("{label} settings"), |w| {
            w.class_name == "ApplicationFrameWindow"
                && window::app_id(w.id)
                    .is_some_and(|id| id.to_lowercase().contains("immersivecontrolpanel"))
        })
    }

    fn search(&mut self, words: &str) -> Result<Outcome> {
        apps::launch_url(&search_url(words))?;
        self.mark_sent();
        self.await_front(&format!("the search for \"{}\"", words.trim()), |w| {
            is_results_page(&w.title, words)
        })
    }

    /// Wait for the right window to be in front.
    fn await_front(&mut self, what: &str, test: impl Fn(&WindowInfo) -> bool) -> Result<Outcome> {
        let found = stop::wait_for(OPEN_LIMIT, || {
            let front = window::foreground().and_then(|id| window::describe(id).ok());
            if front.is_some_and(|w| test(&w)) {
                return Ok(Some(()));
            }
            // It may have opened behind another window.
            let behind = window::list()
                .into_iter()
                .find(|&id| window::describe(id).is_ok_and(|w| test(&w)));
            Ok(behind.and_then(|id| window::activate(id).ok()))
        })?;
        Ok(match found {
            Some(()) => Outcome::Done(format!("{what} is open.")),
            None => Outcome::Unconfirmed(format!(
                "I asked Windows to open {what}, but I cannot see it yet."
            )),
        })
    }

    fn volume(&mut self, change: Volume) -> Result<Outcome> {
        let before = input::read_volume();
        input::press_volume(change)?;
        self.mark_sent();
        let Some(before) = before else {
            return Ok(Outcome::Unconfirmed("The volume key was pressed.".into()));
        };
        let after = stop::wait_for(Duration::from_secs(1), || {
            Ok(input::read_volume().filter(|now| *now != before))
        })?;
        let percent = |level: f32| (level * 100.0).round();
        Ok(match after {
            Some(now) if now.muted => Outcome::Done("Sound is muted.".into()),
            Some(now) => Outcome::Done(format!("Volume is {}%.", percent(now.level))),
            None if change == Volume::Up && before.level >= 0.999 => {
                Outcome::Done("Volume is already at 100%.".into())
            }
            None if change == Volume::Down && before.level <= 0.001 => {
                Outcome::Done("Volume is already at 0%.".into())
            }
            None => Outcome::Unconfirmed(
                "The volume key was pressed, but the volume did not change.".into(),
            ),
        })
    }
}

/// Google titles its results "weather - Google Search". Checking for both
/// parts keeps a folder or note called "weather" from counting.
fn is_results_page(title: &str, words: &str) -> bool {
    let title = router::normalize(title);
    title
        .strip_prefix(&router::normalize(words))
        .is_some_and(|rest| rest.starts_with(" - google"))
}

fn unconfirmed_click(name: &str) -> Outcome {
    Outcome::Unconfirmed(format!(
        "\"{name}\" was clicked, but I saw no change. Please check."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_right_results_page_counts() {
        assert!(is_results_page(
            "weather - Google Search - Google Chrome",
            "Weather "
        ));
        assert!(!is_results_page("weather", "weather"));
        assert!(!is_results_page("weather - Notepad", "weather"));
        assert!(!is_results_page("weather today - Google Search", "weather"));
        assert!(!is_results_page("New Tab - Google Chrome", "weather"));
    }
}
