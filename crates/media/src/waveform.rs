//! Bounded, timeline-aligned peak extraction. Each active track owns one
//! small PCM block. Cached peaks in the gallery contain no PCM.
use std::{
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};

use super::{Info, TrackMix, backend::AudioReader, marked_split};

/// One byte per interval, evenly spread over the *video* duration.
pub const WAVEFORM_BINS: usize = 4096;
/// Long recordings get more, so there is something to see after zooming in.
const MAX_BINS: u64 = 16 * WAVEFORM_BINS as u64;
/// Half a day. More than any drive is likely to hold.
const MAX_DURATION_MS: u64 = 12 * 3_600_000;

pub fn bins(duration_ms: u64) -> usize {
    (duration_ms / 50).clamp(WAVEFORM_BINS as u64, MAX_BINS) as usize
}

/// Decode peaks over the whole clip at the selected Reclip balance. Other
/// multi-track files use the first audio stream, matching rendered exports.
/// Preview volume, mute and trim handles do not affect the stored peaks.
///
/// Run on a worker. No track, cancellation and timeouts return None. Decoded
/// silence produces zeros.
pub fn waveform(
    path: &Path,
    info: &Info,
    mix: TrackMix,
    cancelled: impl Fn() -> bool,
) -> Result<Option<Vec<u8>>> {
    if cancelled() || !info.has_audio() {
        return Ok(None);
    }
    // Bound work even if a damaged file never reports end-of-stream. A
    // waveform failure must not interfere with editing or playing the clip.
    ensure!(
        (1..=MAX_DURATION_MS).contains(&info.duration_ms),
        "Unsupported waveform duration"
    );
    // Let a long local clip keep making progress on a slow decoder. A
    // stalled packet loop gets no extra time as the video gets longer.
    let deadline = Instant::now() + Duration::from_millis(info.duration_ms.clamp(30_000, 120_000));
    let meta = path.metadata()?;
    ensure!(
        meta.is_file() && meta.len() == info.bytes,
        "The clip changed"
    );
    let balance = info.checked_mix(Some(mix).filter(|mix| !mix.unity()))?;
    if balance.is_some() {
        ensure!(
            marked_split(path, meta.len())? == Some(info.audio_tracks as usize),
            "The separate tracks changed"
        );
    }
    let mut peaks = vec![0; bins(info.duration_ms)];
    // The recorded mix includes the limiter. Never infer it by adding two
    // envelopes, or substitute it when the user has removed their mic.
    let selected: Vec<_> = match balance {
        None => vec![(0, 100)],
        Some(mix) => mix.stems().collect(),
    };
    let split = info.split_audio.then_some(info.audio_tracks as usize);
    let mut tracks = Vec::with_capacity(selected.len());
    for (index, gain) in selected {
        if cancelled() || Instant::now() >= deadline {
            return Ok(None);
        }
        tracks.push(Track::open(path, index, split, gain, info.duration_ms)?);
    }
    let Some(rate) = tracks.first().map(|track| track.reader.rate) else {
        return Ok(Some(peaks));
    };
    ensure!(
        tracks.iter().all(|track| track.reader.rate == rate),
        "Mismatched stem rates"
    );
    let frames = (info.duration_ms * u64::from(rate)).div_ceil(1000) as i64;
    let mut cursor = 0;
    while cursor < frames {
        let until = deadline.min(Instant::now() + Duration::from_secs(30));
        let stop = || cancelled() || Instant::now() >= until;
        if stop() {
            return Ok(None);
        }
        for track in &mut tracks {
            track.refill(cursor, &stop)?;
        }
        if stop() {
            return Ok(None);
        }
        // The recorded mix or up to three selected stems. Borrow each
        // decoder's current block without allocating a Vec for every packet.
        let mut inputs = [(&tracks[0].block, 0); 3];
        let blocks = &mut inputs[..tracks.len()];
        for (slot, track) in blocks.iter_mut().zip(&tracks) {
            *slot = (&track.block, track.gain);
        }
        cursor = accumulate(&mut peaks, cursor, frames, blocks);
    }
    Ok((!cancelled()).then_some(peaks))
}

// Accumulate only the overlap for which every decoder has responded.
// Advance over gaps without compressing time. An ended track (start = MAX)
// contributes silence until the others finish.
fn accumulate(peaks: &mut [u8], cursor: i64, frames: i64, tracks: &[(&Block, i32)]) -> i64 {
    let first = tracks.iter().map(|(b, _)| b.start).min();
    let mut pos = cursor.max(first.unwrap_or(i64::MAX));
    let end = tracks.iter().map(|(b, _)| b.end()).fold(frames, i64::min);
    let bins = peaks.len() as u64;
    while pos < end {
        // The first frame in the next bin is ceil((bin + 1) * frames / bins).
        // Recompute the bin at each boundary since short clips skip bins.
        let bin = pos as u64 * bins / frames as u64;
        let boundary = ((bin + 1) * frames as u64).div_ceil(bins) as i64;
        let next = boundary.min(end);
        let peak = if let &[(block, gain)] = tracks {
            // With a single source, apply its gain just once to the
            // loudest sample across both channels in this part of the bin.
            let range = (pos - block.start) as usize..(next - block.start) as usize;
            let loudest = block.pcm[range]
                .as_flattened()
                .iter()
                .map(|s| s.unsigned_abs())
                .max()
                .unwrap_or(0);
            u32::from(loudest) * gain as u32
        } else {
            // Separate stems can cancel each other. Keep the signed
            // per-frame sum before comparing amplitudes.
            let mut peak = 0;
            for frame in pos..next {
                let mut sum = [0; 2];
                for (block, gain) in tracks {
                    let [left, right] = block.get(frame);
                    sum[0] += i32::from(left) * gain;
                    sum[1] += i32::from(right) * gain;
                }
                peak = peak.max(sum[0].unsigned_abs()).max(sum[1].unsigned_abs());
            }
            peak
        };
        const FULL: u32 = 32768 * 100;
        let scaled = ((peak * 255 + FULL / 2) / FULL).min(255) as u8;
        peaks[bin as usize] = peaks[bin as usize].max(scaled);
        pos = next;
    }
    end
}

struct Track {
    reader: AudioReader,
    block: Block,
    gain: i32,
}

impl Track {
    fn open(
        path: &Path,
        index: u32,
        split: Option<usize>,
        gain: u8,
        duration_ms: u64,
    ) -> Result<Self> {
        Ok(Self {
            reader: AudioReader::open(path, index, split, duration_ms)?,
            block: Block::default(),
            gain: i32::from(gain),
        })
    }

    fn refill(&mut self, cursor: i64, stop: &dyn Fn() -> bool) -> Result<()> {
        while self.block.end() <= cursor {
            if stop() || !self.reader.read(&mut self.block, stop)? {
                self.block.start = i64::MAX;
                self.block.pcm.clear();
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Block {
    start: i64,
    pcm: Vec<[i16; 2]>,
}

impl Block {
    fn end(&self) -> i64 {
        self.start + self.pcm.len() as i64
    }

    fn get(&self, pos: i64) -> [i16; 2] {
        self.pcm
            .get((pos - self.start) as usize)
            .copied()
            .unwrap_or_default()
    }

    pub(super) fn set(&mut self, start: i64, channels: usize, data: &[u8]) -> Result<()> {
        ensure!(
            (1..=8).contains(&channels)
                && !data.is_empty()
                && data.len() <= 1024 * 1024
                && data.len().is_multiple_of(2 * channels),
            "Invalid waveform PCM block"
        );
        self.start = start;
        self.pcm.clear();
        match channels {
            1 => self.pcm.extend(
                data.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|s| [i16::from_le_bytes(*s); 2]),
            ),
            2 => self.pcm.extend(
                data.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&[a, b, c, d]| [i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])]),
            ),
            _ => {
                // Surround imports have no separate stems. Preserve
                // their loudest channel without phase cancellation.
                self.pcm
                    .extend(data.chunks_exact(2 * channels).map(|frame| {
                        let loudest = frame
                            .as_chunks::<2>()
                            .0
                            .iter()
                            .copied()
                            .map(i16::from_le_bytes)
                            .max_by_key(|s| s.unsigned_abs())
                            .unwrap();
                        [loudest; 2]
                    }));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_windows_clip_preroll_and_pad_gaps_on_the_video_clock() {
        let mut peaks = [0; 8];
        // A frame before zero and one beyond the video end must be discarded.
        let a = Block {
            start: -1,
            pcm: vec![[32767; 2], [0, i16::MIN], [4096, -4096]],
        };
        let b = Block {
            start: 5,
            pcm: vec![[8192; 2], [0; 2], [16384; 2], [32767; 2]],
        };
        let pos = accumulate(&mut peaks, 0, 8, &[(&a, 100)]);
        assert_eq!(pos, 2);
        assert_eq!(accumulate(&mut peaks, pos, 8, &[(&b, 100)]), 8);
        assert_eq!(peaks, [255, 32, 0, 0, 0, 64, 0, 128]);
    }

    #[test]
    fn single_source_matches_per_frame_mixing_at_uneven_bin_and_block_edges() {
        let silent = Block {
            start: i64::MAX,
            ..Block::default()
        };
        let pcm = (0..1057)
            .map(|i| [(i * 7919) as i16, (i * 997) as i16])
            .collect::<Vec<_>>();
        for (frames, bins) in [(131, 4096), (1001, 9), (72_019, 4096), (1_440_000, 4096)] {
            for gain in [1, 37, 100] {
                let (mut fast, mut mixed) = (vec![0; bins], vec![0; bins]);
                let mut reference = vec![0; bins];
                let mut cursor = 0;
                for start in [-13, 1024, 2501, frames - 500] {
                    if cursor == frames {
                        break;
                    }
                    let mut block = Block {
                        start,
                        pcm: pcm.clone(),
                    };
                    block.pcm[31] = [0, i16::MIN];
                    let source = (&block, gain);
                    let end = accumulate(&mut fast, cursor, frames, &[source]);
                    assert_eq!(end, block.end().min(frames));
                    accumulate(&mut mixed, cursor, frames, &[source, (&silent, 100)]);
                    for pos in cursor.max(start)..end {
                        let [l, r] = block.get(pos);
                        let level = u32::from(l.unsigned_abs().max(r.unsigned_abs())) * gain as u32;
                        let full = 32768 * 100;
                        let scaled = (level * 255 + full / 2) / full;
                        let bin = (pos * bins as i64 / frames) as usize;
                        reference[bin] = reference[bin].max(scaled as u8);
                    }
                    assert_eq!(fast, reference);
                    assert_eq!(mixed, reference);
                    cursor = end;
                }
            }
        }
    }

    #[test]
    fn mix_samples_before_measuring_peaks_even_with_different_packet_edges() {
        let game = Block {
            start: 0,
            pcm: vec![[16384; 2]; 4],
        };
        let mic = Block {
            start: 1,
            pcm: vec![[-8192; 2], [32767; 2]],
        };
        let ended = Block {
            start: i64::MAX,
            ..Block::default()
        };
        let mut peaks = [0; 4];
        let pos = accumulate(&mut peaks, 0, 4, &[(&game, 50), (&mic, 100)]);
        assert_eq!(pos, 3);
        assert_eq!(
            accumulate(&mut peaks, pos, 4, &[(&game, 50), (&ended, 100)]),
            4
        );
        assert_eq!(peaks, [64, 0, 255, 64]);
        // A third track joins the same sum.
        let mut peaks = [0; 4];
        let tracks = [(&game, 50), (&game, 25), (&game, 25)];
        assert_eq!(accumulate(&mut peaks, 0, 4, &tracks), 4);
        assert_eq!(peaks, [128; 4]);
    }

    #[test]
    fn pcm_blocks_require_whole_frames_and_preserve_the_loudest_channel() {
        let mut block = Block::default();
        assert!(block.set(0, 0, &[0, 0]).is_err());
        assert!(block.set(0, 2, &[0, 0, 0]).is_err());
        block.set(1, 1, &[64, 0]).unwrap();
        assert_eq!(block.get(1), [64; 2]);
        block.set(2, 2, &[1, 0, 0, 128, 255, 255, 4, 2]).unwrap();
        assert_eq!(block.get(2), [1, i16::MIN]);
        assert_eq!(block.get(3), [-1, 516]);
        block.set(4, 3, &[1, 0, 0, 0, 0, 128]).unwrap();
        assert_eq!(block.get(4), [i16::MIN; 2]);
    }
}
