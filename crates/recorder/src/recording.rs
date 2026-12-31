//! Full recordings. The capture threads hand over each packet, and one thread
//! of its own turns them into a file that stays usable after a crash. The
//! newest seconds wait in memory first, so muting or turning an app off still
//! covers what was just said, the same as in a replay.
use std::{
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use chrono::{DateTime, Local};
use reclip_core::{AppSound, RecordingMix, RecordingStatus, log};

use crate::{
    mux::{
        self, Samples,
        fragments::{MAX_BOOKMARKS, Recovered, Setup, Writer, recover},
        live::LiveAudio,
    },
    platform,
    replay::{AppId, MIC_FRAME, PCM_FRAME, Picture, SAMPLE_RATE, SECOND, Sound},
};

/// Not `.reclip-`, which marks files that may be thrown away.
const EXTENSION: &str = "recording";
/// Long enough to cover the time between two looks for blocked apps.
const LAG: u64 = 6 * SECOND;
/// Only shorten a wait when both the screen and the audio have gone quiet.
const HOLD: u64 = 30 * SECOND;
/// While the screen is still, commit sound in batches instead of waking the
/// muxer for every audio packet.
const STILL_STEP: u64 = 2 * SECOND;
const BACKLOG: usize = 512 * 1024 * 1024;
/// Refuse to start below the first limit, and stop at the second.
pub const SPACE_TO_START: u64 = 2 << 30;
const SPACE_TO_STOP: u64 = 1 << 30;
const SPACE_CHECK: Duration = Duration::from_secs(4);

pub enum Message {
    /// Pictures from a new encoder follow, at this size.
    Start(u32, u32),
    Picture(Arc<Picture>),
    Game(Sound),
    Mic(Sound),
    App(AppId, Sound),
    ClearGame,
    ClearMic,
    ClearApps,
    /// An app and the processes that also contained its sound.
    ClearApp(String, Vec<u32>),
    TrimApp(AppId, Duration),
    /// The capture ended. Another one may follow.
    Break,
    Levels(RecordingMix, Vec<AppSound>),
    Bookmark(u64),
    Stop(u64),
}

impl Message {
    fn size(&self) -> usize {
        match self {
            Self::Picture(picture) => picture.data.capacity(),
            Self::Game(s) | Self::Mic(s) | Self::App(_, s) => s.pcm.capacity(),
            _ => 0,
        }
    }
}

#[derive(Default)]
struct Progress {
    ms: AtomicU64,
    bytes: AtomicU64,
    bookmarks: AtomicU32,
    waiting: AtomicBool,
    backlog: AtomicUsize,
    overflow: AtomicBool,
}

/// The end of the line that a replay buffer holds while recording.
#[derive(Clone)]
pub struct Tap {
    tx: Sender<Message>,
    progress: Arc<Progress>,
}

impl Tap {
    pub fn send(&self, message: Message) {
        let size = message.size();
        let backlog = &self.progress.backlog;
        if size > 0
            && backlog
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                    used.checked_add(size).filter(|&total| total <= BACKLOG)
                })
                .is_err()
        {
            // Reject the entire packet without charging it. The writer must
            // stop since losing a picture would break the ones after it.
            self.progress.overflow.store(true, Ordering::Relaxed);
            return;
        }
        if self.tx.send(message).is_err() && size > 0 {
            backlog.fetch_sub(size, Ordering::Relaxed);
        }
    }

    #[cfg(test)]
    pub fn test() -> (Self, Receiver<Message>) {
        let (tx, rx) = mpsc::channel();
        let progress = Arc::default();
        (Self { tx, progress }, rx)
    }
}

pub struct Plan {
    pub folder: PathBuf,
    pub game: String,
    pub when: DateTime<Local>,
    pub mix: RecordingMix,
    pub apps: Vec<AppSound>,
}

pub struct Part {
    pub path: PathBuf,
    pub duration_ms: u64,
}

/// What a recording left behind. A failure can still come with a file.
pub struct Outcome {
    pub parts: Vec<Part>,
    pub bookmarks: u32,
    pub error: Option<String>,
}

pub struct Recorder {
    tap: Tap,
    thread: Option<JoinHandle<()>>,
    pub stopping: bool,
}

impl Recorder {
    pub fn start(plan: Plan, done: impl FnOnce(Outcome) + Send + 'static) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let progress = Arc::new(Progress::default());
        let tap = Tap {
            tx,
            progress: progress.clone(),
        };
        let thread = thread::Builder::new()
            .name("recording".into())
            .spawn(move || {
                platform::writer_priority();
                done(record(plan, &rx, progress));
            })?;
        Ok(Self {
            tap,
            thread: Some(thread),
            stopping: false,
        })
    }

    pub fn tap(&self) -> Tap {
        self.tap.clone()
    }

    pub fn bookmark(&self) -> Result<u32> {
        let count = &self.tap.progress.bookmarks;
        ensure!(
            count.load(Ordering::Relaxed) < MAX_BOOKMARKS as u32,
            "A recording can have up to {MAX_BOOKMARKS} bookmarks"
        );
        self.tap.send(Message::Bookmark(reclip_video::now()));
        Ok(count.fetch_add(1, Ordering::Relaxed) + 1)
    }

    pub fn set_levels(&self, mix: RecordingMix, apps: &[AppSound]) {
        self.tap.send(Message::Levels(mix, apps.to_vec()));
    }

    /// Finish the file on its own thread. The result arrives through `done`.
    pub fn stop(&mut self) {
        if !self.stopping {
            self.stopping = true;
            self.tap.send(Message::Stop(reclip_video::now()));
        }
    }

    pub fn status(&self) -> RecordingStatus {
        let progress = &self.tap.progress;
        RecordingStatus {
            seconds: (progress.ms.load(Ordering::Relaxed) / 1000) as u32,
            // Whole megabytes keep the gallery from redrawing for nothing.
            bytes: progress.bytes.load(Ordering::Relaxed) >> 20 << 20,
            bookmarks: progress.bookmarks.load(Ordering::Relaxed),
            waiting: progress.waiting.load(Ordering::Relaxed),
        }
    }

    pub fn join(mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn record(plan: Plan, rx: &Receiver<Message>, progress: Arc<Progress>) -> Outcome {
    let folder = plan.folder.clone();
    let mut take = Take::new(plan, progress.clone());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run(&mut take, rx, &progress, &folder)
    }))
    .unwrap_or_else(|_| Err(anyhow!("The recording stopped unexpectedly")));
    // Keep what there is. If this fails too, the next start finishes it.
    let closed = take.close(None);
    Outcome {
        parts: take.finished,
        bookmarks: progress.bookmarks.load(Ordering::Relaxed),
        error: result.and(closed).err().map(|error| format!("{error:#}")),
    }
}

fn run(take: &mut Take, rx: &Receiver<Message>, progress: &Progress, folder: &Path) -> Result<()> {
    let mut checked = Instant::now();
    loop {
        match rx.recv_timeout(SPACE_CHECK) {
            Ok(message) => {
                progress
                    .backlog
                    .fetch_sub(message.size(), Ordering::Relaxed);
                if let Message::Stop(now) = message {
                    return take.close(Some(now));
                }
                take.handle(message)?;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        if progress.overflow.load(Ordering::Relaxed) {
            bail!("The drive is too slow, so the recording was stopped");
        }
        if checked.elapsed() >= SPACE_CHECK {
            checked = Instant::now();
            if platform::free_space(folder).is_some_and(|free| free < SPACE_TO_STOP) {
                bail!("The drive is almost full, so the recording was stopped");
            }
        }
    }
}

/// One file that is being written.
struct Current {
    out: Writer,
    audio: LiveAudio,
    stage: PathBuf,
    base: String,
    size: (u32, u32),
    parameters: (Vec<u8>, Vec<u8>),
}

impl Current {
    fn write_picture(
        &mut self,
        picture: &Picture,
        from: u64,
        to: u64,
        scratch: &mut Vec<u8>,
    ) -> Result<()> {
        let (from, to) = (mux::samples(from), mux::samples(to));
        if !self.out.extend_still(from, to)? {
            let sample = mux::avc_sample(picture, from, to, std::mem::take(scratch))?;
            self.out.put(1, &sample)?;
            *scratch = sample.bytes.into();
        }
        Ok(())
    }
}

/// Audio capture can start sooner than the video encoder. Keep a short,
/// bounded lead until the first usable picture gives us a start time.
#[derive(Default)]
struct Starting {
    packets: VecDeque<Message>,
    bytes: usize,
}

impl Starting {
    /// Buffer only audio and apply privacy changes to both the old mix and
    /// the packets waiting for the new picture.
    fn handle(&mut self, message: Message) -> Option<Message> {
        match &message {
            Message::Game(_) | Message::Mic(_) | Message::App(_, _) => {
                self.bytes += message.size();
                self.packets.push_back(message);
                while (self.bytes > 4 << 20 || self.packets.len() > 4096)
                    && let Some(removed) = self.packets.pop_front()
                {
                    self.bytes -= removed.size();
                }
                return None;
            }
            Message::ClearGame => self.clear(|p| matches!(p, Message::Game(_))),
            Message::ClearMic => self.clear(|p| matches!(p, Message::Mic(_))),
            Message::ClearApps => self.clear(|p| matches!(p, Message::App(..))),
            Message::ClearApp(exe, shared) => self.clear(|p| match p {
                Message::App(id, _) => id.exe.eq_ignore_ascii_case(exe) || shared.contains(&id.pid),
                _ => false,
            }),
            Message::TrimApp(id, recent) => {
                let time = |p: &Message| match p {
                    Message::App(app, s) if app == id => Some(s.pts),
                    _ => None,
                };
                if let Some(end) = self.packets.iter().rev().find_map(time) {
                    let from = end.saturating_sub((recent.as_nanos() / 100) as u64);
                    self.clear(|p| time(p).is_some_and(|t| t >= from));
                }
            }
            _ => {}
        }
        Some(message)
    }

    fn clear(&mut self, remove: impl Fn(&Message) -> bool) {
        self.packets.retain(|packet| {
            if remove(packet) {
                self.bytes -= packet.size();
                return false;
            }
            true
        });
    }
}

/// Puts packets on the timeline of the file. A capture that ended and started
/// again continues where it left off, without the wait in between.
struct Take {
    plan: Plan,
    progress: Arc<Progress>,
    current: Option<Current>,
    /// The clock at the start of the file, moved along by every cut.
    origin: u64,
    /// File time through the last audio packet and through the settled mix.
    audio_end: u64,
    settled: u64,
    /// Pictures whose turn hasn't come. The newest one always stays here,
    /// since the next one decides how long it is shown.
    pictures: VecDeque<(u64, Arc<Picture>)>,
    size: (u32, u32),
    /// Only a keyframe from the next encoder can continue.
    broken: bool,
    /// Populated after Start, never while paused or minimized.
    starting: Option<Starting>,
    /// Absolute timestamp of the first picture after the latest Start.
    audio_start: u64,
    marks: Vec<u64>,
    scratch: Vec<u8>,
    finished: Vec<Part>,
    finished_bytes: u64,
}

impl Take {
    fn new(plan: Plan, progress: Arc<Progress>) -> Self {
        Self {
            plan,
            progress,
            current: None,
            origin: 0,
            audio_end: 0,
            settled: 0,
            pictures: VecDeque::new(),
            size: (0, 0),
            broken: true,
            starting: None,
            audio_start: 0,
            marks: Vec::new(),
            scratch: Vec::new(),
            finished: Vec::new(),
            finished_bytes: 0,
        }
    }

    fn handle(&mut self, mut message: Message) -> Result<()> {
        if let Some(start) = &mut self.starting {
            let Some(control) = start.handle(message) else {
                return Ok(());
            };
            message = control;
        }
        match message {
            Message::Start(width, height) => {
                self.size = (width, height);
                self.interrupted();
                self.starting = Some(Starting::default());
            }
            Message::Break => self.interrupted(),
            Message::Picture(picture) => {
                let pts = picture.pts;
                self.picture(picture)?;
                if !self.broken
                    && let Some(start) = self.starting.take()
                {
                    self.audio_start = pts;
                    for packet in start.packets {
                        self.handle(packet)?;
                    }
                }
            }
            Message::Bookmark(now) => {
                let time = match self.newest() {
                    None => 0,
                    Some(end) if self.broken => end,
                    Some(_) => now.saturating_sub(self.origin),
                };
                self.marks.push(time);
            }
            Message::Levels(mix, apps) => {
                if let Some(current) = &mut self.current {
                    current.audio.set_levels(mix, &apps);
                }
                // Tracks can't be added to a file that is already open.
                self.plan.mix = RecordingMix {
                    separate_tracks: self.plan.mix.separate_tracks,
                    ..mix
                };
                self.plan.apps = apps;
            }
            Message::Game(sound) => {
                if let Some((audio, sound)) = self.sound::<PCM_FRAME>(sound)? {
                    audio.push_game(sound);
                }
            }
            Message::Mic(sound) => {
                if let Some((audio, sound)) = self.sound::<MIC_FRAME>(sound)? {
                    audio.push_mic(sound);
                }
            }
            Message::App(id, sound) => {
                if let Some((audio, sound)) = self.sound::<PCM_FRAME>(sound)? {
                    audio.push_app(id, sound);
                }
            }
            Message::ClearGame => {
                if let Some(current) = &mut self.current {
                    current.audio.clear_game();
                }
            }
            Message::ClearApps => {
                if let Some(current) = &mut self.current {
                    current.audio.clear_apps();
                }
            }
            Message::ClearMic => {
                if let Some(current) = &mut self.current {
                    current.audio.clear_mic();
                }
            }
            Message::ClearApp(exe, shared) => {
                if let Some(current) = &mut self.current {
                    current.audio.clear_app(&exe, &shared);
                }
            }
            Message::TrimApp(id, recent) => {
                if let Some(current) = &mut self.current {
                    current.audio.trim_app(&id, recent);
                }
            }
            Message::Stop(_) => {}
        }
        Ok(())
    }

    fn interrupted(&mut self) {
        self.broken = true;
        self.starting = None;
        self.progress.waiting.store(true, Ordering::Relaxed);
    }

    fn picture_end(&self) -> Option<u64> {
        let (time, picture) = self.pictures.back()?;
        Some(time + picture.duration.clamp(1, SECOND))
    }

    /// An unchanged window may send no new pictures while someone is talking.
    fn newest(&self) -> Option<u64> {
        Some(self.picture_end()?.max(self.audio_end))
    }

    /// A wait also shifts bookmarks that arrived before the next packet.
    fn cut(&mut self, from: u64, to: u64) {
        for mark in &mut self.marks {
            if *mark > from {
                *mark = mark.saturating_sub(to - from).max(from);
            }
        }
        self.origin += to - from;
    }

    fn limit_silence(&mut self, time: u64) -> u64 {
        let limit = self.newest().unwrap_or(time) + HOLD;
        if time > limit {
            self.cut(limit, time);
            return limit;
        }
        time
    }

    /// Move a packet to the time of the file, without anything from before it.
    fn sound<const FRAME: usize>(
        &mut self,
        mut sound: Sound,
    ) -> Result<Option<(&mut LiveAudio, Sound)>> {
        if self.broken || sound.pcm.is_empty() || !sound.pcm.len().is_multiple_of(FRAME) {
            return Ok(None);
        }
        let start = self.audio_start.max(self.origin);
        if sound.pts < start {
            let early = start - sound.pts;
            let frames = early
                .saturating_mul(u64::from(SAMPLE_RATE))
                .div_ceil(SECOND);
            if frames >= (sound.pcm.len() / FRAME) as u64 {
                return Ok(None);
            }
            sound.pcm.drain(..frames as usize * FRAME);
            sound.pts = start;
        }
        sound.pts = self.limit_silence(sound.pts - self.origin);
        let frames = (sound.pcm.len() / FRAME) as u64;
        let end = sound.pts + frames * SECOND / u64::from(SAMPLE_RATE);
        let report = end / SECOND > self.audio_end / SECOND;
        self.audio_end = self.audio_end.max(end);
        if end >= self.settled + LAG + STILL_STEP {
            self.settle(end - LAG)?;
        }
        if report {
            self.report(end.max(self.pictures.back().map_or(0, |p| p.0)));
        }
        let current = self.current.as_mut().context("No open recording")?;
        Ok(Some((&mut current.audio, sound)))
    }

    fn picture(&mut self, picture: Arc<Picture>) -> Result<()> {
        if (self.broken && !picture.key) || picture.data.is_empty() {
            return Ok(());
        }
        if self.current.is_none() {
            if !picture.key {
                return Ok(());
            }
            self.current = Some(self.open(&picture)?);
            self.origin = picture.pts;
            self.pictures.push_back((0, picture));
            self.broken = false;
            self.progress.waiting.store(false, Ordering::Relaxed);
            return Ok(());
        }
        let (last, previous) = self.pictures.back().context("Missing picture")?;
        if picture.pts <= previous.pts {
            return Ok(());
        }
        // The encoder can catch up after sound has already reached disk.
        // Give late frames at least one sample each. Dropping a P-frame
        // would break the pictures that depend on it.
        let earliest = *last + SECOND.div_ceil(u64::from(SAMPLE_RATE));
        let mut time = picture
            .pts
            .saturating_sub(self.origin)
            .max(earliest)
            .max(self.settled);
        if !self.broken {
            time = self.limit_silence(time);
        }
        let end = self.newest().unwrap_or(time).min(time);
        // One track has one decoder configuration.
        let changed = picture.key
            && self.current.as_ref().is_some_and(|current| {
                let (sps, pps) = picture.parameters();
                current.size != self.size
                    || current.parameters.0 != sps
                    || current.parameters.1 != pps
            });
        if changed {
            let mut next = self.open(&picture)?;
            if let Some(current) = &self.current {
                next.audio.take_over(&current.audio, time);
            }
            let (before, after) = std::mem::take(&mut self.marks)
                .into_iter()
                .partition::<Vec<_>, _>(|&mark| mark < time);
            self.marks = before;
            let finished = self.finish(if self.broken { end } else { time });
            self.marks = after.into_iter().map(|mark| mark - time).collect();
            self.origin = picture.pts;
            self.audio_end = self.audio_end.saturating_sub(time);
            self.settled = 0;
            self.current = Some(next);
            time = 0;
            finished?;
        } else if self.broken {
            if let Some(current) = &mut self.current {
                current.audio.splice(end, time);
            }
            self.cut(end, time);
            time = end;
        }
        self.broken = false;
        self.progress.waiting.store(false, Ordering::Relaxed);
        self.pictures.push_back((time, picture));
        self.settle(time.saturating_sub(LAG))?;
        self.report(time.max(self.audio_end));
        Ok(())
    }

    fn report(&self, time: u64) {
        let earlier: u64 = self.finished.iter().map(|part| part.duration_ms).sum();
        let written = self.current.as_ref().map_or(0, |c| c.out.bytes());
        let progress = &self.progress;
        progress
            .ms
            .store(earlier + time / 10_000, Ordering::Relaxed);
        progress
            .bytes
            .store(self.finished_bytes + written, Ordering::Relaxed);
    }

    /// Write everything up to this time.
    fn settle(&mut self, until: u64) -> Result<()> {
        if until <= self.settled {
            return Ok(());
        }
        let current = self.current.as_mut().context("No open recording")?;
        while let [Some((time, picture)), Some((next, _))] =
            [self.pictures.front(), self.pictures.get(1)]
            && *next <= until
        {
            current.write_picture(picture, *time, *next, &mut self.scratch)?;
            self.pictures.pop_front();
        }
        let heard = current
            .audio
            .advance(&mut current.out, mux::samples(until))?;
        current.out.heard(heard);
        self.marks.retain(|&mark| {
            if mark <= until {
                current.out.mark(mux::samples(mark));
            }
            mark > until
        });
        // Keep the last picture as a reference. A crash during a still scene
        // should lose only the newest seconds of sound, just like gameplay.
        if self.pictures.len() == 1
            && let Some((time, picture)) = self.pictures.front()
            && mux::samples(until) > mux::samples(*time)
        {
            current.write_picture(picture, *time, until, &mut self.scratch)?;
            current.out.flush()?;
        }
        self.settled = until;
        Ok(())
    }

    fn open(&self, first: &Picture) -> Result<Current> {
        let (width, height) = self.size;
        let mut setup = Setup::new(&mux::video_track(first, width, height)?)?;
        let audio = LiveAudio::open(
            &mut setup,
            self.plan.mix,
            &self.plan.apps,
            self.plan.mix.separate_tracks,
        )?;
        let base = mux::clip_name(&self.plan.game, self.plan.when);
        let (file, stage) = create(&self.plan.folder, &base)?;
        let (sps, pps) = first.parameters();
        Ok(Current {
            out: setup.start(file)?,
            audio,
            stage,
            base,
            size: self.size,
            parameters: (sps.to_vec(), pps.to_vec()),
        })
    }

    /// End the current file at this time and give it its name.
    fn finish(&mut self, end: u64) -> Result<()> {
        let Some(mut current) = self.current.take() else {
            return Ok(());
        };
        while let Some((time, picture)) = self.pictures.pop_front() {
            let next = self.pictures.front().map_or(end, |p| p.0);
            current.write_picture(&picture, time, next, &mut self.scratch)?;
        }
        let end = mux::samples(end);
        let heard = current.audio.finish(&mut current.out, end)?;
        current.out.heard(heard);
        for mark in self.marks.drain(..) {
            current.out.mark(mux::samples(mark).min(end));
        }
        let bytes = current.out.bytes();
        let duration = current.out.finish()?;
        let path = publish(current.stage, &current.base)?;
        self.finished_bytes += bytes;
        self.finished.push(Part {
            path,
            duration_ms: duration * 1000 / u64::from(SAMPLE_RATE),
        });
        Ok(())
    }

    /// The player may press stop while nothing moves on screen.
    fn close(&mut self, now: Option<u64>) -> Result<()> {
        let Some(picture_end) = self.picture_end() else {
            return Ok(());
        };
        if now.is_none()
            && self.pictures.len() == 1
            && let Some(current) = &mut self.current
        {
            // A failed still checkpoint leaves the held sample in the
            // pending fragment. Retry it before extending the same frame.
            current.out.flush()?;
        }
        let mut end = picture_end.max(self.audio_end);
        let now = now.and_then(|now| now.checked_sub(self.origin));
        if let Some(now) = now
            && !self.broken
        {
            end = now.min(end + HOLD).max(picture_end).max(self.settled);
        }
        self.finish(end)
    }
}

fn create(folder: &Path, base: &str) -> Result<(fs::File, PathBuf)> {
    fs::create_dir_all(folder).context("Cannot create the clips folder")?;
    let mut options = fs::File::options();
    options.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Nothing else may move, delete or change it meanwhile.
        const FILE_SHARE_READ: u32 = 1;
        options.share_mode(FILE_SHARE_READ);
    }
    for index in 0..1000 {
        let path = folder.join(mux::numbered(base, index, EXTENSION));
        match options.open(&path) {
            Ok(file) => return Ok((file, path)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e).context("Cannot write to the clips folder"),
        }
    }
    bail!("Too many recordings with this filename")
}

/// A virus scanner may be reading a file that was just written. Windows
/// reports that as access denied or as a sharing or lock violation.
fn in_use(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::PermissionDenied || matches!(error.raw_os_error(), Some(32 | 33))
}

fn patiently<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for _ in 0..10 {
        match action() {
            Err(error) if in_use(&error) => thread::sleep(Duration::from_millis(100)),
            result => return result,
        }
    }
    action()
}

/// Give a finished file its final name. It is never deleted here.
fn publish(stage: PathBuf, base: &str) -> Result<PathBuf> {
    let folder = stage.parent().context("Missing folder")?.to_owned();
    let mut file = tempfile::TempPath::try_from_path(stage)?;
    let (mut index, mut tries) = (0, 0);
    loop {
        let path = folder.join(mux::numbered(base, index, "mp4"));
        let error = match file.persist_noclobber(&path) {
            Ok(()) => return Ok(path),
            Err(error) => error,
        };
        file = error.path;
        match error.error.kind() {
            io::ErrorKind::AlreadyExists if index < 1000 => index += 1,
            _ if in_use(&error.error) && tries < 20 => {
                tries += 1;
                thread::sleep(Duration::from_millis(250));
            }
            _ => {
                let _ = file.keep();
                return Err(error.error).context("Cannot name the finished recording");
            }
        }
    }
}

/// The name of a recording in progress starts with its date, like a clip.
fn recording_base(name: &str) -> Option<&str> {
    let base = name.strip_suffix(EXTENSION)?.strip_suffix('.')?;
    let date = base.get(..19)?;
    let pattern = "0000-00-00 00-00-00";
    date.bytes()
        .zip(pattern.bytes())
        .all(|(b, p)| {
            if p == b'0' {
                b.is_ascii_digit()
            } else {
                b == p
            }
        })
        .then_some(base)
}

/// Finish recordings that a crash or power cut interrupted.
pub fn recover_all(folder: &Path) -> Vec<PathBuf> {
    let mut recovered = Vec::new();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(base) = name.to_str().and_then(recording_base) else {
            continue;
        };
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        match recover_one(&entry.path(), base) {
            Ok(Some(path)) => recovered.push(path),
            Ok(None) => {}
            Err(error) => log::write(format_args!("Can't recover a recording: {error:#}")),
        }
    }
    recovered
}

fn recover_one(path: &Path, base: &str) -> Result<Option<PathBuf>> {
    let mut options = fs::File::options();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // This fails while it is still being recorded.
        options.share_mode(0);
    }
    match recover(patiently(|| options.open(path))?)? {
        Recovered::Empty => {
            patiently(|| fs::remove_file(path))?;
            Ok(None)
        }
        Recovered::Complete | Recovered::Finished => publish(path.to_owned(), base).map(Some),
    }
}

#[cfg(test)]
mod tests;
