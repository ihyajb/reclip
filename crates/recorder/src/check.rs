//! Optional interactive test for the user's PC. Capture a window we own, run
//! through the normal audio, encoder, replay and MP4 code, and show the result.
//! This never enumerates games, registers F8, or changes settings.
use crate::{Input, config, mux, session::Session};
use anyhow::{Context, Result, bail};
use chrono::Local;
use reclip_core::{Audio, GameWindow, MicStatus, State, library};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::Path,
    ptr::{null, null_mut},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        System::Threading::{CreateEventW, SetEvent, WaitForSingleObject},
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

const LENGTH_MS: u64 = 5000;

// The independent test process must honor a mute even if the user turns
// their mic back on immediately, or a write to settings.json fails. A
// manual-reset event stays signaled until both the recorder and all active
// tests release it. This covers a child still starting when mute is pressed.
const MUTE_EVENT: *const u16 = if cfg!(test) {
    w!("Local\\Reclip.TestOnly.Mute")
} else {
    w!("Local\\Reclip.RecordingCheck.Mute")
};

fn listen_for_mute() -> io::Result<OwnedHandle> {
    let raw = unsafe { CreateEventW(null(), 1, 0, MUTE_EVENT) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateEventW transferred ownership of a valid event handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

pub fn mute_checks() -> io::Result<OwnedHandle> {
    let event = listen_for_mute()?;
    if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(event)
}

fn mic_revoked(
    path: &Path,
    mic: &mut Option<OwnedHandle>,
    finishing: bool,
    device_id: Option<&str>,
) -> bool {
    let Some(event) = mic.as_ref() else {
        return false;
    };
    // Poll after any disk read so a mute during the read still wins.
    let enabled = !finishing
        || config::load(path).is_ok_and(|pref| {
            pref.settings.mic_enabled()
                && pref
                    .settings
                    .microphone_device
                    .as_ref()
                    .map(|d| d.id.as_str())
                    == device_id
        });
    if enabled && unsafe { WaitForSingleObject(event.as_raw_handle(), 0) } == WAIT_TIMEOUT {
        return false;
    }
    *mic = None;
    true
}

pub fn run(with_mic: bool) -> Result<()> {
    let mut mic = with_mic.then(listen_for_mute).transpose()?;
    let path = config::location()?;
    let mut settings = config::load(&path)?.settings;
    config::check_folder(&settings.folder)?;
    // Even if the user normally captures all apps, don't mix unrelated
    // conversations into a diagnostic. Respect their audio-off preference.
    if settings.audio != Audio::Off {
        settings.audio = Audio::Game;
        settings.game_sound = true;
        settings.apps.clear();
    }
    // The test asks the user to speak, not to hold a key.
    settings.talk_key = None;
    // Plain --check remains a tone-only diagnostic. Only the explicit
    // mic check may record the room, and it still respects stored mute.
    if !settings.mic_enabled() {
        mic = None;
    }
    let device = settings.microphone_device.as_ref().map(|d| d.id.as_str());
    mic_revoked(&path, &mut mic, false, device);
    let window = CheckWindow::open(mic.is_some())?;
    let target = GameWindow {
        hwnd: window.0 as u64,
        pid: std::process::id(),
        title: "Recording check".into(),
        exe: "reclip.exe".into(),
    };
    let (tx, rx) = mpsc::channel();
    let border = reclip_video::CaptureBorder::default();
    if settings.hide_capture_border {
        let capture = border.clone();
        // Keep the diagnostic window pumping even if Windows prompts again.
        let _ = thread::Builder::new()
            .name("border-access".into())
            .spawn(move || {
                capture.apply(reclip_video::CaptureBorder::request_access());
            });
    }
    let mut session = Session::start(
        1,
        target,
        &settings,
        border,
        Default::default(),
        None,
        tx.clone(),
    )?;
    let mut mic_status = MicStatus::Inactive;
    let started = Instant::now();
    let mut video = String::new();
    let mut audio = None;
    let mut tone = None;
    let result = loop {
        if !window.pump(started.elapsed()) {
            break Ok(None);
        }
        let mut failure = None;
        let mut start_mic = false;
        for event in rx.try_iter() {
            match event {
                Input::Started(
                    _,
                    State::Recording {
                        encoder,
                        width,
                        height,
                        fps,
                        hardware,
                        ..
                    },
                ) => {
                    start_mic = mic.is_some();
                    let mode = if hardware { "Hardware" } else { "Software" };
                    video = format!("{mode} · {encoder}\n{width} × {height} · target {fps} fps");
                }
                Input::Audio(_, error) => audio = error,
                Input::Microphone(_, token, status) if session.current_mic(&token) => {
                    mic_status = status;
                }
                Input::Ended(_, outcome) => {
                    failure = Some(
                        outcome
                            .err()
                            .unwrap_or_else(|| anyhow::anyhow!("Capture ended early")),
                    )
                }
                _ => {}
            }
        }
        if let Some(error) = failure {
            break Err(error);
        }
        let elapsed = session.replay.lock().buffered_ms();
        if elapsed >= 1500 && tone.is_none() && settings.audio == Audio::Game {
            tone = Some(thread::spawn(play_tone));
        }
        if mic_revoked(&path, &mut mic, elapsed >= LENGTH_MS, device) {
            session.set_microphone(false, &tx);
            mic_status = MicStatus::Inactive;
            unsafe {
                SetWindowTextW(window.0, w!("Reclip recording check · Microphone off"));
            }
        } else if start_mic && let Some(status) = session.set_microphone(true, &tx) {
            mic_status = status;
        }
        if elapsed >= LENGTH_MS {
            break Ok(session.replay.lock().recent(None));
        }
        if started.elapsed() > Duration::from_secs(25) {
            break Err(anyhow::anyhow!(
                "Timed out waiting for five seconds of video. Keep the test window visible and try again."
            ));
        }
        thread::sleep(Duration::from_millis(15));
    };
    let mic_enabled = mic.is_some();
    drop(mic);
    session.join();
    drop(window);
    let played = tone.is_some_and(|thread| thread.join().unwrap_or(false));
    let Some(clip) = result.context("Reclip recording check failed")? else {
        return Ok(());
    };
    let has_signal = |s: &std::sync::Arc<crate::replay::Sound>| {
        s.pcm
            .as_chunks::<2>()
            .0
            .iter()
            .any(|b| i16::from_le_bytes(*b).unsigned_abs() > 32)
    };
    let voice = if with_mic && !mic_enabled {
        "\nMicrophone off. No microphone audio saved."
    } else if !mic_enabled {
        ""
    } else if mux::voice_after_filter(&clip, settings.mix) {
        "\nMicrophone sound captured"
    } else if clip.mic.iter().any(has_signal) {
        "\nMic signal was muted or filtered out. Raise mic volume or lower the noise gate."
    } else if let MicStatus::Unavailable(error) = &mic_status {
        &format!("\n{error}")
    } else {
        "\nNo microphone sound detected. Check your input level and mute switch."
    };
    let sound = if settings.audio == Audio::Off {
        "Audio disabled".to_owned()
    } else if clip.sounds.iter().any(has_signal) {
        "Test sound captured".to_owned()
    } else if !played {
        "Could not play the test sound. Check the default sound device.".to_owned()
    } else {
        audio.unwrap_or_else(|| {
            "No sound detected. Check Windows audio output and process loopback support.".to_owned()
        })
    };
    let longest = clip
        .pictures
        .windows(2)
        .map(|pair| pair[1].pts.saturating_sub(pair[0].pts))
        .max()
        .unwrap_or(0);
    let total = clip.pictures.len();
    let saving = Instant::now();
    let path = mux::save_with_mix(
        clip,
        &settings.folder,
        "Reclip check",
        Local::now(),
        settings.mix,
    )?;
    let save_ms = saving.elapsed().as_millis();
    let file = std::fs::File::open(&path)?;
    let len = file.metadata()?.len();
    let header = mp4::Mp4Reader::read_header(file, len).context("Cannot reopen the test MP4")?;
    if header.duration() < Duration::from_secs(4) {
        bail!("The test clip was unexpectedly short.");
    }
    let track = header
        .tracks()
        .get(&1)
        .context("Missing test video track")?;
    let encoding = crate::check_stats::video_summary(track)?;
    let count = track.sample_count() as usize;
    if count != total {
        bail!("The saved test clip is missing video frames.");
    }
    let fps = count as f64 / track.duration().as_secs_f64();
    let gap_ms = longest as f64 / 10_000.;
    let mb = len as f64 / 1_000_000.;
    let summary = format!(
        "Saved a five-second test clip\n\n{video}\n{encoding}\n\
         {count} frames · {fps:.1} fps average · longest gap {gap_ms:.1} ms\n\
         {sound}{voice}\n{mb:.1} MB · saved in {save_ms} ms\n\n{}\n\nShow the clip in Explorer?",
        path.display()
    );
    let text: Vec<u16> = summary.encode_utf16().chain([0]).collect();
    if unsafe {
        MessageBoxW(
            null_mut(),
            text.as_ptr(),
            w!("Reclip recording check"),
            MB_YESNO | MB_ICONINFORMATION,
        )
    } == IDYES
    {
        library::reveal(&path)?;
    }
    Ok(())
}

pub struct CheckWindow(pub HWND);

impl CheckWindow {
    pub fn open(mic: bool) -> io::Result<Self> {
        unsafe {
            let class = WNDCLASSW {
                lpfnWndProc: Some(paint),
                hInstance: GetModuleHandleW(null()),
                lpszClassName: w!("Reclip.RecordingCheck"),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(io::Error::last_os_error());
            }
            let hwnd = CreateWindowExW(
                0,
                class.lpszClassName,
                if mic {
                    w!("Reclip recording check · Speak into your microphone")
                } else {
                    w!("Reclip recording check · Keep this window visible")
                },
                WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                960,
                540,
                null_mut(),
                null_mut(),
                class.hInstance,
                null(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(hwnd))
        }
    }

    pub fn pump(&self, elapsed: Duration) -> bool {
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            if IsWindow(self.0) == 0 {
                return false;
            }
            SetWindowLongPtrW(self.0, GWLP_USERDATA, elapsed.as_millis() as isize);
            InvalidateRect(self.0, null(), 0);
            UpdateWindow(self.0);
        }
        true
    }
}

impl Drop for CheckWindow {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

unsafe extern "system" fn paint(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg != WM_PAINT {
            return DefWindowProcW(hwnd, msg, wp, lp);
        }
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut area = RECT::default();
        GetClientRect(hwnd, &mut area);
        let time = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32;
        let fill = |rect, color| {
            let brush = CreateSolidBrush(color);
            FillRect(dc, &rect, brush);
            DeleteObject(brush);
        };
        fill(area, 0x101010);
        let left = (time % 2000) as i32 * (area.right - 68) / 2000;
        fill(
            RECT {
                left,
                right: left + 68,
                top: 0,
                bottom: area.bottom,
            },
            0x4785ff,
        );
        // A shifting stripe and elapsed counter make dropped frames visible.
        let title: Vec<u16> = format!("RECLIP     {:02}.{:03} s", time / 1000, time % 1000)
            .encode_utf16()
            .collect();
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0xffffff);
        let font = CreateFontW(
            -36,
            0,
            0,
            0,
            FW_SEMIBOLD as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32,
            w!("Segoe UI"),
        );
        let previous = SelectObject(dc, font);
        DrawTextW(
            dc,
            title.as_ptr(),
            title.len() as i32,
            &mut area,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
        SelectObject(dc, previous);
        DeleteObject(font);
        EndPaint(hwnd, &ps);
        0
    }
}

// Quiet mono calibration pulse, with a short fade at both ends.
fn play_tone() -> bool {
    let count = 12_000u32;
    crate::platform::play_tone((0..count).map(|i| {
        let fade = i.min(count - 1 - i).min(480) as f32 / 480.0;
        ((std::f32::consts::TAU * i as f32 / 80.).sin() * 2200. * fade) as i16
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_honors_mute_through_the_final_sample_and_never_rearms() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        // A first-time user may never have needed to write preferences.
        let mut mic = Some(listen_for_mute().unwrap());
        assert!(!mic_revoked(&path, &mut mic, true, None));
        assert!(mic.is_some());

        std::fs::write(&path, r#"{"microphone":false}"#).unwrap();
        assert!(mic_revoked(&path, &mut mic, true, None));
        assert!(mic.is_none());
        std::fs::write(&path, r#"{"microphone":true}"#).unwrap();
        assert!(!mic_revoked(&path, &mut mic, true, None));
        assert!(mic.is_none());

        for settings in [r#"{"audio":"Off"}"#, "broken"] {
            std::fs::write(&path, settings).unwrap();
            let mut mic = Some(listen_for_mute().unwrap());
            assert!(mic_revoked(&path, &mut mic, true, None));
            assert!(mic.is_none());
        }
        std::fs::write(
            &path,
            r#"{"microphone_device":{"id":"desk","name":"Desk mic"}}"#,
        )
        .unwrap();
        let mut pinned = Some(listen_for_mute().unwrap());
        assert!(!mic_revoked(&path, &mut pinned, true, Some("desk")));
        assert!(mic_revoked(&path, &mut pinned, true, Some("headset")));
        let mut default = Some(listen_for_mute().unwrap());
        assert!(mic_revoked(&path, &mut default, true, None));
        // Even if the file is still enabled, a live mute must reach all
        // simultaneous checks. A later test starts with a new event.
        std::fs::write(&path, r#"{"microphone":true}"#).unwrap();
        let mut one = Some(listen_for_mute().unwrap());
        let mut two = Some(listen_for_mute().unwrap());
        let guard = mute_checks().unwrap();
        // A mute followed by a rapid unmute still reaches both listeners.
        drop(guard);
        assert!(mic_revoked(&path, &mut one, false, None));
        assert!(mic_revoked(&path, &mut two, true, None));
        // Simulate an unwritable settings file. A diagnostic that hasn't
        // even started when the tray mute arrives must honor it too.
        let guard = mute_checks().unwrap();
        let mut late = Some(listen_for_mute().unwrap());
        assert!(mic_revoked(&path, &mut late, false, None));
        let mut later = Some(listen_for_mute().unwrap());
        assert!(mic_revoked(&path, &mut later, true, None));
        drop(guard);
        let mut next = Some(listen_for_mute().unwrap());
        assert!(!mic_revoked(&path, &mut next, false, None));
    }
}
