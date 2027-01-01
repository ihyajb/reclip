//! End-to-end through the target platform's real codecs. Feed a synthetic
//! two-second clip whose sole keyframe is at zero to detect keyframe-only cuts.
//! Run with: cargo test -p reclip-media --test mp4 -- --ignored

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use reclip_media::{
    Estimate, ExportControl, ExportOptions, ExportProgress, Frame, Player, Quality, Snapshot, card,
    export, optional_encoders, probe, thumbnails,
};

#[derive(Clone, Copy)]
enum Audio {
    Absent,
    Silent,
    Marker,
    TwoTracks,
}

fn fixture(dir: &Path, audio: Audio) -> Result<PathBuf> {
    let path = dir.join("Test game 🎮.mp4");
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.args([
        "-v", "error", "-nostdin", "-f", "lavfi", "-i",
        "color=c=red:s=320x180:r=30:d=1[a];color=c=blue:s=320x180:r=30:d=1[b];[a][b]concat=n=2:v=1:a=0",
    ]);
    let source = match audio {
        Audio::Absent => None,
        Audio::Silent => Some("anullsrc=r=48000:cl=stereo:d=2"),
        // White noise starts exactly at the red/blue cut. Only used for
        // waveform checks, never played through a real output device.
        Audio::Marker | Audio::TwoTracks => {
            Some("anoisesrc=r=48000:d=0.2:a=0.2:s=42,adelay=1000,apad=whole_dur=2")
        }
    };
    if let Some(filter) = source {
        ffmpeg.args(["-f", "lavfi", "-i", filter]);
    }
    if matches!(audio, Audio::TwoTracks) {
        // An inactive silent track comes first, then a default track with
        // the audible marker. Removing audio must eliminate both.
        ffmpeg.args([
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo:d=2",
            "-map",
            "0:v",
            "-map",
            "2:a",
            "-map",
            "1:a",
            "-disposition:a:0",
            "0",
            "-disposition:a:1",
            "default",
        ]);
    }
    if source.is_some() {
        ffmpeg.args(["-ac", "2", "-c:a", "aac"]);
    }
    let status = ffmpeg
        .args([
            "-r",
            "30",
            "-threads",
            "1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-bf",
            "0",
            "-g",
            "120",
            "-sc_threshold",
            "0",
        ])
        .arg(&path)
        .status()?;
    ensure!(status.success(), "Failed to generate MP4 fixture");
    Ok(path)
}

#[test]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn all_twelve_timeline_cells_seek_independently_between_keyframes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Long GOP.mp4");
    // Roughly 31 seconds at 58 fps with only one keyframe. Each twelfth
    // of the clip is a distinct level of grey. A repeated tail would pass
    // a check that merely compares the first two thumbnails.
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "nullsrc=s=192x108:r=58,geq=lum='24+16*floor(12*N/1793)':cb=128:cr=128",
            "-frames:v",
            "1793",
            "-c:v",
            "libx264",
            "-threads",
            "2",
            "-preset",
            "ultrafast",
            "-g",
            "2000",
            "-sc_threshold",
            "0",
            "-bf",
            "0",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&path)
        .status()?;
    ensure!(status.success(), "Failed to generate timeline fixture");

    let times: Vec<_> = (0..12).map(|i| 30_920 * (2 * i + 1) / 24).collect();
    let frames = thumbnails(&path, &times, 176)?;
    assert_eq!(frames.len(), 12);
    for (index, frame) in frames.iter().enumerate() {
        let center = ((frame.height / 2) * frame.width + frame.width / 2) as usize * 4;
        let luma = frame.bgra[center + 1];
        let expected = ((8 + 16 * index) * 255 / 219) as u8;
        assert!(
            luma.abs_diff(expected) <= 7,
            "cell {index} at {} ms gave {luma}, expected about {expected}",
            times[index]
        );
    }
    Ok(())
}

#[cfg(not(windows))]
#[test]
#[ignore = "needs FFmpeg with libx264"]
fn picture_only_seeks_preserve_the_burst_after_a_long_still() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Late action.mp4");
    // Hold the first picture for 29 seconds, then show 15 distinct grey
    // frames at 14 fps. The average frame period exceeds the entire burst.
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "nullsrc=s=160x90:r=14,geq=lum='24+12*N':cb=128:cr=128,setpts='if(eq(N,0),0,406+N)'",
            "-frames:v",
            "16",
            "-fps_mode",
            "vfr",
            "-threads",
            "1",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "32",
            "-sc_threshold",
            "0",
            "-bf",
            "0",
            "-pix_fmt",
            "yuv420p",
        ])
        .arg(&path)
        .status()?;
    ensure!(
        status.success(),
        "Failed to generate sparse timeline fixture"
    );
    let reader = reclip_media::ThumbnailReader::pictures_only(&path, 176)?;
    let check = |frame: Frame, index: u64| {
        let expected = ((8 + 12 * index) * 255 / 219) as u8;
        assert!(frame.bgra[1].abs_diff(expected) <= 5, "frame {index}");
    };
    check(reader.poster()?, 0);
    for index in 1..=12 {
        check(reader.frame(29_000 + (index * 1000 + 125) / 14)?, index);
    }
    check(reader.frame(reader.duration_ms())?, 15);
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 and platform audio decoders"]
fn waveform_respects_video_time_silence_no_audio_and_cancellation() -> Result<()> {
    use reclip_media::{TrackMix, WAVEFORM_BINS, waveform};
    use std::cell::Cell;

    let dir = tempfile::tempdir()?;
    for audio in [
        Audio::Absent,
        Audio::Silent,
        Audio::TwoTracks,
        Audio::Marker,
    ] {
        let path = fixture(dir.path(), audio)?;
        let info = probe(&path)?;
        let run = || waveform(&path, &info, TrackMix::default(), || false);
        if matches!(audio, Audio::Absent) {
            assert!(run()?.is_none());
        } else {
            let peaks = run()?.unwrap();
            assert_eq!(peaks.len(), WAVEFORM_BINS);
            // The unmarked multi-track clip has a silent first track,
            // matching the existing trim/export behavior.
            if matches!(audio, Audio::Silent | Audio::TwoTracks) {
                assert!(peaks.iter().all(|&peak| peak == 0));
            } else {
                let first = peaks.iter().position(|&peak| peak > 10).unwrap();
                let last = peaks.iter().rposition(|&peak| peak > 10).unwrap();
                let ms = |i| i * info.duration_ms as usize / WAVEFORM_BINS;
                assert!(ms(first).abs_diff(1000) < 45);
                assert!(ms(last).abs_diff(1200) < 45);
                let calls = Cell::new(0);
                let result = waveform(&path, &info, TrackMix::default(), || {
                    calls.set(calls.get() + 1);
                    calls.get() >= 12
                })?;
                assert!(result.is_none() && calls.get() >= 12);
            }
        }
        fs::remove_file(path)?;
    }
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 and platform audio decoders"]
fn waveform_uses_the_selected_tracks_and_never_substitutes_the_mix() -> Result<()> {
    use reclip_media::{TrackMix, waveform};
    let dir = tempfile::tempdir()?;
    let path = three_track_fixture(dir.path())?;
    let game_only = TrackMix::new(100, 0);
    assert!(waveform(&path, &probe(&path)?, game_only, || false).is_err());
    append_audio_marker(&path)?;
    let info = probe(&path)?;
    let run = |mix| waveform(&path, &info, mix, || false).map(Option::unwrap);
    let game = run(game_only)?;
    let voice = run(TrackMix::new(0, 100))?;
    let mixed = run(TrackMix::new(50, 80))?;
    let peak = |values: &[u8], half: usize| {
        let n = values.len() / 2;
        *values[half * n + n / 8..half * n + n / 2]
            .iter()
            .max()
            .unwrap()
    };
    assert!(peak(&game, 0) > 12 && peak(&game, 1) > 12);
    assert_eq!(peak(&voice, 0), 0);
    assert!(peak(&voice, 1) > 20);
    assert!((peak(&mixed, 0) * 2).abs_diff(peak(&game, 0)) <= 3);
    assert!(peak(&mixed, 1) > peak(&mixed, 0) + 5);
    assert!(run(TrackMix::new(0, 0))?.iter().all(|&p| p == 0));
    assert!(run(TrackMix::new(101, 0)).is_err());

    // A user can replace a file between probing it and requesting a new
    // balance. Losing the marker must not silently re-enable the mixed mic.
    let mut bytes = fs::read(&path)?;
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&path, bytes)?;
    assert!(run(game_only).is_err());
    Ok(())
}

fn check_audio_sync(path: &Path) -> Result<()> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args([
            "-map", "0:a:0", "-f", "s16le", "-ac", "1", "-ar", "48000", "pipe:1",
        ])
        .output()?;
    assert!(output.status.success());
    let (samples, trailing) = output.stdout.as_chunks::<2>();
    assert!(trailing.is_empty());
    let duration_ms = samples.len() / 48;
    assert!(
        duration_ms.abs_diff(800) < 40,
        "audio length {duration_ms} ms"
    );
    let marker_ms = samples
        .iter()
        .enumerate()
        .find(|(_, sample)| i16::from_le_bytes(**sample).unsigned_abs() > 600)
        .expect("expected non-silent audio")
        .0
        / 48;
    assert!(marker_ms.abs_diff(350) < 35, "audio cut at {marker_ms} ms");
    Ok(())
}

fn red(frame: &Frame) -> bool {
    assert_eq!(frame.bgra.len(), (4 * frame.width * frame.height) as usize);
    let middle = ((frame.height / 2) * frame.width + frame.width / 2) as usize * 4;
    let [b, g, r, a] = frame.bgra[middle..middle + 4] else {
        unreachable!()
    };
    assert_eq!(a, 255);
    assert!(
        g < 10 && r.abs_diff(b) > 200,
        "Expected a red or blue test frame"
    );
    r > b
}

#[test]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn preview_and_trim_mid_gop_preserve_duration_audio_and_original() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::Marker)?;
    let original = fs::read(&path)?;
    let (info, poster) = card(&path, 80)?;
    assert_eq!((poster.width, poster.height), (80, 44));
    assert!(red(&poster));
    assert_eq!((info.width, info.height), (320, 180));
    assert!(info.duration_ms.abs_diff(2_000) <= 33 && info.has_audio());
    let frames = thumbnails(&path, &[0, 500, 1_500, 2_000], 160)?;
    assert_eq!((frames[0].width, frames[0].height), (160, 90));
    assert_eq!(
        frames.iter().map(red).collect::<Vec<_>>(),
        [true, true, false, false]
    );

    // The whole file fits easily. A size-limited selection still needs an
    // accurate trim so that excluded audio and video cannot leak into a share.
    for quality in [
        Quality::Source,
        Quality::Compact,
        Quality::Fit10,
        Quality::Fit20,
    ] {
        let mut progress = vec![];
        let out = export(&path, dir.path(), 650, 1_450, quality, |pct| {
            progress.push(pct)
        })?;
        assert_eq!(progress.first(), Some(&0));
        assert_eq!(progress.last(), Some(&100));
        assert!(progress.windows(2).all(|w| w[0] < w[1]));
        let info = probe(&out)?;
        assert!(
            info.duration_ms.abs_diff(800) <= 34,
            "unexpected duration {info:?}"
        );
        assert!(info.has_audio());
        check_audio_sync(&out)?;
        let cuts = thumbnails(&out, &[100, 600], 128)?;
        assert!(red(&cuts[0]) && !red(&cuts[1]));
    }
    for quality in [Quality::Source, Quality::Fit10, Quality::Fit20] {
        let mut progress = vec![];
        let copy = export(&path, dir.path(), 0, u64::MAX, quality, |p| {
            progress.push(p)
        })?;
        assert_eq!(progress.first(), Some(&0));
        assert_eq!(progress.last(), Some(&100));
        assert!(progress.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(fs::read(copy)?, original);
    }
    assert_eq!(fs::read(&path)?, original);
    assert!(export(&path, dir.path(), 900, 300, Quality::Compact, |_| {}).is_err());
    assert_eq!(fs::read_dir(dir.path())?.count(), 8);
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn staged_progress_distinguishes_copy_render_and_cancellation() -> Result<()> {
    use ExportProgress::*;
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::Marker)?;
    let original = fs::read(&path)?;
    for (quality, cancel_at) in [
        (Quality::Source, Some(Copying(99))),
        (Quality::Compact, Some(Checking)),
        (Quality::Compact, None),
        (Quality::Source, None),
    ] {
        let control = ExportControl::default();
        let mut steps = Vec::new();
        let result =
            control.export_with_progress(&path, dir.path(), 0, u64::MAX, quality.into(), |step| {
                steps.push(step);
                if Some(step) == cancel_at {
                    assert!(control.cancel());
                }
                if step == Publishing {
                    assert!(control.publishing() && !control.cancel());
                }
            });
        assert_eq!(steps[0], Preparing);
        if quality == Quality::Source {
            assert_eq!(steps[1], Copying(0));
            assert!(steps.contains(&Copying(99)) && !steps.contains(&Checking));
        } else {
            assert_eq!(
                steps[1],
                Encoding {
                    percent: 0,
                    retry: false
                }
            );
            assert!(steps.contains(&Checking));
        }
        if let Some(step) = cancel_at {
            assert!(result.is_err() && control.cancelled());
            assert_eq!(steps.last(), Some(&step));
            assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        } else {
            assert!(result?.is_file());
            assert!(steps.ends_with(&[Publishing, Complete]));
        }
        assert_eq!(fs::read(&path)?, original);
    }
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn cancelling_before_encoding_or_copy_leaves_the_original_alone() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::Silent)?;
    let original = fs::read(&path)?;
    for quality in [Quality::Source, Quality::Compact, Quality::Fit10] {
        let control = ExportControl::default();
        let result = control.export(&path, dir.path(), 0, u64::MAX, quality, |pct| {
            assert_eq!(pct, 0);
            assert!(control.cancel());
        });
        assert!(result.is_err() && control.cancelled());
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        assert_eq!(fs::read(&path)?, original);
    }
    let control = ExportControl::default();
    let finished = control.export(&path, dir.path(), 0, u64::MAX, Quality::Source, |pct| {
        if pct == 100 {
            assert!(!control.cancel());
        }
    })?;
    assert!(!control.cancelled());
    assert_eq!(fs::read(finished)?, original);
    Ok(())
}

#[test]
#[cfg(not(windows))]
#[ignore = "needs FFmpeg with libx264 for fixture generation and progress events"]
fn cancelling_during_a_real_render_removes_the_staged_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::Marker)?;
    let control = ExportControl::default();
    let result = control.export(&path, dir.path(), 100, 1_800, Quality::Fit10, |pct| {
        assert!(pct < 100);
        if pct > 0 {
            control.cancel();
        }
    });
    assert!(result.is_err() && control.cancelled());
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn exported_trim_does_not_hide_excluded_frames_in_an_mp4_edit_list() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::Absent)?;
    // Every red frame must be gone even for a recipient who ignores MP4
    // edit lists. A copy starting at the preceding keyframe fails here.
    for quality in [Quality::Source, Quality::Fit10] {
        let out = export(&path, dir.path(), 1_100, 1_500, quality, |_| {})?;
        let decoded = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-ignore_editlist", "1", "-i"])
            .arg(&out)
            .args([
                "-map",
                "0:v:0",
                "-an",
                "-vf",
                "scale=2:2",
                "-fps_mode",
                "passthrough",
                "-pix_fmt",
                "rgb24",
                "-threads",
                "1",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .output()?;
        assert!(decoded.status.success());
        assert_eq!(decoded.stdout.len() % 12, 0);
        assert!((11..=13).contains(&(decoded.stdout.len() / 12)));
        assert!(
            decoded
                .stdout
                .as_chunks::<3>()
                .0
                .iter()
                .all(|rgb| rgb[2] > 200 && rgb[0] < 20)
        );
    }
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg, ffprobe and optional encoder/decoder pairs"]
fn optional_exports_keep_the_requested_codec_and_trimmed_audio() -> Result<()> {
    let support = optional_encoders();
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::Marker)?;
    let original = fs::read(&path)?;
    let silent_dir = tempfile::tempdir()?;
    let silent = fixture(silent_dir.path(), Audio::Absent)?;
    for (quality, codec, status) in [
        (Quality::Hevc, "hevc", support.hevc),
        (Quality::Av1, "av1", support.av1),
    ] {
        if let Err(reason) = status {
            eprintln!("{codec} skipped. {reason}");
            assert!(reason.contains("Compact"));
            continue;
        }
        let mut progress = vec![];
        let out = export(&path, dir.path(), 650, 1_450, quality, |p| progress.push(p))?;
        assert_eq!(progress.first(), Some(&0));
        assert_eq!(progress.last(), Some(&100));
        assert!(progress.windows(2).all(|w| w[0] < w[1]));
        let streams = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-show_entries",
                "stream=codec_name,channels,sample_rate",
                "-of",
                "default=nw=1",
            ])
            .arg(&out)
            .output()?;
        assert!(streams.status.success());
        let streams = String::from_utf8(streams.stdout)?;
        let expected = format!("codec_name={codec}");
        assert!(streams.lines().any(|s| s == expected));
        assert!(streams.contains("codec_name=aac"));
        assert!(streams.contains("channels=2") && streams.contains("sample_rate=48000"));
        let info = probe(&out)?;
        assert!(info.duration_ms.abs_diff(800) <= 34 && info.has_audio());
        check_audio_sync(&out)?;
        let frames = thumbnails(&out, &[100, 600], 128)?;
        assert!(red(&frames[0]) && !red(&frames[1]));

        let copy = export(&silent, dir.path(), 0, u64::MAX, quality, |_| {})?;
        assert!(!probe(&copy)?.has_audio());
        assert_ne!(fs::read(copy)?, fs::read(&silent)?);
    }
    assert_eq!(fs::read(path)?, original);
    Ok(())
}

#[test]
#[cfg(not(windows))]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn rounded_cuts_keep_the_first_and_last_selected_frames() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::Marker)?;
    for (start, expect_red) in [(967, true), (1_000, false), (1_967, false)] {
        let out = export(&path, dir.path(), start, start + 33, Quality::Fit10, |_| {})?;
        let info = probe(&out)?;
        assert!(info.has_audio());
        assert!(info.duration_ms.abs_diff(33) <= 1, "{info:?}");
        assert_eq!(red(&thumbnails(&out, &[0], 128)?[0]), expect_red);
    }
    // Frame 29 starts at 966.667 ms and is displayed as 967 ms. Moving
    // the out point must not discard that last red frame at the in point.
    for end in [1_033, 1_234] {
        let out = export(&path, dir.path(), 967, end, Quality::Source, |_| {})?;
        let info = probe(&out)?;
        assert!(info.duration_ms.abs_diff(end - 967) <= 3, "{info:?}");
        let frames = thumbnails(&out, &[0, 33, info.duration_ms - 1], 128)?;
        assert_eq!(
            frames.iter().map(red).collect::<Vec<_>>(),
            [true, false, false]
        );
    }
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn multi_track_copies_keep_every_track_and_renders_use_the_first() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::TwoTracks)?;
    let info = probe(&path)?;
    assert_eq!(info.audio_tracks, 2);
    for quality in [Quality::Source, Quality::Fit10] {
        let copied = export(&path, dir.path(), 0, info.duration_ms, quality, |_| {})?;
        assert_eq!(fs::read(&copied)?, fs::read(&path)?);
        assert_eq!(probe(&copied)?.audio_tracks, 2);
    }
    for (quality, start, end) in [
        (Quality::Source, 650, 1450),
        (Quality::Compact, 0, info.duration_ms),
    ] {
        let output = export(&path, dir.path(), start, end, quality, |_| {})?;
        assert_eq!(probe(&output)?.audio_tracks, 1);
        // Only the second (default) track contains the noise marker.
        // Check the decoded signal independently of container metadata.
        let decoded = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-i"])
            .arg(output)
            .args([
                "-map", "0:a:0", "-f", "s16le", "-ac", "1", "-ar", "48000", "pipe:1",
            ])
            .output()?;
        assert!(decoded.status.success());
        let (samples, rest) = decoded.stdout.as_chunks::<2>();
        assert!(rest.is_empty() && samples.len() >= 35_000);
        assert!(
            samples
                .iter()
                .all(|sample| i16::from_le_bytes(*sample).unsigned_abs() < 64)
        );
    }
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn remove_audio_strips_the_track_on_full_and_trimmed_exports() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::TwoTracks)?;
    let original = fs::read(&path)?;
    let tracks = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=index",
            "-of",
            "csv=p=0",
        ])
        .arg(&path)
        .output()?;
    assert!(tracks.status.success());
    assert_eq!(String::from_utf8_lossy(&tracks.stdout).lines().count(), 2);
    let source = probe(&path)?;
    assert_eq!(source.audio_tracks, 2);
    for (quality, start, end) in [
        (Quality::Source, 0, source.duration_ms),
        (Quality::Fit10, 0, source.duration_ms),
        (Quality::Fit20, 650, 1450),
        (Quality::Compact, 650, 1450),
    ] {
        let options = ExportOptions {
            remove_audio: true,
            ..quality.into()
        };
        let Estimate { direct_copy, .. } = options.estimate(&source, start, end).unwrap();
        assert!(!direct_copy);
        let output = export(&path, dir.path(), start, end, options, |_| {})?;
        let info = probe(&output)?;
        assert!(!info.has_audio());
        assert!(info.duration_ms.abs_diff(end - start) <= 35);
        // Independent check on both Windows and Linux, including extra tracks.
        let tracks = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "a",
                "-show_entries",
                "stream=index",
                "-of",
                "csv=p=0",
            ])
            .arg(output)
            .output()?;
        assert!(tracks.status.success() && tracks.stdout.is_empty());
    }
    assert_eq!(fs::read(&path)?, original);
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn silent_trim_has_no_audio_track() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::Absent)?;
    for quality in [Quality::Compact, Quality::Fit10] {
        let out = export(&path, dir.path(), 110, 1_120, quality, |_| {})?;
        assert!(!probe(&out)?.has_audio());
    }
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn size_limited_exports_keep_duration_and_audio_and_stay_within_budget() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Moving.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=640x360:r=60:d=24",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=r=48000:d=24:a=0.05:s=125:c=pink",
            "-ac",
            "2",
            "-c:a",
            "aac",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-threads",
            "2",
            "-bf",
            "0",
            "-g",
            "60",
            "-b:v",
            "8M",
            "-maxrate",
            "8M",
            "-bufsize",
            "4M",
            "-x264-params",
            "nal-hrd=cbr",
        ])
        .arg(&path)
        .status()?;
    ensure!(status.success(), "Failed to generate the moving fixture");
    let original = fs::read(&path)?;
    assert!(original.len() > 20_000_000);
    let src = probe(&path)?;
    for (quality, limit) in [(Quality::Fit10, 10_000_000), (Quality::Fit20, 20_000_000)] {
        let mut progress = vec![];
        let out = export(&path, dir.path(), 0, u64::MAX, quality, |p| {
            progress.push(p)
        })?;
        let info = probe(&out)?;
        assert!(info.bytes > 0 && info.bytes <= limit, "{info:?}");
        assert!(info.has_audio());
        assert!(info.duration_ms.abs_diff(src.duration_ms) < 80, "{info:?}");
        let Estimate {
            width: w,
            height: h,
            fps,
            ..
        } = ExportOptions::from(quality)
            .estimate(&src, 0, u64::MAX)
            .unwrap();
        assert_eq!((info.width, info.height), (w, h));
        assert!((info.fps - fps).abs() < 0.1, "{info:?}");
        assert_eq!(progress.first(), Some(&0));
        assert_eq!(progress.last(), Some(&100));
        assert!(progress.windows(2).all(|w| w[0] < w[1]));
    }
    assert_eq!(fs::read(path)?, original);
    assert_eq!(fs::read_dir(dir.path())?.count(), 3);
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 for fixture generation"]
fn compact_limits_resolution_and_frame_rate() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Wide.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "color=c=yellow:s=1440x900:r=60:d=0.5",
            "-threads",
            "2",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-bf",
            "0",
        ])
        .arg(&path)
        .status()?;
    assert!(status.success());
    let out = export(&path, dir.path(), 0, 500, Quality::Compact, |_| {})?;
    let info = probe(&out)?;
    assert_eq!((info.width, info.height), (1152, 720));
    assert!((info.fps - 30.0).abs() < 0.1);
    Ok(())
}

fn wait_for(player: &Player, accept: impl Fn(&Snapshot) -> bool) -> Result<Snapshot> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let changes = player.notifications();
    while Instant::now() < deadline {
        if changes.try_recv().is_ok() {
            let state = player.poll();
            ensure!(state.error.is_none(), "Preview error: {:?}", state.error);
            if accept(&state) {
                return Ok(state);
            }
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
    anyhow::bail!("Preview timeout at {} ms", player.poll().position_ms);
}

#[test]
#[ignore = "needs FFmpeg and the platform's video playback APIs"]
fn hover_starts_at_zero_ignores_transport_and_releases_at_clip_end() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::Marker)?;
    let hover = Player::open_hover(path.clone(), 160);
    let changes = hover.notifications();
    hover.set_playing(false);
    hover.set_range(1_200, 1_600, true);
    hover.set_muted(false);
    hover.set_volume(1.);
    hover.seek(1_500);
    hover.set_preview_width(1920);
    let mut colors = Vec::new();
    let start = Instant::now();
    while !changes.is_closed() || !changes.is_empty() {
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "Hover did not finish"
        );
        if changes.try_recv().is_err() {
            thread::sleep(Duration::from_millis(5));
            continue;
        }
        let state = hover.poll();
        ensure!(state.error.is_none(), "Hover error: {:?}", state.error);
        if let Some(frame) = state.frame {
            assert_eq!((frame.width, frame.height), (160, 90));
            colors.push(red(&frame));
        }
    }
    assert!(
        (2..=20).contains(&colors.len()),
        "Received {} frames",
        colors.len()
    );
    assert_eq!(colors.first(), Some(&true));
    assert_eq!(colors.last(), Some(&false));
    let done = hover.poll();
    assert!(!done.playing && done.frame.is_none());
    assert!(done.position_ms.abs_diff(2_000) <= 33);
    fs::remove_file(path)?;
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg and the platform's video playback APIs"]
fn hover_caps_size_duration_and_pending_frames_and_can_be_cancelled() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("long.mp4");
    let status = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-nostdin",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=s=768x432:r=60:d=6",
            "-threads",
            "1",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "300",
        ])
        .arg(&path)
        .status()?;
    ensure!(status.success(), "Could not make hover fixture");
    let hover = Player::open_hover(path.clone(), u32::MAX);
    let first = wait_for(&hover, |s| s.playing && s.frame.is_some())?;
    let frame = first.frame.unwrap();
    assert_eq!((frame.width, frame.height), (384, 216));
    let changes = hover.notifications();
    let start = Instant::now();
    // Deliberately stop polling. A blocked UI must not accumulate images or
    // keep a decoder alive beyond the end of a one-shot preview.
    while !changes.is_closed() {
        ensure!(
            start.elapsed() < Duration::from_secs(9),
            "Hover did not finish"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(changes.len(), 1);
    let done = hover.poll();
    assert!(done.error.is_none() && !done.playing);
    assert_eq!(done.position_ms, 5_000);
    assert_eq!(done.frame.unwrap().bgra.len(), 384 * 216 * 4);
    assert!(hover.poll().frame.is_none());

    let other = Player::open_hover(path.clone(), 96);
    wait_for(&other, |s| s.frame.as_ref().is_some_and(|f| f.width == 96))?;
    let stopped = other.stop();
    drop(other);
    let start = Instant::now();
    while !stopped.is_closed() {
        ensure!(
            start.elapsed() < Duration::from_secs(3),
            "Hover cancellation timed out"
        );
        thread::sleep(Duration::from_millis(5));
    }
    fs::remove_file(path)?;
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg for the fixture and the platform's video playback APIs"]
fn preview_seeks_steps_loops_and_pauses_at_selection_end() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = fixture(dir.path(), Audio::Silent)?;
    let player = Player::open(path, 160);
    let first = wait_for(&player, |s| s.frame.is_some())?;
    assert!(!first.playing && red(first.frame.as_ref().unwrap()));
    assert!(player.poll().frame.is_none());
    for offset in 0..=1_500 {
        player.seek(offset);
    }
    let seek = wait_for(&player, |s| {
        s.position_ms == 1_500 && s.frame.as_ref().is_some_and(|f| !red(f))
    })?;
    assert!(!seek.playing);

    // Enlarging a paused preview should refresh the same image, without
    // starting playback. A shrink takes effect on the next decoded frame.
    player.set_preview_width(320);
    let enlarged = wait_for(&player, |s| {
        s.frame.as_ref().is_some_and(|f| f.width == 320 && !red(f))
    })?;
    assert_eq!(enlarged.position_ms, 1_500);
    assert!(!enlarged.playing);
    player.set_preview_width(128);
    player.set_volume(0.3);
    player.set_range(500, 1_400, true);
    player.set_playing(true);
    wait_for(&player, |s| {
        s.playing
            && s.position_ms >= 1_000
            && s.frame.as_ref().is_some_and(|f| f.width == 128 && !red(f))
    })?;
    wait_for(&player, |s| {
        s.playing && (500..1_000).contains(&s.position_ms) && s.frame.as_ref().is_some_and(red)
    })?;
    player.set_muted(true);
    player.set_range(500, 1_200, false);
    wait_for(&player, |s| !s.playing && s.position_ms == 1_200)?;
    player.seek(933);
    wait_for(&player, |s| {
        s.position_ms == 933 && s.frame.as_ref().is_some_and(red)
    })?;
    let changes = player.notifications();
    drop(player);
    assert!(changes.is_closed());
    Ok(())
}

// The first track intentionally carries a third frequency. This distinguishes
// the saved mix from accidental fallback to it when a voice should be absent.
fn three_track_fixture(dir: &Path) -> Result<PathBuf> {
    let path = dir.join("three tracks.mp4");
    let mut ffmpeg = Command::new("ffmpeg");
    ffmpeg.args(["-v", "error", "-nostdin"]);
    for source in [
        "color=c=blue:s=320x180:r=30:d=2",
        "sine=frequency=440:sample_rate=48000:duration=2",
        "sine=frequency=1000:sample_rate=48000:duration=2",
        "sine=frequency=500:sample_rate=48000:duration=0.7,adelay=1000,apad=whole_dur=2",
    ] {
        ffmpeg.args(["-f", "lavfi", "-i", source]);
    }
    let status = ffmpeg
        .args([
            "-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:a", "-ac:a:0", "2", "-ac:a:1",
            "2", "-ac:a:2", "1", "-c:a", "aac", "-threads", "1", "-c:v", "libx264", "-pix_fmt",
            "yuv420p", "-bf", "0", "-g", "120",
        ])
        .args([
            "-metadata:s:a:0",
            "handler_name=Reclip Mix",
            "-metadata:s:a:1",
            "handler_name=Game",
            "-metadata:s:a:2",
            "handler_name=Microphone",
            "-disposition:a:0",
            "default",
            "-disposition:a:1",
            "0",
            "-disposition:a:2",
            "0",
        ])
        .arg(&path)
        .status()?;
    ensure!(status.success(), "Could not generate separate-track sample");
    Ok(path)
}

fn append_audio_marker(path: &Path) -> Result<()> {
    use std::io::Write;
    fs::OpenOptions::new()
        .append(true)
        .open(path)?
        .write_all(b"\0\0\0\x10freeRCL7MIX1")?;
    Ok(())
}

// Decode the share independently of the platform used to render it.
fn mono(path: &Path) -> Result<Vec<f32>> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args([
            "-map", "0:a:0", "-f", "f32le", "-ac", "1", "-ar", "48000", "pipe:1",
        ])
        .output()?;
    ensure!(
        output.status.success(),
        "Couldn't decode the exported audio"
    );
    Ok(output
        .stdout
        .as_chunks::<4>()
        .0
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect())
}

fn level(pcm: &[f32], ms: usize, hz: f32) -> f32 {
    let samples = &pcm[ms * 48..(ms + 100) * 48];
    let mut x = 0.;
    let mut y = 0.;
    for (i, &sample) in samples.iter().enumerate() {
        let (s, c) = (std::f32::consts::TAU * hz * i as f32 / 48000.).sin_cos();
        x += sample * s;
        y += sample * c;
    }
    x.hypot(y) * 2.0 / samples.len() as f32
}

#[test]
#[ignore = "needs FFmpeg with libx264 for three-track fixture generation"]
fn only_marked_recordings_allow_remix_and_missing_stems_cannot_be_substituted() -> Result<()> {
    use reclip_media::TrackMix;
    let dir = tempfile::tempdir()?;
    let imported = three_track_fixture(dir.path())?;
    let info = probe(&imported)?;
    assert_eq!(info.audio_tracks, 3);
    assert!(!info.split_audio);
    let request = ExportOptions {
        mix: Some(TrackMix::new(100, 0)),
        ..Quality::Source.into()
    };
    assert!(export(&imported, dir.path(), 0, u64::MAX, request, |_| {}).is_err());
    let player = Player::open_with_mix(imported.clone(), 160, request.mix);
    player.notifications().recv_blocking()?;
    assert!(player.poll().error.is_some());
    drop(player);
    let copy = export(&imported, dir.path(), 0, u64::MAX, Quality::Source, |_| {})?;
    assert!(fs::read(copy)? == fs::read(&imported)?);
    // A matching footer and track count cannot compensate for a swapped
    // microphone and game track.
    let swapped = dir.path().join("swapped.mp4");
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(&imported)
        .args([
            "-map", "0:v", "-map", "0:a:0", "-map", "0:a:2", "-map", "0:a:1", "-c", "copy",
        ])
        .arg(&swapped)
        .status()?;
    ensure!(status.success(), "Could not rearrange fixture audio");
    append_audio_marker(&swapped)?;
    assert!(probe(&swapped).is_err());
    assert!(export(&swapped, dir.path(), 0, u64::MAX, request, |_| {}).is_err());
    let invalid = fixture(dir.path(), Audio::TwoTracks)?;
    append_audio_marker(&invalid)?;
    assert!(probe(&invalid).is_err());
    assert!(export(&invalid, dir.path(), 0, u64::MAX, Quality::Source, |_| {}).is_err());
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 for three-track fixture generation"]
fn game_only_rejects_swapped_stereo_tracks_and_changed_audio_labels() -> Result<()> {
    use reclip_media::TrackMix;
    let dir = tempfile::tempdir()?;
    let path = three_track_fixture(dir.path())?;
    append_audio_marker(&path)?;
    assert!(probe(&path)?.split_audio);
    let original = fs::read(&path)?;
    // This fixture has a final moov with four contiguous trak boxes.
    // Swap only the stereo boxes, preserving even the original track IDs.
    let tracks: Vec<_> = original
        .windows(8)
        .enumerate()
        .filter_map(|(i, bytes)| (&bytes[4..] == b"trak").then_some(i))
        .collect();
    let [_, mix, game, mic] = tracks[..] else {
        panic!("Unexpected fixture tracks")
    };
    let mut swapped = original.clone();
    swapped[mix..mic].rotate_left(game - mix);
    let mut renamed = original.clone();
    let label = original[game..mic]
        .windows(5)
        .position(|b| b == b"Game\0")
        .unwrap();
    renamed[game + label] = b'N';
    let request = ExportOptions {
        mix: Some(TrackMix::new(100, 0)),
        ..Quality::Source.into()
    };
    for (name, data) in [("stereo.mp4", swapped), ("name.mp4", renamed)] {
        let edited = dir.path().join(name);
        fs::write(&edited, data)?;
        let error = probe(&edited).unwrap_err();
        assert!(format!("{error:#}").contains("Reclip mix, game and microphone"));
        assert!(export(&edited, dir.path(), 0, u64::MAX, request, |_| {}).is_err());
        let preview = Player::open_with_mix(edited, 160, request.mix);
        preview.notifications().recv_blocking()?;
        let state = preview.poll();
        assert!(state.error.is_some() && state.info.is_none() && state.frame.is_none());
    }
    Ok(())
}

#[test]
#[ignore = "needs FFmpeg with libx264 and ffprobe to verify track separation"]
fn split_exports_render_only_the_selected_sound_and_trim_both_stems() -> Result<()> {
    use reclip_media::TrackMix;
    let dir = tempfile::tempdir()?;
    let path = three_track_fixture(dir.path())?;
    append_audio_marker(&path)?;
    let original = fs::read(&path)?;
    let info = probe(&path)?;
    assert!(info.split_audio && info.audio_tracks == 3);
    let preview = Player::open_with_mix(path.clone(), 160, Some(TrackMix::new(40, 30)));
    preview.set_muted(true);
    preview.seek(1_200);
    let at_cut = wait_for(&preview, |s| s.position_ms == 1_200 && s.frame.is_some())?;
    assert!(at_cut.info.is_some_and(|source| source.split_audio));
    assert!(!at_cut.playing);
    drop(preview);
    let share =
        |quality: Quality, mix: Option<TrackMix>, remove_audio, start, end| -> Result<PathBuf> {
            let options = ExportOptions {
                mix,
                remove_audio,
                ..quality.into()
            };
            let estimate = options.estimate(&info, start, end).unwrap();
            assert!(!estimate.direct_copy);
            let output = export(&path, dir.path(), start, end, options, |_| {})?;
            let saved = probe(&output)?;
            assert!(!saved.split_audio);
            let silent = remove_audio || mix.is_some_and(TrackMix::silent);
            assert_eq!(saved.audio_tracks, u32::from(!silent));
            assert!(saved.duration_ms.abs_diff(end - start) <= 40);
            Ok(output)
        };
    for (quality, mix) in [
        (Quality::Source, None),
        (Quality::Fit10, Some(TrackMix::default())),
    ] {
        let pcm = mono(&share(quality, mix, false, 0, 2000)?)?;
        assert!(level(&pcm, 1200, 440.) > 0.04);
        assert!(level(&pcm, 1200, 500.) < 0.002 && level(&pcm, 1200, 1000.) < 0.002);
    }
    let cut = |game, mic| {
        mono(&share(
            Quality::Compact,
            Some(TrackMix::new(game, mic)),
            false,
            400,
            1600,
        )?)
    };
    let game = cut(100, 0)?;
    let voice = cut(0, 100)?;
    let both = cut(40, 30)?;
    for pcm in [&game, &voice, &both] {
        assert!(level(pcm, 850, 440.) < 0.002);
        assert!(level(pcm, 200, 500.) < 0.002);
    }
    assert!(level(&game, 850, 500.) < 0.002 && level(&voice, 850, 1000.) < 0.002);
    let game_level = level(&game, 850, 1000.);
    let mic_level = level(&voice, 850, 500.);
    assert!(game_level > 0.04 && mic_level > 0.04);
    assert!((level(&both, 850, 1000.) / game_level - 0.40).abs() < 0.08);
    assert!((level(&both, 850, 500.) / mic_level - 0.30).abs() < 0.08);
    assert!((level(&both, 200, 1000.) / game_level - 0.40).abs() < 0.08);
    let marker = voice.iter().position(|sample| sample.abs() > 0.02).unwrap() / 48;
    assert!(marker.abs_diff(600) < 35, "voice starts at {marker}ms");
    share(Quality::Fit20, Some(TrackMix::new(0, 0)), false, 0, 2000)?;
    share(
        Quality::Source,
        Some(TrackMix::new(50, 60)),
        true,
        400,
        1600,
    )?;
    assert!(fs::read(&path)? == original);
    Ok(())
}
