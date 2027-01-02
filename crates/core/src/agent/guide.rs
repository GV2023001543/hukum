//! "Where is the Save button?": mark the place in the open window and say
//! where it is. Nothing is clicked here, so there is nothing to approve.

use std::sync::atomic::Ordering::SeqCst;

use super::Agent;
use super::assist::order;
use super::goal::{Brains, place_in};
use super::see::changed;
use crate::brain::{self, Brain, Step, View};
use crate::history::Level;
use crate::ocr;
use crate::prompt::Status;
use crate::router::{self, Match};
use crate::safety;
use crate::types::{Bounds, Control, Error, Outcome, Result, WindowId, WindowInfo, plain};
use crate::{log, verify, window};

/// Half the size of the mark around a place that has no borders.
const AROUND: i32 = 24;
/// A control bigger than this part of the window says little about a place.
const MOST_OF_WINDOW: i64 = 6;

/// These words are only used for parts of a window, and the kinds of control
/// they can be.
const PARTS: &[(&str, &[&str])] = &[
    ("text box", &["Edit", "ComboBox", "Document"]),
    ("text field", &["Edit", "ComboBox", "Document"]),
    ("search box", &["Edit", "ComboBox"]),
    ("search field", &["Edit", "ComboBox"]),
    ("search bar", &["Edit", "ComboBox"]),
    ("address bar", &["Edit"]),
    ("button", &["Button", "SplitButton", "MenuItem"]),
    ("tab", &["TabItem"]),
    ("menu", &["MenuItem", "Button", "SplitButton"]),
    ("icon", &[]),
    ("checkbox", &["CheckBox"]),
    ("check box", &["CheckBox"]),
    ("toggle", &["Button", "CheckBox"]),
    ("slider", &["Slider"]),
    ("dropdown", &["ComboBox", "Button"]),
    ("link", &["Hyperlink"]),
    ("toolbar", &["ToolBar"]),
];
/// These can be parts of a window, but also something in the world.
const MAYBE: &[&str] = &[
    "option", "options", "setting", "settings", "folder", "field", "box", "switch", "bar",
];
const HERE: &[&str] = &[
    " on this screen",
    " on the screen",
    " on my screen",
    " on screen",
    " in this window",
    " in the window",
    " in this app",
    " on this page",
    " on the page",
    " here",
];
const VERBS: &[&str] = &[
    "turn on",
    "turn off",
    "switch on",
    "switch off",
    "enable",
    "disable",
    "change",
    "set",
    "open",
    "adjust",
    "add",
    "create",
    "save",
    "print",
    "share",
    "download",
    "upload",
    "edit",
    "rename",
];
const SMALL: &[&str] = &["the ", "a ", "an ", "this ", "my "];

/// What the user wants to see.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Wanted {
    /// Names that it can have, the best first.
    names: Vec<String>,
    /// A button that is called exactly like this does it too.
    verb: Option<String>,
    /// The kinds of control that the user can mean. Empty: any.
    kinds: &'static [&'static str],
    /// For a model.
    goal: String,
    /// It is surely about this window. Otherwise it only counts if something
    /// here really has that name.
    sure: bool,
}

/// `None`: the user does not ask where something is in a window.
pub(super) fn wanted(text: &str) -> Option<Wanted> {
    let mut text = text.trim().trim_end_matches(['?', '.', '!', ' ']);
    let mut here = false;
    while let Some(rest) = HERE.iter().find_map(|end| before(text, end)) {
        (text, here) = (rest.trim_end_matches([',', ' ']), true);
    }
    if let Some(rest) = after(text, &["highlight ", "circle ", "mark "]) {
        // "Highlight the first line" is work on a text.
        return part_of(rest).map(|_| thing(rest, true))?;
    }
    if let Some(rest) = after(
        text,
        &["point to ", "point at ", "point me to ", "point out "],
    ) {
        return thing(rest, true);
    }
    if let Some(rest) = after(text, &["show me where ", "show where "]) {
        if let Some(rest) = after(rest, &["i can ", "i should ", "to ", "i "]) {
            return action(rest, here);
        }
        let rest = after(rest, &["is ", "are "])
            .or_else(|| before(rest, " is"))
            .or_else(|| before(rest, " are"))?;
        return thing(rest, here || part_of(rest).is_some());
    }
    if let Some(rest) = after(text, &["where is ", "where's ", "where are "]) {
        let sure = here || part_of(rest).is_some();
        let maybe = rest
            .split_whitespace()
            .any(|word| MAYBE.contains(&word.to_ascii_lowercase().as_str()));
        return thing(rest, sure).filter(|_| sure || maybe);
    }
    let asks = [
        "where do i ",
        "where can i ",
        "where should i ",
        "where must i ",
        "where would i ",
        "where to ",
    ];
    if let Some(rest) = after(text, &asks) {
        return action(rest, here);
    }
    // Without "here", the user wants to read how it is done.
    let rest = after(text, &["how do i ", "how can i ", "how to "])?;
    action(rest, here).filter(|_| here)
}

/// "The Save button".
fn thing(text: &str, sure: bool) -> Option<Wanted> {
    let whole = without_small(text);
    let own = ["my ", "our ", "your ", "i ", "you", "it", "that", "we "];
    if whole.is_empty() || (!sure && after(text, &own).is_some()) {
        return None;
    }
    let mut names = vec![whole.to_string()];
    let mut kinds: &[&str] = &[];
    if let Some((part, of)) = part_of(whole) {
        kinds = of;
        let rest = before(whole, part).unwrap_or_default().trim();
        if !rest.is_empty() {
            names.push(rest.to_string());
        } else if let Some(name) = before(part, " box")
            .or_else(|| before(part, " field"))
            .or_else(|| before(part, " bar"))
            .filter(|name| *name != "text")
        {
            names.push(name.to_string());
        }
    }
    Some(Wanted {
        goal: format!("click {whole}"),
        names,
        kinds,
        sure,
        verb: None,
    })
}

/// "Turn on dark mode", "click to save this".
fn action(text: &str, here: bool) -> Option<Wanted> {
    if let Some(rest) = after(text, &["find ", "see "]) {
        return thing(rest, here || part_of(rest).is_some());
    }
    let clicks = ["click to ", "press to ", "tap to ", "go to ", "click for "];
    let (text, here) = match after(text, &clicks) {
        Some(rest) => (rest, true),
        None => (text, here),
    };
    if text.is_empty() {
        return None;
    }
    let verb = VERBS.iter().find(|verb| {
        text.eq_ignore_ascii_case(verb) || after(text, &[&format!("{verb} ")]).is_some()
    });
    if verb.is_none() && !here {
        return None;
    }
    let mut names = vec![text.to_string()];
    let object = verb.map_or("", |verb| without_small(text[verb.len()..].trim()));
    if !object.is_empty() {
        names.push(object.to_string());
    }
    Some(Wanted {
        names,
        verb: verb.map(|verb| verb.to_string()),
        kinds: &[],
        goal: text.to_string(),
        sure: here,
    })
}

fn after<'a>(text: &'a str, starts: &[&str]) -> Option<&'a str> {
    starts.iter().find_map(|start| {
        let (first, rest) = text.split_at_checked(start.len())?;
        first.eq_ignore_ascii_case(start).then(|| rest.trim())
    })
}

fn before<'a>(text: &'a str, end: &str) -> Option<&'a str> {
    let (rest, last) = text.split_at_checked(text.len().checked_sub(end.len())?)?;
    last.eq_ignore_ascii_case(end).then_some(rest)
}

fn without_small(text: &str) -> &str {
    after(text, SMALL).unwrap_or(text).trim()
}

/// "Save button" is a button. "The tab key" and "button up shirt" are not.
fn part_of(text: &str) -> Option<(&'static str, &'static [&'static str])> {
    PARTS.iter().copied().find(|(part, _)| {
        before(text, part).is_some_and(|rest| rest.is_empty() || rest.ends_with(' '))
    })
}

/// What was found, and how many have that name.
struct Found {
    name: String,
    place: Bounds,
    of: usize,
}

/// A control with one of these names. `all`: also similar names.
fn named<'a>(wanted: &Wanted, controls: &[&'a Control], all: bool) -> Option<(&'a Control, usize)> {
    let same_kind: Vec<&Control> = controls
        .iter()
        .copied()
        .filter(|c| wanted.kinds.contains(&c.kind.as_str()))
        .collect();
    // The app may call a button something else, such as a menu item.
    [&same_kind[..], controls].into_iter().find_map(|list| {
        let by_name = |name: &String| {
            let names: Vec<&str> = list.iter().map(|c| c.name.as_str()).collect();
            let found = match router::match_name(name, &names) {
                Match::None => return None,
                Match::One(at) => vec![list[at]],
                Match::Many(found) => found.into_iter().map(|at| list[at]).collect(),
            };
            let fits = |c: &&Control| all || has_words(&c.name, name);
            pick(found.into_iter().filter(fits).collect())
        };
        let by_verb = || {
            let verb = wanted.verb.as_ref()?;
            let same = |c: &&Control| {
                let name = c.name.trim_end_matches(['.', '…', ' ']);
                name.eq_ignore_ascii_case(verb) && c.is_clickable()
            };
            pick(list.iter().copied().filter(same).collect())
        };
        by_name(&wanted.names[0])
            .or_else(by_verb)
            .or_else(|| wanted.names[1..].iter().find_map(by_name))
    })
}

/// The text inside a button has the same name as the button.
fn pick(mut found: Vec<&Control>) -> Option<(&Control, usize)> {
    if found.iter().any(|c| c.is_clickable()) {
        found.retain(|c| c.is_clickable());
    }
    let inside = |a: &Control, b: &Control| {
        let (x, y) = a.bounds.center();
        a.id != b.id && a.bounds.area() < b.bounds.area() && b.bounds.contains(x, y)
    };
    let outer: Vec<&Control> = found
        .iter()
        .copied()
        .filter(|a| !found.iter().any(|b| inside(a, b)))
        .collect();
    let first = outer.iter().min_by_key(|c| (c.bounds.top, c.bounds.left))?;
    Some((first, outer.len()))
}

/// Are these words in the name, one after the other?
fn has_words(name: &str, words: &str) -> bool {
    let split = |text: &str| -> Vec<String> {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(str::to_string)
            .collect()
    };
    let (name, words) = (split(name), split(words));
    !words.is_empty() && name.windows(words.len()).any(|part| part == words)
}

/// "At the top right".
fn place_words(window: &Bounds, place: &Bounds) -> &'static str {
    let (x, y) = place.center();
    let third = |at: i32, start: i32, end: i32| (at - start) * 3 / (end - start).max(1);
    let across = third(x, window.left, window.right);
    let down = third(y, window.top, window.bottom);
    match (down.clamp(0, 2), across.clamp(0, 2)) {
        (0, 0) => "at the top left",
        (0, 1) => "at the top",
        (0, _) => "at the top right",
        (1, 0) => "on the left",
        (1, 1) => "in the middle",
        (1, _) => "on the right",
        (_, 0) => "at the bottom left",
        (_, 1) => "at the bottom",
        _ => "at the bottom right",
    }
}

impl Agent {
    /// `None`: this is no question about a place in the window, so it goes on
    /// the usual way.
    pub(super) fn guide(
        &mut self,
        text: &str,
        target: Option<WindowId>,
        brains: &mut Brains,
    ) -> Result<Option<Outcome>> {
        let Some(wanted) = wanted(text) else {
            return Ok(None);
        };
        let window = target
            .filter(|&id| window::is_open(id) && !window::is_minimized(id) && !window::is_ours(id))
            .and_then(|id| window::describe(id).ok());
        let window = match window {
            Some(window) => safety::check_window(&window).map(|()| window),
            None => Err(Error::failed("no window is open to look at.")),
        };
        let window = match window {
            Ok(window) => window,
            Err(error) if wanted.sure => return Err(error),
            Err(_) => return Ok(None),
        };
        let snapshot = self.screen.read(window.id)?;
        let visible: Vec<&Control> = snapshot
            .controls
            .iter()
            .filter(|c| c.visible && !c.bounds.is_empty())
            .collect();
        if let Some((control, of)) = named(&wanted, &visible, wanted.sure) {
            let found = Found {
                name: control.name.clone(),
                place: control.bounds,
                of,
            };
            return self
                .reply(text, |agent| agent.mark(&window, &found))
                .map(Some);
        }
        if !wanted.sure {
            return Ok(None);
        }
        self.reply(text, |agent| {
            let hidden: Vec<&Control> = snapshot.controls.iter().filter(|c| !c.visible).collect();
            let away = named(&wanted, &hidden, false).and_then(|(control, _)| {
                let inside = window::visible_bounds(window.id);
                let way = if control.bounds.is_empty() {
                    return None;
                } else if control.bounds.top >= inside.bottom {
                    "down"
                } else if control.bounds.bottom <= inside.top {
                    "up"
                } else {
                    return None;
                };
                let name = plain(control.name.trim());
                Some(format!(
                    "\"{name}\" is not in view. Scroll {way} to see it."
                ))
            });
            if let Some(away) = away {
                return Ok(away);
            }
            agent.find_drawn(&wanted, &window, &snapshot.controls, brains)
        })
        .map(Some)
    }

    /// Mark it on the screen, and say where it is.
    fn mark(&mut self, window: &WindowInfo, found: &Found) -> Result<String> {
        self.prompt.tell(&Status::Showing {
            window: window.id,
            place: found.place.larger(4),
        });
        let place = place_words(&window::visible_bounds(window.id), &found.place);
        let name = plain(found.name.trim());
        Ok(match (name.is_empty(), found.of) {
            (true, _) => format!("I think it is {place}, but I am not sure. I marked it."),
            (false, 0 | 1) => format!("\"{name}\" is {place}. I marked it."),
            (false, many) => {
                format!("\"{name}\" is here {many} times. I marked the first one, {place}.")
            }
        })
    }

    /// Windows does not know this name. It may be there to read, or a model
    /// finds it in the picture.
    fn find_drawn(
        &mut self,
        wanted: &Wanted,
        window: &WindowInfo,
        controls: &[Control],
        brains: &mut Brains,
    ) -> Result<String> {
        if !self.may_look.load(SeqCst) {
            return Err(Error::failed(
                "I cannot find that by its name, and looking at the screen is turned off. You \
                 can turn it on in Settings.",
            ));
        }
        for level in order(brains.cloud_first) {
            let brain = match level {
                Level::Cloud => &mut brains.cloud,
                _ => &mut brains.local,
            };
            let brain = brain.as_deref_mut().filter(|brain| brain.ready().is_ok());
            // Other windows can be in a picture with menus.
            let on_this_pc = level != Level::Cloud;
            let Some(shot) = self.take_picture(window.id, on_this_pc)? else {
                break;
            };
            let lines = ocr::read(&shot);
            let texts: Vec<String> = lines.iter().map(|line| line.text.clone()).collect();
            let labels: Vec<&str> = texts.iter().map(String::as_str).collect();
            let read = wanted.names.iter().chain(&wanted.verb).find_map(|name| {
                let Match::One(at) = router::match_name(name, &labels) else {
                    return None;
                };
                // A sentence with these words in it is not the thing.
                let most = name.split_whitespace().count() + 2;
                (labels[at].split_whitespace().count() <= most).then_some(at)
            });
            if let Some(at) = read {
                let found = Found {
                    name: lines[at].text.clone(),
                    place: lines[at].place,
                    of: 1,
                };
                return self.mark(window, &found);
            }
            let Some(brain) = brain.filter(|brain| brain.sees()) else {
                continue;
            };
            let chosen = brain::choose(controls, &wanted.goal);
            let offered: Vec<_> = chosen.iter().map(|c| c.id).collect();
            let seen = |c: &&Control| {
                let mut seen = brain::seen(c, None);
                seen.place = Some(place_in(&shot.region, &c.bounds));
                seen
            };
            let words = brain::choose_words(&texts, &wanted.goal);
            let view = View {
                goal: wanted.goal.clone(),
                app: window.exe.clone(),
                title: plain(&window.title),
                controls: chosen.iter().map(seen).collect(),
                single: true,
                words: words.iter().map(|&at| texts[at].clone()).collect(),
                shot: Some(shot.clone()),
                ..View::default()
            };
            self.summary.level = level;
            let reply = match self.ask_for_place(brain, &view) {
                Ok(reply) => reply,
                Err(Error::Failed(_)) => continue,
                Err(error) => return Err(error),
            };
            let Ok(step) = brain::check_reply(&reply, &view, &offered) else {
                continue;
            };
            let place = match step {
                Step::Click(id) | Step::Type { into: Some(id), .. } => controls
                    .iter()
                    .find(|c| c.id == id)
                    .map(|control| control.bounds),
                Step::ClickWord(at) => words.get(at).map(|&at| lines[at].place),
                Step::ClickAt(x, y) => {
                    let (x, y) = shot.to_screen(x, y);
                    Some(around(controls, &shot.window, x, y))
                }
                _ => None,
            };
            let Some(place) = place.filter(|place| !place.is_empty()) else {
                continue;
            };
            // A drawn shape can have words beside it that are not its name.
            let (x, y) = place.center();
            let shape = describes(&wanted.goal);
            let texts = lines.iter().filter(|line| line.place.overlaps(&place));
            let beside = ocr::near(&lines, x, y).into_iter().filter(|_| !shape);
            let there: Vec<&str> = named_at(controls, &shot.window, place)
                .chain(texts.chain(beside).map(|line| line.text.as_str()))
                .collect();
            if !fits(wanted, &there) {
                log::seeing("something else is at the place that the model chose");
                continue;
            }
            if !window::visible_bounds(window.id).is_near(&shot.window, 0) {
                return Err(changed());
            }
            // Nobody checked what the model chose, so it is only a guess.
            let found = Found {
                name: String::new(),
                place,
                of: 1,
            };
            return self.mark(window, &found);
        }
        Err(Error::failed(format!(
            "I cannot find \"{}\" in this window.",
            plain(&wanted.names[0])
        )))
    }

    fn ask_for_place(&mut self, brain: &mut dyn Brain, view: &View) -> Result<String> {
        self.consult(brain, &mut |brain, tell| brain.next(view, tell))
    }
}

/// Seen in a test: asked for a banana button, the model chose "Stop music".
/// A place without any name, such as a drawn circle, can only be trusted.
fn fits(wanted: &Wanted, there: &[&str]) -> bool {
    let verb = |name: &&str| {
        let verb = wanted.verb.as_ref();
        verb.is_some_and(|verb| has_words(name, verb))
    };
    there.is_empty()
        || there
            .iter()
            .any(|name| verb(name) || verify::is_alike(&wanted.goal, name))
}

/// "The red circle" is a look and not a name.
fn describes(goal: &str) -> bool {
    const LOOKS: &[&str] = &[
        "red", "green", "blue", "yellow", "orange", "purple", "pink", "black", "white", "gray",
        "grey", "round", "circle", "square", "triangle", "arrow", "star", "picture", "image",
        "logo", "icon",
    ];
    goal.split(|c: char| !c.is_alphanumeric())
        .any(|word| LOOKS.contains(&word.to_ascii_lowercase().as_str()))
}

/// Names of what can be clicked here. A whole page is no such thing.
fn named_at<'a>(
    controls: &'a [Control],
    window: &Bounds,
    place: Bounds,
) -> impl Iterator<Item = &'a str> {
    let most = window.area() / MOST_OF_WINDOW;
    let (x, y) = place.center();
    controls
        .iter()
        .filter(move |c| c.visible && c.is_clickable() && c.bounds.contains(x, y))
        .filter(move |c| c.bounds.area() < most)
        .map(|c| c.name.trim())
        .filter(|name| !name.is_empty())
}

/// The smallest control at this place, or the place itself.
fn around(controls: &[Control], window: &Bounds, x: i32, y: i32) -> Bounds {
    let most = window.area() / MOST_OF_WINDOW;
    controls
        .iter()
        .filter(|c| c.visible && c.is_clickable() && c.bounds.contains(x, y))
        .map(|c| c.bounds)
        .filter(|bounds| bounds.area() < most)
        .min_by_key(Bounds::area)
        .unwrap_or_else(|| {
            Bounds {
                left: x,
                top: y,
                right: x + 1,
                bottom: y + 1,
            }
            .larger(AROUND)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::testing::control;

    fn names(text: &str) -> Option<(Vec<String>, bool)> {
        wanted(text).map(|w| (w.names, w.sure))
    }

    fn is(text: &str, wanted: &[&str], sure: bool) {
        let wanted: Vec<String> = wanted.iter().map(|name| name.to_string()).collect();
        assert_eq!(names(text), Some((wanted, sure)), "{text}");
    }

    #[test]
    fn questions_about_a_part_of_the_window_are_known() {
        is("where is the Save button?", &["Save button", "Save"], true);
        is("Where's the search box", &["search box", "search"], true);
        is("point to Submit", &["Submit"], true);
        is("show me where the View tab is", &["View tab", "View"], true);
        is("highlight the File menu", &["File menu", "File"], true);
        is("where is the total on this screen?", &["total"], true);
        is(
            "where can I find the export button",
            &["export button", "export"],
            true,
        );
        let click = wanted("where do I click to save this").unwrap();
        assert_eq!(click.goal, "save this");
        assert!(click.sure && click.verb.as_deref() == Some("save"));
        let here = wanted("how do I change the font size here?").unwrap();
        assert!(here.sure && here.names.contains(&"font size".to_string()));
    }

    /// Only if the window has something with that name.
    #[test]
    fn a_question_that_may_be_about_the_window_is_not_sure() {
        is(
            "where do I turn on dark mode?",
            &["turn on dark mode", "dark mode"],
            false,
        );
        is("show me where dark mode is", &["dark mode"], false);
        is(
            "where is the downloads folder",
            &["downloads folder"],
            false,
        );
    }

    #[test]
    fn other_requests_go_the_usual_way() {
        for text in [
            "where is Paris?",
            "where is my manager?",
            "where are you from",
            "where am I",
            "where is it",
            "where can I buy shoes",
            "where does coffee come from",
            "how do I change the font size",
            "how do I boil eggs",
            "show me the mouse settings",
            "highlight the first paragraph",
            "highlight the text yellow",
            "mark the email as read",
            "circle the answer",
            "click the Save button",
            "open the View tab",
            "press the tab key",
            "where ",
            "",
        ] {
            assert_eq!(wanted(text), None, "{text}");
        }
    }

    fn at(index: usize, kind: &str, name: &str, place: (i32, i32, i32, i32)) -> Control {
        let mut control = control(index, kind, name);
        let (left, top, right, bottom) = place;
        control.bounds = Bounds {
            left,
            top,
            right,
            bottom,
        };
        control
    }

    fn find(text: &str, controls: &[Control]) -> Option<(usize, usize)> {
        let wanted = wanted(text).unwrap();
        let all: Vec<&Control> = controls.iter().collect();
        named(&wanted, &all, wanted.sure).map(|(c, of)| (c.id.index, of))
    }

    #[test]
    fn the_kind_that_the_user_said_wins() {
        let page = [
            at(0, "Text", "Save", (0, 0, 50, 20)),
            at(1, "TabItem", "View", (0, 30, 50, 50)),
            at(2, "Button", "View", (0, 60, 50, 80)),
            at(3, "Button", "Save", (100, 0, 150, 20)),
            at(4, "Text", "Save", (110, 5, 140, 15)),
        ];
        assert_eq!(find("where is the View tab", &page), Some((1, 1)));
        assert_eq!(find("where is the View button", &page), Some((2, 1)));
        assert_eq!(find("where do I click to save this", &page), Some((3, 1)));
        assert_eq!(find("point to Save", &page), Some((3, 1)));
    }

    #[test]
    fn of_several_the_first_is_marked_and_counted() {
        let page = [
            at(0, "Button", "Remove", (0, 90, 50, 110)),
            at(1, "Button", "Remove", (0, 30, 50, 50)),
        ];
        assert_eq!(find("where is the Remove button", &page), Some((1, 2)));
    }

    #[test]
    fn a_name_that_only_looks_similar_does_not_count_if_it_is_not_sure() {
        let page = [
            at(0, "Button", "Dark matter", (0, 0, 50, 20)),
            at(1, "Button", "Change user", (0, 30, 50, 50)),
        ];
        assert_eq!(find("where do I turn on dark mode", &page), None);
        assert_eq!(find("where do I change the language", &page), None);
        let page = [at(0, "Button", "Dark mode: off", (0, 0, 50, 20))];
        assert_eq!(find("where do I turn on dark mode", &page), Some((0, 1)));
    }

    #[test]
    fn a_place_with_another_name_is_not_trusted() {
        let trusts = |text: &str, there: &[&str]| fits(&wanted(text).unwrap(), there);
        assert!(!trusts("where is the banana button?", &["Stop music"]));
        assert!(!trusts("point to the green triangle", &["Chrome"]));
        let print = "where do I click to print this page?";
        assert!(!trusts(print, &["Address and search bar"]));
        assert!(trusts(print, &["Print..."]));
        assert!(trusts(
            "where do I click to stop the music?",
            &["Stop music"]
        ));
        assert!(trusts("where do I click to save this?", &["Save"]));
        assert!(trusts("point to the red circle", &[]));
    }

    #[test]
    fn a_place_is_told_in_words() {
        let window = Bounds {
            left: 100,
            top: 100,
            right: 1000,
            bottom: 700,
        };
        let words = |x, y| {
            let place = Bounds {
                left: x,
                top: y,
                right: x + 10,
                bottom: y + 10,
            };
            place_words(&window, &place)
        };
        assert_eq!(words(110, 110), "at the top left");
        assert_eq!(words(500, 400), "in the middle");
        assert_eq!(words(950, 650), "at the bottom right");
        // A menu can be a little outside of its window.
        assert_eq!(words(1100, 400), "on the right");
    }
}
