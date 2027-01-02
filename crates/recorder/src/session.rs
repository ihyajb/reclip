use crate::{
    Input,
    apps::Plan,
    audio_panel::Meter,
    platform,
    platform::AudioSource,
    recording::Tap,
    replay::{AppId, Picture, Replay},
    selection,
    talk::Gate,
};
use anyhow::{Result, anyhow};
use parking_lot::Mutex;
use reclip_core::{
    AppSound, AppStatus, Audio, GameWindow, MAX_APPS, MicStatus, Settings, State, TalkKey,
    TalkReader, log,
};
use reclip_video::{CaptureBorder, EncoderSettings, Event, ScreenshotRequest, Target};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
        mpsc::Sender,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub struct Session {
    pub id: u64,
    pub window: GameWindow,
    pub replay: Arc<Mutex<Replay>>,
    video_settings: (u32, u32, u32),
    audio: Audio,
    game_sound: bool,
    stop: Arc<AtomicBool>,
    video: Option<JoinHandle<()>>,
    mic_stop: Option<Arc<AtomicBool>>,
    game_meter: Arc<Meter>,
    mic_meter: Arc<Meter>,
    meter_enabled: bool,
    mic_device: Option<String>,
    talk: Talk,
    screenshot: ScreenshotRequest,
    apps: Vec<AppCapture>,
    app_status: Vec<(String, AppStatus)>,
    apps_checked: Instant,
}

/// The push to talk key, shared with the thread that reads the microphone.
type Talk = Arc<Mutex<Option<TalkKey>>>;

/// One running copy of an app that is recorded beside the game.
struct AppCapture {
    id: AppId,
    stop: Arc<AtomicBool>,
    meter: Arc<Meter>,
    issue: Option<String>,
}

impl Drop for AppCapture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Session {
    /// A full recording keeps its picture settings until it ends.
    pub fn matches(&self, window: &GameWindow, settings: &Settings, steady: bool) -> bool {
        (steady || self.video_settings == settings.video())
            && self.audio == settings.audio
            && self.game_sound == settings.game_sound
            && selection::same(&self.window, window)
    }

    pub fn start(
        id: u64,
        window: GameWindow,
        settings: &Settings,
        border: CaptureBorder,
        steady: Arc<AtomicBool>,
        tap: Option<Tap>,
        tx: Sender<Input>,
    ) -> Result<Self> {
        let target = Target {
            hwnd: window.hwnd,
            pid: window.pid,
        };
        let game = selection::label(&window, settings);
        let video_settings = settings.video();
        let (max_height, fps, bitrate) = video_settings;
        let profile = EncoderSettings {
            max_height,
            fps,
            bitrate,
        };
        let scope = settings.audio;
        let game_sound = settings.game_sound;
        let stop = Arc::new(AtomicBool::new(false));
        let mut replay = Replay::for_bitrate(settings.buffer_seconds, bitrate);
        if let Some(tap) = tap {
            replay.record(tap);
        }
        let replay = Arc::new(Mutex::new(replay));
        let game_meter = Arc::new(Meter::default());
        let meter = game_meter.clone();
        let ring = replay.clone();
        let flag = stop.clone();
        let screenshot = ScreenshotRequest::default();
        let asked = screenshot.clone();

        let video = thread::Builder::new()
            .name("window-capture".into())
            .spawn(move || {
                let control = tx.clone();
                let cancelled = flag.clone();
                let mut audio_started = false;
                let handler = move |event| {
                    if cancelled.load(Ordering::Acquire) {
                        return;
                    }
                    match event {
                        Event::Priority(Ok(priority)) => {
                            reclip_core::log::write(format_args!("GPU priority: {priority:?}"));
                        }
                        Event::Priority(Err(e)) => {
                            reclip_core::log::write(format_args!("GPU priority not raised: {e}"));
                        }
                        Event::BorderChanged { hidden, applied } => {
                            let _ = control.send(Input::BorderChanged(id, hidden, applied));
                        }
                        Event::SourceChanged { monitor, error } => {
                            let source = if monitor { "monitor" } else { "window" };
                            match error {
                                None => log::write(format_args!("Capturing the {source}")),
                                Some(e) => {
                                    log::write(format_args!("Capturing the {source}: {e}"));
                                }
                            }
                        }
                        Event::Screenshot(result) => {
                            let _ = control.send(Input::Picture(id, result));
                        }
                        Event::Started {
                            encoder,
                            hardware,
                            width,
                            height,
                            fps,
                        } => {
                            ring.lock().start(width, height);
                            let state = State::Recording {
                                game: game.clone(),
                                encoder,
                                hardware,
                                width,
                                height,
                                fps,
                            };
                            let _ = control.send(Input::Started(id, state));
                            if !audio_started
                                && (game_sound || scope != Audio::Game)
                                && let Some(source) = AudioSource::playback(scope, target.pid)
                            {
                                audio_started = true;
                                if let Err(e) = start_capture(
                                    id,
                                    Sink::Playback,
                                    source,
                                    None,
                                    meter.clone(),
                                    cancelled.clone(),
                                    Arc::downgrade(&ring),
                                    control.clone(),
                                ) {
                                    let _ = control.send(Input::Audio(id, Some(e.to_string())));
                                }
                            }
                        }
                        Event::Packet {
                            pts_100ns,
                            duration_100ns,
                            key,
                            data,
                        } => {
                            ring.lock().push_picture(Picture {
                                pts: pts_100ns,
                                duration: duration_100ns,
                                key,
                                data,
                            });
                        }
                    }
                };
                let result = catch_unwind(AssertUnwindSafe(|| {
                    reclip_video::run(
                        target,
                        profile,
                        flag.clone(),
                        border,
                        steady,
                        asked,
                        handler,
                    )
                }))
                .unwrap_or_else(|_| Err(anyhow!("Video capture stopped unexpectedly")));
                flag.store(true, Ordering::Release);
                let _ = tx.send(Input::Ended(id, result));
            })?;
        Ok(Self {
            id,
            window,
            replay,
            video_settings,
            audio: scope,
            game_sound,
            stop,
            video: Some(video),
            mic_stop: None,
            game_meter,
            mic_meter: Arc::new(Meter::default()),
            meter_enabled: false,
            mic_device: settings.microphone_device.as_ref().map(|d| d.id.clone()),
            talk: Arc::new(Mutex::new(settings.talk_key)),
            screenshot,
            apps: Vec::new(),
            app_status: Vec::new(),
            apps_checked: Instant::now(),
        })
    }

    pub fn enable_meters(&mut self, enabled: bool) {
        self.meter_enabled = enabled;
        self.game_meter.enable(enabled);
        self.mic_meter.enable(enabled);
        for app in &self.apps {
            app.meter.enable(enabled);
        }
    }

    /// App levels follow the order of the settings.
    pub fn read_meters(&self, settings: &Settings) -> reclip_core::AudioLevels {
        let mut levels = reclip_core::AudioLevels {
            game_db: self.game_meter.read(),
            mic_db: self.mic_meter.read(),
            ..Default::default()
        };
        for capture in &self.apps {
            let index = settings
                .apps
                .iter()
                .position(|app| app.exe.eq_ignore_ascii_case(&capture.id.exe));
            if let Some(index) = index.filter(|&index| index < MAX_APPS) {
                let level = &mut levels.apps_db[index];
                *level = (*level).max(capture.meter.read());
            }
        }
        levels
    }

    /// Follow the chosen apps as they start and close. A closed app keeps what
    /// it already recorded. Only turning it off discards that.
    pub fn sync_apps(&mut self, plan: Plan, tx: &Sender<Input>) {
        if self.stop.load(Ordering::Acquire) {
            return;
        }
        self.app_status = plan.status;
        // An app that is turned off may have started since the last check.
        let unchecked = self.apps_checked.elapsed() + Duration::from_secs(1);
        self.apps_checked = Instant::now();
        let mut blocked = Vec::new();
        self.apps.retain(|app| {
            if plan.blocked.contains(&app.id) {
                blocked.push(app.id.clone());
            }
            plan.targets.contains(&app.id)
        });
        // The captures above have stopped, so nothing can follow the cut.
        let mut replay = self.replay.lock();
        for id in blocked {
            replay.trim_app(&id, unchecked);
        }
        for (pid, exe) in plan.shared {
            replay.share_app(pid, exe);
        }
        drop(replay);
        for id in plan.targets {
            if self.apps.iter().any(|app| app.id == id) {
                continue;
            }
            let mut capture = AppCapture {
                id: id.clone(),
                issue: None,
                stop: Arc::new(AtomicBool::new(false)),
                meter: Arc::new(Meter::default()),
            };
            capture.meter.enable(self.meter_enabled);
            let started = start_capture(
                self.id,
                Sink::App(id.clone()),
                AudioSource::App(id.pid),
                None,
                capture.meter.clone(),
                capture.stop.clone(),
                Arc::downgrade(&self.replay),
                tx.clone(),
            );
            capture.issue = started.err().map(|error| error.to_string());
            self.apps.push(capture);
        }
    }

    /// Record how a capture is going. Returns the app's name if that changed.
    pub fn app_result(&mut self, pid: u32, issue: Option<String>) -> Option<&str> {
        let app = self.apps.iter_mut().find(|app| app.id.pid == pid)?;
        let changed = app.issue != issue;
        app.issue = issue;
        changed.then_some(app.id.exe.as_str())
    }

    /// One status for each listed app. A new one is idle until the next scan.
    pub fn app_status(&self, apps: &[AppSound]) -> Vec<AppStatus> {
        let status = |app: &AppSound| {
            let same = |exe: &str| exe.eq_ignore_ascii_case(&app.exe);
            let planned = self.app_status.iter().find(|(exe, _)| same(exe));
            let mut captures = self.apps.iter().filter(|c| same(&c.id.exe)).peekable();
            match planned
                .map(|(_, status)| status.clone())
                .unwrap_or_default()
            {
                AppStatus::Live if captures.peek().is_some() => captures
                    .try_fold(String::new(), |_, capture| capture.issue.clone())
                    .map_or(AppStatus::Live, AppStatus::Unavailable),
                status => status,
            }
        };
        apps.iter().map(status).collect()
    }

    pub fn stop_app(&mut self, exe: &str) {
        self.apps
            .retain(|app| !app.id.exe.eq_ignore_ascii_case(exe));
        self.replay.lock().clear_app(exe);
    }

    pub fn select_microphone(&mut self, id: Option<String>, tx: &Sender<Input>) {
        if id != self.mic_device {
            // No samples from the previously selected endpoint in a new save.
            self.set_microphone(false, tx);
            self.mic_device = id;
        }
    }

    /// The next picture arrives as an input of its own.
    pub fn ask_screenshot(&self) {
        self.screenshot.ask();
    }

    pub fn set_push_to_talk(&mut self, key: Option<TalkKey>) {
        // The microphone thread checks the key again under the same lock, so
        // nothing it let through before can follow this.
        let mut replay = self.replay.lock();
        let old = std::mem::replace(&mut *self.talk.lock(), key);
        if old.is_none() && key.is_some() {
            replay.clear_mic();
        }
    }

    // Only called after the video session starts. Repeated Started events
    // (e.g. a fallback encoder) must not start a second copy of the microphone.
    pub fn set_microphone(&mut self, enabled: bool, tx: &Sender<Input>) -> Option<MicStatus> {
        if !enabled {
            if let Some(stop) = self.mic_stop.take() {
                stop.store(true, Ordering::Release);
                self.replay.lock().clear_mic();
                // A late callback from the old device cannot reach the new meter.
                self.mic_meter = Arc::new(Meter::default());
                self.mic_meter.enable(self.meter_enabled);
            }
            return Some(MicStatus::Inactive);
        }
        if self.mic_stop.is_some() || self.stop.load(Ordering::Acquire) {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let result = start_capture(
            self.id,
            Sink::Microphone(self.talk.clone()),
            AudioSource::Microphone,
            self.mic_device.clone(),
            self.mic_meter.clone(),
            stop.clone(),
            Arc::downgrade(&self.replay),
            tx.clone(),
        );
        self.mic_stop = Some(stop);
        Some(match result {
            Ok(()) => MicStatus::Starting,
            Err(error) => MicStatus::Unavailable(format!("Mic unavailable · {error}")),
        })
    }

    pub fn current_mic(&self, stop: &Arc<AtomicBool>) -> bool {
        self.mic_stop
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, stop))
    }

    pub fn cancel(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(stop) = self.mic_stop.take() {
            stop.store(true, Ordering::Release);
        }
        self.apps.clear();
    }

    pub fn finished(&self) -> bool {
        self.video.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn join(mut self) {
        self.cancel();
        if let Some(thread) = self.video.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Where a capture's sound belongs in the replay.
enum Sink {
    Playback,
    Microphone(Talk),
    App(AppId),
}

#[expect(clippy::too_many_arguments, reason = "each one is moved to the thread")]
fn start_capture(
    id: u64,
    sink: Sink,
    source: AudioSource,
    device: Option<String>,
    meter: Arc<Meter>,
    stop: Arc<AtomicBool>,
    replay: Weak<Mutex<Replay>>,
    tx: Sender<Input>,
) -> Result<()> {
    let name = match sink {
        Sink::Playback => "loopback",
        Sink::Microphone(_) => "microphone",
        Sink::App(_) => "app-loopback",
    };
    thread::Builder::new().name(name.into()).spawn(move || {
        let report = |error: Option<String>| {
            let message = match &sink {
                Sink::Microphone(_) => Input::Microphone(
                    id,
                    stop.clone(),
                    error.map_or(MicStatus::Live, MicStatus::Unavailable),
                ),
                Sink::Playback => Input::Audio(id, error),
                // The app may have closed while this was on its way.
                Sink::App(_) if stop.load(Ordering::Acquire) => return,
                Sink::App(app) => Input::AppAudio(id, app.pid, error),
            };
            let _ = tx.send(message);
        };
        let mut failures = 0_u32;
        let (mut gate, mut reader) = (Gate::default(), TalkReader::default());
        while !stop.load(Ordering::Acquire) {
            let result = catch_unwind(AssertUnwindSafe(|| {
                platform::capture_audio(
                    source,
                    device.as_deref(),
                    &stop,
                    || report(None),
                    |mut sound| {
                        // Device activation and waits can outlive this session.
                        // Never pin its entire video history on the audio thread.
                        let Some(replay) = replay.upgrade() else {
                            return;
                        };
                        failures = 0;
                        // Read the key first. Asking a controller can take
                        // a moment and the replay is needed elsewhere.
                        let talk = match &sink {
                            Sink::Microphone(talk) => *talk.lock(),
                            _ => None,
                        };
                        let held = talk.is_some_and(|key| reader.held(key));
                        if !gate.pass(talk, held, &mut sound) {
                            return;
                        }
                        meter.observe(&sound.pcm);
                        // Serialize the final cancellation check with clear_mic.
                        // Even a pending callback cannot restore muted audio.
                        let mut replay = replay.lock();
                        if !stop.load(Ordering::Acquire) {
                            match &sink {
                                // The key has changed since. Drop this one.
                                Sink::Microphone(key) if *key.lock() != talk => {}
                                Sink::Microphone(_) => replay.push_mic(sound),
                                Sink::Playback => replay.push_sound(sound),
                                Sink::App(app) => replay.push_app(app, sound),
                            }
                        }
                    },
                )
            }))
            .unwrap_or_else(|_| Err(anyhow!("Audio capture stopped unexpectedly")));
            if stop.load(Ordering::Acquire) {
                break;
            }
            let Err(error) = result else {
                break;
            };
            failures = failures.saturating_add(1);
            let issue = match source {
                AudioSource::Game(_) => "Game audio unavailable",
                AudioSource::System | AudioSource::App(_) => "App audio unavailable",
                AudioSource::Microphone => {
                    "Mic unavailable. Check your Windows input device and microphone access"
                }
            };
            report(Some(format!("{issue} · {error}")));
            // An output device, an absent mic, a denied permission or an app
            // can recover mid-game.
            // Back off after two quick retries. Reopening it must not
            // require toggling mute and erasing the earlier conversation.
            let delay = if failures >= 3 { 150 } else { 20 };
            for _ in 0..delay {
                if stop.load(Ordering::Acquire) {
                    return;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
    })?;
    Ok(())
}

#[cfg(all(test, windows))]
pub mod live;
