mod capture;
mod encoder;
mod graphics;
mod monitor;
mod priority;
mod samples;
mod screenshot;
mod transform;

use std::{
    cell::Cell,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use windows::Win32::{
    Graphics::Direct3D11::ID3D11Device,
    Media::MediaFoundation::{MF_VERSION, MFSTARTUP_NOSOCKET, MFShutdown, MFStartup},
    System::{
        Com::CoIncrementMTAUsage,
        Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    },
};

use crate::{
    BorderAccess, CaptureBorder, EncoderSettings, Event, ScreenshotRequest, Target,
    timing::{Format, Resize, Size, qpc_ticks},
};
use capture::Capture;
use encoder::Encoder;
use priority::{Priority, trusted};
use screenshot::Screenshots;

/// Keep the multithreaded apartment alive between captures. Otherwise the last
/// RoUninitialize unloads GraphicsCapture.dll while one of its own threads can
/// still be returning from a callback, which crashes the whole recorder.
fn keep_apartment() -> Result<()> {
    static KEPT: OnceLock<windows::core::Result<()>> = OnceLock::new();
    // The usage cookie is dropped on purpose. It is held until the process exits.
    KEPT.get_or_init(|| unsafe { CoIncrementMTAUsage() }.map(|_| ()))
        .clone()
        .context("Keeping the Windows runtime loaded")
}

/// Balance every successful initialization on the same worker thread. Declared
/// before the capture resources so their COM references are released first.
struct Runtime;

pub(super) fn now() -> u64 {
    let (mut counter, mut frequency) = (0, 0);
    // SAFETY: both only write to the integers passed in. They cannot fail on
    // any Windows version that Reclip supports.
    unsafe {
        let _ = QueryPerformanceFrequency(&mut frequency);
        let _ = QueryPerformanceCounter(&mut counter);
    }
    qpc_ticks(counter as u64, frequency as u64)
}

impl Runtime {
    fn enter() -> Result<Self> {
        keep_apartment()?;
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
            if let Err(err) = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) {
                RoUninitialize();
                return Err(err).context("Starting Windows Media Foundation");
            }
        }
        Ok(Self)
    }
}

/// Consent belongs to the capture process, not the separate gallery EXE.
/// The caller waits on a dedicated MTA so a prompt never blocks recording.
pub(super) fn request_borderless() -> windows::core::Result<BorderAccess> {
    use windows::{
        Graphics::Capture::{GraphicsCaptureAccess, GraphicsCaptureAccessKind},
        Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus as Status,
    };
    // SAFETY: this worker has no prior apartment. All WinRT objects are
    // dropped before the balancing RoUninitialize on this thread.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let result = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)
        .and_then(|request| request.join());
    unsafe { RoUninitialize() };
    Ok(match result? {
        Status::Allowed => BorderAccess::Allowed,
        Status::DeniedByUser => BorderAccess::Denied,
        Status::DeniedBySystem => BorderAccess::Restricted,
        _ => BorderAccess::Unavailable,
    })
}

fn open_encoder(
    device: &ID3D11Device,
    size: Size,
    settings: EncoderSettings,
    hardware: bool,
) -> Result<(Encoder, Format)> {
    let format = Format::for_window(size, settings, hardware);
    let safe = Format::for_window(size, settings, false);
    match Encoder::new(device, size, format, hardware) {
        // Older video engines may reject a high resolution or frame rate.
        // Try the capped format on the GPU before paying for CPU encoding.
        Err(err)
            if hardware
                && format != safe
                && err.downcast_ref::<windows::core::Error>().is_some() =>
        {
            Ok((Encoder::new(device, size, safe, hardware)?, safe))
        }
        other => Ok((other?, format)),
    }
}

/// An encoder that ran this long is suited to the PC.
const PROVEN: Duration = Duration::from_secs(30);

#[derive(Debug)]
struct NoFrames;

impl std::fmt::Display for NoFrames {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Windows supplied no game frames. Try borderless or windowed mode.")
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            RoUninitialize();
        }
    }
}

pub(super) fn run(
    target: Target,
    settings: EncoderSettings,
    stop: Arc<AtomicBool>,
    border: CaptureBorder,
    steady: Arc<AtomicBool>,
    screenshot: ScreenshotRequest,
    mut emit: impl FnMut(Event),
) -> Result<()> {
    // Auto-detection can find an already minimized game at app startup.
    // Wait for real window dimensions before creating the GPU surfaces.
    while target.minimized() && target.alive() && !stop.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(100));
    }
    if stop.load(Ordering::Acquire) || !target.alive() {
        return Ok(());
    }
    let _runtime = Runtime::enter()?;
    let item = Capture::item(target)?;
    let began = Cell::new(None::<Instant>);
    let mut attempt = |hardware, adapter| -> Result<()> {
        began.set(None);
        let device = graphics::device(adapter)?;
        let mut priority = Priority::new(&device, target.pid, &mut emit)?;
        let mut capture = Capture::new(target, item.clone(), &device)?;
        // The size asked for. An older video engine may have settled for less.
        let wanted = |size| Format::for_window(size, settings, hardware).size;
        let mut chosen = wanted(capture.size());
        let open = |size, capture: &Capture, emit: &mut _| {
            let (mut encoder, format) = open_encoder(&device, size, settings, hardware)?;
            let running = || !stop.load(Ordering::Acquire) && capture.running();
            let ready = encoder.ready_to_start(running, emit)?;
            Ok(ready.then_some((encoder, format)))
        };
        let opened = priority.open(&mut emit, |emit| open(capture.size(), &capture, emit))?;
        let Some((mut encoder, format)) = opened else {
            return Ok(());
        };
        capture.sync_border(&border, &mut emit);
        capture.start(format.fps)?;
        let mut waiting = Some(Instant::now());
        let mut screenshots = Screenshots::new(&device, screenshot.clone());
        let mut resize = Resize::new(capture.size(), Instant::now());
        while !stop.load(Ordering::Acquire) && capture.running() {
            capture.sync_border(&border, &mut emit);
            let frame = capture.next(&mut emit)?;
            if stop.load(Ordering::Acquire) {
                break;
            }
            if let Some(since) = waiting {
                if frame.is_some() {
                    began.set(Some(Instant::now()));
                    emit(encoder.started(hardware));
                    waiting = None;
                } else if target.minimized() {
                    waiting = Some(Instant::now());
                } else if since.elapsed() > Duration::from_secs(12) {
                    return Err(anyhow::Error::msg(NoFrames));
                }
            }
            if waiting.is_none()
                && !target.minimized()
                && screenshots.update(frame.as_ref(), &mut emit)
            {
                capture.refresh(&mut emit)?;
            }
            encoder
                .pump(&mut emit)
                .inspect_err(|_| priority.failed(&mut emit))?;
            priority.update(encoder.waited(), &mut emit);
            if let Some(frame) = frame {
                encoder
                    .frame(frame, &mut emit)
                    .inspect_err(|_| priority.failed(&mut emit))?;
            }
            let size = capture.size();
            if waiting.is_none()
                && !target.minimized()
                && !steady.load(Ordering::Acquire)
                && resize.settled(size, chosen, wanted(size), Instant::now())
            {
                // The capture stays open. Close the old encoder first, since
                // some drivers allow only a few at once.
                drop(encoder);
                chosen = wanted(size);
                let opened = priority.open(&mut emit, |emit| open(size, &capture, emit))?;
                let Some((reopened, format)) = opened else {
                    return Ok(());
                };
                encoder = reopened;
                capture.pace(format.fps, &mut emit)?;
                // The earlier replay stays savable until the first new picture.
                emit(encoder.started(hardware));
            }
        }
        Ok(())
    };
    let adapters = graphics::adapters();
    let mut hw = None;
    let could_raise = trusted(target.pid);
    for adapter in &adapters {
        match attempt(true, adapter.as_ref()) {
            Ok(()) => return Ok(()),
            // A different encoder cannot fix a blocked capture source.
            Err(e) if e.is::<NoFrames>() => return Err(e),
            // An encoder that was working can work again, for example after
            // a driver reset. Falling back here would leave the rest of the
            // game on the CPU. The caller keeps the footage and retries.
            Err(e) if began.get().is_some_and(|at| at.elapsed() >= PROVEN) => return Err(e),
            // It failed in realtime. The retry stays at high priority.
            Err(e) if could_raise && !trusted(target.pid) => return Err(e),
            Err(e) => hw = Some(e),
        }
        if stop.load(Ordering::Acquire) || !target.alive() {
            return Ok(());
        }
    }
    let result = attempt(false, None);
    if stop.load(Ordering::Acquire) || !target.alive() {
        return Ok(());
    }
    result.with_context(|| {
        let hw = hw.unwrap_or_else(|| anyhow::anyhow!("No video adapter"));
        format!("Hardware recording failed ({hw:#}). Software recording also failed")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use windows::{Win32::UI::WindowsAndMessaging::*, core::w};

    #[test]
    #[ignore = "records a temporary window with a real encoder on an interactive desktop"]
    fn maximizing_a_small_window_records_at_the_new_size() -> Result<()> {
        // SAFETY: The class is a system class and this thread owns the window.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("Reclip resize test"),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                640,
                360,
                None,
                None,
                None,
                None,
            )?
        };
        let target = Target {
            hwnd: hwnd.0 as usize as u64,
            pid: std::process::id(),
        };
        let settings = EncoderSettings {
            max_height: 1080,
            fps: 60,
            bitrate: 6_000_000,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let steady = Arc::default();
            run(
                target,
                settings,
                stopped,
                CaptureBorder::default(),
                steady,
                ScreenshotRequest::default(),
                |e| {
                    let _ = tx.send((Instant::now(), e));
                },
            )
        });
        let start = Instant::now();
        // Maximize, then change the size a little, as hiding a title bar does.
        let mut steps = vec![(6, 1280, 700), (3, 1280, 720)];
        let mut even = false;
        while start.elapsed() < Duration::from_secs(9) {
            unsafe {
                if let Some(&(at, width, height)) = steps.last()
                    && start.elapsed() >= Duration::from_secs(at)
                {
                    SetWindowPos(hwnd, None, 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER)?;
                    steps.pop();
                }
                // Repaint, since Windows only delivers new pictures.
                even = !even;
                let text = if even { w!("Reclip") } else { w!("Test") };
                SetWindowTextW(hwnd, text)?;
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        stop.store(true, Ordering::Release);
        worker.join().unwrap()?;
        unsafe { DestroyWindow(hwnd)? };

        let mut sizes = Vec::new();
        let (mut fresh, mut previous, mut last, mut gap) = (false, 0, start, Duration::ZERO);
        let mut packets = 0;
        for (at, event) in rx {
            match event {
                Event::Started { width, height, .. } => {
                    sizes.push((width, height));
                    fresh = true;
                }
                Event::Packet { pts_100ns, key, .. } => {
                    assert!(key || !fresh, "A new stream must start with a keyframe");
                    assert!(pts_100ns > previous, "Time went backwards");
                    if packets > 0 {
                        gap = gap.max(at - last);
                    }
                    (fresh, previous, last) = (false, pts_100ns, at);
                    packets += 1;
                }
                Event::BorderChanged { .. }
                | Event::SourceChanged { .. }
                | Event::Screenshot(_)
                | Event::Priority(_) => {}
            }
        }
        println!("{sizes:?}, {packets} pictures, longest gap {gap:?}");
        assert_eq!(sizes, [(640, 360), (1280, 720)]);
        assert!(packets > 200 && gap < Duration::from_secs(3));
        Ok(())
    }

    #[test]
    #[ignore = "records a temporary window with a real encoder on an interactive desktop"]
    fn a_screenshot_has_the_size_of_the_window_even_when_it_stands_still() -> Result<()> {
        // SAFETY: The class is a system class and this thread owns the window.
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!(""),
                // SS_WHITERECT fills it with white.
                WS_POPUP | WS_VISIBLE | WINDOW_STYLE(6),
                0,
                0,
                1000,
                700,
                None,
                None,
                None,
                None,
            )?
        };
        let target = Target {
            hwnd: hwnd.0 as usize as u64,
            pid: std::process::id(),
        };
        // The recording itself is much smaller.
        let settings = EncoderSettings {
            max_height: 360,
            fps: 30,
            bitrate: 2_000_000,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let request = ScreenshotRequest::default();
        let (stopped, asked) = (stop.clone(), request.clone());
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let (border, steady) = (CaptureBorder::default(), Arc::default());
            run(target, settings, stopped, border, steady, asked, |e| {
                let _ = tx.send(e);
            })
        });
        let wait = |seconds| {
            let end = Instant::now() + Duration::from_secs(seconds);
            while Instant::now() < end {
                unsafe {
                    let mut msg = MSG::default();
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        wait(3);
        // Nothing repaints the window from here on.
        for _ in 0..2 {
            request.ask();
            wait(2);
        }
        stop.store(true, Ordering::Release);
        worker.join().unwrap()?;
        unsafe { DestroyWindow(hwnd)? };
        let mut pictures = Vec::new();
        for event in rx {
            if let Event::Screenshot(result) = event {
                pictures.push(result.map_err(anyhow::Error::msg)?);
            }
        }
        assert_eq!(pictures.len(), 2);
        for picture in pictures {
            assert_eq!((picture.width, picture.height), (1000, 700));
            assert_eq!(picture.bgra.len(), 1000 * 700 * 4);
            let middle = &picture.bgra[(350 * 1000 + 500) * 4..][..3];
            assert_eq!(middle, [255; 3]);
        }
        Ok(())
    }
}
