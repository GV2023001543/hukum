//! What was done before: the answers to "what did I do yesterday", and what
//! Hukum learns from "that's right" and "that's wrong".

use super::*;
use crate::adapt;
use crate::memory::learn::{self, Ending, Event};
use crate::memory::teach::When;

const MOST_TOLD: usize = 6;

pub(super) fn ending(result: &Result<Outcome>) -> Ending {
    match result {
        Ok(Outcome::Done(_)) => Ending::Done,
        Ok(Outcome::Unconfirmed(_)) => Ending::Unsure,
        Ok(Outcome::Answer(_)) => Ending::Answered,
        Err(Error::Failed(_)) => Ending::Failed,
        Err(Error::Refused(_)) => Ending::Refused,
        Ok(_) | Err(_) => Ending::Open,
    }
}

impl Agent {
    /// For the learning engine.
    pub(super) fn event(&self, now: &Now, result: &Result<Outcome>) -> Event {
        let why = match result {
            Err(Error::Failed(why) | Error::Refused(why)) => why.clone(),
            _ => String::new(),
        };
        let apps = now.ran.iter().filter_map(|command| match command {
            Command::OpenApp(name) => Some(name.clone()),
            _ => None,
        });
        Event {
            at: memory::now(),
            day: memory::day(),
            said: now.said.clone(),
            ending: ending(result),
            why,
            by: if now.handed_over {
                learn::HANDED_OVER
            } else {
                self.summary.level.word()
            },
            opened: apps.collect(),
            by_flow: now.by_flow,
        }
    }

    /// Apps that the user often opens together. It is told once.
    pub(super) fn offer(&mut self, now: &Now) -> Option<String> {
        if now.by_flow || !now.ran.iter().any(|c| matches!(c, Command::OpenApp(_))) {
            return None;
        }
        let mut waiting = self.memories.suggestions().into_iter();
        let flow = waiting.find(|item| item.kind == Kind::Workflow && item.used.is_none())?;
        let _ = self
            .memories
            .write(|store| store.change(flow.id, |item| item.used = Some(memory::now())));
        self.offered = Some(flow.id);
        let apps: Vec<String> = flow.steps.iter().map(|step| steps::shown(step)).collect();
        Some(format!(
            "You often open {} together. To do that with one sentence, say: remember this as my \
             work setup.",
            steps::listed(&apps)
        ))
    }

    /// "That's right", or "that's wrong".
    pub(super) fn judge(&mut self, good: bool) -> Result<Option<Heard>> {
        let Some(last) = self.working.last.clone() else {
            return Ok(None);
        };
        let made = std::mem::take(&mut self.made);
        let learned = !(made.is_empty() && last.used.is_empty());
        if good && self.memories.keeps_examples() {
            let ids = made.iter().chain(&last.used);
            let way = ids
                .filter_map(|&id| self.item(id))
                .find(|item| item.kind == Kind::Way);
            let steps = way.map_or_else(|| adapt::words_of(&last.commands), |way| way.steps);
            let _ = adapt::keep_example(&self.memories, &last.said, &steps);
        }
        self.memories.used(&last.used, good);
        if good {
            self.way_is_right(&made);
        } else {
            let _ = self.memories.write(|store| store.delete(&made));
            if let Some(last) = &mut self.working.last {
                last.worked = false;
            }
        }
        self.learner.judged(&last.said, good);
        let text = match (good, self.last_was_answer) {
            (true, _) if learned => "Good. I will do it the same way next time.",
            (true, _) => "Good.",
            (false, true) => {
                "Sorry. Please ask in other words, or say: ask the cloud AI, and your question."
            }
            (false, false) => "Sorry. Tell me what you wanted, such as: no, I meant Edge.",
        };
        self.about_memory(|_| Ok(text.into()))
    }

    /// "What did I do yesterday?"
    pub(super) fn tell_past(&mut self, when: When) -> Result<Option<Heard>> {
        if let Some(why) = self.memories.why_off() {
            return Err(failed(why));
        }
        if when == When::Last
            && let Some(last) = &self.working.last
        {
            let how = match (last.worked, self.last_was_answer) {
                (_, true) => "You got an answer.",
                (true, _) => "It was done.",
                (false, _) => "It was not done.",
            };
            let text = format!("Your last request was: {}. {how}", last.said);
            return self.about_memory(|_| Ok(text));
        }
        let mut tasks: Vec<Item> = self
            .memories
            .read(|store| store.of(Kind::Task).cloned().collect())
            .unwrap_or_default();
        tasks.sort_by_key(|task| std::cmp::Reverse((task.updated, task.id)));
        let today = memory::day();
        let (name, days) = match when {
            When::Last => ("The last thing", today - 90..=today),
            When::Today => ("Today", today..=today),
            When::Yesterday => ("Yesterday", today - 1..=today - 1),
            When::Week => ("In the last 7 days", today - 6..=today),
        };
        tasks.retain(|task| learn::day_of(task).is_some_and(|day| days.contains(&day)));
        let mut seen: Vec<&str> = Vec::new();
        let mut told = Vec::new();
        for task in &tasks {
            if seen.contains(&task.text.as_str()) {
                continue;
            }
            seen.push(&task.text);
            told.push(match task.steps.first().map(String::as_str) {
                Some("failed") => format!("{} (it did not work)", task.text),
                Some("refused") => format!("{} (not allowed)", task.text),
                Some("stopped") => format!("{} (it stopped)", task.text),
                _ => task.text.clone(),
            });
        }
        let learns = self.memories.learns();
        self.about_memory(|_| {
            if told.is_empty() {
                return Ok(match learns {
                    true => "I have no tasks for that time.",
                    false => {
                        "I keep no tasks, because learning is off. You can turn it on in \
                         Settings, under Memory & Learning."
                    }
                }
                .into());
            }
            if when == When::Last {
                return Ok(format!("{name}: {}.", told[0]));
            }
            let more = told.len().saturating_sub(MOST_TOLD);
            told.truncate(MOST_TOLD);
            let more = match more {
                0 => String::new(),
                1 => ", and one more".into(),
                many => format!(", and {many} more"),
            };
            Ok(format!("{name}: {}{more}.", told.join("; ")))
        })
    }
}
