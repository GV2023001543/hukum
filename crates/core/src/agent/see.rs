//! Everything that needs a picture: clicking what UI Automation does not
//! know, noticing what changed there, and questions about the screen.

use std::sync::atomic::Ordering::SeqCst;

use super::assist::order;
use super::goal::{Brains, NO_CLOUD};
use super::{Agent, expired};
use crate::brain::Sight;
use crate::capture::{self, Shot, Watch};
use crate::history::Level;
use crate::input;
use crate::intent::Scope;
use crate::ocr::{self, Line};
use crate::prompt::Status;
use crate::router::{self, Match};
use crate::safety::{self, Drawn};
use crate::types::{
    Bounds, Control, Error, Outcome, Result, Snapshot, WindowId, WindowInfo, plain,
};
use crate::verify;
use crate::window;

/// Half the size of the place around a click that must look the same.
const AROUND: i32 = 24;

/// Where to click in a picture.
#[derive(Debug, Clone, Copy)]
pub(super) enum Spot<'a> {
    /// These words.
    On(&'a Line),
    /// A place that a model found.
    At(i32, i32),
}

impl Spot<'_> {
    fn center(&self) -> (i32, i32) {
        match self {
            Self::On(line) => line.place.center(),
            Self::At(x, y) => (*x, *y),
        }
    }

    fn area(&self) -> Bounds {
        match self {
            Self::On(line) => line.place.larger(4),
            Self::At(x, y) => Bounds {
                left: *x,
                top: *y,
                right: *x + 1,
                bottom: *y + 1,
            }
            .larger(AROUND),
        }
    }
}

pub(super) fn changed() -> Error {
    Error::failed("the screen changed, so nothing was done. Look again.")
}

impl Agent {
    /// A picture of the window, if the user allows that. They can see it
    /// happen. `None`: the controls have to be enough.
    /// With its menus, it is only for the AI on this PC.
    pub(super) fn take_picture(&mut self, id: WindowId, menus: bool) -> Result<Option<Shot>> {
        if !self.may_look.load(SeqCst) {
            return Ok(None);
        }
        self.prompt
            .tell(&Status::Looking(window::visible_bounds(id)));
        let shot = if menus {
            capture::with_menus(id)
        } else {
            capture::window(id)
        };
        match shot {
            Ok(shot) => {
                self.watches = true;
                Ok(Some(shot))
            }
            Err(error @ (Error::Stopped | Error::TakenOver)) => Err(error),
            Err(_) => Ok(None),
        }
    }

    /// If this window shows more than UI Automation knows, pictures also
    /// tell whether an action did something.
    pub(super) fn watch(&self, target: &WindowInfo) -> Option<Watch> {
        self.watches
            .then(|| Watch::start(window::visible_bounds(target.id), None))
            .flatten()
    }

    /// The user named something that UI Automation does not know. It may
    /// still be there to read.
    pub(super) fn click_drawn(
        &mut self,
        target: &WindowInfo,
        name: &str,
    ) -> Result<Option<Outcome>> {
        let Some(shot) = self.take_picture(target.id, false)? else {
            return Ok(None);
        };
        let lines = ocr::read(&shot);
        // A sentence that begins with the name is not its button.
        let most = name.split_whitespace().count() + 2;
        let is_label = |line: &&Line| line.text.split_whitespace().count() <= most;
        let labels: Vec<&Line> = lines.iter().filter(is_label).collect();
        let names: Vec<&str> = labels.iter().map(|line| line.text.as_str()).collect();
        let found = match router::match_name(name, &names) {
            Match::None => return Ok(None),
            Match::One(at) => {
                return self
                    .click_point(target, &shot, &lines, Spot::On(labels[at]))
                    .map(Some);
            }
            Match::Many(found) => found,
        };
        let same = |at: &usize| router::normalize(names[*at]) == router::normalize(names[found[0]]);
        Err(Error::Failed(if found.iter().all(same) {
            format!(
                "I see \"{name}\" in {} places. Say which one, such as: click {name} at the top \
                 right.",
                found.len()
            )
        } else {
            let names: Vec<String> = found
                .iter()
                .map(|&at| format!("\"{}\"", names[at]))
                .collect();
            format!(
                "\"{name}\" is not clear. Say the whole name: {}.",
                names.join(" or ")
            )
        }))
    }

    /// Click a place in the picture. Whatever UI Automation and the words in
    /// the picture say about that place decides the risk. If they say nothing,
    /// the user is asked.
    pub(super) fn click_point(
        &mut self,
        target: &WindowInfo,
        shot: &Shot,
        lines: &[Line],
        spot: Spot,
    ) -> Result<Outcome> {
        let (x, y) = spot.center();
        let same_window = |id| window::visible_bounds(id).is_near(&shot.window, 0);
        let mut before = self.screen.read(target.id)?;
        if !same_window(target.id) {
            return Err(changed());
        }
        let top = self.screen.on_top(target.id, x, y)?;
        let under = with_top(at_place(&before, x, y), top.as_ref());
        let near: Vec<&str> = ocr::near(lines, x, y)
            .iter()
            .map(|line| line.text.as_str())
            .collect();
        let on = match spot {
            Spot::On(line) => Some(line.text.as_str()),
            Spot::At(..) => None,
        };
        let named = under.iter().rev().map(|c| c.name.trim());
        let name = on
            .or_else(|| named.into_iter().find(|name| !name.is_empty()))
            .or(near.first().copied())
            .unwrap_or_default()
            .to_string();
        let mut verdict = safety::check_place(target, &under, Drawn { on, near: &near })?;
        verdict = safety::with_question(verdict, &name, &question_at(&before, lines, x, y));
        if on.is_some() && self.said_to_click(&name) {
            verdict = verdict.named_by_user();
        }
        if under.iter().any(|c| self.is_unasked(&before, c)) {
            verdict = verdict.unasked();
        }
        if on.is_none() {
            // Words cannot say where it is.
            self.prompt.tell(&Status::Pointing(spot.area()));
        }
        let action = match (on, name.is_empty()) {
            (_, true) => "click the place that is marked on the screen".into(),
            (Some(_), _) => format!("click \"{name}\""),
            (None, _) => format!("click the marked place at \"{name}\""),
        };
        let ordered = self.was_ordered(&name);
        let (cleared, asked) = self.permission(target, verdict, action, ordered)?;
        let stale = if asked { expired } else { changed };
        if asked {
            let names = |list: &[&Control]| -> Vec<(String, Bounds)> {
                list.iter().map(|c| (c.name.clone(), c.bounds)).collect()
            };
            let fresh = self.screen.read(target.id)?;
            let fresh_top = self.screen.on_top(target.id, x, y)?;
            let fresh_under = with_top(at_place(&fresh, x, y), fresh_top.as_ref());
            if names(&fresh_under) != names(&under) {
                return Err(stale());
            }
            before = fresh;
        }
        self.confirm_target(target)?;
        // A model needs time to answer, and so does the user. The place has
        // to look the same as in the picture.
        let area = spot.area();
        let watch = Watch::start(shot.region, Some(shot))
            .filter(|watch| same_window(target.id) && watch.is_same_at(&area, shot))
            .ok_or_else(stale)?;
        let Some(_way) = window::way_to(target.id, x, y) else {
            return Err(stale());
        };
        self.confirm_target(target)?;
        self.begin_action(cleared)?;
        input::click_at(x, y)?;
        self.mark_sent()?;
        let responded = self.wait_for_change(&before, Some((&watch, area)), |after| {
            verify::screen_changed(&before, after)
        })?;
        let what = if name.is_empty() {
            "It".to_string()
        } else {
            format!("\"{name}\"")
        };
        Ok(if responded {
            Outcome::Done(format!("{what} was clicked and the window responded."))
        } else {
            Outcome::Unconfirmed(format!("{what} was clicked, but I saw no change."))
        })
    }

    // ----- Questions about the screen -----

    /// Look and answer. A picture of the whole screen never leaves this
    /// computer.
    pub(super) fn see(
        &mut self,
        text: &str,
        scope: Scope,
        target: Option<WindowId>,
        brains: Brains,
    ) -> Result<Outcome> {
        self.reply(text, |agent| {
            if !agent.may_look.load(SeqCst) {
                return Err(Error::failed(
                    "looking at the screen is turned off. You can turn it on in Settings.",
                ));
            }
            let mut local = brains.local.filter(|brain| brain.ready().is_ok());
            let mut cloud = brains.cloud.filter(|brain| brain.ready().is_ok());
            if local.is_none() && cloud.is_none() {
                return Err(Error::failed(NO_CLOUD));
            }
            let (mut sight, front) = agent.sight(text, scope, target)?;
            let may_go = front
                .as_ref()
                .is_some_and(|w| safety::check_window(w).is_ok());
            let mut problem = Error::failed(
                "a picture of the whole screen never leaves this PC, and the local AI is not \
                 ready. Ask about this window instead.",
            );
            for level in order(brains.cloud_first) {
                let brain = match level {
                    Level::Cloud => cloud.as_deref_mut().filter(|_| may_go),
                    _ => local.as_deref_mut(),
                };
                let Some(brain) = brain else { continue };
                sight.question = text.to_string();
                if level == Level::Cloud {
                    // It only gets what can be seen, not the whole page.
                    if let Some(shot) = sight.shot.as_ref().filter(|_| sight.text.is_empty()) {
                        sight.text = words(shot);
                    }
                    // And it answers in the language of the user.
                    if let Some(said) = agent.said.as_ref().or(agent.now.own.as_ref()) {
                        sight.question = said.clone();
                    }
                }
                agent.summary.level = level;
                match agent.consult(brain, &mut |brain, tell| brain.see(&sight, tell)) {
                    Err(Error::Failed(why)) => problem = Error::Failed(why),
                    result => return result,
                }
            }
            Err(problem)
        })
    }

    /// What can be seen, and the window it is, unless it is the whole screen.
    pub(super) fn sight(
        &mut self,
        question: &str,
        scope: Scope,
        target: Option<WindowId>,
    ) -> Result<(Sight, Option<WindowInfo>)> {
        let front = target
            .filter(|&id| window::is_open(id) && !window::is_minimized(id) && !window::is_ours(id))
            .and_then(|id| window::describe(id).ok());
        let one = front
            .clone()
            .filter(|w| scope == Scope::Window && !safety::is_launcher(w));
        let shot = match &one {
            Some(window) => {
                let place = window::visible_bounds(window.id);
                self.prompt.tell(&Status::Looking(place));
                capture::window(window.id)?
            }
            None => {
                let monitor = window::monitor(front.as_ref().map_or(0, |w| w.id));
                let place = window::screen_bounds(monitor).unwrap_or_default();
                self.prompt.tell(&Status::Looking(place));
                capture::screen(monitor)?
            }
        };
        let page = match &one {
            // Also what is further down the page.
            Some(window) => self.screen.page_text(window.id)?,
            None => None,
        };
        let text = match &page {
            Some(_) => String::new(),
            None => words(&shot),
        };
        let hidden = match &one {
            Some(window) => self.screen.page_notes(window.id)?,
            None => String::new(),
        };
        let name = |w: &WindowInfo| match w.title.trim() {
            "" => w.exe.clone(),
            title => plain(title),
        };
        let windows = match &one {
            Some(window) => vec![name(window)],
            None => window::list()
                .into_iter()
                .filter(|&id| !window::is_minimized(id) && !window::is_ours(id))
                .filter_map(|id| window::describe(id).ok())
                .map(|w| name(&w))
                .collect(),
        };
        let sight = Sight {
            question: question.to_string(),
            windows,
            text,
            page,
            hidden,
            shot: Some(shot),
        };
        Ok((sight, one))
    }
}

/// Everything that can be read in this picture.
fn words(shot: &Shot) -> String {
    let lines: Vec<String> = ocr::read(shot).into_iter().map(|l| l.text).collect();
    lines.join("\n")
}

/// A menu can cover the controls of its window, and Windows knows what is on
/// top. Something to click comes last, because that is what gets the click.
fn with_top<'a>(mut under: Vec<&'a Control>, top: Option<&'a Control>) -> Vec<&'a Control> {
    let Some(top) = top.filter(|top| !top.name.trim().is_empty()) else {
        return under;
    };
    let same = |c: &&Control| c.name == top.name && c.kind == top.kind && c.bounds == top.bounds;
    if !under.iter().any(same) {
        under.push(top);
        if !top.is_clickable() {
            under.sort_by_key(|c| std::cmp::Reverse(c.bounds.area()));
        }
    }
    under
}

/// Visible controls at this pixel, outermost first.
fn at_place(snapshot: &Snapshot, x: i32, y: i32) -> Vec<&Control> {
    let mut found: Vec<&Control> = snapshot
        .controls
        .iter()
        .filter(|c| c.visible && c.bounds.contains(x, y))
        .collect();
    found.sort_by_key(|c| std::cmp::Reverse(c.bounds.area()));
    found
}

/// What a button here may be the answer to: the sentences above it or beside
/// it. A dialog has only one question.
pub(super) fn question_at<'a>(
    snapshot: &'a Snapshot,
    lines: &'a [Line],
    x: i32,
    y: i32,
) -> Vec<&'a str> {
    let dialog = snapshot.window.class_name == "#32770";
    let near = |b: &Bounds| {
        (b.left - 400..b.right + 400).contains(&x) && (b.top - 40..b.bottom + 300).contains(&y)
    };
    let is_sentence = |text: &&str| text.split_whitespace().count() >= 3;
    let mut texts: Vec<&str> = snapshot
        .controls
        .iter()
        .filter(|c| c.visible && !c.is_clickable() && (dialog || near(&c.bounds)))
        .map(|c| c.name.as_str())
        .filter(|text| dialog || is_sentence(text))
        .collect();
    let drawn = lines.iter().filter(|line| near(&line.place));
    texts.extend(drawn.map(|line| line.text.as_str()).filter(is_sentence));
    if dialog {
        texts.push(&snapshot.window.title);
    }
    texts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::testing::{control, window};
    use std::time::Duration;

    fn place(left: i32, top: i32, right: i32, bottom: i32) -> Bounds {
        Bounds {
            left,
            top,
            right,
            bottom,
        }
    }

    fn snapshot(class: &str, title: &str, texts: &[(&str, Bounds)]) -> Snapshot {
        let controls = texts.iter().enumerate().map(|(at, (name, bounds))| {
            let mut control = control(at, "Text", name);
            control.bounds = *bounds;
            control
        });
        Snapshot {
            id: 1,
            window: window("app.exe", class, title),
            controls: controls.collect(),
            complete: true,
            took: Duration::ZERO,
        }
    }

    #[test]
    fn a_button_answers_the_question_above_it() {
        let above = place(300, 300, 600, 320);
        let page = snapshot(
            "Chrome_WidgetWin_1",
            "Files",
            &[
                ("Delete these 3 files?", above),
                ("Delete", above),
                ("How to delete a file again", place(300, 900, 600, 920)),
            ],
        );
        assert_eq!(
            question_at(&page, &[], 550, 400),
            ["Delete these 3 files?"],
            "names of other buttons and texts far away do not count"
        );
        let drawn = [Line {
            text: "Send this message now?".into(),
            place: above,
        }];
        let empty = snapshot("Canvas", "", &[]);
        assert_eq!(
            question_at(&empty, &drawn, 550, 400),
            ["Send this message now?"]
        );
        assert!(question_at(&empty, &drawn, 550, 700).is_empty());
        // The title of a dialog often says it best.
        let dialog = snapshot("#32770", "Delete File", &[]);
        assert_eq!(question_at(&dialog, &[], 0, 0), ["Delete File"]);
    }

    #[test]
    fn controls_at_a_place_come_from_the_outside_in() {
        let page = snapshot(
            "Canvas",
            "",
            &[
                ("inner", place(10, 10, 20, 20)),
                ("outer", place(0, 0, 100, 100)),
                ("other", place(50, 50, 60, 60)),
            ],
        );
        let found = at_place(&page, 15, 15);
        let names: Vec<&str> = found.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["outer", "inner"]);
    }

    #[test]
    fn what_is_on_top_gets_the_click() {
        let page = snapshot("Canvas", "", &[("Background", place(0, 0, 100, 100))]);
        let mut popup = control(usize::MAX, "MenuItem", "Delete");
        popup.bounds = place(10, 10, 40, 30);
        let merged = with_top(at_place(&page, 20, 20), Some(&popup));
        assert_eq!(
            merged.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["Background", "Delete"]
        );
        // A page is on top too, but the button in it gets the click.
        let mut text = control(usize::MAX, "Text", "Page");
        text.bounds = place(0, 0, 200, 200);
        let merged = with_top(at_place(&page, 20, 20), Some(&text));
        assert_eq!(merged.last().unwrap().name, "Background");
        // What is known already is not added again.
        let same = with_top(at_place(&page, 20, 20), Some(&page.controls[0]));
        assert_eq!(same.len(), 1);
    }
}
