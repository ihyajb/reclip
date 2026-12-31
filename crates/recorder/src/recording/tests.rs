use super::*;
use mp4::{Mp4Reader, TrackType};
use std::io::{BufReader, Read};

const START: u64 = 5_000 * SECOND;
const FRAME: u64 = SECOND / 50;

fn plan(folder: &Path) -> Plan {
    Plan {
        folder: folder.to_owned(),
        game: "Test: game".into(),
        when: Local::now(),
        mix: RecordingMix {
            suppression: false,
            separate_tracks: true,
            ..Default::default()
        },
        apps: vec![AppSound::new("Chat.exe")],
    }
}

fn take(folder: &Path) -> Take {
    let mut take = Take::new(plan(folder), Arc::default());
    take.handle(Message::Start(1280, 720)).unwrap();
    take
}

/// Enough of a picture to tell it apart. FFmpeg and Windows check real ones.
fn picture(pts: u64, key: bool) -> Message {
    let number = ((pts / FRAME) % 100) as u8 + 1;
    let mut data = Vec::new();
    if key {
        data.extend([0, 0, 1, 7, 77, 1, 31, 0, 0, 1, 8, 2]);
    }
    data.extend([0, 0, 1, if key { 0x65 } else { 0x41 }, number]);
    Message::Picture(Arc::new(Picture {
        pts,
        duration: FRAME,
        key,
        data,
    }))
}

fn sound(pts: u64, frame: usize) -> Sound {
    Sound {
        pts,
        pcm: 4000_i16.to_le_bytes().repeat(480 * frame / 2),
    }
}

fn chat() -> AppId {
    AppId {
        exe: "chat.exe".into(),
        pid: 7,
    }
}

/// Which sources make a sound.
#[derive(Clone, Copy)]
struct Sources(bool, bool, bool);
const ALL: Sources = Sources(true, true, true);

/// Feed a stretch of footage, in seconds after the start, a keyframe a second.
fn feed(take: &mut Take, from: u64, to: u64, sources: Sources) {
    for time in (START + from * SECOND..START + to * SECOND).step_by((SECOND / 100) as usize) {
        if time.is_multiple_of(FRAME) {
            take.handle(picture(time, time.is_multiple_of(SECOND)))
                .unwrap();
        }
        if sources.0 {
            take.handle(Message::Game(sound(time, PCM_FRAME))).unwrap();
        }
        if sources.1 {
            take.handle(Message::Mic(sound(time, MIC_FRAME))).unwrap();
        }
        if sources.2 {
            let sound = sound(time, PCM_FRAME);
            take.handle(Message::App(chat(), sound)).unwrap();
        }
    }
}

/// The length of the video and of every audio track, in samples.
fn lengths(path: &Path) -> Vec<u64> {
    let file = fs::File::open(path).unwrap();
    let size = file.metadata().unwrap().len();
    let mut reader = Mp4Reader::read_header(BufReader::new(file), size).unwrap();
    let mut ids: Vec<_> = reader.tracks().keys().copied().collect();
    ids.sort_unstable();
    ids.iter()
        .map(|&id| {
            let count = reader.sample_count(id).unwrap();
            let mut end = 0;
            for index in 1..=count {
                let sample = reader.read_sample(id, index).unwrap().unwrap();
                assert_eq!(sample.start_time, end, "track {id}, sample {index}");
                assert!(!sample.bytes.is_empty());
                end += u64::from(sample.duration);
            }
            assert_eq!(reader.tracks()[&id].trak.mdia.mdhd.duration, end);
            end
        })
        .collect()
}

/// The length of the video by the index alone.
fn length(path: &Path) -> u64 {
    let file = fs::File::open(path).unwrap();
    let size = file.metadata().unwrap().len();
    let reader = Mp4Reader::read_header(BufReader::new(file), size).unwrap();
    reader.tracks()[&1].trak.mdia.mdhd.duration
}

/// The top level of a file, as name and size.
fn layout(path: &Path) -> Vec<(String, u64)> {
    let bytes = fs::read(path).unwrap();
    let mut at = 0;
    let mut boxes = Vec::new();
    while at < bytes.len() {
        let mut size = u64::from(u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap()));
        if size == 1 {
            size = u64::from_be_bytes(bytes[at + 8..at + 16].try_into().unwrap());
        }
        let name = String::from_utf8(bytes[at + 4..at + 8].to_vec()).unwrap();
        boxes.push((name, size));
        at += size as usize;
    }
    assert_eq!(at, bytes.len());
    boxes
}

fn bookmarks(path: &Path) -> Vec<u64> {
    reclip_media::bookmarks(path).unwrap()
}

fn close(mut take: Take, now: Option<u64>) -> Vec<Part> {
    take.close(now.map(|seconds| START + seconds * SECOND))
        .unwrap();
    take.finished
}

fn files(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn a_finished_recording_is_an_ordinary_mp4_with_every_track() {
    let temp = tempfile::tempdir().unwrap();
    let mut take = take(temp.path());
    feed(&mut take, 0, 12, ALL);
    take.handle(Message::Bookmark(START + 3 * SECOND)).unwrap();
    take.handle(Message::Bookmark(START + 11 * SECOND)).unwrap();
    feed(&mut take, 12, 20, ALL);
    assert!(files(temp.path())[0].ends_with(" Test game.recording"));
    let parts = close(take, None);
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].duration_ms, 20_000);
    let path = &parts[0].path;
    assert_eq!(
        files(temp.path()),
        [path.file_name().unwrap().to_str().unwrap()]
    );
    assert_eq!(lengths(path), [960_000; 5]);
    let boxes: Vec<_> = layout(path).into_iter().map(|b| b.0).collect();
    assert_eq!(boxes, ["ftyp", "mdat", "moov", "free"]);
    assert_eq!(bookmarks(path), [3_000, 11_000]);

    let file = fs::File::open(path).unwrap();
    let size = file.metadata().unwrap().len();
    let mut reader = Mp4Reader::read_header(BufReader::new(file), size).unwrap();
    assert_eq!(reader.moov.mvhd.next_track_id, 6);
    let names = ["Reclip Mix", "Game", "Microphone", "Apps"];
    for (id, name) in (2..).zip(names) {
        let track = &reader.tracks()[&id];
        assert_eq!(track.track_type().unwrap(), TrackType::Audio);
        assert_eq!(track.trak.mdia.hdlr.name, name);
        assert_eq!(track.trak.tkhd.flags & 1, u32::from(id == 2));
    }
    // Every picture is in its place, and only the real keyframes are marked.
    for index in 0..1000_u64 {
        let sample = reader.read_sample(1, index as u32 + 1).unwrap().unwrap();
        assert_eq!(sample.is_sync, index % 50 == 0);
        let number = (((START / FRAME) + index) % 100) as u8 + 1;
        assert_eq!(sample.bytes.last(), Some(&number));
    }
}

#[test]
fn unused_sources_leave_no_tracks() {
    let temp = tempfile::tempdir().unwrap();
    for (sources, tracks) in [
        (Sources(false, false, false), 1),
        (Sources(true, false, false), 2),
        (Sources(true, true, false), 4),
        (Sources(true, false, true), 5),
    ] {
        let mut take = take(temp.path());
        feed(&mut take, 0, 9, sources);
        let parts = close(take, None);
        assert_eq!(lengths(&parts[0].path), vec![432_000; tracks]);
    }
}

#[test]
fn a_new_capture_continues_the_file_without_the_wait() {
    let temp = tempfile::tempdir().unwrap();
    let mut take = take(temp.path());
    feed(&mut take, 0, 10, ALL);
    take.handle(Message::Break).unwrap();
    assert!(take.progress.waiting.load(Ordering::Relaxed));
    // A bookmark while minimized belongs to the last picture.
    take.handle(Message::Bookmark(START + 50 * SECOND)).unwrap();
    take.handle(Message::Start(1280, 720)).unwrap();
    // Pictures that need an earlier keyframe can't be used.
    let odd = START + 99 * SECOND + FRAME;
    take.handle(picture(odd, false)).unwrap();
    feed(&mut take, 100, 110, ALL);
    take.handle(Message::Bookmark(START + 105 * SECOND))
        .unwrap();
    let parts = close(take, None);
    assert_eq!(parts.len(), 1);
    assert_eq!(lengths(&parts[0].path), [960_000; 5]);
    assert_eq!(bookmarks(&parts[0].path), [10_000, 15_000]);
}

#[test]
fn a_different_picture_size_starts_another_file() {
    let temp = tempfile::tempdir().unwrap();
    let mut take = take(temp.path());
    feed(&mut take, 0, 10, ALL);
    take.handle(Message::Bookmark(START + 9 * SECOND)).unwrap();
    take.handle(Message::Start(1920, 1080)).unwrap();
    feed(&mut take, 10, 18, ALL);
    take.handle(Message::Bookmark(START + 12 * SECOND)).unwrap();
    let parts = close(take, None);
    assert_eq!(parts.len(), 2);
    assert!(parts[1].path.to_str().unwrap().ends_with(" (1).mp4"));
    assert_eq!(lengths(&parts[0].path), [480_000; 5]);
    assert_eq!(lengths(&parts[1].path), [384_000; 5]);
    assert_eq!(bookmarks(&parts[0].path), [9_000]);
    assert_eq!(bookmarks(&parts[1].path), [2_000]);
}

/// Game sound from a static window with no new video frames.
fn still(take: &mut Take, from: u64, to: u64) {
    for time in (from * SECOND..to * SECOND).step_by((SECOND / 100) as usize) {
        let sound = sound(START + time, PCM_FRAME);
        take.handle(Message::Game(sound)).unwrap();
    }
}

#[test]
fn retrying_a_still_checkpoint_never_appends_the_last_picture_twice() {
    let temp = tempfile::tempdir().unwrap();
    let mut take = take(temp.path());
    take.handle(picture(START, true)).unwrap();
    still(&mut take, 0, 2);
    // Reproduce the writer state after appending its sample and failing
    // the flush. On error the recording thread calls close(None).
    let (_, picture) = take.pictures.front().unwrap();
    take.current
        .as_mut()
        .unwrap()
        .write_picture(picture, 0, SECOND, &mut take.scratch)
        .unwrap();
    let parts = close(take, None);
    assert_eq!(lengths(&parts[0].path), [2 * 48_000; 2]);
    let file = fs::File::open(&parts[0].path).unwrap();
    let len = file.metadata().unwrap().len();
    let reader = Mp4Reader::read_header(BufReader::new(file), len).unwrap();
    assert_eq!(reader.sample_count(1).unwrap(), 1);
}

#[test]
fn sound_and_bookmarks_continue_on_a_still_screen() {
    let temp = tempfile::tempdir().unwrap();
    let mut take = take(temp.path());
    take.plan.mix.separate_tracks = false;
    let game = Sources(true, false, false);
    feed(&mut take, 0, 2, game);
    still(&mut take, 2, 17);
    take.handle(Message::Bookmark(START + 17 * SECOND)).unwrap();
    still(&mut take, 17, 40);
    // Even if the last picture was a P-frame, only one copy goes to disk.
    assert_eq!(take.pictures.len(), 1);
    assert!(take.settled >= 40 * SECOND - LAG - STILL_STEP);
    assert!(take.progress.ms.load(Ordering::Relaxed) >= 38_000);
    let stage = &take.current.as_ref().unwrap().stage;
    let bytes = fs::read(stage).unwrap();
    let recovered = crashed(&bytes, temp.path()).unwrap().unwrap();
    let ends = lengths(&recovered);
    assert!(ends[0] >= 32 * 48_000 && ends[0].abs_diff(ends[1]) < 4096);
    assert_eq!(bookmarks(&recovered), [17_000]);
    // A torn final audio fragment must not leave a longer video behind.
    let short = crashed(&bytes[..bytes.len() - 1], temp.path())
        .unwrap()
        .unwrap();
    let shorter = lengths(&short);
    assert!(shorter[0] < ends[0] && shorter[0].abs_diff(shorter[1]) < 4096);

    feed(&mut take, 40, 42, game);
    still(&mut take, 42, 52);
    let parts = close(take, Some(52));
    let path = &parts[0].path;
    assert_eq!(lengths(path), [52 * 48_000; 2]);
    assert_eq!(bookmarks(path), [17_000]);
    let file = fs::File::open(path).unwrap();
    let size = file.metadata().unwrap().len();
    let mut reader = Mp4Reader::read_header(BufReader::new(file), size).unwrap();
    assert_eq!(reader.sample_count(1).unwrap(), 200);
    assert_eq!(
        reader.read_sample(1, 101).unwrap().unwrap().start_time,
        40 * 48_000
    );
}

#[test]
fn a_long_silent_wait_keeps_only_thirty_seconds() {
    let temp = tempfile::tempdir().unwrap();
    let mut take = take(temp.path());
    take.plan.mix.separate_tracks = false;
    feed(&mut take, 0, 1, Sources(false, false, false));
    take.handle(Message::Bookmark(START + 80 * SECOND)).unwrap();
    // The first sound after a silent wait must survive the cut.
    still(&mut take, 100, 101);
    feed(&mut take, 101, 102, Sources(false, false, false));
    let parts = close(take, None);
    assert_eq!(lengths(&parts[0].path), [33 * 48_000; 2]);
    assert_eq!(bookmarks(&parts[0].path), [31_000]);
}

#[test]
fn a_minimize_during_a_still_screen_stops_the_audio_clock() {
    let temp = tempfile::tempdir().unwrap();
    let mut take = take(temp.path());
    take.plan.mix.separate_tracks = false;
    take.handle(picture(START, true)).unwrap();
    still(&mut take, 0, 12);
    take.handle(Message::Break).unwrap();
    still(&mut take, 90, 91);
    take.handle(Message::Bookmark(START + 95 * SECOND)).unwrap();
    take.handle(Message::Start(1280, 720)).unwrap();
    feed(&mut take, 100, 101, Sources(true, false, false));
    let parts = close(take, Some(101));
    assert_eq!(lengths(&parts[0].path), [13 * 48_000; 2]);
    assert_eq!(bookmarks(&parts[0].path), [12_000]);
}

#[test]
fn resumed_audio_can_arrive_before_the_first_keyframe() {
    let temp = tempfile::tempdir().unwrap();
    let mut take = take(temp.path());
    feed(&mut take, 0, 1, Sources(false, false, false));
    take.handle(Message::Break).unwrap();
    let resume = START + 100 * SECOND;
    take.handle(Message::Start(1280, 720)).unwrap();
    // The mic precedes the new keyframe and must not leak into the old part.
    take.handle(Message::Mic(sound(resume - FRAME, MIC_FRAME)))
        .unwrap();
    take.handle(Message::Game(sound(resume, PCM_FRAME)))
        .unwrap();
    take.handle(Message::App(chat(), sound(resume, PCM_FRAME)))
        .unwrap();
    take.handle(Message::ClearApp("other.exe".into(), vec![7]))
        .unwrap();
    take.handle(picture(resume, true)).unwrap();
    let path = close(take, Some(101)).pop().unwrap().path;
    assert_eq!(lengths(&path), [2 * 48_000; 2]);
}

#[test]
fn starting_audio_is_bounded_and_still_respects_mute() {
    let temp = tempfile::tempdir().unwrap();
    let mut take = take(temp.path());
    still(&mut take, 0, 60);
    let waiting = take.starting.as_ref().unwrap();
    assert!(waiting.bytes <= 4 << 20 && waiting.packets.len() < 6000);
    let first = START + 60 * SECOND;
    take.handle(Message::Mic(sound(first, MIC_FRAME))).unwrap();
    take.handle(Message::ClearMic).unwrap();
    take.handle(Message::Game(sound(first, PCM_FRAME))).unwrap();
    take.handle(picture(first, true)).unwrap();
    let path = close(take, Some(61)).pop().unwrap().path;
    assert_eq!(lengths(&path), [48_000; 2]);
}

#[test]
fn late_frames_keep_their_references_and_stop_trims_pending_audio() {
    let temp = tempfile::tempdir().unwrap();
    let mut take = take(temp.path());
    take.plan.mix.separate_tracks = false;
    take.handle(picture(START, true)).unwrap();
    still(&mut take, 0, 10);
    // Two frames arrived after their intended times were already on disk.
    take.handle(picture(START + SECOND, false)).unwrap();
    take.handle(picture(START + SECOND + FRAME, false)).unwrap();
    assert_eq!(take.pictures.len(), 3);
    assert_eq!(take.progress.ms.load(Ordering::Relaxed), 10_000);
    let parts = close(take, Some(9));
    assert_eq!(lengths(&parts[0].path), [9 * 48_000; 2]);
}

#[test]
fn muting_also_covers_the_last_seconds() {
    let temp = tempfile::tempdir().unwrap();
    let mut take = take(temp.path());
    feed(&mut take, 0, 5, ALL);
    take.handle(Message::ClearMic).unwrap();
    take.handle(Message::ClearApp("CHAT.exe".into(), vec![]))
        .unwrap();
    feed(&mut take, 5, 15, Sources(true, false, false));
    let parts = close(take, None);
    // Neither one left anything, so there is only the game.
    assert_eq!(lengths(&parts[0].path).len(), 2);

    // An app inside the capture of another one.
    let mut take = self::take(temp.path());
    feed(&mut take, 0, 5, Sources(false, false, true));
    take.handle(Message::ClearApp("Other.exe".into(), vec![7]))
        .unwrap();
    feed(&mut take, 5, 15, Sources(false, false, false));
    assert_eq!(lengths(&close(take, None)[0].path).len(), 1);

    let mut take = self::take(temp.path());
    feed(&mut take, 0, 5, Sources(false, false, true));
    let recent = Duration::from_secs(5);
    take.handle(Message::TrimApp(chat(), recent)).unwrap();
    feed(&mut take, 5, 15, Sources(false, false, false));
    assert_eq!(lengths(&close(take, None)[0].path).len(), 1);
}

/// Copy a running recording as a crash would leave it.
fn crashed(source: &[u8], folder: &Path) -> Result<Option<PathBuf>> {
    let base = "2026-12-31 20-15-00 Test";
    let path = folder.join(format!("{base}.recording"));
    fs::write(&path, source).unwrap();
    let recovered = recover_one(&path, base)?;
    assert!(!path.exists());
    Ok(recovered)
}

#[test]
fn a_crash_costs_only_the_end() {
    let temp = tempfile::tempdir().unwrap();
    let mut take = take(temp.path());
    feed(&mut take, 0, 4, ALL);
    take.handle(Message::Bookmark(START + 3 * SECOND)).unwrap();
    feed(&mut take, 4, 30, ALL);
    let stage = take.current.as_ref().unwrap().stage.clone();
    let mut first_fragment = 0;
    for (kind, size) in layout(&stage) {
        first_fragment += size as usize;
        if kind == "mdat" {
            break;
        }
    }
    let mut bytes = Vec::new();
    fs::File::open(stage)
        .unwrap()
        .read_to_end(&mut bytes)
        .unwrap();

    let out = tempfile::tempdir().unwrap();
    let path = crashed(&bytes, out.path()).unwrap().unwrap();
    let whole = lengths(&path);
    assert!(whole.len() == 5 && whole.iter().all(|&n| n.abs_diff(whole[0]) < 4096));
    assert!(whole[0] >= 20 * 48_000);
    assert_eq!(bookmarks(&path), [3_000]);

    // Cut off anywhere, or with an end that never reached the drive.
    let clipped = |bytes: &[u8], cut: usize| match crashed(bytes, out.path()) {
        Err(_) if cut < first_fragment => {
            // A partial first fragment has no playable footage. It must
            // survive untouched if the drive did write something.
            let stage = out.path().join("2026-12-31 20-15-00 Test.recording");
            assert_eq!(fs::read(stage).unwrap(), bytes);
            None
        }
        recovered => recovered.unwrap().map(|path| length(&path)),
    };
    let mut shortest = u64::MAX;
    for cut in (0..bytes.len()).step_by(bytes.len() / 60) {
        let mut short = bytes[..cut].to_vec();
        let expected = clipped(&short, cut);
        assert_eq!(expected.is_some(), cut >= first_fragment);
        shortest = shortest.min(expected.unwrap_or(0));
        // A drive loses whole sectors, never a few bytes.
        if bytes.len() - cut < 512 {
            continue;
        }
        short.resize(bytes.len(), 0);
        assert_eq!(clipped(&short, cut), expected, "cut at {cut}");
    }
    assert_eq!(shortest, 0);

    // Stopped between writing the index and announcing it.
    let parts = close(take, None);
    let done = fs::read(&parts[0].path).unwrap();
    let mut half = done.clone();
    let media = layout(&parts[0].path)[0].1 as usize;
    half[media..media + 16].copy_from_slice(b"\0\0\0\x10free\0\0\0\0\0\0\0\0");
    let path = crashed(&half, out.path()).unwrap().unwrap();
    assert_eq!(lengths(&path), [30 * 48_000; 5]);
    assert!(fs::read(&path).unwrap() == done);
    // The final 16-byte write can stop after the tag, before the size.
    half[media..media + 8].copy_from_slice(&done[media..media + 8]);
    let path = crashed(&half, out.path()).unwrap().unwrap();
    assert!(fs::read(&path).unwrap() == done);
    // An otherwise valid, differently laid out file is not ours to trim.
    let mut other = half.clone();
    let handler = other.windows(4).position(|part| part == b"vide").unwrap();
    other[handler..handler + 4].copy_from_slice(b"soun");
    assert!(crashed(&other, out.path()).is_err());
    let stage = out.path().join("2026-12-31 20-15-00 Test.recording");
    assert!(fs::read(&stage).unwrap() == other);
    // If even the original movie is damaged, leave the file for recovery.
    half[media + 16..media + 24].fill(0);
    assert!(crashed(&half, out.path()).is_err());
    assert!(fs::read(stage).unwrap() == half);
    // Only the name was missing.
    let path = crashed(&done, out.path()).unwrap().unwrap();
    assert!(fs::read(&path).unwrap() == done);
}

#[test]
fn recovery_only_touches_unfinished_recordings() {
    let temp = tempfile::tempdir().unwrap();
    let keep = [
        "notes.recording",
        "2026-12-31 Meeting.recording",
        "2026-12-31 20-15-00 Not ours.recording",
        "2026-12-31 20-15-00 Clip.mp4",
    ];
    for name in keep {
        fs::write(temp.path().join(name), b"something else entirely").unwrap();
    }
    let empty = temp.path().join("2026-12-31 20-15-00 Empty.recording");
    fs::write(&empty, b"").unwrap();
    // One that is still being written.
    let mut take = take(temp.path());
    feed(&mut take, 0, 12, ALL);
    let running = take.current.as_ref().unwrap().stage.clone();
    if cfg!(windows) {
        assert!(recover_all(temp.path()).is_empty());
        assert!(running.exists());
    } else {
        let _ = recover_one(&empty, "empty");
    }
    assert!(!empty.exists());
    for name in keep {
        assert!(temp.path().join(name).exists(), "{name}");
    }
    assert_eq!(close(take, None).len(), 1);
}

#[test]
fn the_queue_charges_only_whole_packets_that_reach_the_writer() {
    let (tap, rx) = Tap::test();
    let packet = || Message::Game(sound(START, PCM_FRAME));
    let bytes = packet().size();
    let pending = &tap.progress.backlog;
    pending.store(BACKLOG - bytes, Ordering::Relaxed);
    tap.send(packet());
    assert_eq!(pending.load(Ordering::Relaxed), BACKLOG);
    assert!(!tap.progress.overflow.load(Ordering::Relaxed));
    assert_eq!(rx.try_recv().unwrap().size(), bytes);

    pending.store(BACKLOG - bytes + 1, Ordering::Relaxed);
    tap.send(packet());
    assert!(tap.progress.overflow.load(Ordering::Relaxed));
    assert_eq!(pending.load(Ordering::Relaxed), BACKLOG - bytes + 1);
    tap.send(Message::Stop(START));
    assert!(matches!(rx.try_recv(), Ok(Message::Stop(START))));
    drop(rx);
    pending.store(0, Ordering::Relaxed);
    tap.send(packet());
    assert_eq!(pending.load(Ordering::Relaxed), 0);
}

#[test]
fn a_long_handoff_keeps_early_audio_and_pending_saves() {
    let temp = tempfile::tempdir().unwrap();
    let (tap, rx) = Tap::test();
    let mut replay = crate::replay::Replay::new(30);
    replay.start(640, 360);
    let frame = |at: u64| {
        let Message::Picture(picture) = picture(START + at, at == 0) else {
            unreachable!()
        };
        Arc::into_inner(picture).unwrap()
    };
    replay.push_picture(frame(0));
    // Both sounds cross the first IDR and stop before the privacy delay.
    replay.push_mic(sound(START - SECOND / 200, MIC_FRAME));
    replay.push_app(&chat(), sound(START - SECOND / 200, PCM_FRAME));
    let pending = replay.snapshot().unwrap();
    for second in 1..10 {
        replay.push_picture(frame(second * SECOND));
    }
    let game = sound(START + 9 * SECOND, PCM_FRAME);
    let allocation = game.pcm.as_ptr();
    replay.push_sound(game);
    drop(replay.record(tap));
    let mut recording = Take::new(plan(temp.path()), Arc::default());
    let mut moved = false;
    for message in rx.try_iter() {
        if let Message::Game(sound) = &message {
            moved = sound.pcm.as_ptr() == allocation;
        }
        recording.handle(message).unwrap();
    }
    assert!(moved);
    assert_eq!(pending.mic[0].pcm.len(), 480 * MIC_FRAME);
    assert_eq!(pending.apps[0].sounds[0].pcm.len(), 480 * PCM_FRAME);
    let parts = close(recording, Some(10));
    assert_eq!(lengths(&parts[0].path), [10 * 48_000; 5]);
}

#[test]
fn a_running_replay_hands_over_its_latest_keyframe() {
    let (tap, rx) = Tap::test();
    let mut replay = crate::replay::Replay::new(30);
    replay.start(640, 360);
    let push = |replay: &mut crate::replay::Replay, from: u64, to: u64| {
        for time in (from * SECOND..to * SECOND).step_by(FRAME as usize) {
            if let Message::Picture(picture) = picture(time, time.is_multiple_of(SECOND)) {
                replay.push_picture(Arc::into_inner(picture).unwrap());
            }
            replay.push_sound(sound(time, PCM_FRAME));
        }
    };
    push(&mut replay, 100, 105);
    let old = replay.record(tap);
    assert!(old.buffered_ms() > 4_000 && replay.buffered_ms() == 0);
    push(&mut replay, 105, 106);
    assert_eq!(replay.buffered_ms(), 0);
    replay.stop_recording();
    let sent: Vec<_> = rx.try_iter().collect();
    assert!(matches!(sent[0], Message::Start(640, 360)));
    let times: Vec<_> = sent
        .iter()
        .filter_map(|m| match m {
            Message::Picture(p) => Some(p.pts),
            _ => None,
        })
        .collect();
    assert_eq!((times[0], times.len()), (104 * SECOND, 100));
    // The replay fills up again from the next keyframe.
    push(&mut replay, 106, 108);
    assert!(rx.try_recv().is_err());
    assert!(replay.buffered_ms() > 1_900);
}
