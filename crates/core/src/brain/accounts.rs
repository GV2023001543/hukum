//! More than one key for H Company. Each key has its own record: whether it
//! works, how much it was used, and which limit it has. The keys take turns,
//! and requests wait in one queue.
//!
//! What H Company's rules say (read on 1 January 2027):
//! - "La création ou l'utilisation de plusieurs Comptes par un même
//!   Utilisateur est strictement interdite" (Conditions Générales de Services,
//!   June 2026): one person may not use several accounts.
//! - Over the limit, wait for `retry-after` or buy a higher tier.
//!
//! The owner of Hukum knows this and decided on 1 January 2027: Hukum asks for
//! keys from different accounts, each key has its own limit, and the next key
//! goes on for any reason that stops one.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use windows::Win32::System::SystemInformation::GetLocalTime;

use super::net::Answer;
use crate::stop;
use crate::types::{Error, Result};

/// The key that was always there.
pub const MAIN: u32 = 1;
/// More would not help anybody to go on working.
pub const MOST: usize = 5;
const MINUTE: u64 = 60;
/// After a server problem a key rests, longer each time.
const FIRST_REST: u64 = 30;
const LONGEST_REST: u64 = 600;
/// The company may give access again, and the user may buy a higher tier.
const NO_ACCESS: u64 = 3600;
const LIMIT_COUNTS: u64 = 24 * 3600;

/// Another key for the same service. The key itself is in Windows Credential
/// Manager.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: u32,
    /// What the user calls it.
    pub name: String,
    /// The day on which the user said that H Company allowed this other
    /// account. Only versions 0.3.3 to 0.3.5 asked. What was said is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permitted: Option<String>,
}

/// What the user calls a key, tidied up.
pub fn check_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 || name.chars().any(char::is_control) {
        return Err(Error::failed("give it a name with at most 40 letters."));
    }
    Ok(name)
}

/// One more key next to the first one, which is called `first`.
pub fn new_account(first: &str, known: &[Account], name: &str) -> Result<Account> {
    let name = check_name(name)?;
    let mut names = known.iter().map(|a| a.name.as_str()).chain([first]);
    if names.any(|known| known.to_lowercase() == name.to_lowercase()) {
        return Err(Error::failed("there is a key with this name already."));
    }
    if known.len() + 1 >= MOST {
        return Err(Error::failed(format!("there can be at most {MOST} keys.")));
    }
    Ok(Account {
        id: known.iter().map(|a| a.id).max().unwrap_or(MAIN) + 1,
        name: name.into(),
        permitted: None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    KeyRefused,
    NoAccess,
    NoCredit,
    Limited,
    Down,
}

/// Numbers and times only. Never a key, and nothing that was sent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    /// The numbers of today are for this day.
    day: String,
    requests: u32,
    failed: u32,
    tokens: u64,
    all_requests: u64,
    last_good: u64,
    problem: Option<Problem>,
    problem_at: u64,
    /// Requests in a minute, as the service said.
    per_minute: Option<u32>,
    limit_seen: u64,
    /// The service said to wait until then.
    limited_until: u64,
    /// Server problems in a row.
    down: u32,
    rest_until: u64,
}

impl Record {
    fn on(&mut self, day: &str) -> &mut Self {
        if self.day != day {
            self.day = day.into();
            (self.requests, self.failed, self.tokens) = (0, 0, 0);
        }
        self
    }

    /// Does this key work? One at its limit does, but later.
    fn is_usable(&self, now: u64) -> bool {
        match self.problem {
            Some(Problem::KeyRefused) => false,
            Some(Problem::NoAccess | Problem::NoCredit) => now >= self.problem_at + NO_ACCESS,
            _ => now >= self.rest_until,
        }
    }
}

/// How a key is, for the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Health {
    /// "new", "good", "limited", "resting" or "bad".
    pub state: &'static str,
    pub text: String,
    pub requests_today: u32,
    pub failed_today: u32,
    pub tokens_today: u64,
    pub per_minute: Option<u32>,
}

#[derive(Default)]
struct Pages {
    records: BTreeMap<u32, Record>,
    /// When the last requests of each key went out.
    recent: BTreeMap<u32, VecDeque<u64>>,
    /// The key of the last request. The next one begins after it.
    last: Option<u32>,
    /// Who waits, in order.
    waiting: VecDeque<u64>,
    next_ticket: u64,
}

impl Pages {
    /// So many seconds until this key may be used again, by what the service
    /// said and by its known limit.
    fn wait(&self, id: u32, now: u64) -> u64 {
        let Some(record) = self.records.get(&id) else {
            return 0;
        };
        let fresh = now < record.limit_seen + LIMIT_COUNTS;
        let limit = record.per_minute.filter(|_| fresh);
        let full = limit.zip(self.recent.get(&id)).and_then(|(limit, sent)| {
            let sent: Vec<u64> = sent
                .iter()
                .copied()
                .filter(|at| at + MINUTE > now)
                .collect();
            let over = (sent.len() + 1).checked_sub(limit.max(1) as usize)?;
            Some(sent.get(over.checked_sub(1)?)? + MINUTE)
        });
        let until = record.limited_until.max(full.unwrap_or_default());
        until.saturating_sub(now)
    }
}

pub struct Book {
    file: Option<PathBuf>,
    pages: Mutex<Pages>,
    moved: Condvar,
}

/// The right to send now. The next one in the queue follows when it is gone.
pub struct Turn<'a> {
    book: &'a Book,
    ticket: u64,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut pages = self.book.pages();
        pages.waiting.retain(|ticket| *ticket != self.ticket);
        self.book.moved.notify_all();
    }
}

impl Book {
    /// The one of this program, kept in `%LOCALAPPDATA%\Hukum\accounts.json`.
    pub fn shared() -> Arc<Self> {
        static BOOK: OnceLock<Arc<Book>> = OnceLock::new();
        Arc::clone(BOOK.get_or_init(|| {
            let base = std::env::var_os("LOCALAPPDATA");
            let file = base.map(|base| Path::new(&base).join("Hukum").join("accounts.json"));
            Arc::new(Self::at(file))
        }))
    }

    pub fn at(file: Option<PathBuf>) -> Self {
        let text = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
        let records = text.and_then(|text| serde_json::from_str(&text).ok());
        Self {
            file,
            pages: Mutex::new(Pages {
                records: records.unwrap_or_default(),
                ..Pages::default()
            }),
            moved: Condvar::new(),
        }
    }

    fn pages(&self) -> MutexGuard<'_, Pages> {
        self.pages.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn save(&self, pages: &Pages) {
        if let (Some(file), Ok(text)) = (&self.file, serde_json::to_string(&pages.records)) {
            // Without it only the numbers are lost.
            let _ = std::fs::write(file, text);
        }
    }

    /// First come, first served. Esc leaves the queue.
    pub fn turn(&self) -> Result<Turn<'_>> {
        let ticket = {
            let mut pages = self.pages();
            pages.next_ticket += 1;
            let ticket = pages.next_ticket;
            pages.waiting.push_back(ticket);
            ticket
        };
        let turn = Turn { book: self, ticket };
        let mut pages = self.pages();
        while pages.waiting.front() != Some(&ticket) {
            let waited = self.moved.wait_timeout(pages, Duration::from_millis(20));
            pages = waited.unwrap_or_else(PoisonError::into_inner).0;
            if let Err(error) = stop::check() {
                drop(pages);
                return Err(error);
            }
        }
        drop(pages);
        Ok(turn)
    }

    /// Round robin: the next key after the last one, without those in `tried`
    /// and those with a problem. If all are at their limit, the one that is
    /// free first. If all have a problem, the next one gets another chance.
    pub fn choose(&self, keys: &[u32], tried: &[u32]) -> Option<u32> {
        let (pages, now) = (self.pages(), now());
        let usable = |id: &&u32| pages.records.get(id).is_none_or(|r| r.is_usable(now));
        let last = keys.iter().position(|id| Some(*id) == pages.last);
        let (before, after) = keys.split_at(last.map_or(0, |at| at + 1));
        let left = || after.iter().chain(before).filter(|id| !tried.contains(id));
        let first = || left().next().filter(|_| tried.is_empty());
        // The first one of several that are free.
        let free = left().filter(usable).min_by_key(|id| pages.wait(**id, now));
        free.or_else(first).copied()
    }

    /// How long to wait before the next request with this key, so that the
    /// service does not have to refuse it.
    pub fn wait(&self, id: u32) -> Duration {
        Duration::from_secs(self.pages().wait(id, now()))
    }

    pub fn sent(&self, id: u32) {
        let (mut pages, now) = (self.pages(), now());
        let recent = pages.recent.entry(id).or_default();
        recent.retain(|at| at + MINUTE > now);
        recent.push_back(now);
        pages.last = Some(id);
        let record = pages.records.entry(id).or_default().on(&today());
        record.requests += 1;
        record.all_requests += 1;
    }

    /// What the service said about this key.
    pub(super) fn answered(&self, id: u32, answer: &Answer) {
        let now = now();
        let mut pages = self.pages();
        let record = pages.records.entry(id).or_default().on(&today());
        let problem = match answer.status {
            401 => Some(Problem::KeyRefused),
            402 => Some(Problem::NoCredit),
            403 => Some(Problem::NoAccess),
            429 => {
                record.limited_until = now + answer.retry_after.unwrap_or(MINUTE).min(3600);
                if answer.per_minute.is_some() {
                    record.per_minute = answer.per_minute;
                    record.limit_seen = now;
                }
                Some(Problem::Limited)
            }
            408 | 500..=599 => Some(Problem::Down),
            _ => None,
        };
        match problem {
            Some(_) => {
                record.failed += 1;
                (record.problem, record.problem_at) = (problem, now);
            }
            None => {
                record.tokens += tokens(&answer.body);
                record.last_good = now;
                (record.problem, record.down, record.rest_until) = (None, 0, 0);
            }
        }
        self.save(&pages);
    }

    /// It had a server problem after all retries, so leave it alone for a
    /// while.
    pub fn rest(&self, id: u32) {
        let mut pages = self.pages();
        let record = pages.records.entry(id).or_default();
        record.down += 1;
        let time = FIRST_REST << (record.down - 1).min(8);
        record.rest_until = now() + time.min(LONGEST_REST);
        self.save(&pages);
    }

    /// The user saved another key or tests it: its old problems are over. Its
    /// limit stays, because that belongs to the account.
    pub fn forgive(&self, id: u32) {
        let mut pages = self.pages();
        if let Some(record) = pages.records.get_mut(&id) {
            (record.problem, record.down, record.rest_until) = (None, 0, 0);
        }
        self.save(&pages);
    }

    pub fn remove(&self, id: u32) {
        let mut pages = self.pages();
        pages.records.remove(&id);
        pages.recent.remove(&id);
        self.save(&pages);
    }

    /// The key `from` takes the place of `to`, with its record.
    pub fn replace(&self, to: u32, from: u32) {
        let mut pages = self.pages();
        let record = pages.records.remove(&from).unwrap_or_default();
        pages.records.insert(to, record);
        let recent = pages.recent.remove(&from).unwrap_or_default();
        pages.recent.insert(to, recent);
        self.save(&pages);
    }

    pub fn health(&self, id: u32) -> Health {
        let now = now();
        let mut record = self.pages().records.get(&id).cloned().unwrap_or_default();
        record.on(&today());
        let (state, text) = match record.problem {
            _ if record.limited_until > now => (
                "limited",
                format!(
                    "At its limit. It goes on in {} seconds.",
                    record.limited_until - now
                ),
            ),
            Some(Problem::KeyRefused) => ("bad", "H Company did not accept this key.".into()),
            Some(Problem::NoAccess) => (
                "bad",
                "This key has no access to the model. H Company's support can help.".into(),
            ),
            Some(Problem::NoCredit) => (
                "bad",
                "This account has no credit for the model. Add some at H Company.".into(),
            ),
            Some(Problem::Down) if record.rest_until > now => (
                "resting",
                format!(
                    "H Company had a problem. Tried again in {} seconds.",
                    record.rest_until - now
                ),
            ),
            Some(Problem::Down) => ("resting", "H Company had a problem the last time.".into()),
            Some(Problem::Limited) | None if record.last_good > 0 => ("good", "Works.".into()),
            _ => ("new", "Not used yet.".into()),
        };
        Health {
            state,
            text,
            requests_today: record.requests,
            failed_today: record.failed,
            tokens_today: record.tokens,
            per_minute: record.per_minute,
        }
    }
}

fn now() -> u64 {
    let time = SystemTime::now().duration_since(UNIX_EPOCH);
    time.map_or(0, |time| time.as_secs())
}

fn today() -> String {
    let now = unsafe { GetLocalTime() };
    format!("{}-{:02}-{:02}", now.wYear, now.wMonth, now.wDay)
}

/// The service counts them itself.
fn tokens(body: &str) -> u64 {
    let body: Value = serde_json::from_str(body).unwrap_or_default();
    let usage = &body["usage"];
    let part = |name: &str| usage[name].as_u64().unwrap_or_default();
    let both = part("prompt_tokens") + part("completion_tokens");
    usage["total_tokens"].as_u64().unwrap_or(both)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: u16) -> Answer {
        Answer {
            status,
            retry_after: None,
            per_minute: None,
            body: String::new(),
        }
    }

    #[test]
    fn a_new_key_needs_its_own_name() {
        let one = new_account("Home", &[], " Spare ").unwrap();
        assert_eq!((one.id, one.name.as_str()), (2, "Spare"));
        let known = [one];
        assert_eq!(new_account("Home", &known, "Work").unwrap().id, 3);
        for name in ["", "spare", "HOME", "line\nbreak", &"x".repeat(41)] {
            assert!(new_account("Home", &known, name).is_err(), "{name}");
        }
        let many: Vec<Account> = (2..=MOST as u32)
            .map(|id| Account {
                id,
                name: id.to_string(),
                permitted: None,
            })
            .collect();
        assert!(new_account("Home", &many, "one more").is_err());
    }

    #[test]
    fn what_was_said_before_is_kept() {
        let old = r#"{"id":2,"name":"Spare","permitted":"2027-01-01"}"#;
        let account: Account = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&account).unwrap(), old);
        let new = new_account("Home", &[], "Spare").unwrap();
        assert!(!serde_json::to_string(&new).unwrap().contains("permitted"));
    }

    #[test]
    fn a_key_takes_the_place_of_a_deleted_one() {
        let book = Book::at(None);
        book.answered(1, &answer(401));
        book.sent(2);
        book.answered(2, &answer(200));
        book.replace(1, 2);
        assert_eq!(
            (book.health(1).state, book.health(1).requests_today),
            ("good", 1)
        );
        assert_eq!(book.health(2).state, "new");
    }

    #[test]
    fn a_key_with_any_problem_is_left_out() {
        let book = Book::at(None);
        let keys = [1, 2, 3];
        assert_eq!(book.choose(&keys, &[]), Some(1));
        book.answered(1, &answer(429));
        assert_eq!(book.choose(&keys, &[]), Some(2), "at its limit");
        book.answered(1, &answer(200));
        assert_eq!(book.choose(&keys, &[]), Some(2), "its time is not over");
        for status in [402, 403, 401] {
            let book = Book::at(None);
            book.answered(1, &answer(status));
            assert_eq!(book.choose(&keys, &[]), Some(2), "{status}");
        }
        let book = Book::at(None);
        book.answered(1, &answer(401));
        book.answered(2, &answer(503));
        assert_eq!(book.choose(&keys, &[]), Some(2), "it was only once");
        book.rest(2);
        assert_eq!(book.choose(&keys, &[]), Some(3));
        book.answered(3, &answer(403));
        assert_eq!(book.choose(&keys, &[]), Some(1), "one more chance");
        assert_eq!(book.choose(&keys, &[1]), None, "but not all of them again");
        book.answered(2, &answer(200));
        assert_eq!(book.choose(&keys, &[]), Some(2));
        book.forgive(1);
        assert_eq!(book.choose(&keys, &[]), Some(1));
    }

    #[test]
    fn the_keys_take_turns() {
        let book = Book::at(None);
        let keys = [1, 2, 3, 4];
        let mut used = Vec::new();
        for round in 0..10 {
            if round == 5 {
                book.answered(3, &answer(401));
            }
            let key = book.choose(&keys, &[]).unwrap();
            book.sent(key);
            used.push(key);
        }
        assert_eq!(
            used,
            [1, 2, 3, 4, 1, 2, 4, 1, 2, 4],
            "without the broken one"
        );
        // A deleted key does not stop the others.
        assert_eq!(book.choose(&[1, 2], &[]), Some(1));
    }

    #[test]
    fn each_key_has_its_own_limit() {
        let book = Book::at(None);
        let limited = |seconds| Answer {
            retry_after: Some(seconds),
            per_minute: Some(3),
            ..answer(429)
        };
        book.answered(1, &limited(40));
        assert!(book.wait(1) >= Duration::from_secs(39));
        assert_eq!(book.wait(2), Duration::ZERO);
        book.answered(2, &limited(20));
        assert_eq!(book.choose(&[1, 2, 3], &[]), Some(3));
        assert_eq!(book.choose(&[1, 2], &[]), Some(2), "it is free first");

        // Later, with a known limit of 3, the fourth request waits.
        let later = now() + 100;
        for _ in 0..3 {
            assert_eq!(book.pages().wait(1, later), 0);
            book.pages().recent.entry(1).or_default().push_back(later);
        }
        assert_eq!(book.pages().wait(1, later + 10), 50);
        assert_eq!(book.pages().wait(2, later + 10), 0);
        assert_eq!(book.pages().wait(1, later + 60), 0);
        // The user may have a higher tier by now.
        let next_day = later + LIMIT_COUNTS;
        for _ in 0..9 {
            book.pages()
                .recent
                .entry(1)
                .or_default()
                .push_back(next_day);
        }
        assert_eq!(book.pages().wait(1, next_day), 0);
    }

    #[test]
    fn a_key_rests_longer_each_time() {
        let book = Book::at(None);
        let left = |book: &Book| book.pages().records[&1].rest_until - now();
        for wanted in [30, 60, 120, 240, 480, 600, 600] {
            book.rest(1);
            assert!(left(&book).abs_diff(wanted) <= 1);
        }
        assert_eq!(book.health(1).requests_today, 0);
        book.answered(1, &answer(200));
        assert_eq!(book.health(1).state, "good");
    }

    #[test]
    fn use_is_counted_for_each_key_and_kept() {
        let file = std::env::temp_dir().join(format!("hukum-book-{}.json", std::process::id()));
        let book = Book::at(Some(file.clone()));
        for id in [1, 1, 2] {
            book.sent(id);
            let body = r#"{"usage":{"prompt_tokens":90,"completion_tokens":10}}"#.to_string();
            book.answered(
                id,
                &Answer {
                    body,
                    ..answer(200)
                },
            );
        }
        book.sent(2);
        book.answered(2, &answer(401));
        let again = Book::at(Some(file.clone()));
        let (one, two) = (again.health(1), again.health(2));
        assert_eq!(
            (one.requests_today, one.failed_today, one.tokens_today),
            (2, 0, 200)
        );
        assert_eq!(
            (two.requests_today, two.failed_today, two.tokens_today),
            (2, 1, 100)
        );
        assert_eq!((one.state, two.state), ("good", "bad"));
        again.remove(2);
        assert_eq!(Book::at(Some(file.clone())).health(2).state, "new");
        // A damaged file only loses the numbers.
        std::fs::write(&file, "{").unwrap();
        assert_eq!(Book::at(Some(file.clone())).health(1).state, "new");
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn everybody_waits_for_their_turn() {
        let book = Book::at(None);
        let order = Mutex::new(Vec::new());
        let first = book.turn().unwrap();
        std::thread::scope(|scope| {
            for name in 1..=3 {
                let (book, order) = (&book, &order);
                scope.spawn(move || {
                    let _turn = book.turn().unwrap();
                    order.lock().unwrap().push(name);
                });
                while book.pages().waiting.len() <= name {
                    std::thread::yield_now();
                }
            }
            assert!(order.lock().unwrap().is_empty());
            drop(first);
        });
        assert_eq!(*order.lock().unwrap(), [1, 2, 3]);
    }
}
