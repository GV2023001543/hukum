//! Pictures of the target window, or of a whole screen for the AI on this PC.
//! They stay in memory and are never saved. Two of them tell what an action
//! changed, and a part of one can be looked at more closely. The
//! windows-capture crate uses another version of the windows crate, so only
//! plain numbers and bytes pass between them.

use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use jpeg_encoder::{ColorType, Encoder};
use windows_capture::capture::{Context, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
    MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
};
use windows_capture::window::Window;

use crate::stop;
use crate::types::{Bounds, Error, Result, WindowId};
use crate::window;

/// PRD section 9: the longest side is at most this.
const MAX_SIDE: u32 = 1280;
const QUALITY: u8 = 80;
const LIMIT: Duration = Duration::from_secs(2);
/// Changes are found in squares of this many pixels.
const TILE: u32 = 16;
/// A color is different if one of its parts changed by more than this.
const DIFFERENT: u8 = 24;
/// The blinking line in a text box is thinner and has fewer pixels.
const CARET_WIDTH: i32 = 5;
const CARET_PIXELS: u32 = 90;
/// At the place of a click, less is enough, such as the tick in a box.
const TICK_PIXELS: u32 = 20;
/// What moves by itself is seen in two pictures with this time between them.
const MOVES: Duration = Duration::from_millis(80);

/// One picture, and what is needed to turn a place in it into a place on
/// the screen.
#[derive(Clone)]
pub struct Shot {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The part of the screen in the picture, in real pixels.
    pub region: Bounds,
    /// Where the window was. Its menus can be larger.
    pub window: Bounds,
    /// Picture size divided by screen size.
    pub scale: f64,
    pub monitor: isize,
    pub dpi: u32,
    /// It shows more than the target window, so it never leaves this PC.
    pub whole_screen: bool,
    /// Every pixel, for a closer look.
    pixels: Arc<RawFrame>,
}

/// What is different between two pictures of the same place.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// For each tile, row by row, how many of its pixels are different.
    tiles: Vec<u32>,
    columns: u32,
    region: Bounds,
    /// Screen pixels for one pixel of the picture. Not 1 if they differ.
    size: (f64, f64),
    /// The columns of pixels that changed, from the first to the last.
    width: i32,
}

impl Change {
    /// A person could notice it. The blinking line in a text box is not one.
    pub fn is_real(&self) -> bool {
        self.tiles.iter().sum::<u32>() >= CARET_PIXELS && self.width >= CARET_WIDTH
    }

    /// Nothing is different, except perhaps the blinking line in a text box.
    pub fn is_nothing(&self) -> bool {
        self.width < CARET_WIDTH
    }

    /// How much of the picture changed, from 0 to 1.
    pub fn share(&self) -> f32 {
        let changed = self.tiles.iter().filter(|count| **count > 0).count();
        changed as f32 / self.tiles.len().max(1) as f32
    }

    fn is_at_least(&self, pixels: u32) -> bool {
        self.tiles.iter().sum::<u32>() >= pixels
    }

    /// Without the places that also changed by themselves, such as a video.
    pub fn without(self, restless: &Change) -> Self {
        if self.columns != restless.columns {
            return self;
        }
        self.without_tiles(&restless.tiles_changed())
    }

    /// For each tile, row by row, whether something in it is different.
    pub fn tiles_changed(&self) -> Vec<bool> {
        self.tiles.iter().map(|count| *count > 0).collect()
    }

    /// Without these tiles and the ones next to them.
    pub fn without_tiles(mut self, restless: &[bool]) -> Self {
        if self.tiles.len() != restless.len() {
            return self;
        }
        let (columns, rows) = (
            self.columns as i32,
            self.tiles.len() as i32 / self.columns as i32,
        );
        for (at, tile) in self.tiles.iter_mut().enumerate() {
            let (x, y) = (at as i32 % columns, at as i32 / columns);
            // What moves does not stay inside its old tiles.
            let moves = (-1..=1).any(|dy| {
                (-1..=1).any(|dx| {
                    let (x, y) = (x + dx, y + dy);
                    (0..columns).contains(&x)
                        && (0..rows).contains(&y)
                        && restless[(y * columns + x) as usize]
                })
            });
            if moves {
                *tile = 0;
            }
        }
        self
    }

    /// Only the changes at this place on the screen.
    pub fn within(self, place: &Bounds) -> Self {
        self.only(|tile| tile.overlaps(place))
    }

    /// Only the changes outside of this place on the screen.
    pub fn outside(self, place: &Bounds) -> Self {
        self.only(|tile| !tile.overlaps(place))
    }

    fn only(mut self, keep: impl Fn(&Bounds) -> bool) -> Self {
        let columns = self.columns as usize;
        for at in 0..self.tiles.len() {
            let (x, y) = (at % columns, at / columns);
            if self.tiles[at] > 0 && !keep(&self.tiles_at(x, y, x + 1, y + 1)) {
                self.tiles[at] = 0;
            }
        }
        self
    }

    /// These columns and rows on the screen.
    fn tiles_at(&self, left: usize, top: usize, right: usize, bottom: usize) -> Bounds {
        let at = |tile: usize, start: i32, size: f64, end: i32| {
            let at = f64::from(start) + tile as f64 * f64::from(TILE) * size;
            (at.round() as i32).min(end)
        };
        let region = &self.region;
        Bounds {
            left: at(left, region.left, self.size.0, region.right),
            top: at(top, region.top, self.size.1, region.bottom),
            right: at(right, region.left, self.size.0, region.right),
            bottom: at(bottom, region.top, self.size.1, region.bottom),
        }
    }

    /// The part of the screen with all changes in it.
    pub fn place(&self) -> Option<Bounds> {
        let columns = self.columns as usize;
        let changed = self
            .tiles
            .iter()
            .enumerate()
            .filter(|(_, count)| **count > 0);
        let (mut left, mut top, mut right, mut bottom) = (usize::MAX, usize::MAX, 0, 0);
        for (at, _) in changed {
            let (x, y) = (at % columns, at / columns);
            (left, top) = (left.min(x), top.min(y));
            (right, bottom) = (right.max(x + 1), bottom.max(y + 1));
        }
        (right > 0).then(|| self.tiles_at(left, top, right, bottom))
    }
}

/// Notices what an action changes in a part of the screen. What moves by
/// itself, such as a video, does not count.
pub struct Watch {
    before: Shot,
    restless: Vec<Change>,
    /// Hukum's own windows show news all the time.
    _unseen: window::Unseen,
}

impl Watch {
    /// `earlier` is what the model saw. Nothing was done since then, so what
    /// is different now changes by itself.
    pub fn start(region: Bounds, earlier: Option<&Shot>) -> Option<Self> {
        let unseen = window::Unseen::ours();
        let first = visible(region)?;
        std::thread::sleep(MOVES);
        let before = visible(region)?;
        let changes = [Some(&first), earlier].into_iter().flatten();
        Some(Self {
            restless: changes.filter_map(|shot| shot.change(&before)).collect(),
            before,
            _unseen: unseen,
        })
    }

    /// Does this place still look like it did in the earlier picture?
    pub fn is_same_at(&self, place: &Bounds, earlier: &Shot) -> bool {
        earlier
            .change(&self.before)
            .is_some_and(|change| !change.within(place).is_at_least(TICK_PIXELS))
    }

    /// Did something happen since the start, above all at this place?
    pub fn changed(&self, place: Option<&Bounds>) -> bool {
        let Some(now) = visible(self.before.region) else {
            return false;
        };
        let Some(change) = self.before.change(&now) else {
            return true;
        };
        let change = self.restless.iter().fold(change, Change::without);
        change.is_real() || place.is_some_and(|place| change.within(place).is_at_least(TICK_PIXELS))
    }
}

impl Shot {
    fn new(pixels: RawFrame, region: Bounds, monitor: isize, dpi: u32) -> Option<Self> {
        let mut shot = Self::raw(pixels, region, monitor, dpi);
        shot.draw(MAX_SIDE)?;
        Some(shot)
    }

    /// Without a picture for a model, which takes some time to make.
    fn raw(pixels: RawFrame, region: Bounds, monitor: isize, dpi: u32) -> Self {
        Self {
            jpeg: Vec::new(),
            width: pixels.width,
            height: pixels.height,
            region,
            window: region,
            scale: 1.0,
            monitor,
            dpi,
            whole_screen: false,
            pixels: Arc::new(pixels),
        }
    }

    /// Make the picture for a model, with this longest side at most.
    fn draw(&mut self, longest: u32) -> Option<()> {
        let from = &self.pixels;
        if from.pixels.is_empty() {
            return None;
        }
        (self.width, self.height) = fit(from.width, from.height, longest);
        let rgb = resize(
            &from.pixels,
            from.width,
            from.height,
            self.width,
            self.height,
        );
        self.jpeg = jpeg(&rgb, self.width, self.height)?;
        self.scale = f64::from(self.width) / f64::from(self.region.right - self.region.left);
        Some(())
    }

    /// Every pixel as red, green, blue and nothing, with the size.
    pub fn pixels(&self) -> (&[u8], u32, u32) {
        (&self.pixels.pixels, self.pixels.width, self.pixels.height)
    }

    /// The same picture in another size.
    pub fn sized(&self, longest: u32) -> Option<Self> {
        let mut shot = self.clone();
        shot.draw(longest)?;
        Some(shot)
    }

    /// Only this part of the screen, made `longest` pixels wide or high.
    pub fn part(&self, place: Bounds, longest: u32) -> Option<Self> {
        let mut part = self.crop(place)?;
        let from = &part.pixels;
        let most = from.width.max(from.height);
        let size = |side: u32| (side * longest / most).max(1);
        (part.width, part.height) = (size(from.width), size(from.height));
        let rgb = resize(
            &from.pixels,
            from.width,
            from.height,
            part.width,
            part.height,
        );
        part.jpeg = jpeg(&rgb, part.width, part.height)?;
        part.scale = f64::from(part.width) / f64::from(part.region.right - part.region.left);
        Some(part)
    }

    /// Only this part of the screen, to read the words in it. It has no
    /// picture for a model.
    pub fn crop(&self, place: Bounds) -> Option<Self> {
        let from = &self.pixels;
        let wide = f64::from(from.width) / f64::from(self.region.right - self.region.left);
        let high = f64::from(from.height) / f64::from(self.region.bottom - self.region.top);
        let at = |value: i32, start: i32, scale: f64, end: u32| {
            (f64::from(value - start) * scale)
                .round()
                .clamp(0.0, f64::from(end)) as u32
        };
        let left = at(place.left, self.region.left, wide, from.width);
        let right = at(place.right, self.region.left, wide, from.width);
        let top = at(place.top, self.region.top, high, from.height);
        let bottom = at(place.bottom, self.region.top, high, from.height);
        if right <= left || bottom <= top {
            return None;
        }
        let mut pixels = Vec::with_capacity(((right - left) * (bottom - top) * 4) as usize);
        for row in top..bottom {
            let start = (row * from.width + left) as usize * 4;
            pixels.extend(&from.pixels[start..start + (right - left) as usize * 4]);
        }
        let place = Bounds {
            left: self.region.left + (f64::from(left) / wide).round() as i32,
            top: self.region.top + (f64::from(top) / high).round() as i32,
            right: self.region.left + (f64::from(right) / wide).round() as i32,
            bottom: self.region.top + (f64::from(bottom) / high).round() as i32,
        };
        let frame = RawFrame {
            pixels,
            width: right - left,
            height: bottom - top,
        };
        Some(Self {
            whole_screen: self.whole_screen,
            ..Self::raw(frame, place, self.monitor, self.dpi)
        })
    }

    /// The part around a place, this share of the whole picture in size.
    pub fn around(&self, x: i32, y: i32, share: f64, longest: u32) -> Option<Self> {
        let region = &self.region;
        let side = |from: i32, to: i32, middle: i32| {
            let half = (f64::from(to - from) * share / 2.0).round() as i32;
            let start = (middle - half).clamp(from, (to - 2 * half).max(from));
            (start, (start + 2 * half).min(to))
        };
        let (left, right) = side(region.left, region.right, x);
        let (top, bottom) = side(region.top, region.bottom, y);
        let place = Bounds {
            left,
            top,
            right,
            bottom,
        };
        self.part(place, longest)
    }

    /// What is different in a later picture. `None`: it shows another place
    /// or has another size, so everything is different.
    pub fn change(&self, later: &Shot) -> Option<Change> {
        let (a, b) = (&self.pixels, &later.pixels);
        if self.region != later.region || a.width != b.width || a.height != b.height {
            return None;
        }
        let (columns, rows) = (a.width.div_ceil(TILE), a.height.div_ceil(TILE));
        let mut tiles = vec![0_u32; (columns * rows) as usize];
        let (mut first, mut last) = (u32::MAX, 0);
        let line = a.width as usize * 4;
        let lines = a.pixels.chunks_exact(line).zip(b.pixels.chunks_exact(line));
        for (y, (old, new)) in (0_u32..).zip(lines) {
            // Most lines are the same, and comparing them whole is quick.
            if old == new {
                continue;
            }
            let pairs = old.as_chunks::<4>().0.iter().zip(new.as_chunks::<4>().0);
            for (x, (old, new)) in (0_u32..).zip(pairs) {
                let far = |at: usize| old[at].abs_diff(new[at]) > DIFFERENT;
                if far(0) || far(1) || far(2) {
                    tiles[(y / TILE * columns + x / TILE) as usize] += 1;
                    (first, last) = (first.min(x), last.max(x));
                }
            }
        }
        let size = (
            f64::from(self.region.right - self.region.left) / f64::from(a.width),
            f64::from(self.region.bottom - self.region.top) / f64::from(a.height),
        );
        Some(Change {
            tiles,
            columns,
            region: self.region,
            size,
            width: if first > last {
                0
            } else {
                (last - first + 1) as i32
            },
        })
    }

    /// From 0..=1000 in the picture to a real pixel inside the window.
    pub fn to_screen(&self, x: u16, y: u16) -> (i32, i32) {
        let place = |part: u16, from: i32, to: i32| {
            let size = i64::from(to - from);
            let at = i64::from(from) + i64::from(part.min(1000)) * size / 1000;
            at.min(i64::from(to) - 1) as i32
        };
        (
            place(x, self.region.left, self.region.right),
            place(y, self.region.top, self.region.bottom),
        )
    }
}

/// Red, green, blue and nothing for each pixel.
#[derive(Default)]
struct RawFrame {
    pixels: Vec<u8>,
    width: u32,
    height: u32,
}

struct OneFrame(Sender<RawFrame>);

impl GraphicsCaptureApiHandler for OneFrame {
    type Flags = Sender<RawFrame>;
    type Error = std::io::Error;

    fn new(context: Context<Self::Flags>) -> std::result::Result<Self, Self::Error> {
        Ok(Self(context.flags))
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        control: InternalCaptureControl,
    ) -> std::result::Result<(), Self::Error> {
        let buffer = frame.buffer().map_err(std::io::Error::other)?;
        let mut spare = Vec::new();
        let _ = self.0.send(RawFrame {
            width: buffer.width(),
            height: buffer.height(),
            pixels: buffer.as_nopadding_buffer(&mut spare).to_vec(),
        });
        control.stop();
        Ok(())
    }
}

pub fn window(id: WindowId) -> Result<Shot> {
    let failed = || Error::failed("I could not take a picture of the window. Try again.");
    let region = window::visible_bounds(id);
    if window::is_minimized(id) || region.is_empty() {
        return Err(failed());
    }
    let (tx, rx) = mpsc::channel();
    let settings = Settings::new(
        Window::from_raw_hwnd(id as *mut _),
        CursorCaptureSettings::WithoutCursor,
        DrawBorderSettings::WithoutBorder,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Rgba8,
        tx,
    );
    let capture = OneFrame::start_free_threaded(settings).map_err(|_| failed())?;
    let frame = stop::wait_for(LIMIT, || Ok(rx.try_recv().ok()));
    // Stopping waits for the capture thread, so do not make the task wait.
    std::thread::spawn(move || {
        let _ = capture.stop();
    });
    let frame = frame?.ok_or_else(failed)?;
    if !window::visible_bounds(id).is_near(&region, 0) {
        return Err(failed());
    }

    Shot::new(frame, region, window::monitor(id), window::dpi(id)).ok_or_else(failed)
}

/// The window with its open menus. They are windows of their own, so `window`
/// does not show them. Other windows can be in this picture too, so it is only
/// for the AI on this PC.
pub fn with_menus(id: WindowId) -> Result<Shot> {
    let place = window::visible_bounds(id);
    let menus: Vec<Bounds> = window::owned_by(id)
        .into_iter()
        .map(window::visible_bounds)
        .filter(|menu| !menu.is_empty())
        .collect();
    if menus.is_empty() {
        return window(id);
    }
    let failed = || Error::failed("I could not take a picture of the window. Try again.");
    let screen = window::screen_bounds(window::monitor(id)).ok_or_else(failed)?;
    let all = menus.iter().fold(place, |all, menu| Bounds {
        left: all.left.min(menu.left),
        top: all.top.min(menu.top),
        right: all.right.max(menu.right),
        bottom: all.bottom.max(menu.bottom),
    });
    let region = Bounds {
        left: all.left.max(screen.left),
        top: all.top.max(screen.top),
        right: all.right.min(screen.right),
        bottom: all.bottom.min(screen.bottom),
    };
    let mut shot = {
        let _unseen = window::Unseen::ours();
        visible(region)
    }
    .ok_or_else(failed)?;
    shot.window = place;
    shot.monitor = window::monitor(id);
    shot.dpi = window::dpi(id);
    shot.whole_screen = true;
    shot.draw(MAX_SIDE).ok_or_else(failed)?;
    Ok(shot)
}

/// Everything that can be seen on one screen, without Hukum's own windows.
/// Only for the AI on this PC.
pub fn screen(monitor: isize) -> Result<Shot> {
    let failed = || Error::failed("I could not take a picture of the screen. Try again.");
    let region = window::screen_bounds(monitor).ok_or_else(failed)?;
    let mut shot = {
        let _unseen = window::Unseen::ours();
        visible(region)
    }
    .ok_or_else(failed)?;
    shot.monitor = monitor;
    shot.whole_screen = true;
    shot.draw(MAX_SIDE).ok_or_else(failed)?;
    Ok(shot)
}

/// What the user sees in this part of the screen. Quicker than `window`, but
/// with everything that lies above it. Only to compare it with a later one:
/// it has no picture for a model.
pub fn visible(region: Bounds) -> Option<Shot> {
    let pixels = window::copy_screen(region)?;
    let frame = RawFrame {
        pixels,
        width: (region.right - region.left) as u32,
        height: (region.bottom - region.top) as u32,
    };
    Some(Shot::raw(frame, region, 0, 96))
}

/// A white picture with one red square, to test what a model sees.
pub(crate) fn red_square(width: u16, height: u16, middle: (u16, u16), half: u16) -> Result<Shot> {
    let mut pixels = Vec::with_capacity(usize::from(width) * usize::from(height) * 4);
    for y in 0..height {
        for x in 0..width {
            let inside = x.abs_diff(middle.0) <= half && y.abs_diff(middle.1) <= half;
            pixels.extend(if inside { [220, 0, 0, 255] } else { [255; 4] });
        }
    }
    let frame = RawFrame {
        pixels,
        width: width.into(),
        height: height.into(),
    };
    let region = Bounds {
        left: 0,
        top: 0,
        right: width.into(),
        bottom: height.into(),
    };
    Shot::new(frame, region, 0, 96)
        .ok_or_else(|| Error::failed("the test picture could not be made."))
}

fn jpeg(rgb: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let (width, height) = (u16::try_from(width).ok()?, u16::try_from(height).ok()?);
    let mut jpeg = Vec::new();
    Encoder::new(&mut jpeg, QUALITY)
        .encode(rgb, width, height, ColorType::Rgb)
        .ok()?;
    Some(jpeg)
}

fn fit(width: u32, height: u32, most: u32) -> (u32, u32) {
    let longest = width.max(height).max(1);
    if longest <= most {
        return (width.max(1), height.max(1));
    }
    let side = |s: u32| (s * most / longest).max(1);
    (side(width), side(height))
}

fn resize(rgba: &[u8], w: u32, h: u32, new_w: u32, new_h: u32) -> Vec<u8> {
    if new_w > w || new_h > h {
        enlarge::<4, 3>(rgba, w, h, new_w, new_h)
    } else {
        shrink(rgba, w, h, new_w, new_h)
    }
}

/// Mix the four pixels around each place, so that small signs become larger
/// without hard steps.
/// `FROM` bytes for each pixel, of which the first `TO` are kept.
pub(crate) fn enlarge<const FROM: usize, const TO: usize>(
    pixels: &[u8],
    w: u32,
    h: u32,
    new_w: u32,
    new_h: u32,
) -> Vec<u8> {
    let places = |old: u32, new: u32| -> Vec<(u32, u32, u32)> {
        (0..new)
            .map(|at| {
                // In 256 parts of a pixel.
                let place = ((2 * at + 1) * 128 * old / new).saturating_sub(128);
                let first = (place >> 8).min(old - 1);
                (first, (first + 1).min(old - 1), place & 255)
            })
            .collect()
    };
    let (across, down) = (places(w, new_w), places(h, new_h));
    let mut out = Vec::with_capacity((new_w * new_h) as usize * TO);
    for (top, bottom, y) in down {
        let line = |row: u32| &pixels[(row * w) as usize * FROM..((row + 1) * w) as usize * FROM];
        let (upper, lower) = (line(top), line(bottom));
        for &(left, right, x) in &across {
            let at = |line: &[u8], column: u32, color: usize| {
                u32::from(line[column as usize * FROM + color])
            };
            for color in 0..TO {
                let above = at(upper, left, color) * (256 - x) + at(upper, right, color) * x;
                let below = at(lower, left, color) * (256 - x) + at(lower, right, color) * x;
                out.push(((above * (256 - y) + below * y) >> 16) as u8);
            }
        }
    }
    out
}

/// Average every block of pixels, so small text stays readable.
fn shrink(rgba: &[u8], w: u32, h: u32, new_w: u32, new_h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((new_w * new_h * 3) as usize);
    for y in 0..new_h {
        let (top, bottom) = (y * h / new_h, ((y + 1) * h / new_h).max(y * h / new_h + 1));
        for x in 0..new_w {
            let (left, right) = (x * w / new_w, ((x + 1) * w / new_w).max(x * w / new_w + 1));
            let mut sum = [0u32; 3];
            for row in top..bottom {
                for column in left..right {
                    let at = ((row * w + column) * 4) as usize;
                    for (s, value) in sum.iter_mut().zip(&rgba[at..at + 3]) {
                        *s += u32::from(*value);
                    }
                }
            }
            let count = (bottom - top) * (right - left);
            out.extend(sum.map(|s| (s / count) as u8));
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub fn shot(region: Bounds) -> Shot {
        Shot {
            jpeg: vec![0xFF, 0xD8],
            width: 1,
            height: 1,
            region,
            window: region,
            scale: 1.0,
            monitor: 1,
            dpi: 96,
            whole_screen: false,
            pixels: Arc::default(),
        }
    }

    /// A picture from its pixels, as if it filled the screen.
    pub fn picture(pixels: Vec<u8>, width: u32, height: u32) -> Shot {
        let region = Bounds {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        let frame = RawFrame {
            pixels,
            width,
            height,
        };
        Shot::new(frame, region, 1, 96).unwrap()
    }

    /// A gray picture with squares of other colors: left, top, side, gray.
    pub fn drawn(region: Bounds, squares: &[(u32, u32, u32, u8)]) -> Shot {
        let width = (region.right - region.left) as u32;
        let height = (region.bottom - region.top) as u32;
        let mut pixels = vec![128; (width * height * 4) as usize];
        for &(left, top, side, gray) in squares {
            for y in top..(top + side).min(height) {
                for x in left..(left + side).min(width) {
                    let at = ((y * width + x) * 4) as usize;
                    pixels[at..at + 3].fill(gray);
                }
            }
        }
        let frame = RawFrame {
            pixels,
            width,
            height,
        };
        Shot::new(frame, region, 1, 96).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_stay_inside_the_window() {
        // A window on a second monitor, left of the main one.
        let shot = testing::shot(Bounds {
            left: -1920,
            top: 100,
            right: -480,
            bottom: 1000,
        });
        assert_eq!(shot.to_screen(0, 0), (-1920, 100));
        assert_eq!(shot.to_screen(500, 500), (-1200, 550));
        assert_eq!(shot.to_screen(1000, 1000), (-481, 999));
        // The example in the Holo docs, for a 1440x900 picture.
        assert_eq!(shot.to_screen(932, 880), (-1920 + 1342, 100 + 792));
    }

    #[test]
    fn big_pictures_shrink_and_small_ones_do_not() {
        assert_eq!(fit(2560, 1440, 1280), (1280, 720));
        assert_eq!(fit(1000, 4000, 1280), (320, 1280));
        assert_eq!(fit(800, 600, 1280), (800, 600));
    }

    const PLACE: Bounds = Bounds {
        left: -800,
        top: 100,
        right: 0,
        bottom: 700,
    };

    #[test]
    fn a_change_is_found_where_it_is() {
        let before = testing::drawn(PLACE, &[]);
        assert!(!before.change(&before.clone()).unwrap().is_real());
        let after = testing::drawn(PLACE, &[(200, 320, 40, 255)]);
        let change = before.change(&after).unwrap();
        assert!(change.is_real() && change.share() < 0.02);
        let place = change.place().unwrap();
        assert!(place.left <= -600 && place.right >= -560, "{place:?}");
        assert!(place.top <= 420 && place.bottom >= 460, "{place:?}");
        assert!(place.area() < 70 * 70, "{place:?}");
        // The window moved, so everything is different.
        let moved = Bounds {
            left: -790,
            right: 10,
            ..PLACE
        };
        assert_eq!(before.change(&testing::drawn(moved, &[])), None);
    }

    #[test]
    fn a_blinking_line_and_a_video_are_not_the_result_of_an_action() {
        let line: Vec<_> = (0..24).map(|y| (300, 200 + y, 1, 0)).collect();
        let line: Vec<_> = line.iter().chain(&line).copied().collect();
        let before = testing::drawn(PLACE, &[]);
        let blink = before.change(&testing::drawn(PLACE, &line)).unwrap();
        assert!(!blink.is_real());
        // A video moves all the time. Something else appears.
        let first = testing::drawn(PLACE, &[(16, 16, 200, 10)]);
        let second = testing::drawn(PLACE, &[(16, 16, 200, 90)]);
        let third = testing::drawn(PLACE, &[(16, 16, 200, 200)]);
        let restless = first.change(&second).unwrap();
        assert!(!second.change(&third).unwrap().without(&restless).is_real());
        let more = testing::drawn(PLACE, &[(16, 16, 200, 200), (500, 400, 40, 0)]);
        let change = second.change(&more).unwrap().without(&restless);
        assert!(change.is_real());
        assert!(change.place().unwrap().left >= -800 + 496);
    }

    #[test]
    fn a_closer_look_keeps_its_place_on_the_screen() {
        let shot = testing::drawn(PLACE, &[(400, 300, 40, 255)]);
        let near = shot.around(-380, 420, 0.4, 960).unwrap();
        assert_eq!((near.width, near.height), (960, 720));
        assert_eq!(near.region.right - near.region.left, 320);
        // The middle of the square, found in the part and on the screen.
        let (x, y) = near.to_screen(500, 500);
        assert!((x + 380).abs() <= 2 && (y - 420).abs() <= 2, "{x} {y}");
        // At an edge the part stays inside.
        let corner = shot.around(-799, 101, 0.4, 960).unwrap();
        assert_eq!((corner.region.left, corner.region.top), (-800, 100));
        assert_eq!(corner.region.right - corner.region.left, 320);
        let outside = Bounds {
            left: 100,
            right: 200,
            ..PLACE
        };
        assert!(shot.part(outside, 960).is_none());
    }

    #[test]
    fn enlarging_mixes_the_pixels() {
        let pixels = [[0, 0, 0, 255], [200, 100, 40, 255]].concat();
        let big = enlarge::<4, 3>(&pixels, 2, 1, 4, 1);
        assert_eq!(&big[..3], [0, 0, 0]);
        assert_eq!(&big[9..], [200, 100, 40]);
        assert!(big[3] > 0 && big[3] < big[6] && big[6] < 200);
    }

    #[test]
    fn shrinking_averages_the_pixels() {
        let pixels = [[0, 0, 0, 255], [100, 200, 50, 255]].concat();
        assert_eq!(shrink(&pixels, 2, 1, 1, 1), [50, 100, 25]);
        assert_eq!(shrink(&pixels, 2, 1, 2, 1), [0, 0, 0, 100, 200, 50]);
    }
}
