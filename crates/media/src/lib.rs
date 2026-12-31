//! Local MP4 preview, thumbnails and trim/export. The Windows build relies on
//! system media codecs. All blocking methods are intended for background threads.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use anyhow::{Context, Result, ensure};

#[cfg_attr(windows, path = "windows/mod.rs")]
#[cfg_attr(not(windows), path = "ffmpeg.rs")]
mod backend;

mod chapters;
mod export;
mod player;
mod rate;
mod split;
pub use chapters::bookmarks;
mod waveform;

pub use export::{
    Estimate, ExportControl, ExportOptions, ExportProgress, OptionalEncoders, Quality, export,
    optional_encoders, trim_replay,
};
pub use player::{Player, Snapshot};
pub use waveform::{WAVEFORM_BINS, bins as waveform_bins, waveform};

/// Balance of the isolated tracks, as percentages of their recorded level.
/// At unity, use the recorder's pre-mixed track including its peak limiter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrackMix {
    pub game: u8,
    pub mic: u8,
    /// Set only for a recording that has a track of other apps.
    pub apps: Option<u8>,
}

impl Default for TrackMix {
    fn default() -> Self {
        Self::new(100, 100)
    }
}

impl TrackMix {
    /// Levels for a recording without other apps.
    pub const fn new(game: u8, mic: u8) -> Self {
        Self {
            game,
            mic,
            apps: None,
        }
    }

    pub fn silent(self) -> bool {
        self.stems().next().is_none()
    }

    /// Nothing was changed, so the recorded mix is already right.
    pub fn unity(self) -> bool {
        self.game == 100 && self.mic == 100 && self.apps.is_none_or(|level| level == 100)
    }

    /// The audible isolated tracks by position, after the mix at zero.
    fn stems(self) -> impl Iterator<Item = (u32, u8)> {
        [
            (1, self.game),
            (2, self.mic),
            (3, self.apps.unwrap_or_default()),
        ]
        .into_iter()
        .filter(|(_, level)| *level > 0)
    }
}

#[derive(Clone, Debug)]
pub struct Info {
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub bytes: u64,
    /// Tracks reported by the source, including inactive audio.
    pub audio_tracks: u32,
    /// A Reclip recording with an identified mix, game and microphone layout.
    /// Other apps are a fourth track when they were recorded too.
    pub split_audio: bool,
}

/// Channels and bitrate of the mix, game, microphone and app tracks. Windows
/// can list tracks in reverse and hides their names, so each one needs a
/// format that nothing else in the recording has.
pub const SPLIT_TRACKS: [(u32, u32); 4] = [(2, 160_000), (2, 144_000), (1, 80_000), (2, 128_000)];

/// Find the position of each Reclip track, in the order above, among the
/// formats a decoder reports. Never guess when they don't match.
#[cfg_attr(not(windows), allow(dead_code))]
fn track_order(found: &[(u32, u32)], tracks: usize) -> Result<Vec<u32>> {
    let position = |format| {
        let mut matches = (0..).zip(found).filter(|(_, f)| **f == format);
        let first = matches.next()?.0;
        matches.next().is_none().then_some(first)
    };
    let exact = SPLIT_TRACKS.into_iter().take(tracks).map(position);
    if let Some(order) = exact.collect::<Option<Vec<_>>>()
        && found.len() == tracks
    {
        return Ok(order);
    }
    // Version 0.1 wrote its mix and game tracks alike. Its mono microphone
    // came last in the file, so it shows which way Windows lists them.
    match *found {
        [(2, mix), (2, game), (1, _)] if tracks == 3 && mix == game => Ok(vec![0, 1, 2]),
        [(1, _), (2, game), (2, mix)] if tracks == 3 && mix == game => Ok(vec![2, 1, 0]),
        _ => anyhow::bail!("Unexpected Reclip audio layout. Can't identify the separate tracks."),
    }
}

impl Info {
    pub fn has_audio(&self) -> bool {
        self.audio_tracks != 0
    }

    /// The recording keeps other apps apart from the game.
    pub fn app_audio(&self) -> bool {
        self.split_audio && self.audio_tracks == 4
    }

    /// The balance as it was recorded.
    pub fn recorded_mix(&self) -> TrackMix {
        TrackMix {
            apps: self.app_audio().then_some(100),
            ..TrackMix::default()
        }
    }

    /// Never fall back to playing or copying an unverified track when the
    /// user expected to remove a voice or change the balance.
    fn checked_mix(&self, mix: Option<TrackMix>) -> Result<Option<TrackMix>> {
        if let Some(balance) = mix {
            ensure!(
                self.split_audio && matches!(self.audio_tracks, 3 | 4),
                "This clip doesn't have separate Reclip audio tracks. Refresh the library."
            );
            ensure!(
                balance.game <= 100
                    && balance.mic <= 100
                    && balance.apps.is_none_or(|level| level <= 100),
                "Track levels must be between 0 and 100 percent"
            );
            // An app track must never be dropped or expected by accident.
            ensure!(
                balance.unity() || balance.apps.is_some() == self.app_audio(),
                "This clip has different audio tracks. Refresh the library."
            );
        }
        Ok(mix.filter(|m| !m.unity()))
    }

    /// Preserve aspect ratio, avoid upscaling and keep the size of an individual
    /// preview bounded even for tall recordings or invalid input dimensions.
    fn fit(&self, max_width: u32, max_height: u32) -> (u32, u32) {
        let scale = (max_width as f64 / self.width as f64)
            .min(max_height as f64 / self.height as f64)
            .min(1.0);
        let even = |n: u32| ((n as f64 * scale).round() as u32).max(2) & !1;
        (even(self.width), even(self.height))
    }

    fn preview_size(&self, max_width: u32) -> (u32, u32) {
        self.fit(max_width.clamp(2, 1920), 1080)
    }
}

/// Tightly packed top-down BGRA8 pixels, ready to move into a gallery image.
#[derive(Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Read a local file's duration, dimensions, audio availability and file size.
pub fn probe(path: &Path) -> Result<Info> {
    Ok(open(path)?.0)
}

// Keep the platform source alive across metadata, thumbnails or rendering so
// opening a card or exporting a selection only instantiates the reader once.
fn open(path: &Path) -> Result<(Info, backend::Source)> {
    open_expected(path, None)
}

// Ordinary imported videos can have any number and order of audio streams.
// Recognize Reclip's explicit final MP4 free box, then validate all the
// stream formats with the native reader before enabling any track controls.
// Returns the number of audio tracks, including the mix.
fn marked_split(path: &Path, bytes: u64) -> Result<Option<usize>> {
    const MARKER: &[u8; 16] = b"\0\0\0\x10freeRCL7MIX1";
    const APPS_MARKER: &[u8; 16] = b"\0\0\0\x10freeRCL8MIX1";
    if bytes < MARKER.len() as u64 {
        return Ok(None);
    }
    let mut file = File::open(path).context("Can't read the clip's audio layout")?;
    let mut footer = [0; MARKER.len()];
    file.seek(SeekFrom::End(-(MARKER.len() as i64)))?;
    file.read_exact(&mut footer)?;
    let tracks = match &footer {
        MARKER => 3,
        APPS_MARKER => 4,
        _ => return Ok(None),
    };
    split::verify_roles(&mut file, bytes - MARKER.len() as u64, tracks).context(
        "Can't verify the Reclip mix, game and microphone tracks. Use the original recording",
    )?;
    Ok(Some(tracks))
}

fn open_expected(path: &Path, codec: Option<export::Codec>) -> Result<(Info, backend::Source)> {
    let metadata = path.metadata().context("Can't read the clip")?;
    ensure!(
        metadata.is_file() && metadata.len() > 0,
        "Empty or missing clip"
    );
    let split = marked_split(path, metadata.len())?;
    let (mut info, source) =
        backend::open(path, codec, split).context("Can't read video properties")?;
    ensure!(info.width > 0 && info.height > 0, "No video stream");
    ensure!(info.duration_ms > 0, "Clip has no duration");
    if !(0.01..=1000.0).contains(&info.fps) {
        info.fps = 30.0;
    }
    // An import with an unusual layout keeps the reported average.
    if let Ok(Some(rate)) = rate::peak(path)
        && rate > info.fps
    {
        info.fps = rate;
    }
    info.bytes = metadata.len();
    Ok((info, source))
}

/// Reuse one open clip while decoding independent timeline cells. Keep this
/// reader on the worker thread and drop it when the editor switches clips.
pub struct ThumbnailReader {
    decoder: backend::ThumbnailSource,
    info: Info,
    size: (u32, u32),
}

impl ThumbnailReader {
    pub fn open(path: &Path, max_width: u32) -> Result<Self> {
        let (info, source) = open(path)?;
        let size = info.preview_size(max_width);
        Self::from_source(info, source, size)
    }

    /// Pictures need neither audio track roles nor the busiest second's frame
    /// rate. Avoid re-reading those MP4 tables on every card and zoom. The
    /// player and exporter still do all the checks in open_expected.
    pub fn pictures_only(path: &Path, width: u32) -> Result<Self> {
        let (info, source) = backend::open(path, None, None)?;
        ensure!(
            info.width > 0 && info.height > 0 && info.duration_ms > 0,
            "No video"
        );
        let width = width.clamp(2, 1920);
        let size = info.fit(width, (2 * width).min(1080));
        Self::from_source(info, source, size)
    }

    fn from_source(info: Info, source: backend::Source, size: (u32, u32)) -> Result<Self> {
        Ok(Self {
            decoder: backend::ThumbnailSource::new(source)?,
            info,
            size,
        })
    }

    pub fn duration_ms(&self) -> u64 {
        self.info.duration_ms
    }

    pub fn poster(&self) -> Result<Frame> {
        self.decoder
            .read(self.info.duration_ms / 4, self.size, &self.info, true)
    }

    /// Decode the nearest video frame, even between keyframes.
    pub fn frame(&self, ms: u64) -> Result<Frame> {
        self.decoder.read(
            ms.min(self.info.duration_ms - 1),
            self.size,
            &self.info,
            false,
        )
    }
}

/// Read metadata and one inexpensive preview image for a gallery card.
pub fn card(path: &Path, max_width: u32) -> Result<(Info, Frame)> {
    let reader = ThumbnailReader::open(path, max_width)?;
    let frame = reader.poster()?;
    Ok((reader.info, frame))
}

/// Decode timeline previews in the order requested. Out-of-range positions are
/// clamped to the final millisecond. Call this from a background thread.
pub fn thumbnails(path: &Path, times_ms: &[u64], max_width: u32) -> Result<Vec<Frame>> {
    if times_ms.is_empty() {
        return Ok(Vec::new());
    }
    let reader = ThumbnailReader::open(path, max_width)?;
    times_ms.iter().map(|&ms| reader.frame(ms)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_tracks_are_identified_in_any_order() {
        let [mix, game, mic, apps] = SPLIT_TRACKS;
        let four = |found: &[_]| track_order(found, 4);
        assert_eq!(four(&[mix, game, mic, apps]).unwrap(), [0, 1, 2, 3]);
        assert_eq!(four(&[apps, mic, game, mix]).unwrap(), [3, 2, 1, 0]);
        assert_eq!(four(&[mix, mic, apps, game]).unwrap(), [0, 3, 1, 2]);
        assert!(four(&[mix, game, mic, game]).is_err());
        assert!(four(&[mix, game, mic]).is_err());
        assert!(four(&[mix, game, mic, apps, apps]).is_err());

        let three = |found: &[_]| track_order(found, 3);
        assert_eq!(three(&[mix, game, mic]).unwrap(), [0, 1, 2]);
        assert_eq!(three(&[mic, game, mix]).unwrap(), [2, 1, 0]);
        assert_eq!(three(&[game, mix, mic]).unwrap(), [1, 0, 2]);
        assert!(three(&[mix, game, mic, apps]).is_err());
        assert!(three(&[mix, apps, mic]).is_err());

        // The mix and game tracks of older recordings have the same format.
        assert_eq!(three(&[mix, mix, mic]).unwrap(), [0, 1, 2]);
        assert_eq!(three(&[mic, mix, mix]).unwrap(), [2, 1, 0]);
        assert!(three(&[mix, mic, mix]).is_err());
        assert!(three(&[mix, mix, mix]).is_err());
        assert!(four(&[mic, mix, mix, mix]).is_err());
    }

    #[test]
    fn balances_must_match_the_tracks_in_the_clip() {
        let info = |tracks| Info {
            duration_ms: 1000,
            width: 2,
            height: 2,
            fps: 30.,
            bytes: 1,
            audio_tracks: tracks,
            split_audio: true,
        };
        let (plain, apps) = (info(3), info(4));
        assert!(!plain.app_audio() && apps.app_audio());
        let with = |level| TrackMix {
            apps: Some(level),
            ..TrackMix::default()
        };
        for clip in [&plain, &apps] {
            assert!(clip.recorded_mix().unity());
            // The recorded mix is right for either layout.
            for unity in [TrackMix::default(), with(100)] {
                assert_eq!(clip.checked_mix(Some(unity)).unwrap(), None);
            }
        }
        // Leaving out the level could otherwise play or drop someone's voice.
        assert!(apps.checked_mix(Some(TrackMix::new(100, 0))).is_err());
        assert!(plain.checked_mix(Some(with(0))).is_err());
        assert!(apps.checked_mix(Some(with(101))).is_err());
        assert_eq!(apps.checked_mix(Some(with(0))).unwrap(), Some(with(0)));
        let only = |game, mic, apps| TrackMix { game, mic, apps };
        assert!(!only(0, 0, Some(40)).silent() && only(0, 0, Some(0)).silent());
        assert!(only(0, 0, None).silent());
        let stems: Vec<_> = only(70, 0, Some(40)).stems().collect();
        assert_eq!(stems, [(1, 70), (3, 40)]);
    }
}
