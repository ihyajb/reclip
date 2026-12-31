//! The recorder keeps real capture times, so a loading screen or a stutter
//! lowers a clip's average frame rate. Exporting at that average would drop
//! frames from the action. Find the rate of the busiest second instead.

use std::{collections::VecDeque, fs::File, io::Read, path::Path};

use anyhow::{Result, ensure};

use super::split::{children, one, prefix};

/// About nine hours at 60 fps with uneven frame times. A longer table keeps
/// the average.
const MAX_FRAMES: u64 = 1 << 22;
const MAX_RUNS: u32 = 1 << 21;
const MAX_FPS: u32 = 240;
const COMMON: [u32; 11] = [24, 25, 30, 48, 50, 60, 75, 90, 100, 120, 144];

/// None for a steady clip, whose average is already right.
pub(super) fn peak(path: &Path) -> Result<Option<f64>> {
    let mut file = File::open(path)?;
    let end = file.metadata()?.len();
    let top = children(&mut file, 0..end)?;
    let movie = children(&mut file, one(&top, b"moov")?)?;
    for (_, track) in movie.iter().filter(|(kind, _)| kind == b"trak") {
        let parts = children(&mut file, track.clone())?;
        let media = children(&mut file, one(&parts, b"mdia")?)?;
        let handler = prefix::<12>(&mut file, &one(&media, b"hdlr")?)?;
        if &handler[8..] != b"vide" {
            continue;
        }
        let header = prefix::<24>(&mut file, &one(&media, b"mdhd")?)?;
        let offset = if header[0] == 1 { 20 } else { 12 };
        let scale = u32::from_be_bytes(header[offset..offset + 4].try_into()?);
        let info = children(&mut file, one(&media, b"minf")?)?;
        let tables = children(&mut file, one(&info, b"stbl")?)?;
        let times = one(&tables, b"stts")?;
        let count = prefix::<8>(&mut file, &times)?;
        let count = u32::from_be_bytes(count[4..].try_into()?);
        ensure!(
            count <= MAX_RUNS && u64::from(count) * 8 <= times.end - times.start - 8,
            "Invalid MP4 frame times"
        );
        // prefix left the cursor at the first run.
        return busiest_second(file, count, scale);
    }
    Ok(None)
}

/// Read the time-to-sample table once. Even a long recording needs only
/// one second of frame durations in memory.
fn busiest_second(mut reader: impl Read, runs: u32, scale: u32) -> Result<Option<f64>> {
    ensure!(scale > 0, "Invalid MP4 time scale");
    let mut bytes = [0; 8192];
    let (mut frames, mut longest, mut duration) = (0u64, 0, 0u64);
    // The sum of the queued durations is the distance from the oldest
    // frame's start to the next one. A positive span implies a nonempty queue.
    let mut window = VecDeque::with_capacity(MAX_FPS as usize);
    let (mut span, mut most) = (0u64, 0);
    let table_bytes = runs as usize * 8;
    for start in (0..table_bytes).step_by(bytes.len()) {
        let len = bytes.len().min(table_bytes - start);
        reader.read_exact(&mut bytes[..len])?;
        for run in bytes[..len].as_chunks::<8>().0 {
            let count = u32::from_be_bytes(run[..4].try_into()?);
            let ticks = u32::from_be_bytes(run[4..].try_into()?);
            frames += u64::from(count);
            ensure!(frames <= MAX_FRAMES, "Too many frames to measure");
            longest = longest.max(count);
            duration += u64::from(count) * u64::from(ticks);
            if most > MAX_FPS {
                continue; // Keep validating the rest of the table.
            }
            // After 241 identical durations the window contains only that
            // duration and stays the same, or the rate is already unsupported.
            for _ in 0..count.min(MAX_FPS + 1) {
                while span >= u64::from(scale) {
                    span -= u64::from(window.pop_front().unwrap());
                }
                most = most.max(window.len() as u32 + 1);
                if most > MAX_FPS {
                    break;
                }
                window.push_back(ticks);
                span += u64::from(ticks);
            }
        }
    }
    // Encoders often give only the last frame another duration.
    if u64::from(longest) * 20 >= frames * 19 || duration < u64::from(scale) || most > MAX_FPS {
        return Ok(None);
    }
    // Uneven times can fit one more frame into a second than was requested.
    let rate = COMMON
        .into_iter()
        .find(|common| most == *common || most == common + 1)
        .unwrap_or(most);
    Ok(Some(f64::from(rate)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(runs: &[(u32, u32)], scale: u32) -> Result<Option<f64>> {
        let bytes: Vec<_> = runs
            .iter()
            .flat_map(|(count, ticks)| count.to_be_bytes().into_iter().chain(ticks.to_be_bytes()))
            .collect();
        busiest_second(bytes.as_slice(), runs.len() as u32, scale)
    }

    #[test]
    fn a_quiet_scene_does_not_lower_the_rate_of_the_action() {
        // Twenty seconds at 5 fps, then ten at 60 from a 165 Hz display.
        let mut runs = vec![(100, 9600)];
        runs.extend([(1, 873), (2, 582), (1, 1163)].repeat(150));
        let rate = measure(&runs, 48_000).unwrap();
        assert_eq!(rate, Some(60.));
        // A game that never reached the requested rate.
        let slow = [(1, 1000), (1, 1182)].repeat(300);
        let rate = measure(&slow, 48_000).unwrap().unwrap();
        assert!((44. ..=45.).contains(&rate), "{rate}");
    }

    #[test]
    fn a_long_run_retains_exactly_the_last_second() {
        // At the 240 fps limit the previous second's first frame must
        // leave the window before the next one arrives.
        assert_eq!(
            measure(&[(1_000_000, 200), (100_000, 800)], 48_000).unwrap(),
            Some(240.)
        );
        assert_eq!(
            measure(&[(1_000_000, 199), (100_000, 800)], 48_000).unwrap(),
            None
        );
        // The 95% steady-rate rule uses the actual number of frames.
        assert_eq!(
            measure(&[(950_000, 800), (50_000, 9600)], 48_000).unwrap(),
            None
        );
        assert_eq!(
            measure(&[(949_999, 800), (50_001, 9600)], 48_000).unwrap(),
            Some(60.)
        );
    }

    #[test]
    fn a_busy_second_can_span_two_reads() {
        let mut runs = vec![(1, 9600); 1010];
        runs.extend([(1, 800); 60]);
        assert_eq!(measure(&runs, 48_000).unwrap(), Some(60.));
    }

    #[test]
    fn dense_streams_still_validate_later_runs_and_read_exactly_the_table() {
        let half = (MAX_FRAMES / 2) as u32;
        assert_eq!(measure(&[(half, 0), (half, 800)], 48_000).unwrap(), None);
        assert!(measure(&[(half, 0), (half + 1, 800)], 48_000).is_err());
        let mut input = &[0; 17][..];
        assert_eq!(busiest_second(&mut input, 2, 48_000).unwrap(), None);
        assert_eq!(input.len(), 1);
        assert!(busiest_second(input, 1, 48_000).is_err());
    }

    #[test]
    fn steady_short_and_damaged_clips_keep_the_reported_rate() {
        assert_eq!(measure(&[(900, 1001)], 30_000).unwrap(), None);
        assert_eq!(measure(&[(900, 800), (1, 40)], 48_000).unwrap(), None);
        assert_eq!(measure(&[], 48_000).unwrap(), None);
        assert_eq!(measure(&[(5, 800), (5, 900)], 48_000).unwrap(), None);
        assert!(measure(&[(1, 1)], 0).is_err());
        assert!(measure(&[(u32::MAX, 0), (u32::MAX, 1)], 48_000).is_err());
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"\0\0\0\x08moov").unwrap();
        assert_eq!(peak(file.path()).unwrap(), None);
        std::fs::write(file.path(), b"not a video").unwrap();
        assert!(peak(file.path()).is_err());
    }
}
