//! How a task was done. If the same request worked twice with the same steps,
//! or the user said that it was right, Hukum takes this way the next time and
//! does not have to think first.
//!
//! A step is an app, a key or the NAME of a button, never a place on the
//! screen. Each time, Hukum looks at the window, finds the name there, and
//! every check and question is the same as for a new task. If something is
//! different, a model goes on from there.

use super::*;
use crate::brain::plan::Planned;
use crate::memory::store::{Consent, Saved};

const MOST_STEPS: usize = 8;
const LONGEST_NAME: usize = 60;
/// The second time makes it sure.
const ONCE: f64 = 0.5;
/// Nobody knows if the result was right. Only the user can make it sure.
const UNPROVEN: f64 = 0.3;

/// Steps that worked before.
pub(in crate::agent) struct Way {
    id: i64,
    pub steps: Vec<Planned>,
}

/// What a step is in the memory. `None`: it must not be repeated blindly, such
/// as a text that was typed.
fn words(step: &Planned) -> Option<String> {
    let (verb, what) = match step {
        Planned::Open(what) => ("open", what),
        Planned::Press(keys) => ("press", keys),
        Planned::Click(name) => ("click", name),
        Planned::Search(words) => ("search for", words),
        Planned::Type(_) | Planned::Write(_) | Planned::SearchOn(..) | Planned::Look(_) => {
            return None;
        }
    };
    let what = what.trim();
    let fits = !what.is_empty() && what.chars().count() <= LONGEST_NAME;
    (fits && !what.contains('\n')).then(|| format!("{verb} {what}"))
}

fn read(step: &str) -> Option<Planned> {
    let what = |verb: &str| step.strip_prefix(verb).map(str::to_string);
    what("open ")
        .map(Planned::Open)
        .or_else(|| what("press ").map(Planned::Press))
        .or_else(|| what("click ").map(Planned::Click))
        .or_else(|| what("search for ").map(Planned::Search))
}

/// It does not matter where it starts.
fn starts_anew(step: &Planned) -> bool {
    matches!(step, Planned::Open(_) | Planned::Search(_))
}

fn key(text: &str, app: Option<&str>) -> String {
    format!("{} | {}", intent::plain(text), app.unwrap_or_default())
}

/// The same words have to mean the same every time.
fn can_be_kept(text: &str) -> bool {
    guard::outline(text) == text.split_whitespace().collect::<Vec<_>>().join(" ")
        && !intent::wants_typing(text)
}

impl Agent {
    /// The way for this request, in this app.
    pub(in crate::agent) fn known_way(&mut self, text: &str, app: Option<&str>) -> Option<Way> {
        let named = |app| self.memories.named(Kind::Way, &key(text, app));
        let item = named(None).or_else(|| named(Some(app?)))?;
        let steps: Option<Vec<Planned>> = item.steps.iter().map(|step| read(step)).collect();
        let steps = steps.filter(|steps| !steps.is_empty())?;
        log::memory("this worked before in a known way");
        self.now.used.push(item.id);
        Some(Way { id: item.id, steps })
    }

    /// Something was different this time.
    pub(in crate::agent) fn way_is_old(&mut self, way: &Way) {
        log::memory("the known way does not work any more");
        self.now.used.retain(|id| *id != way.id);
        self.memories.used(&[way.id], false);
    }

    /// The task worked with these steps. `proven`: the result was seen.
    pub(in crate::agent) fn keep_way(
        &mut self,
        text: &str,
        app: Option<&str>,
        steps: &[Planned],
        proven: bool,
    ) {
        if !self.memories.learns() || !can_be_kept(text) {
            return;
        }
        if !(2..=MOST_STEPS).contains(&steps.len()) {
            return;
        }
        let list: Option<Vec<String>> = steps.iter().map(words).collect();
        let Some(list) = list else {
            return;
        };
        let app = app.filter(|_| !starts_anew(&steps[0]));
        let key = key(text, app);
        if !proven {
            let known = self
                .memories
                .read(|store| store.named(Kind::Way, &key).cloned());
            if let Some(known) = known.flatten() {
                // Doing it again proves nothing, and something proven stays.
                if known.steps == list {
                    self.now.made.push(known.id);
                }
                if known.steps == list || known.is_active() {
                    return;
                }
            }
        }
        let new = New::noticed(Kind::Way, key, text).steps(list);
        let sure = if proven { ONCE } else { UNPROVEN };
        let Ok(saved) = self.memories.save(new.sure(sure).matters(0.5)) else {
            return;
        };
        let id = saved.id();
        self.now.made.push(id);
        if matches!(saved, Saved::Same(_)) && self.item(id).is_some_and(|way| way.is_active()) {
            self.memories.note("Learned how a task is done", id);
        }
    }

    /// The user said that the last task was done right.
    pub(super) fn way_is_right(&mut self, ids: &[i64]) {
        let _ = self.memories.write(|store| {
            for &id in ids {
                store.change(id, |way| {
                    way.confidence = way.confidence.max(0.9);
                    (way.source, way.consent) = (Source::Answered, Consent::Given);
                })?;
                store.note("Learned how a task is done", Some(id), memory::now())?;
            }
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::testing::empty;

    fn agent() -> Agent {
        let mut agent = Agent::new().unwrap();
        agent.memories = empty();
        agent
    }

    fn steps() -> Vec<Planned> {
        vec![
            Planned::Click("File".into()),
            Planned::Click("Page setup".into()),
            Planned::Press("enter".into()),
        ]
    }

    #[test]
    fn a_way_counts_from_the_second_time_and_only_in_its_app() {
        let mut agent = agent();
        let (text, app) = ("show me the page setup", Some("notepad.exe"));
        agent.keep_way(text, app, &steps(), true);
        assert!(agent.known_way(text, app).is_none());
        agent.keep_way(text, app, &steps(), true);
        assert_eq!(
            agent
                .known_way("Show me the page setup!", app)
                .unwrap()
                .steps,
            steps()
        );
        assert!(agent.known_way(text, Some("winword.exe")).is_none());
        assert!(agent.known_way("show me the page", app).is_none());
        // It did not work once, so it is not taken blindly again.
        let way = agent.known_way(text, app).unwrap();
        agent.way_is_old(&way);
        assert!(agent.known_way(text, app).is_none());
    }

    #[test]
    fn other_steps_replace_the_old_ones() {
        let mut agent = agent();
        let text = "show me the page setup";
        let other = [
            Planned::Open("notepad".into()),
            Planned::Press("ctrl+p".into()),
        ];
        agent.keep_way(text, None, &steps(), true);
        agent.keep_way(text, None, &other, true);
        assert!(agent.known_way(text, None).is_none());
        agent.keep_way(text, None, &other, true);
        assert_eq!(agent.known_way(text, None).unwrap().steps, other);
        assert_eq!(agent.memories.all().len(), 1);
    }

    #[test]
    fn what_was_typed_is_never_part_of_a_way() {
        let mut agent = agent();
        let typed = [
            Planned::Open("notepad".into()),
            Planned::Type("hello".into()),
        ];
        let one = [Planned::Open("notepad".into())];
        for _ in 0..2 {
            agent.keep_way("do the thing", None, &typed, true);
            agent.keep_way("do the other thing", None, &one, true);
            agent.keep_way("tell Asha that I am late", None, &steps(), true);
        }
        assert!(agent.memories.all().is_empty());
    }

    #[test]
    fn what_nobody_could_check_waits_for_the_user() {
        let mut agent = agent();
        let text = "show me the page setup";
        // However often it is done, nobody knows if it was right.
        for _ in 0..3 {
            agent.keep_way(text, None, &steps(), false);
        }
        assert!(agent.known_way(text, None).is_none());
        assert_eq!(agent.memories.all().len(), 1);
        let made = agent.now.made.clone();
        agent.way_is_right(&made);
        assert_eq!(agent.known_way(text, None).unwrap().steps, steps());
        // Other steps without a proof do not take its place.
        let other = [
            Planned::Open("notepad".into()),
            Planned::Press("ctrl+p".into()),
        ];
        agent.keep_way(text, None, &other, false);
        assert_eq!(agent.known_way(text, None).unwrap().steps, steps());
    }

    #[test]
    fn the_user_can_approve_a_way_at_once() {
        let mut agent = agent();
        agent.keep_way("show me the page setup", None, &steps(), true);
        let made = agent.now.made.clone();
        agent.way_is_right(&made);
        assert!(agent.known_way("show me the page setup", None).is_some());
        assert_eq!(
            agent.memories.activity(1)[0].what,
            "Learned how a task is done"
        );
    }
}
