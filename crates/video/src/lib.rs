//! Window-only gameplay capture. All platform handles live on the calling worker.
//! The replay buffer receives owned H.264 access units on the same QPC clock as
//! WASAPI, so the encoder can run ahead without copying frame pixels to the UI.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use anyhow::{Result, ensure};

mod bitstream;
#[cfg(any(windows, test))]
mod cpu;
#[cfg(any(windows, test))]
mod timing;
#[cfg(windows)]
mod win;

pub use bitstream::nal_units;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Target {
    pub hwnd: u64,
    pub pid: u32,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct EncoderSettings {
    pub max_height: u32,
    pub fps: u32,
    /// Average target in bits per second.
    pub bitrate: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BorderAccess {
    Allowed,
    Denied,
    Restricted,
    Unavailable,
}

/// A fresh recorder starts with the standard Windows capture indicator.
/// Only an explicit Windows grant can set the shared flag. The session
/// reads it when starting or when changing the preference during capture.
#[derive(Default, Clone)]
pub struct CaptureBorder(Arc<AtomicBool>);

impl CaptureBorder {
    /// May wait for Windows consent. Call on a separate, non-capture thread.
    pub fn request_access() -> BorderAccess {
        #[cfg(windows)]
        let access = win::request_borderless().unwrap_or(BorderAccess::Unavailable);
        #[cfg(not(windows))]
        let access = BorderAccess::Unavailable;
        access
    }

    pub fn apply(&self, access: BorderAccess) {
        self.0
            .store(access == BorderAccess::Allowed, Ordering::Release);
    }

    pub fn show(&self) {
        self.0.store(false, Ordering::Release);
    }

    pub fn hide_requested(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Asks a running capture for one picture at the game's own size. Asking again
/// before it arrives changes nothing.
#[derive(Default, Clone)]
pub struct ScreenshotRequest(Arc<AtomicBool>);

impl ScreenshotRequest {
    pub fn ask(&self) {
        self.0.store(true, Ordering::Release);
    }

    #[cfg(windows)]
    fn take(&self) -> bool {
        self.0.swap(false, Ordering::AcqRel)
    }
}

/// Pixels in blue, green, red, unused order without padding between rows.
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Image {} x {}", self.width, self.height)
    }
}

/// How soon Windows runs the recorder's GPU work beside the game's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuPriority {
    Normal,
    High,
    Realtime,
}

#[derive(Debug)]
pub enum Event {
    /// Recording goes on at the current priority after an error.
    Priority(std::result::Result<GpuPriority, String>),
    /// This is the session's request, not proof of what Windows displayed.
    BorderChanged { hidden: bool, applied: bool },
    /// Fullscreen OpenGL games are captured from their monitor while focused.
    SourceChanged {
        monitor: bool,
        error: Option<String>,
    },
    /// The answer to a [`ScreenshotRequest`].
    Screenshot(std::result::Result<Image, String>),
    /// Discard packets from any previous stream, including after encoder fallback.
    Started {
        encoder: String,
        hardware: bool,
        width: u32,
        height: u32,
        fps: u32,
    },
    /// One complete Annex B access unit. Every key is an IDR with SPS and PPS.
    Packet {
        /// Absolute QPC time in 100 ns units.
        pts_100ns: u64,
        /// Nominal frame time. For VFR use the next PTS difference when known.
        duration_100ns: u64,
        key: bool,
        data: Vec<u8>,
    },
}

/// The clock of every picture and sound, in 100 ns units.
pub fn now() -> u64 {
    #[cfg(windows)]
    {
        win::now()
    }
    #[cfg(not(windows))]
    {
        static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
        let start = START.get_or_init(std::time::Instant::now);
        (start.elapsed().as_nanos() / 100) as u64
    }
}

/// Run on a dedicated thread until the window closes or `stop` is set.
/// While `steady` is set, a resized window keeps the picture size it began with.
/// The event handler must return promptly. Queue file writes on a separate thread.
pub fn run(
    target: Target,
    settings: EncoderSettings,
    stop: Arc<AtomicBool>,
    border: CaptureBorder,
    steady: Arc<AtomicBool>,
    screenshot: ScreenshotRequest,
    event: impl FnMut(Event) + Send + 'static,
) -> Result<()> {
    ensure!(target.hwnd != 0 && target.pid != 0, "Select a game window");
    ensure!(
        (144..=2160).contains(&settings.max_height),
        "Invalid capture height"
    );
    ensure!((1..=120).contains(&settings.fps), "Invalid frame rate");
    ensure!(
        (100_000..=100_000_000).contains(&settings.bitrate),
        "Invalid video bit rate"
    );

    #[cfg(windows)]
    {
        win::run(target, settings, stop, border, steady, screenshot, event)
    }
    #[cfg(not(windows))]
    {
        let _ = (stop, border, steady, screenshot, event);
        anyhow::bail!("Window capture requires Windows")
    }
}

#[cfg(test)]
mod border_tests {
    use super::*;

    #[test]
    fn only_a_grant_can_change_a_running_capture_to_borderless() {
        let recorder = CaptureBorder::default();
        let session = recorder.clone();
        assert!(!session.hide_requested());
        for decision in [
            BorderAccess::Denied,
            BorderAccess::Restricted,
            BorderAccess::Unavailable,
        ] {
            recorder.apply(BorderAccess::Allowed);
            assert!(session.hide_requested());
            recorder.apply(decision);
            assert!(!session.hide_requested());
        }
        recorder.apply(BorderAccess::Allowed);
        recorder.show();
        assert!(!session.hide_requested());
        assert!(!CaptureBorder::default().hide_requested());
    }
}
