//! Reads and uses controls through UI Automation, on one dedicated COM
//! thread. Only plain data leaves that thread. If an app freezes the thread,
//! it is abandoned and a new one starts, so Hukum never freezes with it.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use uiautomation::patterns::{
    UIExpandCollapsePattern, UIInvokePattern, UIScrollItemPattern, UIScrollPattern,
    UISelectionItemPattern, UISelectionPattern, UITextPattern, UITogglePattern, UIValuePattern,
};
use uiautomation::types::{
    ExpandCollapseState, Point, PropertyConditionFlags, ScrollAmount, TextPatternRangeEndpoint,
    TextUnit, TreeScope, UIProperty,
};
use uiautomation::{UIAutomation, UIElement};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Accessibility::{CUIAutomation8, IUIAutomation, IUIAutomation2};
use windows::core::Interface;

use crate::commands::Direction;
use crate::safety;
use crate::stop;
use crate::types::{
    Ability, Bounds, Control, ControlId, Error, Focus, Result, Snapshot, WindowId, WindowInfo,
};
use crate::window;

/// Stop reading after this and use what was found.
pub const READ_LIMIT: Duration = Duration::from_millis(1500);
/// Extra time for the last call to return before the thread is abandoned.
const GRACE: Duration = Duration::from_millis(150);
const ACT_LIMIT: Duration = Duration::from_secs(3);
/// UI Automation's word for "do not move this way".
const SAME: f64 = -1.0;
const MAX_CONTROLS: usize = 5000;
const MAX_TEXT: i32 = 200_000;
/// Enough of a page to answer a question about it.
const PAGE_TEXT: i32 = 20_000;
/// With less than this, most of the page is something else than text.
const SHORT_PAGE: usize = 200;
/// How many characters `text_before_caret` looks at.
pub const BEFORE_CARET: i32 = 64;

/// What `Screen::find` looks for.
#[derive(Debug, Clone, Copy)]
pub enum Wanted {
    /// The automation ID. In a web page this is the ID of the element.
    Id(&'static str),
    /// A part of the class name.
    Class(&'static str),
    /// The whole name.
    Name(&'static str),
}

type UiaResult<T> = uiautomation::Result<T>;
type Job = Box<dyn FnOnce(&mut Worker) + Send>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clicked {
    /// Done through UI Automation.
    Sent(Ability),
    /// The control is a text box, so it was given the keyboard.
    Focused,
    /// UI Automation cannot click this. A mouse click is needed here.
    NeedsMouse(i32, i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scrolled {
    Moved,
    AtEnd,
    /// The app accepted it but has not reported a new position. Do not send
    /// it again, or the page would scroll twice.
    Sent,
    /// Nothing here supports UI Automation scrolling.
    NeedsWheel,
}

pub struct Screen {
    jobs: Sender<Job>,
    next_id: u64,
    /// Browser processes that already show their page contents.
    awake: HashSet<u32>,
}

impl Screen {
    pub fn new() -> Result<Self> {
        Ok(Self {
            jobs: start_worker()?,
            next_id: 1,
            awake: HashSet::new(),
        })
    }

    /// Read the target window and any dialog or menu it owns.
    pub fn read(&mut self, target: WindowId) -> Result<Snapshot> {
        let mut snapshot = self.read_once(target)?;
        // Chrome and apps built on it only expose the page after the first
        // request, so ask again until it appears. Once per process.
        let pid = snapshot.window.pid;
        if snapshot.window.class_name.starts_with("Chrome_WidgetWin") && !self.awake.contains(&pid)
        {
            let end = Instant::now() + READ_LIMIT;
            while !shows_page(&snapshot) && Instant::now() < end {
                stop::sleep(Duration::from_millis(100))?;
                snapshot = self.read_once(target)?;
            }
            if shows_page(&snapshot) {
                self.awake.insert(pid);
            }
        }
        Ok(snapshot)
    }

    fn read_once(&mut self, target: WindowId) -> Result<Snapshot> {
        let info = window::describe(target)?;
        let id = self.next_id;
        self.next_id += 1;
        let start = Instant::now();
        let mut roots = vec![target];
        roots.extend(window::owned_by(target));

        let found = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::clone(&found);
        let finished = self.run(READ_LIMIT + GRACE, move |worker| {
            worker.read(id, &roots, start + READ_LIMIT, &shared)
        })?;
        let controls = std::mem::take(&mut *found.lock().unwrap_or_else(|p| p.into_inner()));
        Ok(Snapshot {
            id,
            window: info,
            controls,
            complete: finished.unwrap_or(false),
            took: start.elapsed(),
        })
    }

    /// Only the controls that fit, without reading the whole window. A big web
    /// page has thousands of controls, and this asks for a few.
    pub fn find(&mut self, target: WindowId, what: Wanted) -> Result<Snapshot> {
        let info = window::describe(target)?;
        let id = self.next_id;
        self.next_id += 1;
        let start = Instant::now();
        let found = self.run(READ_LIMIT + GRACE, move |worker| {
            worker.find(id, target, what).ok()
        })?;
        Ok(Snapshot {
            id,
            window: info,
            complete: matches!(found, Some(Some(_))),
            controls: found.flatten().unwrap_or_default(),
            took: start.elapsed(),
        })
    }

    /// The address of the web page in this window, from the page itself. A
    /// title can say anything.
    pub fn page_url(&mut self, target: WindowId) -> Result<Option<url::Url>> {
        let address = self
            .run(READ_LIMIT, move |worker| {
                worker.page_address(target).ok().flatten()
            })?
            .flatten();
        Ok(address.and_then(|address| url::Url::parse(&address).ok()))
    }

    /// All text of the page or document in this window, also what is further
    /// down. `None`: the window has none, or does not tell.
    pub fn page_text(&mut self, target: WindowId) -> Result<Option<String>> {
        let text = self
            .run(READ_LIMIT, move |worker| {
                worker.page_text(target).ok().flatten()
            })?
            .flatten();
        Ok(text.filter(|text| !is_short(text)))
    }

    /// What the user wrote into the boxes of the page, and all text of a short
    /// page, also what is not visible now.
    pub fn page_notes(&mut self, target: WindowId) -> Result<String> {
        let notes = self.run(READ_LIMIT, move |worker| {
            let text = worker.page_text(target).ok().flatten();
            let text = text.filter(|text| is_short(text)).unwrap_or_default();
            let boxes = worker.page_boxes(target).unwrap_or_default();
            [boxes, vec![text.trim().to_string()]].concat().join("\n")
        })?;
        Ok(notes.unwrap_or_default().trim().to_string())
    }

    /// What this window or one of its menus has on top at this point. `None`:
    /// nothing is known, or something else is there, such as Hukum's own bar.
    pub fn on_top(&mut self, target: WindowId, x: i32, y: i32) -> Result<Option<Control>> {
        if !window::is_at_point(target, x, y) {
            return Ok(None);
        }
        Ok(self
            .run(READ_LIMIT, move |worker| worker.on_top(x, y).ok())?
            .flatten())
    }

    pub fn click(&mut self, control: &Control, window: &WindowInfo) -> Result<Clicked> {
        let control = control.clone();
        // Invoking a file in File Explorer would open it, and that could run
        // a program. So files are only selected, like one mouse click.
        let select_only = safety::is_file_row(window, &control);
        self.run(ACT_LIMIT, move |worker| worker.click(&control, select_only))?
            // Some apps only answer once the dialog they opened is closed.
            // The later check decides whether it worked.
            .unwrap_or(Ok(Clicked::Sent(Ability::Invoke)))
    }

    /// Give a text box the keyboard and select what is in it, so that new
    /// text takes its place.
    pub fn enter_box(&mut self, control: &Control) -> Result<()> {
        let control = control.clone();
        self.run(ACT_LIMIT, move |worker| worker.enter_box(&control))?
            .unwrap_or(Ok(()))
    }

    /// Scroll until this control can be seen. It has a new place then, so
    /// read it again.
    pub fn bring_into_view(&mut self, control: &Control) -> Result<()> {
        let id = control.id;
        self.run(ACT_LIMIT, move |worker| {
            if let Some(element) = worker.live(id) {
                let _ = element
                    .get_pattern::<UIScrollItemPattern>()
                    .and_then(|p| p.scroll_into_view());
            }
        })?;
        Ok(())
    }

    /// The control with the keyboard, if it is inside the target window.
    pub fn focus(&mut self, target: WindowId) -> Result<Option<Focus>> {
        Ok(self
            .run(READ_LIMIT, move |worker| {
                worker.focus(target).ok().flatten()
            })?
            .flatten())
    }

    /// Text of the focused control. Kept in memory only, and never read from
    /// a password field.
    pub fn focused_text(&mut self, target: WindowId) -> Result<Option<String>> {
        Ok(self
            .run(READ_LIMIT, move |worker| {
                worker.focused_text(target).ok().flatten()
            })?
            .flatten())
    }

    /// The text just before the typing mark, if the app shows it.
    pub fn text_before_caret(&mut self, target: WindowId) -> Result<Option<String>> {
        Ok(self
            .run(READ_LIMIT, move |worker| {
                worker.text_before_caret(target).ok().flatten()
            })?
            .flatten())
    }

    /// Fill an empty text box in one step. False means "use the keyboard".
    pub fn set_empty_text(&mut self, target: WindowId, text: &str) -> Result<bool> {
        let text = text.to_string();
        self.run(ACT_LIMIT, move |worker| {
            worker.set_empty_text(target, &text)
        })?
        .unwrap_or_else(|| {
            Err(Error::failed(
                "the app did not answer. Check whether the text appeared.",
            ))
        })
    }

    /// What text boxes and lists show now. Password fields are left out.
    pub fn values(&mut self, ids: Vec<ControlId>) -> Result<HashMap<ControlId, String>> {
        Ok(self
            .run(READ_LIMIT, move |worker| worker.values(&ids))?
            .unwrap_or_default())
    }

    /// `over` limits it to that control or what is around it, if possible.
    pub fn scroll(
        &mut self,
        snapshot: &Snapshot,
        direction: Direction,
        over: Option<&Control>,
    ) -> Result<Scrolled> {
        self.scroll_by(snapshot, direction, over, false)
    }

    /// To the top or the bottom of the biggest part that can scroll.
    pub fn scroll_to_end(&mut self, snapshot: &Snapshot, direction: Direction) -> Result<Scrolled> {
        self.scroll_by(snapshot, direction, None, true)
    }

    fn scroll_by(
        &mut self,
        snapshot: &Snapshot,
        direction: Direction,
        over: Option<&Control>,
        to_end: bool,
    ) -> Result<Scrolled> {
        let mut areas: Vec<&Control> = snapshot
            .controls
            .iter()
            .filter(|c| c.visible && c.can(Ability::Scroll))
            .collect();
        areas.sort_by_key(|c| std::cmp::Reverse(c.bounds.area()));
        if let Some(over) = over {
            let (x, y) = over.bounds.center();
            let around = |c: &Control| {
                let b = &c.bounds;
                (b.left..b.right).contains(&x) && (b.top..b.bottom).contains(&y)
            };
            // The smallest area around the control first.
            areas.retain(|c| around(c));
            areas.reverse();
        }
        let ids: Vec<ControlId> = areas.iter().map(|c| c.id).collect();
        let result = self.run(ACT_LIMIT, move |worker| {
            worker.scroll(&ids, direction, to_end)
        })?;
        // No answer in time: it may still happen, so do not repeat it.
        Ok(result.unwrap_or(Scrolled::Sent))
    }

    /// Run work on the UI Automation thread. `None` means it took too long.
    /// Esc ends the wait at once.
    fn run<T: Send + 'static>(
        &mut self,
        limit: Duration,
        work: impl FnOnce(&mut Worker) -> T + Send + 'static,
    ) -> Result<Option<T>> {
        let (tx, rx) = mpsc::channel();
        let job: Job = Box::new(move |worker| {
            let _ = tx.send(work(worker));
        });
        if let Err(mpsc::SendError(job)) = self.jobs.send(job) {
            self.jobs = start_worker()?;
            let _ = self.jobs.send(job);
        }
        let end = Instant::now() + limit;
        loop {
            if let Err(stopped) = stop::check() {
                self.jobs = start_worker()?;
                return Err(stopped);
            }
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(value) => return Ok(Some(value)),
                Err(RecvTimeoutError::Timeout) if Instant::now() < end => {}
                Err(_) => {
                    self.jobs = start_worker()?;
                    return Ok(None);
                }
            }
        }
    }
}

/// Is there anything inside a web page?
fn shows_page(snapshot: &Snapshot) -> bool {
    snapshot.controls.iter().any(|c| {
        c.parent
            .is_some_and(|p| snapshot.controls[p].kind == "Document")
    })
}

fn start_worker() -> Result<Sender<Job>> {
    let failed = || Error::failed("Windows UI Automation did not start. Restart Hukum.");
    let (jobs, inbox) = mpsc::channel::<Job>();
    let (tx, ready) = mpsc::channel();
    std::thread::Builder::new()
        .name("hukum-uia".into())
        .spawn(move || {
            let mut worker = match Worker::new() {
                Ok(worker) => {
                    let _ = tx.send(true);
                    worker
                }
                Err(_) => {
                    let _ = tx.send(false);
                    return;
                }
            };
            while let Ok(job) = inbox.recv() {
                job(&mut worker);
            }
        })
        .map_err(|_| failed())?;
    match ready.recv_timeout(Duration::from_secs(5)) {
        Ok(true) => Ok(jobs),
        _ => Err(failed()),
    }
}

/// Lives on the UI Automation thread and is the only owner of its objects.
fn is_short(text: &str) -> bool {
    text.trim().chars().count() < SHORT_PAGE
}

struct Worker {
    automation: UIAutomation,
    /// Elements of the newest snapshot. Older IDs have expired.
    snapshot: u64,
    elements: Vec<UIElement>,
}

const CACHED: &[UIProperty] = &[
    UIProperty::Name,
    UIProperty::ControlType,
    UIProperty::IsEnabled,
    UIProperty::IsOffscreen,
    UIProperty::BoundingRectangle,
    UIProperty::IsPassword,
    UIProperty::HasKeyboardFocus,
    UIProperty::AutomationId,
    UIProperty::ClassName,
    UIProperty::FrameworkId,
    UIProperty::IsInvokePatternAvailable,
    UIProperty::IsValuePatternAvailable,
    UIProperty::IsTogglePatternAvailable,
    UIProperty::IsSelectionItemPatternAvailable,
    UIProperty::IsExpandCollapsePatternAvailable,
    UIProperty::IsScrollPatternAvailable,
    UIProperty::ToggleToggleState,
    UIProperty::SelectionItemIsSelected,
    UIProperty::ExpandCollapseExpandCollapseState,
];

impl Worker {
    fn new() -> UiaResult<Self> {
        let automation: IUIAutomation = unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let automation: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_ALL)?;
            // Without this, one call to a frozen app can block for a minute.
            if let Ok(timeouts) = automation.cast::<IUIAutomation2>() {
                let _ = timeouts.SetConnectionTimeout(1000);
                let _ = timeouts.SetTransactionTimeout(1000);
            }
            automation
        };
        Ok(Self {
            automation: automation.into(),
            snapshot: 0,
            elements: Vec::new(),
        })
    }

    fn cache(&self) -> UiaResult<uiautomation::core::UICacheRequest> {
        let cache = self.automation.create_cache_request()?;
        for property in CACHED {
            cache.add_property(*property)?;
        }
        Ok(cache)
    }

    /// Returns true if everything was read before the time limit.
    fn read(
        &mut self,
        id: u64,
        roots: &[WindowId],
        end: Instant,
        found: &Mutex<Vec<Control>>,
    ) -> bool {
        self.snapshot = id;
        self.elements.clear();
        self.read_tree(id, roots, end, found).unwrap_or(false)
    }

    fn read_tree(
        &mut self,
        id: u64,
        roots: &[WindowId],
        end: Instant,
        found: &Mutex<Vec<Control>>,
    ) -> UiaResult<bool> {
        let cache = self.cache()?;
        let condition = self.automation.get_control_view_condition()?;
        let mut queue: VecDeque<(UIElement, Option<usize>)> = VecDeque::new();
        for &root in roots {
            let handle = HWND(root as *mut _).into();
            if let Ok(element) = self.automation.element_from_handle(handle) {
                queue.push_back((element, None));
            }
        }
        let mut complete = !queue.is_empty();
        // A pop-up can be listed inside its window and also on its own.
        let mut seen = HashSet::new();
        // Level by level, so toolbars and menus come before deep content.
        while let Some((element, parent)) = queue.pop_front() {
            if Instant::now() >= end || self.elements.len() >= MAX_CONTROLS {
                return Ok(false);
            }
            let Ok(children) =
                element.find_all_build_cache(TreeScope::Children, &condition, &cache)
            else {
                complete = false;
                continue;
            };
            for child in children {
                if child.get_runtime_id().is_ok_and(|id| !seen.insert(id)) {
                    continue;
                }
                let index = self.elements.len();
                let control = to_control(
                    &child,
                    ControlId {
                        snapshot: id,
                        index,
                    },
                    parent,
                );
                // A hidden list or page has nothing to click inside it, but
                // layout groups are sometimes marked hidden by mistake.
                let look_inside = control.visible
                    || matches!(
                        control.kind.as_str(),
                        "Pane" | "Group" | "Custom" | "Window"
                    );
                found
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .push(control);
                self.elements.push(child.clone());
                if look_inside {
                    queue.push_back((child, Some(index)));
                }
            }
        }
        Ok(complete)
    }

    fn on_top(&self, x: i32, y: i32) -> UiaResult<Control> {
        let element = self
            .automation
            .element_from_point_build_cache(Point::new(x, y), &self.cache()?)?;
        let id = ControlId {
            snapshot: self.snapshot,
            index: usize::MAX,
        };
        Ok(to_control(&element, id, None))
    }

    fn find(&mut self, id: u64, target: WindowId, what: Wanted) -> UiaResult<Vec<Control>> {
        self.snapshot = id;
        self.elements.clear();
        let (property, text, flags) = match what {
            Wanted::Id(text) => (UIProperty::AutomationId, text, None),
            Wanted::Name(text) => (UIProperty::Name, text, None),
            Wanted::Class(text) => (
                UIProperty::ClassName,
                text,
                Some(PropertyConditionFlags::MatchSubstring),
            ),
        };
        let fits = self
            .automation
            .create_property_condition(property, text.into(), flags)?;
        let root = self
            .automation
            .element_from_handle(HWND(target as *mut _).into())?;
        self.elements = root.find_all_build_cache(TreeScope::Descendants, &fits, &self.cache()?)?;
        self.elements.truncate(MAX_CONTROLS);
        let seen = self.elements.iter().enumerate();
        Ok(seen
            .map(|(index, element)| {
                let id = ControlId {
                    snapshot: id,
                    index,
                };
                to_control(element, id, None)
            })
            .collect())
    }

    fn page_address(&self, target: WindowId) -> UiaResult<Option<String>> {
        let page = self.front_page(target)?;
        Ok(page.and_then(|page| page.get_pattern::<UIValuePattern>().ok()?.get_value().ok()))
    }

    fn page_text(&self, target: WindowId) -> UiaResult<Option<String>> {
        let Some(page) = self.front_page(target)? else {
            return Ok(None);
        };
        let range = page.get_pattern::<UITextPattern>()?.get_document_range()?;
        Ok(Some(range.get_text(PAGE_TEXT)?))
    }

    fn page_boxes(&self, target: WindowId) -> UiaResult<Vec<String>> {
        const MOST: usize = 40;
        let Some(page) = self.front_page(target)? else {
            return Ok(Vec::new());
        };
        let is_box = self.automation.create_property_condition(
            UIProperty::ControlType,
            (uiautomation::types::ControlType::Edit as i32).into(),
            None,
        )?;
        let boxes = page.find_all(TreeScope::Descendants, &is_box)?;
        let line = |element: &UIElement| {
            // If Windows cannot say, treat it as a password field.
            if element.is_password().unwrap_or(true) {
                return None;
            }
            let name = element.get_name().ok()?;
            let value = element
                .get_pattern::<UIValuePattern>()
                .ok()?
                .get_value()
                .ok()?;
            let value = if value.is_empty() { "(empty)" } else { &value };
            Some(format!("The box \"{}\" contains: {value}", name.trim()))
        };
        Ok(boxes.iter().take(MOST).filter_map(line).collect())
    }

    fn front_page(&self, target: WindowId) -> UiaResult<Option<UIElement>> {
        let is_page = self.automation.create_property_condition(
            UIProperty::ControlType,
            (uiautomation::types::ControlType::Document as i32).into(),
            None,
        )?;
        let root = self
            .automation
            .element_from_handle(HWND(target as *mut _).into())?;
        let pages = root.find_all_build_cache(TreeScope::Descendants, &is_page, &self.cache()?)?;
        // A page can contain others, such as advertisements. It comes first.
        Ok(pages
            .into_iter()
            .find(|page| !page.is_cached_offscreen().unwrap_or(true)))
    }

    /// Get the live element, and confirm it is still what the user saw.
    fn confirm(&self, seen: &Control) -> Result<(UIElement, Control)> {
        let changed = || {
            Error::failed(format!(
                "the screen changed, so \"{}\" was not clicked. Try again.",
                seen.name
            ))
        };
        if seen.id.snapshot != self.snapshot {
            return Err(changed());
        }
        let element = self.elements.get(seen.id.index).ok_or_else(changed)?;
        let fresh = self
            .cache()
            .and_then(|cache| element.build_updated_cache(&cache))
            .map_err(|_| changed())?;
        let now = to_control(&fresh, seen.id, seen.parent);
        if now.name != seen.name || now.kind != seen.kind || !now.visible {
            return Err(changed());
        }
        if !now.bounds.is_near(&seen.bounds, 4) {
            return Err(changed());
        }
        if !now.enabled {
            return Err(Error::failed(format!(
                "\"{}\" is greyed out right now, so it cannot be clicked.",
                seen.name
            )));
        }
        if now.is_password {
            return Err(Error::refused(
                "this is a password field. Please use it yourself.",
            ));
        }
        Ok((element.clone(), now))
    }

    fn click(&self, seen: &Control, select_only: bool) -> Result<Clicked> {
        let (element, now) = self.confirm(seen)?;
        let failed = |_| {
            Error::failed(format!(
                "the app did not accept the click on \"{}\". Try again.",
                seen.name
            ))
        };
        if matches!(now.kind.as_str(), "Edit" | "Document") {
            element.set_focus().map_err(failed)?;
            if now.framework == "Chrome" && self.outside_web_page(&element) {
                // A real click on the address bar selects the old address.
                // Without this, new text would be added to it.
                let _ = element
                    .get_pattern::<UITextPattern>()
                    .and_then(|p| p.get_document_range())
                    .and_then(|range| range.select());
            }
            return Ok(Clicked::Focused);
        }
        let expands_first = matches!(now.kind.as_str(), "MenuItem" | "ComboBox");
        let order: &[Ability] = if select_only {
            &[Ability::Select]
        } else if expands_first {
            &[
                Ability::Expand,
                Ability::Invoke,
                Ability::Toggle,
                Ability::Select,
            ]
        } else {
            &[
                Ability::Invoke,
                Ability::Toggle,
                Ability::Select,
                Ability::Expand,
            ]
        };
        let Some(ability) = order.iter().copied().find(|a| now.can(*a)) else {
            let (x, y) = match element.get_clickable_point() {
                Ok(Some(point)) => (point.get_x(), point.get_y()),
                _ => now.bounds.center(),
            };
            return Ok(Clicked::NeedsMouse(x, y));
        };
        match ability {
            Ability::Invoke => element
                .get_pattern::<UIInvokePattern>()
                .and_then(|p| p.invoke()),
            Ability::Toggle => element
                .get_pattern::<UITogglePattern>()
                .and_then(|p| p.toggle()),
            Ability::Select => element
                .get_pattern::<UISelectionItemPattern>()
                .and_then(|p| p.select()),
            _ => element
                .get_pattern::<UIExpandCollapsePattern>()
                .and_then(|p| match p.get_state()? {
                    ExpandCollapseState::Collapsed => p.expand(),
                    ExpandCollapseState::LeafNode => {
                        element.get_pattern::<UIInvokePattern>()?.invoke()
                    }
                    _ => p.collapse(),
                }),
        }
        .map_err(failed)?;
        Ok(Clicked::Sent(ability))
    }

    fn live(&self, id: ControlId) -> Option<&UIElement> {
        self.elements
            .get(id.index)
            .filter(|_| id.snapshot == self.snapshot)
    }

    fn enter_box(&self, seen: &Control) -> Result<()> {
        let (element, _) = self.confirm(seen)?;
        element
            .set_focus()
            .map_err(|_| Error::failed("the search box did not take the keyboard."))?;
        let _ = element
            .get_pattern::<UITextPattern>()
            .and_then(|p| p.get_document_range())
            .and_then(|range| range.select());
        Ok(())
    }

    /// True for the browser's own controls, such as the address bar.
    fn outside_web_page(&self, element: &UIElement) -> bool {
        let Ok(walker) = self.automation.get_control_view_walker() else {
            return false;
        };
        let mut current = element.clone();
        for _ in 0..40 {
            let Ok(parent) = walker.get_parent(&current) else {
                return true;
            };
            if parent
                .get_control_type()
                .is_ok_and(|kind| kind == uiautomation::types::ControlType::Document)
            {
                return false;
            }
            current = parent;
        }
        false
    }

    /// The focused element, but only if it is inside the target window.
    fn focused_in(&self, target: WindowId) -> UiaResult<Option<(UIElement, Vec<String>)>> {
        let element = self
            .automation
            .get_focused_element_build_cache(&self.cache()?)?;
        let walker = self.automation.get_control_view_walker()?;
        let mut ancestors = Vec::new();
        let mut inside = false;
        let mut current = element.clone();
        for _ in 0..40 {
            if let Ok(handle) = current.get_native_window_handle()
                && !handle.is_invalid()
            {
                let handle: HWND = handle.into();
                inside = window::belongs_to(handle.0 as WindowId, target);
                break;
            }
            let Ok(parent) = walker.get_parent(&current) else {
                break;
            };
            for text in [
                parent.get_name(),
                parent.get_classname(),
                parent.get_automation_id(),
            ] {
                ancestors.extend(text.ok().filter(|t| !t.is_empty()));
            }
            current = parent;
        }
        Ok(inside.then_some((element, ancestors)))
    }

    fn focus(&self, target: WindowId) -> UiaResult<Option<Focus>> {
        let Some((element, ancestors)) = self.focused_in(target)? else {
            return Ok(None);
        };
        let control = to_control(
            &element,
            ControlId {
                snapshot: 0,
                index: 0,
            },
            None,
        );
        let is_document = control.kind == "Document";
        let is_web = control.framework == "Chrome";
        // A web page itself is a "document", but typing there means shortcuts.
        let read_only = element
            .get_pattern::<UIValuePattern>()
            .and_then(|p| p.is_readonly())
            .unwrap_or(is_document && is_web);
        Ok(Some(Focus {
            multiline: is_document && !is_web && !read_only,
            element: element.get_runtime_id().unwrap_or_default(),
            control,
            ancestors,
            read_only,
        }))
    }

    fn focused_text(&self, target: WindowId) -> UiaResult<Option<String>> {
        let Some((element, _)) = self.focused_in(target)? else {
            return Ok(None);
        };
        // If Windows cannot say, treat it as a password field.
        if element.is_password().unwrap_or(true) {
            return Ok(None);
        }
        if let Ok(value) = element
            .get_pattern::<UIValuePattern>()
            .and_then(|p| p.get_value())
        {
            return Ok(Some(value));
        }
        let text = element
            .get_pattern::<UITextPattern>()?
            .get_document_range()?
            .get_text(MAX_TEXT)?;
        Ok(Some(text))
    }

    fn text_before_caret(&self, target: WindowId) -> UiaResult<Option<String>> {
        let Some((element, _)) = self.focused_in(target)? else {
            return Ok(None);
        };
        // If Windows cannot say, treat it as a password field.
        if element.is_password().unwrap_or(true) {
            return Ok(None);
        }
        let selected = element.get_pattern::<UITextPattern>()?.get_selection()?;
        let Some(range) = selected.first() else {
            return Ok(None);
        };
        range.move_endpoint_by_unit(
            TextPatternRangeEndpoint::Start,
            TextUnit::Character,
            -BEFORE_CARET,
        )?;
        Ok(Some(range.get_text(MAX_TEXT)?))
    }

    fn values(&self, ids: &[ControlId]) -> HashMap<ControlId, String> {
        let read = |element: &UIElement| -> Option<String> {
            // If Windows cannot say, treat it as a password field.
            if element.is_password().unwrap_or(true) {
                return None;
            }
            let text = element
                .get_pattern::<UIValuePattern>()
                .and_then(|p| p.get_value())
                .ok()
                .filter(|t| !t.is_empty());
            text.or_else(|| {
                let chosen = element
                    .get_pattern::<UISelectionPattern>()
                    .and_then(|p| p.get_selection())
                    .ok()?;
                chosen.first()?.get_name().ok()
            })
        };
        ids.iter()
            .filter(|id| id.snapshot == self.snapshot)
            .filter_map(|id| Some((*id, read(self.elements.get(id.index)?)?)))
            .collect()
    }

    fn set_empty_text(&self, target: WindowId, text: &str) -> Result<bool> {
        let attempt = || -> UiaResult<bool> {
            let Some((element, _)) = self.focused_in(target)? else {
                return Ok(false);
            };
            if element.is_password().unwrap_or(true)
                || element.get_cached_control_type()? != uiautomation::types::ControlType::Edit
            {
                return Ok(false);
            }
            let Ok(value) = element.get_pattern::<UIValuePattern>() else {
                return Ok(false);
            };
            if value.is_readonly()? || !value.get_value()?.is_empty() {
                return Ok(false);
            }
            value.set_value(text)?;
            Ok(true)
        };
        // Never fall back to typing after an error: the text may be there.
        attempt().map_err(|_| {
            Error::failed("the text box did not accept the text. Check it before trying again.")
        })
    }

    fn scroll(&self, ids: &[ControlId], direction: Direction, to_end: bool) -> Scrolled {
        for id in ids.iter().filter(|id| id.snapshot == self.snapshot) {
            let Some(element) = self.elements.get(id.index) else {
                continue;
            };
            let Ok(pattern) = element.get_pattern::<UIScrollPattern>() else {
                continue;
            };
            if !pattern.is_vertically_scrollable().unwrap_or(false) {
                continue;
            }
            let Ok(before) = pattern.get_vertical_scroll_percent() else {
                continue;
            };
            let (amount, at_end) = match direction {
                Direction::Up => (ScrollAmount::LargeDecrement, before <= 0.01),
                Direction::Down => (ScrollAmount::LargeIncrement, before >= 99.99),
            };
            if at_end {
                return Scrolled::AtEnd;
            }
            let sent = match (to_end, direction) {
                (false, _) => pattern.scroll(ScrollAmount::NoAmount, amount),
                (true, Direction::Up) => pattern.set_scroll_percent(SAME, 0.0),
                (true, Direction::Down) => pattern.set_scroll_percent(SAME, 100.0),
            };
            if sent.is_err() {
                continue;
            }
            // Smooth scrolling takes a moment to report a new position.
            for _ in 0..20 {
                let now = pattern.get_vertical_scroll_percent().unwrap_or(before);
                if (now - before).abs() > 0.001 {
                    return Scrolled::Moved;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            return Scrolled::Sent;
        }
        Scrolled::NeedsWheel
    }
}

fn to_control(element: &UIElement, id: ControlId, parent: Option<usize>) -> Control {
    let flag = |p: UIProperty| -> bool {
        element
            .get_cached_property_value(p)
            .ok()
            .and_then(|v| v.try_into().ok())
            .unwrap_or(false)
    };
    let number = |p: UIProperty| -> Option<i32> {
        element
            .get_cached_property_value(p)
            .ok()
            .and_then(|v| v.try_into().ok())
    };
    let mut abilities = Vec::new();
    for (property, ability) in [
        (UIProperty::IsInvokePatternAvailable, Ability::Invoke),
        (UIProperty::IsValuePatternAvailable, Ability::SetValue),
        (UIProperty::IsTogglePatternAvailable, Ability::Toggle),
        (UIProperty::IsSelectionItemPatternAvailable, Ability::Select),
        (
            UIProperty::IsExpandCollapsePatternAvailable,
            Ability::Expand,
        ),
        (UIProperty::IsScrollPatternAvailable, Ability::Scroll),
    ] {
        if flag(property) {
            abilities.push(ability);
        }
    }
    let mut state = String::new();
    if abilities.contains(&Ability::Toggle) {
        state += &format!("toggle{:?} ", number(UIProperty::ToggleToggleState));
    }
    if abilities.contains(&Ability::Select) && flag(UIProperty::SelectionItemIsSelected) {
        state += "selected ";
    }
    if abilities.contains(&Ability::Expand) {
        state += &format!(
            "expand{:?}",
            number(UIProperty::ExpandCollapseExpandCollapseState)
        );
    }
    let bounds = element.get_cached_bounding_rectangle().map_or_else(
        |_| Bounds::default(),
        |r| Bounds {
            left: r.get_left(),
            top: r.get_top(),
            right: r.get_right(),
            bottom: r.get_bottom(),
        },
    );
    Control {
        id,
        parent,
        name: element.get_cached_name().unwrap_or_default(),
        kind: element
            .get_cached_control_type()
            .map_or_else(|_| "Unknown".into(), |kind| format!("{kind:?}")),
        enabled: element.is_cached_enabled().unwrap_or(false),
        visible: !element.is_cached_offscreen().unwrap_or(true) && !bounds.is_empty(),
        bounds,
        abilities,
        is_password: element.is_cached_password().unwrap_or(false),
        focused: element.has_cached_keyboard_focus().unwrap_or(false),
        automation_id: element.get_cached_automation_id().unwrap_or_default(),
        class_name: element.get_cached_classname().unwrap_or_default(),
        framework: element.get_cached_framework_id().unwrap_or_default(),
        state,
    }
}
