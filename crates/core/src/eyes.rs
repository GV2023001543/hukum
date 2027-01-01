//! Keeps looking at the user's window from the moment Hukum is called until
//! the task ends. No model takes part: two pictures in a row tell what moves.
//! So Hukum decides only when the screen is calm, and looks again if it
//! changed while a model was thinking. Only the last picture is kept, in
//! memory, and nothing of it is saved or sent.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::capture::{self, Shot};
use crate::types::{Bounds, Result, WindowId};
use crate::{safety, stop, window};

/// Between two looks.
const PAUSE: Duration = Duration::from_millis(220);
/// The same while a task waits for a calm screen.
const SHORT_PAUSE: Duration = Duration::from_millis(60);
/// Nothing moved for this long, so the screen is calm.
const QUIET: Duration = Duration::from_millis(250);
/// A task never waits longer than this for a calm screen.
const MOST_WAIT: Duration = Duration::from_millis(1500);
/// What moves for this long is a video or something like it.
const RESTLESS: Duration = Duration::from_millis(1000);
/// A place that did not move for this long is calm again.
const GAP: Duration = Duration::from_millis(600);
/// It stops by itself if nobody needs it for this long.
const LEASE: Duration = Duration::from_secs(60);
/// So much of the window is different that an older decision is worth nothing.
const ANOTHER_SCREEN: f32 = 0.25;

/// What moves in the pictures of one window.
#[derive(Default)]
struct Tracker {
    last: Option<Shot>,
    /// For each tile since when it moves, and when it moved last.
    moves: Vec<Option<(Instant, Instant)>>,
    /// Hukum's own windows in the last picture.
    own: Vec<Bounds>,
    last_change: Option<Instant>,
    /// What changed since the last mark.
    since_mark: Vec<bool>,
    /// The window has another place or size since the last mark.
    all_new: bool,
}

impl Tracker {
    fn see(&mut self, shot: Shot, own: Vec<Bounds>, now: Instant) {
        let change = self.last.as_ref().and_then(|last| last.change(&shot));
        let before = std::mem::replace(&mut self.own, own);
        let is_first = self.last.replace(shot).is_none();
        let Some(change) = change else {
            self.moves.clear();
            self.since_mark.clear();
            self.all_new |= !is_first;
            self.last_change = Some(now);
            return;
        };
        let change = before
            .iter()
            .chain(&self.own)
            .fold(change, |c, place| c.outside(place));
        let moved = change.tiles_changed();
        self.moves.resize(moved.len(), None);
        let restless: Vec<bool> = self
            .moves
            .iter()
            .map(|m| {
                m.is_some_and(|(start, last)| {
                    last - start >= RESTLESS && now.saturating_duration_since(last) <= GAP
                })
            })
            .collect();
        for (tile, moved) in self.moves.iter_mut().zip(&moved) {
            if *moved {
                let start = tile.filter(|(_, last)| now.saturating_duration_since(*last) <= GAP);
                *tile = Some((start.map_or(now, |(start, _)| start), now));
            }
        }
        let change = change.without_tiles(&restless);
        if change.is_real() {
            self.last_change = Some(now);
            self.since_mark.resize(moved.len(), false);
            for (all, new) in self.since_mark.iter_mut().zip(change.tiles_changed()) {
                *all |= new;
            }
        }
    }

    fn mark(&mut self) {
        self.since_mark.clear();
        self.all_new = false;
    }

    /// How much is different since the mark, from 0 to 1.
    fn changed(&self) -> f32 {
        if self.all_new {
            return 1.0;
        }
        let changed = self.since_mark.iter().filter(|new| **new).count();
        changed as f32 / self.since_mark.len().max(1) as f32
    }

    fn is_calm(&self, now: Instant) -> bool {
        self.last_change
            .is_some_and(|last| now.saturating_duration_since(last) >= QUIET)
    }
}

#[derive(Default)]
struct State {
    target: Option<WindowId>,
    /// Until when somebody needs it. `None`: closed.
    until: Option<Instant>,
    runs: bool,
    /// A task waits, so look more often.
    hurry: bool,
    looks: u32,
    tracker: Tracker,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

/// All copies are the same eyes.
#[derive(Clone)]
pub struct Eyes {
    shared: Arc<Shared>,
    /// The user's setting "Look at the screen when needed".
    allowed: Arc<AtomicBool>,
}

impl Eyes {
    pub fn new(allowed: Arc<AtomicBool>) -> Self {
        Self {
            shared: Arc::default(),
            allowed,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Start to look at this window, or go on. Another window starts anew.
    pub fn open(&self, target: WindowId) {
        if !self.allowed.load(SeqCst) || !may_watch(target) {
            return self.close();
        }
        let mut state = self.state();
        if state.target != Some(target) {
            state.target = Some(target);
            state.tracker = Tracker::default();
        }
        state.until = Some(Instant::now() + LEASE);
        if !state.runs {
            let eyes = self.clone();
            let thread = std::thread::Builder::new().name("hukum-eyes".into());
            state.runs = thread.spawn(move || eyes.work()).is_ok();
        }
        self.shared.wake.notify_all();
    }

    /// Nothing is looked at from now on, and the last picture is gone.
    pub fn close(&self) {
        let mut state = self.state();
        state.until = None;
        state.target = None;
        state.tracker = Tracker::default();
        self.shared.wake.notify_all();
    }

    pub fn is_open(&self) -> bool {
        self.state().until.is_some()
    }

    /// How often it looked since the program started.
    pub fn looks(&self) -> u32 {
        self.state().looks
    }

    /// Wait until nothing moves in the window, except what always moves. A
    /// screen that never gets calm does not stop a task. Was it calm?
    pub fn wait_until_calm(&self) -> Result<bool> {
        self.state().hurry = true;
        self.shared.wake.notify_all();
        let found = stop::wait_for(MOST_WAIT, || {
            let state = self.state();
            Ok((state.until.is_none() || state.tracker.is_calm(Instant::now())).then_some(()))
        });
        self.state().hurry = false;
        Ok(found?.is_some())
    }

    /// The model gets its picture now.
    pub fn mark(&self) {
        self.state().tracker.mark();
    }

    /// Is the window so different since the mark that the picture is old?
    pub fn is_another_screen(&self) -> bool {
        let state = self.state();
        state.until.is_some() && state.tracker.changed() >= ANOTHER_SCREEN
    }

    fn work(&self) {
        let mut state = self.state();
        loop {
            let now = Instant::now();
            let wanted = state.until.is_some_and(|until| now < until);
            let target = state
                .target
                .filter(|_| wanted && self.allowed.load(SeqCst))
                .filter(|&id| window::is_open(id));
            let Some(target) = target else {
                state.until = None;
                state.target = None;
                state.tracker = Tracker::default();
                state.runs = false;
                return;
            };
            drop(state);
            let seen = (!window::is_minimized(target))
                .then(|| capture::visible(window::visible_bounds(target)))
                .flatten();
            let own = window::ours_on_screen();
            state = self.state();
            // Meanwhile it may have been closed, or look at another window.
            if let Some(shot) = seen
                && state.target == Some(target)
            {
                state.looks = state.looks.wrapping_add(1);
                state.tracker.see(shot, own, Instant::now());
            }
            let pause = if state.hurry { SHORT_PAUSE } else { PAUSE };
            state = self
                .shared
                .wake
                .wait_timeout(state, pause)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// The same windows that Hukum never works in are never watched.
fn may_watch(id: WindowId) -> bool {
    !window::is_ours(id)
        && window::describe(id).is_ok_and(|info| safety::check_window(&info).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::testing::drawn;

    const PLACE: Bounds = Bounds {
        left: 0,
        top: 0,
        right: 640,
        bottom: 480,
    };

    struct Film {
        tracker: Tracker,
        start: Instant,
    }

    impl Film {
        fn new() -> Self {
            Self {
                tracker: Tracker::default(),
                start: Instant::now(),
            }
        }
        fn at(&self, ms: u64) -> Instant {
            self.start + Duration::from_millis(ms)
        }
        fn see(&mut self, ms: u64, squares: &[(u32, u32, u32, u8)]) {
            self.see_with(ms, squares, Vec::new());
        }
        fn see_with(&mut self, ms: u64, squares: &[(u32, u32, u32, u8)], own: Vec<Bounds>) {
            let now = self.at(ms);
            self.tracker.see(drawn(PLACE, squares), own, now);
        }
        fn calm(&self, ms: u64) -> bool {
            self.tracker.is_calm(self.at(ms))
        }
    }

    #[test]
    fn a_page_that_loads_is_calm_only_at_its_end() {
        let mut film = Film::new();
        assert!(!film.calm(0), "nothing was seen yet");
        film.see(0, &[]);
        film.see(200, &[]);
        assert!(!film.calm(200));
        assert!(film.calm(260));
        film.see(400, &[(0, 0, 200, 0)]);
        film.see(600, &[(0, 0, 200, 0), (300, 0, 200, 0)]);
        film.see(800, &[(0, 0, 200, 0), (300, 0, 200, 0)]);
        assert!(!film.calm(840));
        assert!(film.calm(860));
    }

    #[test]
    fn a_video_does_not_keep_the_screen_restless() {
        let mut film = Film::new();
        for look in 0..8_u64 {
            film.see(look * 200, &[(0, 0, 200, (look * 30) as u8)]);
        }
        // It moves at 1400 ms, but that is known by now.
        assert!(film.calm(1480));
        film.tracker.mark();
        film.see(1600, &[(0, 0, 200, 250)]);
        assert!(film.calm(1600));
        assert_eq!(film.tracker.changed(), 0.0);
        // Something else beside the video still counts.
        film.see(1800, &[(0, 0, 200, 5), (400, 300, 60, 0)]);
        assert!(!film.calm(1800));
        assert!(film.tracker.changed() > 0.0);
    }

    #[test]
    fn a_video_that_stopped_is_a_usual_place_again() {
        let mut film = Film::new();
        for look in 0..8_u64 {
            film.see(look * 200, &[(0, 0, 200, (look * 30) as u8)]);
        }
        film.see(2400, &[(0, 0, 200, 210)]);
        film.see(2600, &[(0, 0, 200, 0)]);
        assert!(!film.calm(2600));
    }

    #[test]
    fn only_a_big_change_makes_a_decision_old() {
        let mut film = Film::new();
        film.see(0, &[]);
        film.tracker.mark();
        film.see(200, &[(0, 0, 60, 0)]);
        assert!(film.tracker.changed() < ANOTHER_SCREEN);
        film.see(400, &[(0, 0, 480, 0)]);
        assert!(film.tracker.changed() >= ANOTHER_SCREEN);
        film.tracker.mark();
        assert_eq!(film.tracker.changed(), 0.0);
        // It changed and changed back. What was decided meanwhile is old.
        film.see(600, &[]);
        film.see(800, &[(0, 0, 480, 0)]);
        assert!(film.tracker.changed() >= ANOTHER_SCREEN);
    }

    #[test]
    fn another_place_or_size_of_the_window_is_another_screen() {
        let mut film = Film::new();
        film.see(0, &[]);
        assert_eq!(film.tracker.changed(), 0.0, "the first look is no change");
        let moved = Bounds {
            left: 10,
            right: 650,
            ..PLACE
        };
        let now = film.at(200);
        film.tracker.see(drawn(moved, &[]), Vec::new(), now);
        assert_eq!(film.tracker.changed(), 1.0);
        assert!(!film.calm(300));
    }

    #[test]
    fn hukums_own_windows_and_a_cursor_do_not_count() {
        let bar = Bounds {
            left: 200,
            top: 0,
            right: 440,
            bottom: 100,
        };
        let mut film = Film::new();
        film.see_with(0, &[], vec![bar]);
        film.see_with(400, &[(210, 10, 80, 0)], vec![bar]);
        assert!(film.calm(400));
        // The bar is gone, and what was below it appears.
        film.see_with(600, &[(210, 10, 80, 255)], Vec::new());
        assert!(film.calm(600));
        // The blinking line in a text box.
        let line: Vec<_> = (0..20).map(|y| (500, 300 + y, 1, 0)).collect();
        film.see(800, &[&line[..], &[(210, 10, 80, 255)]].concat());
        assert!(film.calm(800));
    }

    #[test]
    fn closed_eyes_never_wait() {
        let eyes = Eyes::new(Arc::new(AtomicBool::new(true)));
        let start = Instant::now();
        assert!(eyes.wait_until_calm().unwrap());
        assert!(start.elapsed() < Duration::from_millis(200));
        assert!(!eyes.is_another_screen() && !eyes.is_open());
        // No such window, and the user does not allow it.
        eyes.open(0);
        assert!(!eyes.is_open());
    }
}
