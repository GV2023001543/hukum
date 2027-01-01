//! Working where the user already is: search inside the open website or app,
//! play a video in the YouTube page that is open, and go on with it. Every
//! step is checked with a new look at the screen.

use std::time::{Duration, Instant};

use url::Url;

use super::{Agent, BROWSERS, FOCUS_LEFT, OPEN_LIMIT, expired};
use crate::brain::plan;
use crate::commands::{Command, SettingsPage, parse_keys};
use crate::context::{self, Mode, Nth, On, Video, Wish};
use crate::history::Summary;
use crate::input;
use crate::intent;
use crate::log;
use crate::media;
use crate::prompt::Status;
use crate::safety::{self, Verdict};
use crate::screen::{Clicked, Wanted};
use crate::stop;
use crate::types::{Control, Error, Outcome, Result, Snapshot, WindowId, WindowInfo, plain};
use crate::window;

/// "Search for bluetooth" belongs to an app that Hukum opened this long ago.
const RECENT: Duration = Duration::from_secs(10 * 60);
/// A list of results is complete if it stays the same this long.
const CALM: Duration = Duration::from_millis(400);
/// Advertisements and slow connections need time.
const PLAY_LIMIT: Duration = Duration::from_secs(15);
/// The time of a playing video changes at least this often.
const TICK: Duration = Duration::from_millis(1600);
const CHOICES: usize = 5;

/// The last search for a video, and what was played from it.
#[derive(Default)]
pub(super) struct Watched {
    words: String,
    titles: Vec<String>,
}

/// How a wish ended.
pub(super) enum Here {
    Finished(Outcome),
    /// Nothing here depends on what is open. Go the usual way.
    Usual,
    /// The controls did not help. A model has to look at this window.
    Look(WindowId),
}

/// Where a wish is carried out.
#[derive(Clone, Copy)]
enum Place {
    /// The window that shows YouTube, if there is one.
    YouTube(Option<WindowId>),
    /// The search box of this window, and the name of the site.
    Box(WindowId, Option<&'static str>),
    /// A site that is not open.
    Site(&'static str),
    Settings,
}

/// A video link on the screen.
struct Link {
    video: Video,
    url: Url,
    control: Control,
}

/// What the player shows.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Player {
    past: u32,
    whole: u32,
}

impl Agent {
    /// A request that depends on what is open.
    pub(super) fn do_wish(
        &mut self,
        wish: &Wish,
        text: &str,
        target: Option<WindowId>,
    ) -> Result<Here> {
        let Some(place) = self.place_for(wish, target)? else {
            return Ok(Here::Usual);
        };
        log::command(wish.kind());
        self.summary = Summary {
            kinds: vec![wish.kind()],
            ..Summary::default()
        };
        let mut orders = text.to_string();
        if *wish == Wish::Another {
            // The user said these words a moment ago.
            orders += &format!("\n{}", self.watched.words);
        }
        self.orders = Some(orders);
        let result = self.task(|agent| agent.go(wish, place));
        self.orders = None;
        if let Ok(Here::Finished(outcome)) = &result {
            self.summary.result = log::outcome(outcome);
        }
        result
    }

    /// Remember the window that is in front after opening something.
    pub(super) fn remember(&mut self, window: Option<WindowId>) {
        self.recent = window
            .filter(|&id| !window::is_ours(id))
            .map(|id| (id, Instant::now()));
    }

    /// The window that Hukum opened a moment ago, if it is still in front.
    pub(super) fn just_opened(&self, front: Option<WindowId>) -> Option<WindowId> {
        self.recent
            .filter(|(id, time)| time.elapsed() < RECENT && Some(*id) == front)
            .map(|(id, _)| id)
    }

    /// Did the user just open an app that is for writing?
    pub(super) fn can_write_in(&self, front: Option<WindowId>) -> bool {
        const FOR_TEXT: &[&str] = &["notepad.exe", "winword.exe", "wordpad.exe", "onenote.exe"];
        self.just_opened(front)
            .and_then(|id| window::describe(id).ok())
            .is_some_and(|w| FOR_TEXT.contains(&w.exe.as_str()))
    }

    // ----- Where -----

    pub(super) fn is_browser(id: WindowId) -> bool {
        window::describe(id).is_ok_and(|w| BROWSERS.contains(&w.exe.as_str()))
    }

    /// The address of the page in a browser. Chrome shows its page to other
    /// programs only after the first request, so ask again for a moment.
    fn address(&mut self, id: WindowId) -> Result<Option<Url>> {
        if !Self::is_browser(id) {
            return Ok(None);
        }
        let screen = &mut self.screen;
        let end = Instant::now() + Duration::from_millis(1200);
        loop {
            let url = screen.page_url(id)?;
            if url.is_some() || Instant::now() >= end {
                return Ok(url);
            }
            stop::sleep(Duration::from_millis(100))?;
        }
    }

    /// The window that shows YouTube: the one in front, or another one. The
    /// title only says where to look, the address decides.
    fn youtube_window(&mut self, front: Option<WindowId>) -> Result<Option<WindowId>> {
        self.window_of("YouTube", front, &context::is_youtube)
    }

    fn window_of(
        &mut self,
        name: &str,
        front: Option<WindowId>,
        is_site: &dyn Fn(&Url) -> bool,
    ) -> Result<Option<WindowId>> {
        let others = window::list()
            .into_iter()
            .filter(|&id| Some(id) != front && window::title(id).contains(name));
        for id in front.into_iter().chain(others) {
            if self.address(id)?.is_some_and(|url| is_site(&url)) {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }

    fn place_for(&mut self, wish: &Wish, target: Option<WindowId>) -> Result<Option<Place>> {
        let front = target.filter(|&id| {
            !window::is_ours(id)
                && window::describe(id).is_ok_and(|w| safety::check_window(&w).is_ok())
        });
        Ok(match wish {
            Wish::Play(_) => {
                let exe = front.and_then(|id| window::describe(id).ok());
                let exe = exe.map(|w| w.exe).unwrap_or_default();
                let url = match front {
                    Some(id) => self.address(id)?,
                    None => None,
                };
                if context::is_other_player(&exe, url.as_ref()) {
                    return Ok(None);
                }
                Some(Place::YouTube(self.youtube_window(front)?))
            }
            // Only if there is a video or a list to talk about.
            Wish::Another if self.watched.words.is_empty() => None,
            Wish::Another | Wish::Pick(_) | Wish::Pause | Wish::Resume => self
                .youtube_window(front)?
                .map(|id| Place::YouTube(Some(id))),
            Wish::Search { on, .. } => self.place_to_search(*on, front)?,
        })
    }

    fn place_to_search(&mut self, on: On, front: Option<WindowId>) -> Result<Option<Place>> {
        let url = match front {
            Some(id) => self.address(id)?,
            None => None,
        };
        let open = url.as_ref().and_then(context::has_own_search);
        Ok(match (on, front) {
            (On::Site(name), Some(id)) if open.is_some_and(|o| o.eq_ignore_ascii_case(name)) => {
                Some(Place::Box(id, open))
            }
            (On::Site("youtube"), _) => match self.youtube_window(front)? {
                Some(id) => Some(Place::Box(id, Some("YouTube"))),
                None => Some(Place::Site("youtube")),
            },
            (On::Site(name), _) => Some(Place::Site(name)),
            (On::Settings, _) => Some(Place::Settings),
            (On::Here, Some(id)) => Some(Place::Box(id, open)),
            (On::Open, Some(id)) if open.is_some() => Some(Place::Box(id, open)),
            // The user opened this app with Hukum to do something in it. An
            // empty browser is not a place, it is for the web.
            (On::Open, Some(id)) if self.just_opened(front).is_some() => {
                (!Self::is_browser(id)).then_some(Place::Box(id, None))
            }
            _ => None,
        })
    }

    /// "Open YouTube", and it is open: bring it to the front. No second tab.
    pub(super) fn show_open_site(&mut self, url: &str) -> Result<Option<Outcome>> {
        let Some(name) = intent::site_of_home(url) else {
            return Ok(None);
        };
        let Ok(home) = Url::parse(url) else {
            return Ok(None);
        };
        let is_site = |page: &Url| page.host_str() == home.host_str();
        let Some(id) = self.window_of(name, window::foreground(), &is_site)? else {
            return Ok(None);
        };
        safety::check_window(&window::describe(id)?)?;
        self.begin_low_risk()?;
        window::activate(id)?;
        self.mark_sent()?;
        Ok(Some(Outcome::Done(format!(
            "{name} was already open. It is in front now."
        ))))
    }

    // ----- Doing it -----

    fn go(&mut self, wish: &Wish, place: Place) -> Result<Here> {
        match (wish, place) {
            (Wish::Play(words), Place::YouTube(open)) => self.play(words, open, false),
            (Wish::Another, Place::YouTube(open)) => {
                let words = self.watched.words.clone();
                self.play(&words, open, true)
            }
            (Wish::Pick(nth), Place::YouTube(Some(id))) => self.pick(*nth, id),
            (Wish::Pause, Place::YouTube(Some(id))) => self.set_playing(id, false),
            (Wish::Resume, Place::YouTube(Some(id))) => self.set_playing(id, true),
            (Wish::Search { words, .. }, Place::Box(id, site)) => self.search_at(id, site, words),
            (Wish::Search { words, .. }, Place::Settings) => self.search_settings(words),
            (Wish::Search { words, .. }, Place::Site(site)) => self
                .dispatch(&plan::search_on(site, words), None)
                .map(Here::Finished),
            _ => Ok(Here::Usual),
        }
    }

    /// Bring a window to the front, as one action.
    fn show(&mut self, id: WindowId) -> Result<()> {
        if window::in_front(id) {
            return Ok(());
        }
        self.begin_low_risk()?;
        window::activate(id)?;
        self.mark_sent()?;
        self.plan_again()
    }

    /// The search of Windows Settings. Its first answer opens with Enter.
    fn search_settings(&mut self, words: &str) -> Result<Here> {
        let is_open = |id: &WindowId| {
            window::describe(*id).is_ok_and(|w| {
                w.class_name == "ApplicationFrameWindow"
                    && window::app_id(w.id)
                        .is_some_and(|id| id.to_lowercase().contains("immersivecontrolpanel"))
            })
        };
        let mut found = window::list().into_iter().find(is_open);
        if found.is_none() {
            let _ = self.open_settings(SettingsPage::DISPLAY)?;
            self.plan_again()?;
            found = window::list().into_iter().find(is_open);
            // Its search box comes a little later.
            stop::sleep(Duration::from_millis(900))?;
        }
        match found {
            Some(id) => self.search_at(id, None, words),
            None => Ok(Here::Usual),
        }
    }

    fn search_at(&mut self, id: WindowId, site: Option<&'static str>, words: &str) -> Result<Here> {
        self.show(id)?;
        let before = self.address(id)?;
        if !self.search_in(id, words)? {
            // No search box. Some sites have an address for that.
            let done = match site.map(|site| plan::search_on(site, words)) {
                Some(Command::OpenUrl(url)) => {
                    self.plan_again()?;
                    self.go_to(id, &url)?
                }
                _ => false,
            };
            if !done {
                return Ok(match site {
                    Some(_) => Here::Look(id),
                    None => Here::Usual,
                });
            }
        }
        let at = match site {
            Some(site) => site.to_string(),
            None => plain(window::app_name(&window::title(id))),
        };
        let shown = stop::wait_for(OPEN_LIMIT, || {
            // The address has the words now, or the window shows them.
            let url = self.address(id)?;
            let told = url.is_some_and(|url| {
                let words = intent::plain(words);
                // Wikipedia goes directly to the article: /wiki/Black_hole.
                let last = url.path_segments().and_then(|mut parts| parts.next_back());
                let article = last.unwrap_or_default().replace('_', " ");
                Some(&url) != before.as_ref()
                    && (intent::plain(&article) == words
                        || url
                            .query_pairs()
                            .any(|(_, value)| intent::plain(&value) == words))
            });
            if told || (site.is_none() && self.mentions_on_screen(id, words)?) {
                return Ok(Some(()));
            }
            stop::sleep(Duration::from_millis(150))?;
            Ok(None)
        })?;
        Ok(Here::Finished(match shown {
            Some(()) => Outcome::Done(format!("I searched for \"{words}\" in {at}.")),
            None => Outcome::Unconfirmed(format!(
                "I typed \"{words}\" into the search of {at}, but I cannot see the results."
            )),
        }))
    }

    /// Is one of the words somewhere outside the box they were typed into?
    fn mentions_on_screen(&mut self, id: WindowId, words: &str) -> Result<bool> {
        let snapshot = self.screen.read(id)?;
        let words = intent::plain(words);
        Ok(snapshot.controls.iter().any(|c| {
            c.visible
                && !matches!(c.kind.as_str(), "Edit" | "ComboBox" | "Document")
                && intent::plain(&c.name).contains(&words)
        }))
    }

    /// Search with the box of this window. A page that still loads can take
    /// the keyboard away. Then nothing more was typed, and it is tried again.
    fn search_in(&mut self, id: WindowId, words: &str) -> Result<bool> {
        match self.type_in_box(id, words) {
            Err(Error::Paused(why)) if why == FOCUS_LEFT && window::in_front(id) => {
                stop::sleep(Duration::from_millis(500))?;
                self.plan_again()?;
                self.type_in_box(id, words)
            }
            result => result,
        }
    }

    /// Type the words into the search box of this window and press Enter.
    /// False: there is no such box, or it did not take the words.
    fn type_in_box(&mut self, id: WindowId, words: &str) -> Result<bool> {
        let target = self.target(Some(id))?;
        let snapshot = self.screen.read(id)?;
        let is_browser = BROWSERS.contains(&target.exe.as_str());
        let Some(at) = context::search_box(&snapshot, is_browser) else {
            return Ok(false);
        };
        let found = snapshot.controls[at].clone();
        self.prompt
            .tell(&Status::Step(format!("search for \"{}\"", plain(words))));
        let verdict = safety::check_click(&target, &found)?;
        let Some(cleared) = verdict.clear(true) else {
            return Ok(false);
        };
        self.confirm_target(&target)?;
        self.begin_action(cleared)?;
        self.screen.enter_box(&found)?;
        self.mark_sent()?;
        let screen = &mut self.screen;
        let ready = stop::wait_for(Duration::from_millis(1500), || {
            Ok(screen.focus(id)?.filter(|focus| {
                focus.is_text() && focus.control.kind == found.kind && {
                    let (a, b) = (&focus.control, &found);
                    a.name == b.name && a.class_name == b.class_name
                }
            }))
        })?;
        if ready.is_none() {
            return Ok(false);
        }
        self.plan_again()?;
        let same = |text: Option<String>| text.is_some_and(|text| text.trim() == words.trim());
        let old = self.screen.focused_text(id)?;
        if !same(old.clone()) {
            if old.is_some_and(|old| !old.is_empty()) {
                self.select_all(&target)?;
            }
            let _ = self.type_text(&target, words)?;
            self.plan_again()?;
            if !same(self.screen.focused_text(id)?) {
                return Ok(false);
            }
        }
        let _ = self.press(&target, &parse_keys("enter")?)?;
        Ok(true)
    }

    /// The new words take the place of the old ones.
    fn select_all(&mut self, target: &WindowInfo) -> Result<()> {
        let keys = parse_keys("ctrl+a")?;
        let focus = self.focused(target)?;
        let verdict = safety::check_keys(target, focus.as_ref(), &keys)?;
        self.begin_action(verdict.clear(true).ok_or_else(expired)?)?;
        input::press(&keys.keys)?;
        self.mark_sent()?;
        stop::sleep(Duration::from_millis(80))?;
        self.plan_again()
    }

    /// Go to an address in the tab that is open, not in a new one.
    fn go_to(&mut self, id: WindowId, url: &str) -> Result<bool> {
        let target = self.target(Some(id))?;
        let bar = self.screen.find(id, Wanted::Class("OmniboxViewViews"))?;
        let Some(bar) = bar.controls.first().cloned() else {
            return Ok(false);
        };
        self.confirm_target(&target)?;
        self.begin_low_risk()?;
        self.screen.enter_box(&bar)?;
        self.mark_sent()?;
        self.plan_again()?;
        self.select_all(&target)?;
        let focus = self.focused(&target)?;
        if focus.is_none_or(|f| f.control.class_name != bar.class_name) {
            return Ok(false);
        }
        if let Some(orders) = &mut self.orders {
            // Rust made this address from the user's words.
            *orders += &format!("\n{url}");
        }
        let _ = self.type_text(&target, url)?;
        self.plan_again()?;
        let typed = self.screen.focused_text(id)?.unwrap_or_default();
        // The bar adds a guess at the end, which would be another page.
        if typed.trim_start_matches("https://") != url.trim_start_matches("https://") {
            return Ok(false);
        }
        let _ = self.press(&target, &parse_keys("enter")?)?;
        self.plan_again()?;
        Ok(true)
    }

    // ----- Videos -----

    fn play(&mut self, words: &str, open: Option<WindowId>, other: bool) -> Result<Here> {
        let old = match open {
            Some(id) => self.links(id)?.1,
            None => Vec::new(),
        };
        let id = match open {
            Some(id) => {
                self.show(id)?;
                let shown = self
                    .address(id)?
                    .is_some_and(|url| context::shows_results(&url, words));
                if shown {
                    id
                } else if self.results_here(id, words)? {
                    // The old list may still be there for a moment.
                    self.await_other_links(id, &old)?;
                    id
                } else {
                    self.open_results(words)?
                }
            }
            None => self.open_results(words)?,
        };
        self.plan_again()?;
        let (snapshot, links) = self.calm_links(id)?;
        if links.is_empty() {
            return Ok(Here::Look(id));
        }
        if self.watched.words != words {
            self.watched = Watched {
                words: words.to_string(),
                titles: Vec::new(),
            };
        }
        let videos: Vec<Video> = links.iter().map(|link| link.video.clone()).collect();
        let seen = if other {
            self.watched.titles.clone()
        } else {
            Vec::new()
        };
        match context::choose(words, &videos, &seen) {
            Some(at) => self.start_video(id, &links[at]).map(Here::Finished),
            None => Ok(Here::Finished(Outcome::Choices {
                message: format!("Nothing here is clearly \"{words}\". Which one do you want?"),
                controls: links
                    .iter()
                    .take(CHOICES)
                    .map(|link| link.control.clone())
                    .collect(),
                snapshot: Box::new(snapshot),
            })),
        }
    }

    fn pick(&mut self, nth: Nth, id: WindowId) -> Result<Here> {
        self.show(id)?;
        let (_, links) = self.calm_links(id)?;
        let link = match nth {
            Nth::At(at) => links.get(at),
            Nth::Last => links.last(),
        };
        match link {
            Some(link) => self.start_video(id, link).map(Here::Finished),
            None if links.is_empty() => Ok(Here::Look(id)),
            None => Err(Error::failed(format!(
                "I see only {} videos here.",
                links.len()
            ))),
        }
    }

    /// The results in the tab that is open: with the search box of the page,
    /// or with their address.
    fn results_here(&mut self, id: WindowId, words: &str) -> Result<bool> {
        if self.search_in(id, words)? && self.await_results(id, words)? {
            return Ok(true);
        }
        self.plan_again()?;
        let Command::OpenUrl(url) = plan::search_on("youtube", words) else {
            return Ok(false);
        };
        Ok(self.go_to(id, &url)? && self.await_results(id, words)?)
    }

    /// The results in the user's browser.
    fn open_results(&mut self, words: &str) -> Result<WindowId> {
        self.plan_again()?;
        let _ = self.dispatch(&plan::search_on("youtube", words), None)?;
        let end = Instant::now() + OPEN_LIMIT;
        loop {
            stop::check()?;
            if let Some(id) = window::foreground()
                && self
                    .address(id)?
                    .is_some_and(|url| context::shows_results(&url, words))
            {
                return Ok(id);
            }
            if Instant::now() >= end {
                return Err(Error::failed(
                    "I asked your browser for YouTube, but I cannot see the results. Is there \
                     an internet connection?",
                ));
            }
            stop::sleep(Duration::from_millis(150))?;
        }
    }

    fn await_results(&mut self, id: WindowId, words: &str) -> Result<bool> {
        let found = stop::wait_for(OPEN_LIMIT, || {
            let url = self.address(id)?;
            stop::sleep(Duration::from_millis(100))?;
            Ok(url
                .filter(|url| context::shows_results(url, words))
                .map(|_| ()))
        })?;
        Ok(found.is_some())
    }

    /// The links to videos that can be watched for free. Films to buy or
    /// rent, Shorts and advertisements look different and are left out.
    fn links(&mut self, id: WindowId) -> Result<(Snapshot, Vec<Link>)> {
        let snapshot = self.screen.find(id, Wanted::Id("video-title"))?;
        let list: Vec<&Control> = snapshot
            .controls
            .iter()
            .filter(|c| c.kind == "Hyperlink" && c.enabled && !c.name.trim().is_empty())
            .collect();
        let addresses = self.screen.values(list.iter().map(|c| c.id).collect())?;
        let links = list
            .into_iter()
            .filter_map(|control| {
                let url = Url::parse(addresses.get(&control.id)?).ok()?;
                context::video_id(&url)?;
                Some(Link {
                    video: context::read_video(&control.name),
                    url,
                    control: control.clone(),
                })
            })
            .collect();
        Ok((snapshot, links))
    }

    fn await_other_links(&mut self, id: WindowId, old: &[Link]) -> Result<()> {
        stop::wait_for(Duration::from_secs(5), || {
            let (_, now) = self.links(id)?;
            stop::sleep(Duration::from_millis(100))?;
            let same = now.first().map(|l| &l.url) == old.first().map(|l| &l.url);
            let is_new = if now.is_empty() {
                self.says_nothing_found(id)?
            } else {
                !same
            };
            Ok(is_new.then_some(()))
        })?;
        Ok(())
    }

    /// The words of YouTube in English. In another language it only takes
    /// longer to see that nothing comes.
    fn says_nothing_found(&mut self, id: WindowId) -> Result<bool> {
        let snapshot = self.screen.find(id, Wanted::Name("No results found"))?;
        Ok(snapshot.controls.iter().any(|c| c.visible))
    }

    /// The list after it stopped growing.
    fn calm_links(&mut self, id: WindowId) -> Result<(Snapshot, Vec<Link>)> {
        let end = Instant::now() + Duration::from_secs(8);
        let mut count = 0;
        let mut since = Instant::now();
        loop {
            let (snapshot, links) = self.links(id)?;
            if links.len() != count {
                count = links.len();
                since = Instant::now();
            }
            let calm = count > 0 && since.elapsed() >= CALM;
            let empty = count == 0 && self.says_nothing_found(id)?;
            if calm || empty || Instant::now() >= end {
                return Ok((snapshot, links));
            }
            stop::sleep(Duration::from_millis(120))?;
        }
    }

    /// Open one video and look whether it really plays.
    fn start_video(&mut self, id: WindowId, link: &Link) -> Result<Outcome> {
        let title = plain(&link.video.title);
        self.prompt.tell(&Status::Step(format!("play \"{title}\"")));
        let target = self.target(Some(id))?;
        self.confirm_target(&target)?;
        self.screen.bring_into_view(&link.control)?;
        stop::sleep(Duration::from_millis(250))?;
        // The page moved, so look again.
        let (_, links) = self.links(id)?;
        let now = links
            .into_iter()
            .find(|l| l.url == link.url && l.control.name == link.control.name)
            .ok_or_else(|| Error::failed("the list of videos changed. Please say it again."))?;
        let page = self.address(id)?.ok_or_else(expired)?;
        let verdict = safety::check_video(&target, &page, &now.url)?;
        let cleared = verdict.clear(true).ok_or_else(expired)?;
        self.confirm_target(&target)?;
        self.begin_action(cleared)?;
        if self.screen.click(&now.control, &target)? == Clicked::Focused {
            return Err(Error::failed("the video did not open."));
        }
        self.mark_sent()?;
        let wanted = context::video_id(&now.url);
        let opened = stop::wait_for(OPEN_LIMIT, || {
            let url = self.address(id)?;
            stop::sleep(Duration::from_millis(100))?;
            Ok(url
                .filter(|url| context::video_id(url) == wanted)
                .map(|_| ()))
        })?;
        if opened.is_none() {
            return Ok(Outcome::Unconfirmed(format!(
                "I clicked \"{title}\", but I cannot see that it opened."
            )));
        }
        self.remember(Some(id));
        self.watched.titles.push(link.video.title.clone());
        self.see_it_play(id, &title, link.video.minutes)
    }

    fn see_it_play(&mut self, id: WindowId, title: &str, minutes: Option<f32>) -> Result<Outcome> {
        let end = Instant::now() + PLAY_LIMIT;
        let mut helped = false;
        while Instant::now() < end {
            match self.is_playing(id)? {
                Some((true, player)) => {
                    // The player shows the length of what it plays now.
                    let is_ad = self.mode(id)?.ad
                        || minutes.is_some_and(|m| (player.whole as f32) < m * 60.0 * 0.8 - 60.0);
                    let mut text = format!("\"{title}\" is playing on YouTube.");
                    if is_ad {
                        text = format!(
                            "\"{title}\" is open on YouTube. An advertisement plays first."
                        );
                    }
                    if input::read_volume().is_some_and(|v| v.muted || v.level < 0.01) {
                        text += " The sound of the PC is off.";
                    }
                    return Ok(Outcome::Done(text));
                }
                // It waits for a click. Once is enough.
                Some((false, _)) if !helped => {
                    helped = true;
                    self.plan_again()?;
                    self.press_play(id)?;
                }
                _ => stop::sleep(Duration::from_millis(300))?,
            }
        }
        Ok(Outcome::Unconfirmed(format!(
            "\"{title}\" is open on YouTube, but I cannot see it playing. Please check."
        )))
    }

    fn player(&mut self, id: WindowId) -> Result<Option<Player>> {
        let snapshot = self.screen.find(id, Wanted::Class("ytp-time-"))?;
        let time = snapshot
            .controls
            .iter()
            .find_map(|c| context::read_time(&c.name));
        Ok(time.map(|(past, whole)| Player { past, whole }))
    }

    /// What the big player of the page says about itself.
    fn mode(&mut self, id: WindowId) -> Result<Mode> {
        let snapshot = self.screen.find(id, Wanted::Class("html5-video-player"))?;
        let player = snapshot
            .controls
            .iter()
            .find(|c| c.automation_id == "movie_player");
        Ok(player
            .map(|c| context::read_mode(&c.class_name))
            .unwrap_or_default())
    }

    /// Does the video play? The clock of the player proves it, but the page
    /// stops the clock when it hides its buttons. Then the player itself says
    /// it, or Windows, because the browser tells it. `None`: there is no
    /// player, or nothing is clear.
    fn is_playing(&mut self, id: WindowId) -> Result<Option<(bool, Player)>> {
        let Some(first) = self.player(id)? else {
            return Ok(None);
        };
        let mut state = None;
        let moved = stop::wait_for(TICK, || {
            let now = self.player(id)?;
            if now.is_some_and(|now| now != first) {
                return Ok(now);
            }
            state = match self.mode(id)?.playing {
                None => media::state_of(&window::title(id), &media::list()),
                known => known,
            };
            stop::sleep(Duration::from_millis(100))?;
            // It says so from the first moment, so give the clock its time.
            Ok(None)
        })?;
        if let Some(now) = moved {
            return Ok(Some((true, now)));
        }
        Ok(state.or(self.button_says(id)?).map(|state| (state, first)))
    }

    /// The button shows "Play" while the video stands still.
    fn button_says(&mut self, id: WindowId) -> Result<Option<bool>> {
        let snapshot = self.screen.find(id, Wanted::Class("ytp-play-button"))?;
        let name = snapshot.controls.first().map(|c| c.name.to_lowercase());
        Ok(name.filter(|name| name.starts_with("play")).map(|_| false))
    }

    /// The button for playing and pausing.
    fn press_play(&mut self, id: WindowId) -> Result<()> {
        let target = self.target(Some(id))?;
        let page = self.address(id)?.ok_or_else(expired)?;
        let _ = safety::check_video(&target, &page, &page)?;
        let snapshot = self.screen.find(id, Wanted::Class("ytp-play-button"))?;
        let button = snapshot
            .controls
            .iter()
            .find(|c| c.kind == "Button" && c.enabled)
            .ok_or_else(|| Error::failed("I cannot see the button of the player."))?;
        self.confirm_target(&target)?;
        self.begin_action(Verdict::LOW.clear(true).ok_or_else(expired)?)?;
        let _ = self.screen.click(button, &target)?;
        self.mark_sent()
    }

    fn set_playing(&mut self, id: WindowId, wanted: bool) -> Result<Here> {
        if self.player(id)?.is_none() {
            return Ok(Here::Usual);
        }
        let playing = match self.mode(id)?.playing {
            Some(playing) => playing,
            // If nothing is clear, then the button does not say "Play".
            None => self.is_playing(id)?.is_none_or(|(playing, _)| playing),
        };
        let word = if wanted { "playing" } else { "paused" };
        if playing == wanted {
            return Ok(Here::Finished(Outcome::Done(format!(
                "The video is already {word}."
            ))));
        }
        self.show(id)?;
        self.press_play(id)?;
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            let now = match self.mode(id)?.playing {
                None => self.is_playing(id)?.map(|(playing, _)| playing),
                known => known,
            };
            if now == Some(wanted) {
                return Ok(Here::Finished(Outcome::Done(format!(
                    "The video is {word}."
                ))));
            }
            stop::sleep(Duration::from_millis(100))?;
        }
        Ok(Here::Finished(Outcome::Unconfirmed(format!(
            "I pressed the button, but I cannot see that the video is {word}."
        ))))
    }

    /// The user picked a video from the numbered list.
    pub(super) fn picked_video(
        &mut self,
        snapshot: &Snapshot,
        control: &Control,
    ) -> Result<Option<Outcome>> {
        if control.automation_id != "video-title" {
            return Ok(None);
        }
        let id = snapshot.window.id;
        let (_, links) = self.links(id)?;
        match links.iter().find(|l| l.control.name == control.name) {
            Some(link) => self.start_video(id, link).map(Some),
            None => Ok(None),
        }
    }
}
