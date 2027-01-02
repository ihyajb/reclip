//! The recorder is the single owner of game selection, preferences and saves.
//! Capture threads never wait for the gallery, storage, or a user interaction.
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, ensure};
use chrono::{DateTime, Local};
use reclip_core::{
    AppSound, AppStatus, Audio, BorderStatus, Command, GameWindow, MAX_APPS, MAX_SECONDS,
    MIN_SECONDS, MicStatus, Quality, Settings, Snapshot, State, library, log,
    updates::{Install, UpdateInfo},
    valid_shortcuts,
};

use reclip_video::{BorderAccess, CaptureBorder};

use crate::{
    Input, Launch, Notice, SavedClip, SavedScreenshot, apps,
    audio_panel::AudioPanel,
    config::{self, Preferences},
    gallery::Gallery,
    mux,
    platform::{self, Tray},
    recording::{self, Message, Recorder},
    replay::{Clip, Replay},
    screenshot,
    selection::{self, Desktop},
    session::Session,
    updates::{Checker, install::Updater},
};

const MAX_GAMES: usize = 1024;

/// How long recording may wait at startup for the release check, and then for
/// the download of an update.
const CHECK_HOLD: Duration = Duration::from_secs(12);
const DOWNLOAD_HOLD: Duration = Duration::from_secs(90);
/// Windows can start Reclip before the network is up.
const CHECK_AGAIN: Duration = Duration::from_secs(3);

/// Recording waits for an automatic update that runs when Reclip opens.
struct Hold {
    until: Instant,
    check: Option<Instant>,
    background: bool,
}

/// How often to look for chosen apps that started or closed during a game.
const APP_SCAN: Duration = Duration::from_secs(4);

fn add_game(games: &mut Vec<String>, exe: &str) -> Result<()> {
    if !games.iter().any(|s| s.eq_ignore_ascii_case(exe)) {
        ensure!(games.len() < MAX_GAMES, "The game list is full");
        games.push(exe.to_owned());
        games.sort_by_cached_key(|s| s.to_ascii_lowercase());
    }
    Ok(())
}

fn add_missing_games(games: &mut Vec<String>) -> Result<()> {
    let missing: Vec<_> = {
        let contains = reclip_core::game_lookup(games);
        reclip_core::DEFAULT_GAMES
            .iter()
            .filter_map(|&(exe, _)| (!contains(exe)).then_some(exe))
            .collect()
    };
    ensure!(
        games.len() + missing.len() <= MAX_GAMES,
        "That would exceed the {MAX_GAMES} game limit. Remove some games first."
    );
    games.extend(missing.into_iter().map(String::from));
    games.sort_by_cached_key(|name| name.to_ascii_lowercase());
    Ok(())
}

// One write in progress and one queued snapshot. Count the active job
// as well as the channel, even if the writer hasn't woken up yet.
pub const MAX_PENDING_SAVES: usize = 2;
/// A 4K picture takes about 60 MB until it is written.
const MAX_SCREENSHOTS: usize = 3;

struct Save {
    clip: Clip,
    kept: Option<u64>,
    source: (u64, u32),
    mix: reclip_core::RecordingMix,
    folder: PathBuf,
    game: String,
    when: DateTime<Local>,
}

/// Footage from a capture that ended before anyone saved it. It stays available
/// until new footage arrives, it has been saved, or the user pauses.
struct Kept {
    id: u64,
    window: GameWindow,
    replay: Replay,
    saving: bool,
}

/// A full recording. It stays on its window, whatever else is in front.
struct Recording {
    id: u64,
    window: GameWindow,
    recorder: Recorder,
    /// Since when capture has been failing.
    failing: Option<Instant>,
}

/// Capture gets this long to come back before a recording is finished.
const RECORDING_PATIENCE: Duration = Duration::from_secs(45);

struct Retry {
    window: GameWindow,
    time: Instant,
    message: String,
}

// The gallery displays whole seconds but a partial first second is already
// savable. Keep the recorder's exact times off the wire between UI changes.
fn displayed_buffer(ms: u64) -> u64 {
    match ms {
        0 => 0,
        1..1000 => 1,
        _ => ms / 1000 * 1000,
    }
}

/// Use the volumes that apply now. An app that is off or silent leaves no track.
fn apply_levels(clip: &mut Clip, apps: &[AppSound]) {
    for track in &mut clip.apps {
        track.level = apps
            .iter()
            .find(|app| app.enabled && app.exe.eq_ignore_ascii_case(&track.exe))
            .map_or(0, |app| app.level);
    }
    clip.apps.retain(|track| track.level > 0);
}

/// Only the open picker needs unrelated applications' window titles. While
/// paused, even an empty picker doesn't invalidate the pinned game. Resume
/// always checks that the handle, PID and executable still match.
fn inventory(
    watch_windows: bool,
    paused: bool,
    settings: &Settings,
    manual: &mut Option<GameWindow>,
    mut scan: impl FnMut(Option<&[String]>) -> std::io::Result<Desktop>,
) -> std::io::Result<Desktop> {
    let auto = settings.auto && !settings.games.is_empty();
    let desktop = if watch_windows {
        scan(None)?
    } else if paused {
        return Ok(Desktop::default());
    } else if let Some(window) = manual.as_ref() {
        let pinned = scan(Some(std::slice::from_ref(&window.exe)))?;
        if auto && pinned.find(window).is_none() {
            // The pinned window closed. Check already running games now.
            scan(Some(&settings.games))?
        } else {
            pinned
        }
    } else if auto {
        scan(Some(&settings.games))?
    } else {
        return Ok(Desktop::default());
    };
    if !paused && manual.as_ref().is_some_and(|w| desktop.find(w).is_none()) {
        *manual = None;
    }
    Ok(desktop)
}

struct Controller {
    tx: Sender<Input>,
    writer: SyncSender<Save>,
    tray: Tray,
    gallery: Option<Gallery>,
    audio: AudioPanel,
    storage: crate::storage::Maintenance,
    watch_windows: bool,
    /// The gallery is waiting for a new shortcut to be pressed.
    listening: bool,
    sent: Option<Arc<Snapshot>>,
    config_path: PathBuf,
    state: Snapshot,
    border: CaptureBorder,
    paused: bool,
    manual: Option<GameWindow>,
    desktop: Desktop,
    last_scan: Instant,
    app_scan: Instant,
    next_id: u64,
    session: Option<Session>,
    stopping: Option<Session>,
    kept: Option<Kept>,
    recording: Option<Recording>,
    /// Stopped, but still writing the end of the file.
    finishing: Vec<Recording>,
    /// Tells the capture to keep its picture size.
    steady: Arc<AtomicBool>,
    retry: Option<Retry>,
    audio_issue: Option<String>,
    settings_issue: Option<String>,
    write_issue: Option<String>,
    #[cfg(windows)]
    muted_checks: Option<std::os::windows::io::OwnedHandle>,
    notice_until: Instant,
    background_alert: Option<String>,
    logged: (String, Option<(String, Instant)>),
    saves: usize,
    /// Screenshots that are being written.
    screenshots: Vec<thread::JoinHandle<()>>,
    releases: Checker,
    updater: Updater,
    hold: Option<Hold>,
    /// The updater is waiting for Reclip to close.
    leaving: bool,
}

pub fn run(tx: Sender<Input>, rx: Receiver<Input>, tray: Tray, launch: Launch) -> Result<()> {
    let background = launch.background;
    let path = config::location()?;
    let (pref, mut settings_issue) = match config::load(&path) {
        Ok(pref) => (pref, None),
        Err(error) => {
            let copy = config::keep_unreadable(&path);
            let kept = match copy.as_deref().ok().and_then(|p| p.file_name()) {
                Some(name) => format!(" The old settings are in {}.", name.display()),
                None => String::new(),
            };
            log::write(format_args!("{error:#}.{kept}"));
            let pref = Preferences {
                paused: true,
                catalog_version: config::CATALOG_VERSION,
                // An unreadable preference file may contain an opt-out.
                settings: Settings {
                    update_reminders: false,
                    microphone: false,
                    ..Default::default()
                },
            };
            let issue = format!("{error}. Paused until you choose Resume.{kept}");
            (pref, Some(issue))
        }
    };
    if let Err(error) = config::check_folder(&pref.settings.folder) {
        settings_issue = Some(error.to_string());
    }
    let settings = &pref.settings;
    let (height, fps, bitrate) = settings.video();
    log::write(format_args!(
        "Reclip {} started. {:?} ({height}p{fps}, {} Mbps), {} s, audio {:?}, {} other app(s), mic {}{}",
        reclip_core::VERSION,
        settings.quality,
        bitrate / 1_000_000,
        settings.buffer_seconds,
        settings.audio,
        settings.recorded_apps().count(),
        if settings.mic_enabled() { "on" } else { "off" },
        if pref.paused { ", paused" } else { "" },
    ));
    crate::leftovers::start(&settings.folder, &settings.screenshot_folder, tx.clone());
    let (writer, requests) = mpsc::sync_channel::<Save>(MAX_PENDING_SAVES);
    let sender = tx.clone();
    let worker = thread::Builder::new()
        .name("mp4-writer".into())
        .spawn(move || {
            platform::writer_priority();
            for job in requests {
                let result = std::panic::catch_unwind(|| {
                    mux::save_recording(job.clip, &job.folder, &job.game, job.when, job.mix)
                })
                .unwrap_or_else(|_| Err(anyhow!("The MP4 writer stopped unexpectedly")));
                // A catalog write failure must never hide a published MP4
                // or register an imported file as a recorder-owned replay.
                let saved = match result {
                    Ok(saved) => saved,
                    Err(error) => {
                        let _ = sender.send(Input::Saved(job.kept, Err(error)));
                        continue;
                    }
                };
                let indexed = saved.recording.and_then(|recording| {
                    std::panic::catch_unwind(|| {
                        library::catalog::Store::for_folder(&job.folder)?.recorded(
                            &saved.path,
                            &job.game,
                            recording,
                        )
                    })
                    .unwrap_or_else(|_| {
                        Err(std::io::Error::other(
                            "Library indexing stopped unexpectedly",
                        ))
                    })
                });
                let _ = sender.send(Input::Saved(
                    job.kept,
                    Ok(SavedClip {
                        path: saved.path,
                        source: job.source,
                        duration_ms: saved.duration_ms,
                    }),
                ));
                if !matches!(indexed, Ok(false)) {
                    let _ = sender.send(Input::Indexed(job.folder, indexed));
                }
            }
        })?;
    let mut releases = Checker::load(&path);
    let opened_by_updater = launch.updated || launch.broken.is_some();
    let auto = pref.settings.auto_update && !opened_by_updater;
    let mut updater = Updater::load(&path);
    if let Some(release) = launch.broken {
        updater.fail(format!(
            "Reclip {} didn't start, so {} was restored.",
            release.version(),
            reclip_core::VERSION
        ));
        releases.mark_broken(release);
    }
    let mut app = Controller {
        tx,
        writer,
        tray,
        gallery: None,
        audio: AudioPanel::default(),
        storage: Default::default(),
        watch_windows: false,
        listening: false,
        sent: None,
        config_path: path,
        #[cfg(windows)]
        muted_checks: if pref.settings.mic_enabled() {
            None
        } else {
            crate::check::mute_checks().ok()
        },
        state: Snapshot {
            settings: pref.settings,
            start_on_login: platform::start_on_login(),
            ..Default::default()
        },
        releases,
        updater,
        hold: None,
        leaving: false,
        border: CaptureBorder::default(),
        paused: pref.paused,
        manual: None,
        desktop: Desktop::default(),
        last_scan: Instant::now(),
        app_scan: Instant::now(),
        next_id: 0,
        session: None,
        stopping: None,
        kept: None,
        recording: None,
        finishing: Vec::new(),
        steady: Arc::default(),
        retry: None,
        audio_issue: None,
        settings_issue,
        write_issue: None,
        notice_until: Instant::now(),
        background_alert: None,
        logged: Default::default(),
        saves: 0,
        screenshots: Vec::new(),
    };
    if !background {
        app.open()?;
    }
    if launch.updated {
        app.tray.notify(
            &format!("Updated to Reclip {}", reclip_core::VERSION),
            false,
        );
    } else if let Install::Failed(message) = app.updater.state() {
        app.tray.notify(&message, true);
    }
    // Only an installed copy can update itself. Look before the first tick,
    // so nothing is recording when Reclip restarts.
    if auto && app.updater.supported() {
        app.hold = Some(Hold {
            until: Instant::now() + CHECK_HOLD,
            check: None,
            background,
        });
        app.check_releases();
    }
    app.show_updates();
    // Persist only the user's preference. A new process must obtain its
    // own permission. Never ask on a default installation.
    if app.state.settings.hide_capture_border && app.request_border_access().is_err() {
        app.border_result(BorderAccess::Unavailable);
    }
    app.tick();
    app.publish();
    #[cfg(windows)]
    if launch.updated {
        crate::updates::apply::announce();
    }
    // An update stored earlier is only useful to an automatic one. The one
    // that just finished must stay until the updater knows this copy works.
    if !auto {
        app.updater.clean();
    }
    let mut scan_at = Instant::now() + app.interval();
    loop {
        let wake = app.audio.deadline(app.session.is_some(), scan_at);
        match rx.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            Ok(Input::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Ok(input) => {
                if let Err(error) = app.handle(input) {
                    app.notice(format!("{error:#}"), true);
                }
                if app.leaving {
                    break;
                }
                if app.gallery.is_none()
                    && let Err(error) = app.storage.start_next(&app.tx)
                {
                    app.notice(format!("Couldn't start storage cleanup. {error}"), true);
                }
                if !cfg!(windows) && app.gallery.is_none() && !app.storage.busy() {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) if Instant::now() < scan_at => {
                let was_testing = app.state.testing_input;
                app.audio
                    .update(app.session.as_ref(), app.gallery.as_ref(), &mut app.state);
                if was_testing != app.state.testing_input {
                    app.publish();
                }
                continue;
            }
            Err(RecvTimeoutError::Timeout) => {}
        }
        app.check_hold();
        if Instant::now() >= scan_at {
            app.timer();
            if app.app_scan.elapsed() >= APP_SCAN {
                app.sync_apps();
            }
            app.check_if_idle();
            scan_at = Instant::now() + app.interval();
        } else {
            scan_at = scan_at.min(Instant::now() + app.interval());
        }
        app.audio
            .update(app.session.as_ref(), app.gallery.as_ref(), &mut app.state);
        app.publish();
    }

    log::write("Quitting");
    // Stop before the next recycle. The active one must finish its recovery checks.
    app.storage.pause();
    app.audio.stop_test(&mut app.state);
    if let Some(gallery) = app.gallery.take() {
        gallery.close();
    }
    app.stop_recording();
    if let Some(session) = app.session.take() {
        session.join();
    }
    // Finish the file while the clips below are still being written.
    for recording in app.finishing.drain(..) {
        recording.recorder.join();
    }
    if let Some(session) = app.stopping.take() {
        session.join();
    }
    // Let any shell operation finish its recovery checks before exit.
    app.storage.finish();
    // Close the queue, letting a just-saved clip finish even if Quit followed F8.
    drop(app.writer);
    let _ = worker.join();
    for shot in app.screenshots.drain(..) {
        let _ = shot.join();
    }
    for input in rx.try_iter() {
        let problem = match input {
            Input::Screenshot(Err(error)) => format!("Could not save a screenshot: {error:#}"),
            Input::Saved(_, Err(error)) => format!("Could not save a pending clip: {error:#}"),
            Input::Recorded(_, outcome) => match outcome.error {
                Some(error) => format!("The recording has a problem: {error}"),
                None => continue,
            },
            _ => continue,
        };
        log::write(&problem);
        platform::show_error(&problem);
    }
    Ok(())
}

impl Controller {
    fn interval(&self) -> Duration {
        if self.stopping.is_some() {
            return Duration::from_millis(80);
        }
        if self.watch_windows
            || self.hold.is_some()
            || self.state.notice.is_some()
            || self.session.is_some()
            || self.recording.is_some()
            || (!self.paused && self.manual.is_some())
        {
            return Duration::from_secs(1);
        }
        if self.paused || !self.state.settings.auto || self.state.settings.games.is_empty() {
            return Duration::from_secs(60);
        }
        if self.gallery.is_some() {
            Duration::from_secs(1)
        } else {
            Duration::from_millis(750)
        }
    }

    // Evaluate after the desktop scan so a game starting on the same tick
    // always gets priority. No extra wakeups or persistent network thread.
    fn check_if_idle(&mut self) {
        if (self.state.settings.update_reminders || self.auto_update())
            && self.hold.is_none()
            && self.session.is_none()
            && self.stopping.is_none()
            && self.recording.is_none()
            && self.finishing.is_empty()
            && self.saves == 0
            && self.releases.due()
        {
            self.check_releases();
        }
    }

    fn timer(&mut self) {
        // During teardown the 80 ms timer checks for thread completion.
        // Keep picker refreshes at their normal cadence if shutdown is slow.
        if let Some(session) = &self.stopping
            && !session.finished()
            && (!self.watch_windows || self.last_scan.elapsed() < Duration::from_secs(1))
        {
            return;
        }
        // With the picker closed, an unchanged foreground needs only a
        // cheap HWND check. Periodic scans catch games launched in the background.
        // Commands, encoder errors and window-close events bypass this cache.
        if !self.watch_windows
            && self.stopping.is_none()
            && self.last_scan.elapsed() < Duration::from_secs(6)
            && self.windows_unchanged()
        {
            return;
        }
        self.tick();
    }

    /// The window that was picked by hand, or that is being recorded.
    fn pinned(&self) -> Option<&GameWindow> {
        let recorded = self.recording.as_ref().map(|r| &r.window);
        recorded.or(self.manual.as_ref())
    }

    fn windows_unchanged(&self) -> bool {
        let target = match self.state.state {
            State::Idle => None,
            State::Recording { .. } => self.session.as_ref().map(|s| (&s.window, false)),
            // Minimize releases the session. Check the last chosen HWND and
            // PID directly so restoring it wakes capture on the next tick.
            State::Suspended { .. } => {
                let Some(window) =
                    self.desktop
                        .choose(&self.state.settings, self.paused, self.pinned(), None)
                else {
                    return false;
                };
                Some((window, true))
            }
            _ => return false,
        };
        platform::unchanged(self.desktop.foreground, target)
    }

    fn open(&mut self) -> Result<()> {
        if self.gallery.as_mut().is_some_and(Gallery::activate) {
            return Ok(());
        }
        self.audio
            .watch(false, &mut self.state, self.session.as_mut(), &self.tx)?;
        // An active shell operation cannot be interrupted safely. Keep the
        // tray responsive and open on Cleaned so the first scan is current.
        if self.storage.pause() {
            return Ok(());
        }
        self.gallery = Some(Gallery::open(self.tx.clone())?);
        self.state.start_on_login = platform::start_on_login();
        self.watch_windows = false;
        self.listening = false;
        self.state.windows.clear();
        self.sent = None;
        Ok(())
    }

    fn notice(&mut self, message: String, warning: bool) {
        if warning {
            log::write(&message);
        }
        if self.gallery.is_none() || warning {
            self.tray.notify(&message, warning);
        }
        self.state.notice_is_error = warning;
        self.state.notice = Some(message);
        self.notice_until = Instant::now() + Duration::from_secs(5);
    }

    /// Log a change of state or warning once, not on every refresh. A window
    /// that rarely changes, such as a chat, keeps raising the same warning.
    fn record_status(&mut self) {
        let state = match &self.state.state {
            State::Paused => "Paused".into(),
            State::Idle => "Idle".into(),
            State::Suspended { game } => format!("Minimized: {game}"),
            State::Starting { game } => format!("Starting: {game}"),
            State::Recording {
                game,
                encoder,
                hardware,
                width,
                height,
                fps,
            } => format!(
                "Recording: {game}, {width}x{height} at {fps} fps, {encoder} ({})",
                if *hardware { "hardware" } else { "software" }
            ),
            State::Error { message } => format!("Error: {message}"),
        };
        if self.logged.0 != state {
            log::write(&state);
            self.logged.0 = state;
        }
        if let Some(warning) = &self.state.warning
            && should_log(&self.logged.1, warning, Instant::now())
        {
            log::write(format_args!("Warning: {warning}"));
            self.logged.1 = Some((warning.clone(), Instant::now()));
        }
    }

    fn publish(&mut self) {
        if Instant::now() >= self.notice_until {
            self.state.notice = None;
            self.state.notice_is_error = false;
        }
        self.state.manual = self.manual.is_some();
        self.state.saving = self.saves > 0 || !self.finishing.is_empty();
        self.watch_recording();
        self.state.recording = self.recording.as_ref().map(|r| r.recorder.status());
        self.state.save_queued = self.saves >= MAX_PENDING_SAVES;
        let (mut buffered_ms, live, stale) =
            self.session.as_ref().map_or((0, false, false), |session| {
                let mut replay = session.replay.lock();
                let replaced = replay.take_replaced();
                let status = (replay.buffered_ms(), replay.live(), replay.stale());
                drop(replay);
                // Free the old packets without holding up the capture threads.
                drop(replaced);
                status
            });
        if buffered_ms > 0 {
            self.kept = None;
        } else if let Some(kept) = self.kept.as_ref().filter(|kept| !kept.saving) {
            buffered_ms = kept.replay.buffered_ms();
        }
        self.state.buffered_ms = displayed_buffer(buffered_ms);
        self.state.held = buffered_ms > 0 && !live;
        self.state.busy_shortcuts = self.tray.publish(
            &self.state,
            self.saves,
            self.state.update_reminder().is_some(),
            self.listening,
        );
        let busy: Vec<_> = self.state.conflicts().map(ToString::to_string).collect();
        let hotkey_issue = self.state.shortcut_conflict().then(|| {
            format!(
                "{} {} in use. Choose another key in Settings → Keybinds.",
                busy.join(" and "),
                if busy.len() == 1 { "is" } else { "are" }
            )
        });
        self.state.warning = self
            .write_issue
            .clone()
            .or_else(|| self.settings_issue.clone())
            .or_else(|| {
                stale.then(|| {
                    let rest = if self.recording.is_some() {
                        "The recording continues when they arrive."
                    } else {
                        "You can still save the last replay."
                    };
                    format!("Waiting for fresh frames from the game window. {rest}")
                })
            })
            .or_else(|| self.audio_issue.clone())
            .or_else(|| hotkey_issue.clone());
        self.record_status();
        // Once per failure transition, including when the key is already owned
        // by another application. Do not repeat on each automatic retry.
        if self.gallery.is_none() {
            let issue = self.write_issue.as_deref().or(match &self.state.state {
                State::Error { message } => Some(message.as_str()),
                State::Recording { .. } => {
                    hotkey_issue.as_deref().or(match &self.state.microphone {
                        MicStatus::Unavailable(reason) => Some(reason.as_str()),
                        _ => None,
                    })
                }
                _ => None,
            });
            if let Some(text) = issue {
                if self.background_alert.as_deref() != Some(text) {
                    self.tray.notify(text, true);
                    self.background_alert = Some(text.to_owned());
                }
            } else if !matches!(self.state.state, State::Starting { .. }) {
                self.background_alert = None;
            }
        }
        if let Some(editor) = self.gallery.as_ref()
            && self.sent.as_deref() != Some(&self.state)
        {
            // The pipe worker and the next comparison can share one copy of
            // the settings, game list and any open window or audio pickers.
            let state = Arc::new(self.state.clone());
            editor.send(state.clone());
            self.sent = Some(state);
        }
    }

    fn handle(&mut self, input: Input) -> Result<()> {
        match input {
            Input::Open => {
                self.open()?;
                self.tick();
            }
            Input::Closed(pid) if self.gallery.as_ref().is_some_and(|g| g.pid() == pid) => {
                if let Some(gallery) = self.gallery.take() {
                    gallery.close();
                }
                // Recheck the persisted limit even after an interrupted quit
                // or if the editor closed before its final message arrived.
                self.storage.request(&self.state.settings.folder);
                self.sent = None;
                self.audio
                    .watch(false, &mut self.state, self.session.as_mut(), &self.tx)?;
                self.watch_windows = false;
                self.listening = false;
                self.state.windows.clear();
                self.desktop = Desktop::default();
                self.tick();
            }
            Input::Folder => {
                // Select the last completed replay for drag-and-drop sharing.
                // Do no folder scanning or file checks until the tray click.
                let folder = &self.state.settings.folder;
                let last = self
                    .state
                    .saved
                    .as_deref()
                    .filter(|p| p.parent() == Some(folder));
                if !last.is_some_and(|file| library::reveal(file).is_ok()) {
                    library::open_folder(folder)?;
                }
            }
            Input::TogglePause => self.command(if self.paused {
                Command::Resume
            } else {
                Command::Pause
            })?,
            Input::Command(cmd) => self.command(cmd)?,
            // Closing an editor and immediately reopening it can leave
            // pending commands in the old reader's queue. In particular a
            // late WatchWindows(true) must not reactivate title collection.
            Input::GalleryCommand(pid, cmd)
                if self.gallery.as_ref().is_some_and(|g| g.pid() == pid) =>
            {
                self.command(cmd)?
            }
            Input::UpdateChecked(id, result) => {
                if self.releases.finish(id, result) {
                    self.follow_check();
                }
                self.show_updates();
            }
            Input::Update(id, event) => {
                let prepared = self.updater.handle(id, event, self.hold.is_some());
                self.show_updates();
                if let Some(prepared) = prepared {
                    self.publish();
                    match prepared.go(self.gallery.is_some()) {
                        Ok(()) => self.leaving = true,
                        Err(error) => {
                            self.updater.abandoned(error);
                            self.release_hold();
                        }
                    }
                } else if !self.updater.busy() {
                    self.release_hold();
                }
            }
            Input::BorderAccess(access) if self.state.border == BorderStatus::Requesting => {
                self.border_result(access);
            }
            Input::BorderChanged(id, hidden, applied)
                if self.active(id)
                    && matches!(
                        self.state.border,
                        BorderStatus::Normal | BorderStatus::ChangeFailed
                    )
                    && hidden == self.border.hide_requested() =>
            {
                self.state.border = if applied {
                    BorderStatus::Normal
                } else {
                    BorderStatus::ChangeFailed
                };
            }
            Input::Started(id, state) if self.active(id) => {
                // A resized window starts again too. Mention the CPU only once.
                let software = |state: &State| {
                    matches!(
                        state,
                        State::Recording {
                            hardware: false,
                            ..
                        }
                    )
                };
                if software(&state) && !software(&self.state.state) {
                    self.notice(
                        "Hardware encoding unavailable. Using CPU at up to 720p30.".into(),
                        true,
                    );
                }
                // A fallback encoder also starts again. Once is enough.
                if !matches!(self.state.state, State::Recording { .. }) {
                    self.remember_icon();
                }
                self.state.state = state;
                self.relabel();
                self.sync_microphone();
                self.sync_apps();
            }
            Input::Microphone(id, token, status)
                if self
                    .session
                    .as_ref()
                    .is_some_and(|s| s.id == id && s.current_mic(&token)) =>
            {
                self.state.microphone = status;
            }
            Input::Audio(id, issue) if self.active(id) => {
                if self.audio_issue != issue
                    && let Some(text) = &issue
                {
                    self.notice(text.clone(), true);
                }
                self.audio_issue = issue;
            }
            Input::AppAudio(id, pid, issue) if self.active(id) => {
                if let Some(session) = &mut self.session
                    && let Some(exe) = session.app_result(pid, issue.clone())
                    && let Some(issue) = issue
                {
                    log::write(format_args!("Can't record {exe}. {issue}"));
                }
                self.show_apps();
            }
            Input::Ended(id, outcome) if self.active(id) => {
                let window = self.session.as_ref().unwrap().window.clone();
                self.stop_session();
                // A closed window drops out on this tick. If Windows ends
                // capture but keeps the HWND, back off before reacquiring it.
                let (wait, message) = match outcome {
                    Ok(()) => (2, "Capture stopped. Reconnecting…".to_owned()),
                    Err(error) => (15, format!("{error:#}")),
                };
                self.retry = Some(Retry {
                    window,
                    time: Instant::now() + Duration::from_secs(wait),
                    message,
                });
                self.tick();
            }
            Input::Inputs(result) => {
                let inputs = &mut self.state.inputs;
                inputs.loading = false;
                if self.audio.watching {
                    match result {
                        Ok(devices) => inputs.devices = devices,
                        Err(error) => inputs.error = Some(format!("Can't list inputs. {error}")),
                    }
                }
            }
            Input::SoundApps(result) => {
                let list = &mut self.state.sound_apps;
                list.loading = false;
                if self.audio.watching {
                    // The current game already has its own row.
                    let game = self.session.as_ref().map(|s| s.window.exe.as_str());
                    let other =
                        |exe: &String| !game.is_some_and(|game| game.eq_ignore_ascii_case(exe));
                    match result {
                        Ok(apps) => list.apps = apps.into_iter().filter(other).collect(),
                        Err(error) => list.error = Some(format!("Can't list apps. {error}")),
                    }
                }
            }
            Input::TestEnded(token, result) => {
                if self.audio.ended(token, &mut self.state) {
                    // Keep device failures beside the meter. They clear on
                    // retry rather than covering a successful input test.
                    self.state.inputs.test_error = result.err().map(|error| error.to_string());
                }
            }
            Input::Indexed(folder, result) => {
                if result.context("Replay saved, but it couldn't be indexed for cleanup")? {
                    self.storage.request(&folder);
                }
            }
            Input::Recorded(id, outcome) => self.recorded(id, outcome)?,
            Input::Recovered(paths) => {
                log::write(format_args!(
                    "Recovered {} interrupted recordings",
                    paths.len()
                ));
                self.notice("Recovered a recording that was interrupted".into(), false);
                if let Some(path) = paths.into_iter().next_back()
                    && path.parent() == Some(self.state.settings.folder.as_path())
                {
                    self.state.saved = Some(path);
                }
            }
            Input::Cleaned(result) => {
                if self.storage.finish() {
                    self.open()?;
                    self.tick();
                }
                result.context("Automatic cleanup stopped")?;
            }
            Input::Saved(kept, result) => {
                self.saves = self.saves.saturating_sub(1);
                // Footage that is safely on disk needs no more memory or key.
                // After a failed write the user can try again.
                if let Some(old) = &mut self.kept
                    && kept == Some(old.id)
                {
                    old.saving = false;
                    if result.is_ok() {
                        self.kept = None;
                    }
                }
                let saved = result.context("Could not save replay")?;
                log::write(format_args!("Saved a {} ms replay", saved.duration_ms));
                let path = saved.path;
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.confirm(
                    saved.source,
                    Notice::Clip {
                        duration_ms: saved.duration_ms,
                    },
                    format!("Saved {name}"),
                );
                if path.parent() == Some(self.state.settings.folder.as_path()) {
                    self.state.saved = Some(path);
                    // A drive that was missing at startup is back.
                    self.settings_issue = None;
                }
            }
            Input::Picture(id, result) if self.active(id) => {
                let image = result
                    .map_err(anyhow::Error::msg)
                    .context("Couldn't take a screenshot")?;
                self.write_screenshot(image)?;
            }
            Input::Screenshot(result) => {
                let saved = result.context("Could not save the screenshot")?;
                let name = saved.path.file_name().unwrap_or_default().to_string_lossy();
                let text = format!("Saved {name}");
                let (width, height) = saved.size;
                self.confirm(saved.source, Notice::Screenshot(width, height), text);
                self.state.screenshot = Some(saved.path);
            }
            // Late events from a window that was closed or replaced must not
            // change the new session's status or resources.
            _ => {}
        }
        Ok(())
    }

    /// Tell the player that a key press worked, the way they chose.
    fn confirm(&mut self, source: (u64, u32), notice: Notice, text: String) {
        let feedback = self.state.settings.save_feedback;
        if feedback.sound() {
            platform::save_sound();
        }
        // A minimized gallery cannot display its toast. When it's
        // foreground, keep the existing interactive Show in folder action.
        if feedback.notification()
            && !self
                .tray
                .overlay(source, notice, self.gallery.as_ref().map(Gallery::pid))
        {
            self.notice(text, false);
        }
    }

    /// Record everything from now on, instead of keeping a replay.
    fn start_recording(&mut self) -> Result<()> {
        let session = self
            .session
            .as_ref()
            .filter(|_| matches!(self.state.state, State::Recording { .. }))
            .context("Open a game first. Then you can start a recording.")?;
        let settings = &self.state.settings;
        config::check_folder(&settings.folder)?;
        if let Some(free) = platform::free_space(&settings.folder) {
            ensure!(
                free >= recording::SPACE_TO_START,
                "The drive with your clips folder is almost full. Free some space first."
            );
        }
        self.next_id += 1;
        let (id, tx) = (self.next_id, self.tx.clone());
        let recorder = Recorder::start(
            recording::Plan {
                folder: settings.folder.clone(),
                game: selection::label(&session.window, settings),
                when: Local::now(),
                mix: settings.mix,
                apps: settings.apps.clone(),
            },
            move |outcome| {
                let _ = tx.send(Input::Recorded(id, outcome));
            },
        )?;
        let earlier = session.replay.lock().record(recorder.tap());
        // Freeing the old footage must not hold up the capture threads.
        drop(earlier);
        self.kept = None;
        self.steady.store(true, Ordering::Release);
        let window = session.window.clone();
        let source = (window.hwnd, window.pid);
        self.recording = Some(Recording {
            id,
            window,
            recorder,
            failing: None,
        });
        log::write("Started a full recording");
        let key = self.state.record_key();
        self.confirm(
            source,
            Notice::RecordingStarted(key),
            "Recording started".into(),
        );
        Ok(())
    }

    /// Go back to keeping a replay. The file is finished on its own thread.
    fn stop_recording(&mut self) {
        let Some(mut recording) = self.recording.take() else {
            return;
        };
        if let Some(session) = &self.session {
            session.replay.lock().stop_recording();
        }
        self.steady.store(false, Ordering::Release);
        recording.recorder.stop();
        self.finishing.push(recording);
    }

    fn recorded(&mut self, id: u64, outcome: recording::Outcome) -> Result<()> {
        // It ended by itself if the drive filled up.
        if self.recording.as_ref().is_some_and(|r| r.id == id) {
            self.stop_recording();
        }
        let Some(index) = self.finishing.iter().position(|r| r.id == id) else {
            return Ok(());
        };
        let recording = self.finishing.remove(index);
        let source = (recording.window.hwnd, recording.window.pid);
        recording.recorder.join();
        let duration_ms = outcome.parts.iter().map(|part| part.duration_ms).sum();
        let saved = outcome.parts.last().map(|part| part.path.clone());
        log::write(format_args!(
            "Saved a {duration_ms} ms recording in {} file(s) with {} bookmark(s)",
            outcome.parts.len(),
            outcome.bookmarks
        ));
        if let Some(path) = &saved
            && outcome.error.is_none()
        {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            self.confirm(
                source,
                Notice::RecordingSaved { duration_ms },
                format!("Saved {name}"),
            );
        }
        if let Some(path) = saved.clone()
            && path.parent() == Some(self.state.settings.folder.as_path())
        {
            self.state.saved = Some(path);
            self.settings_issue = None;
        }
        // The picture settings may have changed in the meantime.
        self.tick();
        match (outcome.error, saved) {
            (Some(error), Some(_)) => {
                anyhow::bail!("{error}. What was recorded until then is saved.")
            }
            (Some(error), None) => anyhow::bail!("Could not save the recording. {error}"),
            (None, None) => anyhow::bail!("The recording ended before anything was recorded"),
            (None, Some(_)) => Ok(()),
        }
    }

    /// Finish a recording whose capture doesn't come back.
    fn watch_recording(&mut self) {
        let Some(recording) = &mut self.recording else {
            return;
        };
        match self.state.state {
            State::Error { .. } => {
                let since = *recording.failing.get_or_insert_with(Instant::now);
                if since.elapsed() >= RECORDING_PATIENCE {
                    self.stop_recording();
                }
            }
            State::Recording { .. } | State::Suspended { .. } => recording.failing = None,
            _ => {}
        }
    }

    fn bookmark(&mut self) -> Result<()> {
        let recording = self.recording.as_ref().context("Nothing is recording")?;
        let number = recording.recorder.bookmark()?;
        let source = (recording.window.hwnd, recording.window.pid);
        let seconds = recording.recorder.status().seconds;
        self.confirm(
            source,
            Notice::Bookmark(seconds),
            format!("Added bookmark {number}"),
        );
        Ok(())
    }

    /// Ask the capture for its next picture. It answers within moments.
    fn ask_screenshot(&mut self) -> Result<()> {
        let session = self
            .session
            .as_ref()
            .filter(|_| matches!(self.state.state, State::Recording { .. }))
            .context("Open a game first. Then you can take a screenshot.")?;
        self.screenshots.retain(|shot| !shot.is_finished());
        ensure!(
            self.screenshots.len() < MAX_SCREENSHOTS,
            "Screenshots are still saving. Please try again."
        );
        session.ask_screenshot();
        Ok(())
    }

    fn write_screenshot(&mut self, image: reclip_video::Image) -> Result<()> {
        let session = self.session.as_ref().context("The game closed")?;
        let settings = &self.state.settings;
        let game = selection::label(&session.window, settings);
        let source = (session.window.hwnd, session.window.pid);
        let folder = settings.screenshot_folder.clone();
        let (tx, when) = (self.tx.clone(), Local::now());
        let writer = thread::Builder::new()
            .name("screenshot".into())
            .spawn(move || {
                platform::writer_priority();
                let result = screenshot::save(&image, &folder, &game, when);
                let _ = tx.send(Input::Screenshot(result.map(|path| SavedScreenshot {
                    path,
                    source,
                    size: (image.width, image.height),
                })));
            })?;
        self.screenshots.push(writer);
        Ok(())
    }

    /// A game can get a new name while it runs.
    fn relabel(&mut self) {
        if let (Some(session), State::Starting { game } | State::Recording { game, .. }) =
            (&self.session, &mut self.state.state)
        {
            *game = selection::label(&session.window, &self.state.settings);
        }
    }

    /// Keep a copy of the game's icon for the gallery, away from this thread.
    fn remember_icon(&self) {
        let (Some(session), Some(folder)) = (&self.session, self.config_path.parent()) else {
            return;
        };
        let hwnd = session.window.hwnd;
        let game = selection::label(&session.window, &self.state.settings);
        let folder = folder.join("icons");
        let _ = thread::Builder::new()
            .name("game-icon".into())
            .spawn(move || {
                platform::writer_priority();
                let Some(icon) = platform::window_icon(hwnd) else {
                    log::write(format_args!("{game} has no window icon"));
                    return;
                };
                if let Err(error) = icon.store(&folder, &game) {
                    log::write(format_args!("Can't store the icon for {game}. {error}"));
                }
            });
    }

    fn active(&self, id: u64) -> bool {
        self.session.as_ref().is_some_and(|s| s.id == id)
    }

    fn save(&mut self, seconds: Option<u32>) -> Result<()> {
        // Reject a third press before locking the live buffer or copying
        // thousands of packet handles. Only this controller enqueues jobs.
        ensure!(
            self.saves < MAX_PENDING_SAVES,
            "Two clips are already saving. Please try again."
        );
        let current = self
            .session
            .as_ref()
            .and_then(|s| Some((s.replay.lock().recent(seconds)?, None, &s.window)));
        let (mut clip, kept, window) = match (current, &self.kept) {
            (Some(live), _) => live,
            (None, Some(old)) if !old.saving => {
                let clip = old.replay.recent(seconds).context("The replay is empty")?;
                // Only a save of everything uses it up.
                let whole = seconds.is_none_or(|s| u64::from(s) * 1000 >= old.replay.buffered_ms());
                (clip, whole.then_some(old.id), &old.window)
            }
            (None, Some(_)) => anyhow::bail!("This replay is already saving"),
            (None, None) if self.session.is_some() => {
                anyhow::bail!("Waiting for fresh game frames")
            }
            (None, None) => anyhow::bail!("Choose a game window to start recording"),
        };
        apply_levels(&mut clip, &self.state.settings.apps);
        let job = Save {
            clip,
            kept,
            // The player can switch windows while this job is queued.
            source: (window.hwnd, window.pid),
            mix: self.state.settings.mix,
            folder: self.state.settings.folder.clone(),
            game: selection::label(window, &self.state.settings),
            when: Local::now(),
        };
        self.writer
            .try_send(job)
            .map_err(|_| anyhow!("The MP4 writer is unavailable"))?;
        self.saves += 1;
        if kept.is_some()
            && let Some(old) = &mut self.kept
        {
            old.saving = true;
        }
        Ok(())
    }

    fn request_border_access(&mut self) -> Result<()> {
        let tx = self.tx.clone();
        thread::Builder::new()
            .name("border-access".into())
            .spawn(move || {
                let access = CaptureBorder::request_access();
                let _ = tx.send(Input::BorderAccess(access));
            })?;
        self.state.border = BorderStatus::Requesting;
        Ok(())
    }

    fn border_result(&mut self, access: BorderAccess) {
        self.state.border = match access {
            BorderAccess::Allowed => BorderStatus::Normal,
            BorderAccess::Denied => BorderStatus::Denied,
            BorderAccess::Restricted => BorderStatus::Restricted,
            BorderAccess::Unavailable => BorderStatus::Unavailable,
        };
        self.border.apply(access);
        if self.state.settings.hide_capture_border != self.border.hide_requested() {
            self.state.settings.hide_capture_border = self.border.hide_requested();
            self.store_preferences();
        }
    }

    fn check_releases(&mut self) {
        self.releases.start(self.tx.clone());
        self.show_updates();
    }

    fn show_updates(&mut self) {
        self.state.updates = UpdateInfo {
            install: self.updater.state(),
            holding: self.hold.is_some(),
            ..self.releases.info()
        };
    }

    fn auto_update(&self) -> bool {
        self.state.settings.auto_update && self.updater.supported()
    }

    /// At startup an automatic update goes ahead at once. Later on it is only
    /// stored, so nothing closes while someone may be playing.
    fn follow_check(&mut self) {
        let release = self.releases.installable().cloned();
        match release {
            _ if !self.auto_update() => self.release_hold(),
            // After a failed check, an update stored earlier still works.
            Some(release) => {
                if let Some(hold) = &mut self.hold {
                    hold.until = Instant::now() + DOWNLOAD_HOLD;
                    self.updater.start(release, true, self.tx.clone());
                } else if self.session.is_none() && !self.updater.busy() {
                    self.updater.start(release, false, self.tx.clone());
                }
            }
            None => match &mut self.hold {
                Some(hold) if hold.background && self.releases.failed() => {
                    hold.check = Some(Instant::now() + CHECK_AGAIN);
                }
                _ => self.release_hold(),
            },
        }
    }

    fn check_hold(&mut self) {
        let Some(hold) = &mut self.hold else { return };
        let now = Instant::now();
        if now >= hold.until {
            log::write("Skipped the update at startup. It took too long");
            self.updater.cancel();
            self.release_hold();
        } else if hold.check.is_some_and(|time| now >= time) {
            hold.check = None;
            self.check_releases();
        }
    }

    fn release_hold(&mut self) {
        if self.hold.take().is_some() {
            self.show_updates();
            self.tick();
        }
    }

    fn store_preferences(&mut self) {
        let pref = Preferences {
            paused: self.paused,
            catalog_version: config::CATALOG_VERSION,
            settings: self.state.settings.clone(),
        };
        // A mute takes effect immediately even when preferences are locked.
        // Clear just the write warning on recovery, preserving folder issues.
        self.write_issue = config::store(&self.config_path, &pref)
            .err()
            .map(|error| format!("Changes are temporary. {error}"));
        #[cfg(windows)]
        if self.state.settings.mic_enabled() && self.write_issue.is_none() {
            // An in-flight check retains its own signaled handle. A new
            // diagnostic may read the new input once it is safely on disk.
            self.muted_checks = None;
        }
    }

    fn command(&mut self, command: Command) -> Result<()> {
        let in_place = matches!(
            command,
            Command::SetShortcuts(_)
                | Command::SetRecordKey(_)
                | Command::SetScreenshotKey(_)
                | Command::SetTalkKey(_)
                | Command::SetScreenshotFolder(_)
                | Command::EditShortcuts(_)
                | Command::AddApp(_)
                | Command::SetAppEnabled(..)
                | Command::SetAppLevel(..)
                | Command::RemoveApp(_)
                | Command::SetMicrophone(_)
                | Command::SelectMicrophone(_)
                | Command::SetMix(_)
                | Command::SetSaveFeedback(_)
                | Command::SetHideCaptureBorder(_)
                | Command::SetUpdateReminders(_)
                | Command::SetAutoUpdate(_)
                | Command::SetAccent(_)
                | Command::HideAudioTip
        );
        let old = self.state.settings.clone();
        let was_paused = self.paused;
        let settings = &mut self.state.settings;
        match command {
            // There is no replay during a full recording. Mark the moment.
            Command::Save(_) if self.recording.is_some() => return self.bookmark(),
            Command::Save(seconds) => return self.save(seconds),
            Command::Bookmark => return self.bookmark(),
            Command::Screenshot => return self.ask_screenshot(),
            Command::ToggleRecording => {
                if self.recording.is_none() {
                    return self.start_recording();
                }
                self.stop_recording();
            }
            Command::Pause => {
                // Pause drops buffered data, but unlike Stop it retains the chosen
                // window for this session. Resume revalidates its HWND, PID and exe.
                self.paused = true;
                self.stop_recording();
                self.stop_session();
                self.kept = None;
            }
            Command::Resume => {
                self.paused = false;
                self.retry = None;
            }
            Command::Stop => {
                self.stop_recording();
                self.manual = None;
                self.retry = None;
            }
            Command::Record(target) => {
                // Never trust a stale selection or resolve by title alone.
                let desktop = platform::desktop(Some(std::slice::from_ref(&target.exe)))?;
                let current = desktop
                    .find(&target)
                    .context("That window is no longer available")?;
                let current = current.clone();
                if self
                    .recording
                    .as_ref()
                    .is_some_and(|r| !selection::same(&r.window, &current))
                {
                    self.stop_recording();
                }
                self.manual = Some(current);
                self.retry = None;
                self.paused = false;
            }
            Command::SetUpdateReminders(enabled) => {
                settings.update_reminders = enabled;
                if !enabled && !self.auto_update() {
                    self.releases.disable();
                    self.show_updates();
                }
            }
            Command::SetAutoUpdate(enabled) => {
                ensure!(
                    !enabled || self.updater.supported(),
                    "This copy of Reclip wasn't installed, so it can't update itself."
                );
                settings.auto_update = enabled;
                if !enabled {
                    if !settings.update_reminders {
                        self.releases.disable();
                    }
                    self.updater.cancel_automatic(self.hold.is_some());
                    self.release_hold();
                    self.show_updates();
                }
            }
            Command::InstallUpdate(release) => {
                ensure!(
                    self.releases.available() == Some(&release),
                    "That release is no longer the newest. Check again."
                );
                self.updater.start(release, true, self.tx.clone());
                self.show_updates();
                return Ok(());
            }
            Command::CancelUpdate => {
                self.updater.cancel();
                self.release_hold();
                self.show_updates();
                return Ok(());
            }
            Command::CheckForUpdates => {
                self.check_releases();
                return Ok(());
            }
            Command::DismissUpdate(release) => {
                self.releases.dismiss(&release);
                self.show_updates();
                return Ok(());
            }
            Command::SetAuto(enabled) => settings.auto = enabled,
            Command::SetShortcuts(_)
            | Command::SetRecordKey(_)
            | Command::SetScreenshotKey(_)
            | Command::SetTalkKey(_) => {
                let mut changed = settings.clone();
                match command {
                    Command::SetShortcuts(list) => changed.shortcuts = valid_shortcuts(&list),
                    Command::SetRecordKey(key) => changed.record_key = key,
                    Command::SetScreenshotKey(key) => changed.screenshot_key = key,
                    Command::SetTalkKey(key) => changed.talk_key = key,
                    _ => {}
                }
                ensure!(!changed.keys_clash(), "Another keybind already uses that.");
                *settings = changed;
                if let Some(session) = &mut self.session {
                    session.set_push_to_talk(settings.talk_key);
                }
            }
            Command::EditShortcuts(listening) => {
                self.listening = listening && self.gallery.is_some();
                return Ok(());
            }
            Command::SetHideCaptureBorder(hide) => {
                if self.state.border == BorderStatus::Requesting {
                    return Ok(());
                }
                if hide {
                    return if self.border.hide_requested() {
                        Ok(())
                    } else {
                        self.request_border_access()
                    };
                }
                self.border.show();
                settings.hide_capture_border = false;
                self.state.border = BorderStatus::Normal;
            }
            Command::WatchAudio(enabled) => {
                return self.audio.watch(
                    enabled && self.gallery.is_some(),
                    &mut self.state,
                    self.session.as_mut(),
                    &self.tx,
                );
            }
            Command::ListApps => return self.audio.list_apps(&mut self.state, &self.tx),
            Command::RefreshInputs => return self.audio.refresh(&mut self.state, &self.tx),
            Command::TestInput(start) => return self.audio.test(start, &mut self.state, &self.tx),
            Command::SetStartOnLogin(enabled) => {
                let result = platform::set_start_on_login(enabled);
                self.state.start_on_login = platform::start_on_login();
                return result;
            }
            Command::SetSaveFeedback(option) => settings.save_feedback = option,
            Command::SetAccent(color) => settings.accent = color,
            Command::HideAudioTip => settings.audio_tip = false,
            Command::SetMix(mix) => settings.set_mix(mix),
            Command::SelectMicrophone(device) => {
                if let Some(input) = &device {
                    ensure!(
                        self.state.inputs.devices.contains(input),
                        "This input is no longer listed. Refresh devices."
                    );
                }
                if let Some(session) = self.session.as_mut() {
                    session.select_microphone(device.as_ref().map(|d| d.id.clone()), &self.tx);
                }
                settings.microphone_device = device;
                self.audio.stop_test(&mut self.state);
                self.sync_microphone();
            }
            Command::SetMicrophone(enabled) => {
                settings.microphone = enabled;
                self.sync_microphone();
            }
            Command::SetAudio(audio) => {
                settings.audio = audio;
                self.retry = None;
            }
            Command::SetGameSound(enabled) => {
                settings.game_sound = enabled;
                self.retry = None;
            }
            Command::AddApp(input) => {
                let exe = config::sound_app(&input)?;
                if !settings
                    .apps
                    .iter()
                    .any(|a| a.exe.eq_ignore_ascii_case(&exe))
                {
                    ensure!(
                        settings.apps.len() < MAX_APPS,
                        "You can add up to {MAX_APPS} apps. Remove one first."
                    );
                    settings.apps.push(AppSound::new(exe));
                }
            }
            Command::SetAppEnabled(exe, enabled) => {
                let mut apps = settings.apps.iter_mut();
                if let Some(app) = apps.find(|a| a.exe.eq_ignore_ascii_case(&exe)) {
                    app.enabled = enabled;
                }
            }
            Command::SetAppLevel(exe, level) => {
                let mut apps = settings.apps.iter_mut();
                if let Some(app) = apps.find(|a| a.exe.eq_ignore_ascii_case(&exe)) {
                    app.level = level.min(reclip_core::RecordingMix::MAX_LEVEL);
                }
            }
            Command::RemoveApp(exe) => {
                settings.apps.retain(|a| !a.exe.eq_ignore_ascii_case(&exe));
            }
            Command::SetQuality(quality) => {
                settings.quality = quality;
                self.retry = None;
            }
            Command::SetCustomQuality(custom) => {
                settings.custom_quality = custom.clamped();
                settings.quality = Quality::Custom;
                self.retry = None;
            }
            Command::SetBuffer(seconds) => {
                settings.buffer_seconds = seconds.clamp(MIN_SECONDS, MAX_SECONDS);
                if let Some(s) = &self.session {
                    s.replay.lock().resize(settings.buffer_seconds);
                }
                if let Some(old) = &mut self.kept {
                    old.replay.resize(settings.buffer_seconds);
                }
            }
            Command::StorageChanged => {
                self.storage.request(&settings.folder);
                return Ok(());
            }
            Command::ClipDeleted(path) => {
                if self.state.saved.as_ref() == Some(&path) {
                    self.state.saved = None;
                }
                return Ok(());
            }
            Command::ClipRenamed { old, new } => {
                if self.state.saved.as_ref() == Some(&old)
                    && new.parent() == Some(settings.folder.as_path())
                    && new
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
                {
                    self.state.saved = Some(new);
                }
                return Ok(());
            }
            Command::SetFolder(folder) => {
                config::check_folder(&folder)?;
                settings.folder = folder;
                self.state.saved = None;
                self.settings_issue = None;
            }
            Command::SetScreenshotFolder(folder) => {
                config::check_folder(&folder)?;
                settings.screenshot_folder = folder;
            }
            Command::AddGame(input) => add_game(&mut settings.games, &config::game(&input)?)?,
            Command::NameGame { entry, name } => {
                let exe = config::game(&entry)?;
                add_game(&mut settings.games, &exe)?;
                config::name_game(settings, &exe, &name);
            }
            Command::AddMissingGames => add_missing_games(&mut settings.games)?,
            Command::RemoveGame(exe) => {
                settings.games.retain(|s| !s.eq_ignore_ascii_case(&exe));
                let names = &mut settings.game_names;
                names.retain(|entry, _| !entry.eq_ignore_ascii_case(&exe));
            }
            Command::WatchWindows(enabled) => {
                self.watch_windows = enabled && self.gallery.is_some();
                if !self.watch_windows {
                    self.state.windows.clear();
                    self.desktop = Desktop::default();
                }
            }
            Command::Refresh => {}
        }
        if !self.state.settings.mic_enabled() {
            self.audio.stop_test(&mut self.state);
        }
        // A diagnostic started against the previous device must never
        // finish with its audio. Keep blocking checks on a failed write.
        #[cfg(windows)]
        if (!self.state.settings.mic_enabled()
            || old.microphone_device != self.state.settings.microphone_device)
            && self.muted_checks.is_none()
        {
            self.muted_checks = crate::check::mute_checks().ok();
        }
        if self.state.settings != old || was_paused != self.paused {
            if was_paused && !self.paused {
                self.settings_issue = None;
            }
            self.store_preferences();
        }
        // In-place preferences must not change the selected window
        // or restart its encoder and clear the replay.
        if !in_place {
            self.tick();
        }
        // Earlier footage follows the same privacy rules as a live replay.
        // Check after the tick, which can end a session and keep its footage.
        let settings = &self.state.settings;
        let recorded = |list: &Settings, app: &AppSound| {
            let same = |other: &&AppSound| other.exe.eq_ignore_ascii_case(&app.exe);
            list.apps.iter().find(same).is_some_and(|app| app.enabled)
        };
        // An app that was turned off or removed takes its unsaved sound along.
        for app in old.apps.iter().filter(|app| !recorded(settings, app)) {
            if let Some(session) = &mut self.session {
                session.stop_app(&app.exe);
            }
            if let Some(kept) = &mut self.kept {
                kept.replay.clear_app(&app.exe);
            }
        }
        // So does a microphone that is off, replaced or waits for its key.
        let quiet = !settings.mic_enabled()
            || old.microphone_device != settings.microphone_device
            || (old.talk_key.is_none() && settings.talk_key.is_some());
        // The same goes for the end of a recording that isn't written yet.
        if let Some(recording) = &self.recording {
            let tap = recording.recorder.tap();
            let silent = settings.audio == Audio::Off
                || (settings.audio == Audio::Game && !settings.game_sound);
            if silent && (old.audio, old.game_sound) != (settings.audio, settings.game_sound) {
                tap.send(Message::ClearGame);
            }
            if quiet {
                tap.send(Message::ClearMic);
            }
            // Without a session nothing knows which captures also held the app.
            if self.session.is_none() && old.apps.iter().any(|app| !recorded(settings, app)) {
                tap.send(Message::ClearApps);
            }
            if (old.mix, &old.apps) != (settings.mix, &settings.apps) {
                recording.recorder.set_levels(settings.mix, &settings.apps);
            }
        }
        if old.audio != settings.audio || old.game_sound != settings.game_sound {
            self.kept = None;
        } else if let Some(kept) = &mut self.kept
            && quiet
        {
            kept.replay.clear_mic();
        }
        if old.apps != self.state.settings.apps {
            self.sync_apps();
        }
        if old.game_names != self.state.settings.game_names {
            self.relabel();
            // The gallery looks for the icon under the new name.
            if matches!(self.state.state, State::Recording { .. }) {
                self.remember_icon();
            }
        }
        Ok(())
    }

    /// Match the captures to the chosen apps that are running now.
    fn sync_apps(&mut self) {
        self.app_scan = Instant::now();
        if matches!(self.state.state, State::Recording { .. })
            && let Some(session) = &mut self.session
        {
            let settings = &self.state.settings;
            // Read nothing about other programs unless one was chosen.
            let processes = if settings.recorded_apps().next().is_some() {
                match platform::processes() {
                    Ok(list) => list,
                    // Keep what is running and look again shortly.
                    Err(_) => return,
                }
            } else {
                Vec::new()
            };
            let plan = apps::plan(&processes, settings, session.window.pid);
            session.sync_apps(plan, &self.tx);
        }
        self.show_apps();
    }

    fn show_apps(&mut self) {
        let apps = &self.state.settings.apps;
        self.state.app_status = match &self.session {
            Some(session) => session.app_status(apps),
            None => vec![AppStatus::Idle; apps.len()],
        };
    }

    fn sync_microphone(&mut self) {
        if matches!(self.state.state, State::Recording { .. })
            && let Some(session) = &mut self.session
            && let Some(status) =
                session.set_microphone(self.state.settings.mic_enabled(), &self.tx)
        {
            self.state.microphone = status;
        }
    }

    fn stop_session(&mut self) {
        self.state.microphone = MicStatus::Inactive;
        if self.state.border == BorderStatus::ChangeFailed {
            self.state.border = BorderStatus::Normal;
        }
        if let Some(mut session) = self.session.take() {
            session.cancel();
            // A capture that never produced a picture leaves the previous
            // footage alone.
            let footage = session.replay.lock().detach();
            if let Some(replay) = footage {
                self.kept = Some(Kept {
                    id: session.id,
                    window: session.window.clone(),
                    replay,
                    saving: false,
                });
            }
            self.stopping = Some(session);
        }
        self.audio_issue = None;
        self.show_apps();
    }

    fn tick(&mut self) {
        if self.stopping.as_ref().is_some_and(Session::finished)
            && let Some(session) = self.stopping.take()
        {
            session.join();
        }
        if self.hold.is_some() {
            self.state.state = if self.paused {
                State::Paused
            } else {
                State::Idle
            };
            return;
        }

        // A recording ends with its own window, not when another game opens.
        let mut recorded = self.recording.as_ref().map(|r| r.window.clone());
        let pinned = if recorded.is_some() {
            &mut recorded
        } else {
            &mut self.manual
        };
        match inventory(
            self.watch_windows,
            self.paused,
            &self.state.settings,
            pinned,
            platform::desktop,
        ) {
            Ok(desktop) => {
                if self.recording.is_some() && recorded.is_none() {
                    log::write("The recorded window closed");
                    self.stop_recording();
                    return self.tick();
                }
                if self.watch_windows && desktop.windows != self.state.windows {
                    self.state.windows.clone_from(&desktop.windows);
                }
                self.desktop = desktop;
                self.last_scan = Instant::now();
            }
            Err(error) => {
                // Throttle picker retries during teardown, too. A failed scan
                // leaves the manual pin intact but its old list is unusable.
                self.last_scan = Instant::now();
                self.state.windows.clear();
                self.desktop = Desktop::default();
                self.stop_session();
                self.state.state = State::Error {
                    message: format!("Cannot read game windows. {error}"),
                };
                return;
            }
        }
        let target = self
            .desktop
            .choose(
                &self.state.settings,
                self.paused,
                self.pinned(),
                self.session.as_ref().map(|s| &s.window),
            )
            .cloned();
        if let Some(window) = &target
            && self.desktop.minimized.contains(&window.hwnd)
        {
            self.stop_session();
            self.retry = None;
            self.state.state = State::Suspended {
                game: selection::label(window, &self.state.settings),
            };
            return;
        }
        if let (Some(session), Some(window)) = (&self.session, &target)
            && session.matches(window, &self.state.settings, self.recording.is_some())
        {
            return;
        }
        self.stop_session();
        let Some(window) = target else {
            self.retry = None;
            self.state.state = if self.paused {
                State::Paused
            } else {
                State::Idle
            };
            return;
        };
        if let Some(retry) = &self.retry
            && selection::same(&retry.window, &window)
            && retry.time > Instant::now()
        {
            self.state.state = State::Error {
                message: retry.message.clone(),
            };
            return;
        }
        self.retry = None;
        self.audio.stop_test(&mut self.state);
        self.state.state = State::Starting {
            game: selection::label(&window, &self.state.settings),
        };
        if self.stopping.is_some() {
            return;
        }
        self.next_id += 1;
        match Session::start(
            self.next_id,
            window,
            &self.state.settings,
            self.border.clone(),
            self.steady.clone(),
            self.recording.as_ref().map(|r| r.recorder.tap()),
            self.tx.clone(),
        ) {
            Ok(mut session) => {
                session.enable_meters(self.audio.watching);
                self.session = Some(session);
            }
            Err(error) => {
                self.state.state = State::Error {
                    message: error.to_string(),
                }
            }
        }
    }
}

/// The same warning is only worth another line after a while.
fn should_log(last: &Option<(String, Instant)>, warning: &str, now: Instant) -> bool {
    last.as_ref().is_none_or(|(text, at)| {
        text != warning || now.duration_since(*at) >= Duration::from_secs(600)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_warning_that_comes_and_goes_is_logged_once_in_a_while() {
        let start = Instant::now();
        let last = Some(("Waiting".to_owned(), start));
        assert!(should_log(&None, "Waiting", start));
        assert!(!should_log(
            &last,
            "Waiting",
            start + Duration::from_secs(9)
        ));
        assert!(should_log(&last, "Disk full", start));
        assert!(should_log(
            &last,
            "Waiting",
            start + Duration::from_secs(600)
        ));
    }

    #[test]
    fn restore_missing_games_keeps_custom_entries_and_is_atomic_at_the_limit() {
        let mut list = vec!["My Game.exe".into(), "Cs2.exe".into()];
        add_missing_games(&mut list).unwrap();
        assert_eq!(list.len(), reclip_core::DEFAULT_GAMES.len() + 1);
        assert!(list.iter().any(|g| g == "My Game.exe"));
        assert!(list.iter().any(|g| g == "Cs2.exe"));
        let all = list.clone();
        add_missing_games(&mut list).unwrap();
        assert_eq!(list, all);
        let mut full: Vec<String> = (1..MAX_GAMES).map(|i| format!("Game{i}.exe")).collect();
        let before = full.clone();
        assert!(add_missing_games(&mut full).is_err());
        assert_eq!(full, before);
    }

    /// The other half of the live test below. It needs a window in another
    /// process, painted until its parent creates the freeze file.
    #[test]
    #[cfg(windows)]
    #[ignore = "helper process for interrupted_footage_stays_savable"]
    fn capture_target() {
        let Some(freeze) = std::env::var_os("RECLIP_TEST_FREEZE") else {
            return;
        };
        let window = crate::check::CheckWindow::open(false).unwrap();
        // SAFETY: The window belongs to this thread. The system icon is shared.
        unsafe {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                ICON_BIG, IDI_WARNING, LoadIconW, SendMessageW, WM_SETICON,
            };
            let icon = LoadIconW(std::ptr::null_mut(), IDI_WARNING);
            SendMessageW(window.0 as _, WM_SETICON, ICON_BIG as usize, icon as isize);
        }
        println!("hwnd={}", window.0 as u64);
        let length = std::env::var("RECLIP_TEST_SECONDS").map_or(60, |s| s.parse().unwrap());
        let length = Duration::from_secs(length);
        thread::spawn(move || crate::session::live::play_note(length));
        let start = Instant::now();
        while start.elapsed() < length {
            if !std::path::Path::new(&freeze).exists() && !window.pump(start.elapsed()) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(windows)]
    struct Child(std::process::Child);
    #[cfg(windows)]
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Open a moving window in another process.
    #[cfg(windows)]
    fn target(freeze: &std::path::Path, seconds: u64, note: Option<&str>) -> (Child, GameWindow) {
        use std::io::{BufRead, BufReader};
        let exe = std::env::current_exe().unwrap();
        let mut child = Child(
            std::process::Command::new(&exe)
                .args(["--exact", "controller::tests::capture_target"])
                .args(["--ignored", "--nocapture"])
                .env("RECLIP_TEST_FREEZE", freeze)
                .env("RECLIP_TEST_SECONDS", seconds.to_string())
                .envs(note.map(|note| ("RECLIP_TEST_NOTE", note)))
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut lines = BufReader::new(child.0.stdout.take().unwrap()).lines();
        let hwnd: u64 = lines
            .find_map(|line| line.unwrap().split_once("hwnd=")?.1.trim().parse().ok())
            .unwrap();
        // The test runner prints again after a minute and ends if nobody reads.
        thread::spawn(move || lines.for_each(drop));
        let window = GameWindow {
            hwnd,
            pid: child.0.id(),
            title: "Target".into(),
            exe: exe.file_name().unwrap().to_string_lossy().into_owned(),
        };
        (child, window)
    }

    /// A controller with the real tray and encoder, away from the user's own
    /// settings and clips.
    #[cfg(windows)]
    fn live(
        temp: &std::path::Path,
        window: GameWindow,
    ) -> (Controller, mpsc::Receiver<Input>, mpsc::Receiver<Save>) {
        let (tx, rx) = mpsc::channel();
        let (writer, jobs) = mpsc::sync_channel(MAX_PENDING_SAVES);
        let path = temp.join("settings.json");
        let tray = Tray::start(tx.clone(), false, true).unwrap().unwrap();
        let app = Controller {
            tx,
            writer,
            tray,
            gallery: None,
            audio: AudioPanel::default(),
            storage: Default::default(),
            watch_windows: false,
            listening: false,
            sent: None,
            releases: Checker::load(&path),
            updater: Updater::load(&temp.join("settings.json")),
            hold: None,
            leaving: false,
            config_path: path,
            muted_checks: None,
            state: Snapshot {
                settings: Settings {
                    folder: temp.to_owned(),
                    screenshot_folder: temp.join("Screenshots"),
                    auto: false,
                    audio: reclip_core::Audio::Off,
                    update_reminders: false,
                    record_key: None,
                    screenshot_key: None,
                    ..Default::default()
                },
                ..Default::default()
            },
            border: CaptureBorder::default(),
            paused: false,
            manual: Some(window),
            desktop: Desktop::default(),
            last_scan: Instant::now(),
            app_scan: Instant::now(),
            next_id: 0,
            session: None,
            stopping: None,
            kept: None,
            recording: None,
            finishing: Vec::new(),
            steady: Arc::default(),
            retry: None,
            audio_issue: None,
            settings_issue: None,
            write_issue: None,
            notice_until: Instant::now(),
            background_alert: None,
            logged: Default::default(),
            saves: 0,
            screenshots: Vec::new(),
        };
        (app, rx, jobs)
    }

    #[cfg(windows)]
    fn wait_for(
        app: &mut Controller,
        rx: &mpsc::Receiver<Input>,
        seconds: u64,
        what: &str,
        ready: &dyn Fn(&Snapshot) -> bool,
    ) {
        let start = Instant::now();
        while !ready(&app.state) {
            assert!(
                start.elapsed() < Duration::from_secs(seconds),
                "Timed out waiting for {what}: {:?}",
                app.state
            );
            for input in rx.try_iter() {
                app.handle(input).unwrap();
            }
            app.tick();
            app.publish();
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Records for a minute, or for RECLIP_RECORD_SECONDS. Watch this process
    /// meanwhile to see what a long recording costs.
    #[test]
    #[cfg(windows)]
    #[ignore = "records a temporary window that plays a quiet note. Quit Reclip and free F8 first"]
    fn a_long_recording_keeps_its_length_and_sound() {
        let length = std::env::var("RECLIP_RECORD_SECONDS").map_or(60, |s| s.parse().unwrap());
        let temp = tempfile::tempdir().unwrap();
        let note = Some("1300 0.02");
        let (_child, window) = target(&temp.path().join("freeze"), length + 60, note);
        let (mut app, rx, _jobs) = live(temp.path(), window);
        app.state.settings.audio = reclip_core::Audio::Game;
        app.state.settings.microphone = false;
        wait_for(&mut app, &rx, 15, "live footage", &|s| {
            s.can_save() && s.buffered_ms >= 3_000
        });
        app.command(Command::ToggleRecording).unwrap();
        let start = Instant::now();
        app.publish();
        wait_for(&mut app, &rx, length + 20, "the recording", &|s| {
            assert!(
                s.recording.is_some(),
                "It ended after {:?}",
                start.elapsed()
            );
            start.elapsed() >= Duration::from_secs(length)
        });
        let status = app.state.recording.clone().unwrap();
        assert!(!status.waiting);
        app.command(Command::ToggleRecording).unwrap();
        let took = start.elapsed();
        app.publish();
        wait_for(&mut app, &rx, 30, "a finished recording", &|s| !s.saving);
        let finish = start.elapsed() - took;
        let path = app.state.saved.clone().unwrap();
        let info = reclip_media::probe(&path).unwrap();
        println!(
            "Recorded {:?} as {} ms, {:.2} fps, {} bytes, finished in {finish:?}",
            took, info.duration_ms, info.fps, info.bytes
        );
        assert!(info.duration_ms.abs_diff(took.as_millis() as u64) < 1_500);
        assert!(info.fps > 50.);
        let peaks = reclip_media::waveform(&path, &info, Default::default(), || false)
            .unwrap()
            .unwrap();
        // The note has short pauses, and starts and ends with the window.
        let each = info.duration_ms / peaks.len() as u64 + 1;
        let quiet = peaks.split(|&peak| peak > 0).map(<[u8]>::len).max();
        let quiet = quiet.unwrap() as u64 * each;
        println!("Longest silence: {quiet} ms");
        assert!(quiet < 1_500);
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "captures a temporary window with the real encoder and tray. Quit Reclip and free F8 first"]
    fn a_screenshot_goes_to_its_own_folder_and_leaves_the_replay_alone() {
        let temp = tempfile::tempdir().unwrap();
        let (_child, window) = target(&temp.path().join("freeze"), 60, None);
        let (mut app, rx, _jobs) = live(temp.path(), window);
        assert!(app.command(Command::Screenshot).is_err());
        wait_for(&mut app, &rx, 15, "live footage", &|s| {
            s.can_save() && s.buffered_ms >= 2_000
        });
        let before = app.state.buffered_ms;
        let asked = Instant::now();
        app.command(Command::Screenshot).unwrap();
        wait_for(&mut app, &rx, 5, "a screenshot", &|s| {
            s.screenshot.is_some()
        });
        println!("Saved after {:?}", asked.elapsed());
        let path = app.state.screenshot.clone().unwrap();
        assert_eq!(
            path.parent(),
            Some(temp.path().join("Screenshots").as_path())
        );
        let file = std::io::BufReader::new(std::fs::File::open(&path).unwrap());
        let reader = png::Decoder::new(file).read_info().unwrap();
        let (width, height) = (reader.info().width, reader.info().height);
        println!("{width} x {height}");
        assert!(width > 100 && height > 100);
        assert!(app.state.buffered_ms >= before && !app.state.held);
        // Another folder and key take effect without a new capture.
        let id = app.session.as_ref().unwrap().id;
        let other = temp.path().join("Other");
        let f9 = Some("F9".parse().unwrap());
        app.command(Command::SetScreenshotFolder(other.clone()))
            .unwrap();
        app.command(Command::SetScreenshotKey(f9)).unwrap();
        assert!(app.command(Command::SetRecordKey(f9)).is_err());
        let talk = Some("F9".parse().unwrap());
        assert!(app.command(Command::SetTalkKey(talk)).is_err());
        assert_eq!(app.state.settings.talk_key, None);
        app.command(Command::Screenshot).unwrap();
        wait_for(&mut app, &rx, 5, "the other folder", &|s| {
            s.screenshot.as_ref().and_then(|p| p.parent()) == Some(other.as_path())
        });
        assert_eq!(app.session.as_ref().unwrap().id, id);
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "captures a temporary window with the real encoder and tray. Quit Reclip and free F8 first"]
    fn interrupted_footage_stays_savable() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SW_MINIMIZE, SW_RESTORE, ShowWindowAsync,
        };

        let temp = tempfile::tempdir().unwrap();
        let freeze = temp.path().join("freeze");
        let (child, window) = target(&freeze, 60, None);
        let hwnd = window.hwnd;
        let game = selection::label(&window, &Settings::default());
        let (mut app, rx, jobs) = live(temp.path(), window);
        let wait = |app: &mut Controller, what: &str, ready: &dyn Fn(&Snapshot) -> bool| {
            wait_for(app, &rx, 15, what, ready);
        };
        let saved = |kept| {
            Input::Saved(
                kept,
                Ok(SavedClip {
                    path: PathBuf::from("clip.mp4"),
                    source: (0, 0),
                    duration_ms: 1,
                }),
            )
        };

        wait(&mut app, "live footage", &|s| {
            s.can_save() && !s.held && s.buffered_ms >= 2_000
        });
        // The gallery finds this beside the clip's game name.
        let icon = reclip_core::icons::GameIcon::load(&temp.path().join("icons"), &game);
        assert!(icon.is_some_and(|icon| icon.width >= 16));
        // Freeze for longer than the capture gap. The key keeps working.
        std::fs::write(&freeze, "").unwrap();
        wait(&mut app, "a frozen game", &|s| s.held);
        assert!(app.state.can_save() && app.tray.held() == 1);
        app.command(Command::Save(None)).unwrap();
        let frozen = jobs.try_recv().unwrap();
        assert!(frozen.kept.is_none() && frozen.clip.pictures.len() > 30);
        app.handle(saved(None)).unwrap();
        std::fs::remove_file(&freeze).unwrap();
        wait(&mut app, "new footage after the freeze", &|s| {
            !s.held && s.buffered_ms >= 1_000
        });
        app.command(Command::Save(None)).unwrap();
        let fresh = jobs.try_recv().unwrap();
        let end = frozen.clip.pictures.last().unwrap().pts;
        assert!(fresh.clip.pictures[0].pts > end);
        app.handle(saved(None)).unwrap();

        // Minimizing ends the session but not the footage.
        wait(&mut app, "a few seconds of footage", &|s| {
            s.buffered_ms >= 3_000
        });
        unsafe { ShowWindowAsync(hwnd as _, SW_MINIMIZE) };
        wait(&mut app, "a minimized game", &|s| {
            matches!(s.state, State::Suspended { .. })
        });
        assert!(app.session.is_none() && app.state.held);
        assert!(app.state.can_save() && app.tray.held() == 1);
        // A short save leaves the rest of that footage available.
        app.command(Command::Save(Some(1))).unwrap();
        let short = jobs.try_recv().unwrap();
        assert!(short.kept.is_none());
        app.handle(saved(None)).unwrap();
        app.publish();
        assert!(app.state.can_save());
        app.command(Command::Save(None)).unwrap();
        let minimized = jobs.try_recv().unwrap();
        assert!(minimized.kept.is_some());
        assert!(minimized.clip.pictures.len() > short.clip.pictures.len() + 10);
        // It is a real recording, not just a set of packets.
        let height = minimized.clip.height;
        let file = mux::save_recording(
            minimized.clip,
            temp.path(),
            &minimized.game,
            minimized.when,
            minimized.mix,
        )
        .unwrap();
        assert!(file.duration_ms >= 1_000);
        assert_eq!(reclip_media::probe(&file.path).unwrap().height, height);
        // A failed write allows another try. A finished one releases it.
        assert!(app.command(Command::Save(None)).is_err());
        let failed = Input::Saved(minimized.kept, Err(anyhow!("Disk full")));
        assert!(app.handle(failed).is_err());
        app.publish();
        assert!(app.state.can_save());
        app.command(Command::Save(None)).unwrap();
        app.handle(saved(minimized.kept)).unwrap();
        app.publish();
        assert!(!app.state.can_save() && app.tray.held() == 0);

        // Restore, and record in full, across another minimize.
        unsafe { ShowWindowAsync(hwnd as _, SW_RESTORE) };
        wait(&mut app, "a restored game", &|s| !s.held && s.can_save());
        let seconds = |s: &Snapshot| s.recording.as_ref().map_or(0, |r| r.seconds);
        app.command(Command::ToggleRecording).unwrap();
        app.publish();
        assert!(app.state.recording.is_some() && !app.state.can_save());
        wait(&mut app, "a recording", &|s| seconds(s) >= 3);
        // The key now adds a bookmark. Nothing reaches the clip writer.
        while jobs.try_recv().is_ok() {}
        app.command(Command::Save(None)).unwrap();
        assert!(jobs.try_recv().is_err());
        unsafe { ShowWindowAsync(hwnd as _, SW_MINIMIZE) };
        wait(&mut app, "a waiting recording", &|s| {
            matches!(s.state, State::Suspended { .. })
                && s.recording.as_ref().is_some_and(|r| r.waiting)
        });
        assert_eq!(app.tray.held(), 1);
        unsafe { ShowWindowAsync(hwnd as _, SW_RESTORE) };
        let before = seconds(&app.state);
        wait(&mut app, "a continued recording", &|s| {
            seconds(s) >= before + 3
        });
        let recorded = seconds(&app.state);
        app.command(Command::ToggleRecording).unwrap();
        app.publish();
        assert!(app.state.recording.is_none() && app.state.saving);
        wait(&mut app, "a finished recording", &|s| !s.saving);
        let path = app.state.saved.clone().unwrap();
        let info = reclip_media::probe(&path).unwrap();
        assert_eq!(info.height, height);
        assert!(info.duration_ms.abs_diff(u64::from(recorded) * 1000) < 2_000);
        let marks = reclip_media::bookmarks(&path).unwrap();
        assert!(marks.len() == 1 && (2_500..5_000).contains(&marks[0]));
        // Windows decodes it on both sides of the minimize.
        let times = [500, info.duration_ms - 500];
        assert_eq!(
            reclip_media::thumbnails(&path, &times, 320).unwrap().len(),
            2
        );
        println!(
            "Recorded {} ms, bookmark at {} ms",
            info.duration_ms, marks[0]
        );
        // The replay fills up again. Leave footage behind, which Pause discards.
        wait(&mut app, "a replay after the recording", &|s| {
            !s.held && s.can_save()
        });
        drop(child);
        wait(&mut app, "a closed game", &|s| s.state == State::Idle);
        assert!(app.state.can_save() && app.state.held);
        app.command(Command::Pause).unwrap();
        app.publish();
        assert!(app.kept.is_none() && !app.state.can_save());
        assert!(app.tray.held() == 0);
    }

    #[test]
    fn saved_apps_use_the_current_volume_and_leave_out_silent_ones() {
        let track = |exe: &str| crate::replay::AppTrack {
            exe: exe.into(),
            level: 100,
            sounds: Vec::new(),
        };
        let mut clip = Clip {
            trim_lead_ms: 0,
            width: 2,
            height: 2,
            pictures: Vec::new(),
            sounds: Vec::new(),
            mic: Vec::new(),
            apps: ["Discord.exe", "Spotify.exe", "Old.exe", "Off.exe"]
                .map(track)
                .into(),
        };
        let app = |exe: &str, enabled, level| AppSound {
            exe: exe.into(),
            enabled,
            level,
        };
        let apps = [
            app("discord.exe", true, 60),
            app("Spotify.exe", true, 0),
            app("Off.exe", false, 80),
        ];
        apply_levels(&mut clip, &apps);
        let kept: Vec<_> = clip
            .apps
            .iter()
            .map(|a| (a.exe.as_str(), a.level))
            .collect();
        assert_eq!(kept, [("Discord.exe", 60)]);
    }

    fn game(pid: u32) -> GameWindow {
        GameWindow {
            hwnd: 42,
            pid,
            title: "Round 1".into(),
            exe: "manual.exe".into(),
        }
    }

    #[test]
    fn only_the_picker_requests_unfiltered_windows() {
        let mut settings = Settings {
            games: vec!["game.exe".into()],
            ..Default::default()
        };
        let mut manual = None;
        let mut scans = vec![];
        let mut scan = |filter: Option<&[String]>| {
            scans.push(filter.map(<[_]>::to_vec));
            Ok(Desktop::default())
        };
        inventory(false, true, &settings, &mut manual, &mut scan).unwrap();
        inventory(true, true, &settings, &mut manual, &mut scan).unwrap();
        inventory(false, false, &settings, &mut manual, &mut scan).unwrap();
        settings.auto = false;
        inventory(false, false, &settings, &mut manual, &mut scan).unwrap();
        inventory(true, false, &settings, &mut manual, &mut scan).unwrap();
        assert_eq!(scans, [None, Some(settings.games), None]);
    }

    #[test]
    fn closing_the_gallery_while_paused_preserves_the_pin_until_resume() {
        let settings = Settings {
            auto: false,
            ..Default::default()
        };
        let mut manual = Some(game(10));
        inventory(true, true, &settings, &mut manual, |_| {
            Ok(Desktop::default())
        })
        .unwrap();
        inventory(false, true, &settings, &mut manual, |_| {
            panic!("unexpected scan")
        })
        .unwrap();
        assert_eq!(manual, Some(game(10)));
        for pid in [10, 11] {
            let desktop = inventory(false, false, &settings, &mut manual, |filter| {
                assert_eq!(filter.unwrap(), ["manual.exe"]);
                Ok(Desktop {
                    windows: vec![game(pid)],
                    ..Default::default()
                })
            })
            .unwrap();
            // A reused HWND with another PID is no longer the selected game.
            assert_eq!(manual, (pid == 10).then(|| game(10)));
            assert_eq!(
                desktop.choose(&settings, false, manual.as_ref(), None),
                manual.as_ref()
            );
        }
    }

    #[test]
    fn missing_pin_falls_back_to_watch_list_only_after_a_successful_scan() {
        let settings = Settings::default();
        let mut manual = Some(game(10));
        assert!(
            inventory(false, false, &settings, &mut manual, |_| {
                Err(std::io::ErrorKind::PermissionDenied.into())
            })
            .is_err()
        );
        assert_eq!(manual, Some(game(10)));
        let mut scans = vec![];
        inventory(false, false, &settings, &mut manual, |filter| {
            scans.push(filter.unwrap().to_vec());
            Ok(Desktop::default())
        })
        .unwrap();
        assert_eq!(scans, [vec![game(10).exe], settings.games]);
        assert!(manual.is_none());
    }

    #[test]
    fn gallery_updates_preserve_save_readiness_and_visible_seconds() {
        for ms in [0, 1, 16, 999, 1000, 1001, 29999, 30000, 120000] {
            assert_eq!(displayed_buffer(ms) > 0, ms > 0);
            assert_eq!(displayed_buffer(ms) / 1000, ms / 1000);
        }
        assert_eq!(displayed_buffer(16), displayed_buffer(999));
        assert_eq!(displayed_buffer(1010), displayed_buffer(1999));
    }
}
