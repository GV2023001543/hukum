//! A picture of the target window only. It stays in memory and is never
//! saved. The windows-capture crate uses another version of the windows
//! crate, so only plain numbers and bytes pass between them.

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

/// One picture, and what is needed to turn a place in it into a place on
/// the screen.
#[derive(Clone)]
pub struct Shot {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The part of the screen in the picture, in real pixels.
    pub region: Bounds,
    /// Picture size divided by screen size.
    pub scale: f64,
    pub monitor: isize,
    pub dpi: u32,
}

impl Shot {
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

    let (width, height) = fit(frame.width, frame.height);
    let rgb = shrink(&frame.pixels, frame.width, frame.height, width, height);
    let mut jpeg = Vec::new();
    Encoder::new(&mut jpeg, QUALITY)
        .encode(&rgb, width as u16, height as u16, ColorType::Rgb)
        .map_err(|_| failed())?;
    Ok(Shot {
        jpeg,
        width,
        height,
        region,
        scale: f64::from(width) / f64::from(region.right - region.left),
        monitor: window::monitor(id),
        dpi: window::dpi(id),
    })
}

/// A white picture with one red square, to test what a model sees.
pub(crate) fn red_square(width: u16, height: u16, middle: (u16, u16), half: u16) -> Result<Shot> {
    let mut rgb = Vec::with_capacity(usize::from(width) * usize::from(height) * 3);
    for y in 0..height {
        for x in 0..width {
            let inside = x.abs_diff(middle.0) <= half && y.abs_diff(middle.1) <= half;
            rgb.extend(if inside { [220, 0, 0] } else { [255; 3] });
        }
    }
    let mut jpeg = Vec::new();
    Encoder::new(&mut jpeg, QUALITY)
        .encode(&rgb, width, height, ColorType::Rgb)
        .map_err(|_| Error::failed("the test picture could not be made."))?;
    Ok(Shot {
        jpeg,
        width: width.into(),
        height: height.into(),
        region: Bounds::default(),
        scale: 1.0,
        monitor: 0,
        dpi: 96,
    })
}

fn fit(width: u32, height: u32) -> (u32, u32) {
    let longest = width.max(height).max(1);
    if longest <= MAX_SIDE {
        return (width.max(1), height.max(1));
    }
    let side = |s: u32| (s * MAX_SIDE / longest).max(1);
    (side(width), side(height))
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
            scale: 1.0,
            monitor: 1,
            dpi: 96,
        }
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
        assert_eq!(fit(2560, 1440), (1280, 720));
        assert_eq!(fit(1000, 4000), (320, 1280));
        assert_eq!(fit(800, 600), (800, 600));
    }

    #[test]
    fn shrinking_averages_the_pixels() {
        let pixels = [[0, 0, 0, 255], [100, 200, 50, 255]].concat();
        assert_eq!(shrink(&pixels, 2, 1, 1, 1), [50, 100, 25]);
        assert_eq!(shrink(&pixels, 2, 1, 2, 1), [0, 0, 0, 100, 200, 50]);
    }
}
