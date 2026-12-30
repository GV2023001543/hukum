//! The microphone. It stays on while Hukum listens for its name, moves to a
//! new device by itself and comes back after it was unplugged.

use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample};
use sherpa_onnx::LinearResampler;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
use windows::core::{HSTRING, w};

use super::RATE;
use crate::types::{Error, Result};

/// How often to look for a new standard microphone.
const LOOK: Duration = Duration::from_secs(3);

pub struct Mic {
    _stream: cpal::Stream,
    sound: Receiver<Vec<f32>>,
    resampler: Option<LinearResampler>,
    device: String,
    looked: Instant,
}

/// Windows Settings, Privacy & security, Microphone.
pub fn is_allowed() -> bool {
    let says_no = |path: &str| {
        let mut text = [0_u16; 32];
        let mut size = size_of_val(&text) as u32;
        let result = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(path),
                w!("Value"),
                RRF_RT_REG_SZ,
                None,
                Some(text.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        result.is_ok() && String::from_utf16_lossy(&text).starts_with("Deny")
    };
    let store = r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";
    !says_no(store) && !says_no(&format!(r"{store}\NonPackaged"))
}

fn name_of(device: &cpal::Device) -> String {
    device.id().map(|id| id.to_string()).unwrap_or_default()
}

impl Mic {
    pub fn open() -> Result<Self> {
        if !is_allowed() {
            return Err(Error::refused(
                "Windows does not let apps use the microphone. Allow it in Windows Settings, \
                 Privacy & security, Microphone.",
            ));
        }
        let no_mic = |_| {
            Error::failed(
                "the microphone did not start. Another app may be using it. Check it in Windows \
                 Settings, Sound.",
            )
        };
        let device = cpal::default_host()
            .default_input_device()
            .ok_or_else(|| Error::failed("Windows has no microphone. Connect one."))?;
        let config = device.default_input_config().map_err(no_mic)?;
        let (rate, format) = (config.sample_rate(), config.sample_format());
        let (tx, sound) = mpsc::channel();
        let stream = match format {
            SampleFormat::F32 => input::<f32>(&device, config.into(), tx),
            SampleFormat::I16 => input::<i16>(&device, config.into(), tx),
            SampleFormat::I32 => input::<i32>(&device, config.into(), tx),
            _ => return Err(Error::failed("this microphone uses an unknown format.")),
        }
        .map_err(no_mic)?;
        stream.play().map_err(no_mic)?;
        let resampler = if rate == RATE {
            None
        } else {
            let made = LinearResampler::create(rate as i32, RATE as i32);
            Some(made.ok_or_else(|| Error::failed("this microphone uses an unknown rate."))?)
        };
        Ok(Self {
            _stream: stream,
            sound,
            resampler,
            device: name_of(&device),
            looked: Instant::now(),
        })
    }

    /// The next piece of 16 kHz sound. An error means: open it again.
    pub fn read(&mut self) -> Result<Vec<f32>> {
        let gone = || Error::failed("the microphone was disconnected.");
        if self.looked.elapsed() > LOOK {
            self.looked = Instant::now();
            let now = cpal::default_host().default_input_device();
            if now.is_none_or(|device| name_of(&device) != self.device) {
                return Err(gone());
            }
        }
        let mut sound = match self.sound.recv_timeout(Duration::from_millis(500)) {
            Ok(sound) => sound,
            Err(RecvTimeoutError::Timeout) => return Ok(Vec::new()),
            Err(RecvTimeoutError::Disconnected) => return Err(gone()),
        };
        while let Ok(more) = self.sound.try_recv() {
            sound.extend(more);
        }
        Ok(match &self.resampler {
            Some(resampler) => resampler.resample(&sound, false),
            None => sound,
        })
    }
}

/// The sender goes away on an error, which ends the stream.
fn input<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    tx: Sender<Vec<f32>>,
) -> std::result::Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels.max(1));
    let tx = Arc::new(Mutex::new(Some(tx)));
    let on_error = Arc::clone(&tx);
    device.build_input_stream(
        config,
        move |data: &[T], _: &_| {
            let mono = data.chunks(channels).map(|frame| {
                let sum: f32 = frame.iter().map(|s| s.to_sample::<f32>()).sum();
                sum / channels as f32
            });
            if let Ok(tx) = tx.lock()
                && let Some(tx) = tx.as_ref()
            {
                let _ = tx.send(mono.collect());
            }
        },
        move |error| {
            use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
            if !matches!(error.kind(), DeviceChanged | RealtimeDenied | Xrun)
                && let Ok(mut tx) = on_error.lock()
            {
                tx.take();
            }
        },
        None,
    )
}

/// Waits before the next try, but not when Hukum closes.
pub fn rest(quit: &AtomicBool, time: Duration) {
    let end = Instant::now() + time;
    while !quit.load(SeqCst) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
}
