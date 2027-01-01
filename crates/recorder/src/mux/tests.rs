use super::*;
use crate::replay::Replay;
use std::{io::Cursor, process::Command};

fn raw() -> RecordingMix {
    RecordingMix {
        suppression: false,
        ..RecordingMix::default()
    }
}

fn save(clip: Clip, folder: &Path, game: &str, when: DateTime<Local>) -> Result<PathBuf> {
    save_with_mix(clip, folder, game, when, raw())
}

fn mux(clip: &Clip, stream: &mut (impl Write + Seek)) -> Result<u64> {
    mux_with_mix(clip, stream, Some(raw()))
}

#[test]
fn save_notice_uses_the_video_interval_after_removing_decoder_history() {
    let mut clip = timed_clip(60_000);
    clip.sounds.clear();
    for (lead_ms, expected) in [(0, 1_250), (301, 949)] {
        clip.trim_lead_ms = lead_ms;
        assert_eq!(mux(&clip, &mut Cursor::new(Vec::new())).unwrap(), expected);
    }
}

impl Pcm {
    fn planar(&mut self, offset: i64, end: i64, out: &mut [f32; 2 * BLOCK]) {
        let mut block = Block::default();
        self.read(offset, end, &mut block);
        *out = block.game;
        add_apps(out, &block.apps);
        add_voice(out, &block.mic);
    }
}

fn pcm_packet(pts: u64, count: usize, amplitude: i16) -> Sound {
    let mut pcm = Vec::with_capacity(count * PCM_FRAME);
    for _ in 0..count {
        pcm.extend_from_slice(&amplitude.to_le_bytes());
        pcm.extend_from_slice(&(-amplitude).to_le_bytes());
    }
    Sound { pts, pcm }
}

fn mic_packet(pts: u64, count: usize, amplitude: i16) -> Sound {
    Sound {
        pts,
        pcm: amplitude.to_le_bytes().repeat(count),
    }
}

fn tone(pts: u64, hz: f32, channels: usize) -> Sound {
    let mut pcm = Vec::with_capacity(480 * channels * 2);
    for i in 0..480 {
        let phase = std::f32::consts::TAU * i as f32 * hz / SAMPLE_RATE as f32;
        let sample = (phase.sin() * 13000.0) as i16;
        for _ in 0..channels {
            pcm.extend_from_slice(&sample.to_le_bytes());
        }
    }
    Sound { pts, pcm }
}

fn marker(pts: u64) -> Sound {
    tone(pts, 1000.0, 2)
}

#[test]
fn fractional_qpc_ticks_do_not_pull_in_the_previous_mic_sample() {
    let base = SECOND;
    let tick = SECOND / u64::from(SAMPLE_RATE);
    let mut clip = timed_clip(3);
    clip.sounds = vec![Arc::new(pcm_packet(base + tick, 1, 8192))];
    clip.mic = vec![Arc::new(Sound {
        pts: base - tick,
        pcm: [-8192_i16, 4096, 0]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect(),
    })];
    let mut block = [0.0; BLOCK * 2];
    Pcm::new(&clip, base, raw()).planar(0, 3, &mut block);
    assert_eq!(&block[..3], &[0.125, 0.25, 0.0]);
    assert_eq!(&block[BLOCK..BLOCK + 3], &[0.125, -0.25, 0.0]);
}

#[test]
fn microphone_follows_its_own_clock_without_doubling_overlaps() {
    let base = SECOND * 12_345;
    let ms = SECOND / 1000;
    let mut clip = timed_clip(1536);
    clip.sounds = vec![Arc::new(pcm_packet(base + 3 * ms, 480, 8192))];
    let mut leading = mic_packet(base - 5 * ms, 480, 4096);
    leading.pcm[..240 * MIC_FRAME].fill(0);
    clip.mic = vec![
        Arc::new(leading),
        // A millisecond of device jitter. Snap to the mic at 5 ms.
        Arc::new(mic_packet(base + 6 * ms, 720, 8192)),
        // A 3 ms overlap. Use only the part from 20 to 27 ms.
        Arc::new(mic_packet(base + 17 * ms, 480, 16384)),
        Arc::new(mic_packet(base + 30 * ms, 480, 4096)),
    ];
    let mut pcm = Pcm::new(&clip, base, raw());
    let mut block = [0.0; BLOCK * 2];
    for offset in [0, BLOCK] {
        pcm.planar(offset as i64, 1536, &mut block);
        for i in 0..BLOCK {
            let t = offset + i;
            let voice = match t {
                0..240 | 1440..1536 => 0.125,
                240..960 => 0.25,
                960..1296 => 0.5,
                _ => 0.0,
            };
            let game = if (144..624).contains(&t) { 0.25 } else { 0.0 };
            assert_eq!(block[i], voice + game, "left sample {t}");
            assert_eq!(block[BLOCK + i], voice - game, "right sample {t}");
        }
    }
}

#[test]
fn mixing_preserves_solo_levels_and_limits_simultaneous_peaks() {
    for s in [-1.0, -0.99, -0.5, 0.0, 0.5, 0.99, 1.0] {
        assert_eq!(mix(s, 0.0), s);
        assert_eq!(mix(0.0, s), s);
        assert_eq!(mix(s, -s), 0.0);
        let peak = mix(s, s);
        assert_eq!(peak.signum(), s.signum());
        assert!((s.abs()..=1.0).contains(&peak.abs()));
    }
    assert!((0.875..1.0).contains(&mix(0.5, 0.5)));
}

#[test]
fn sync_handles_leading_audio_jitter_and_silence() {
    let base = SECOND * 15_000;
    let sounds = vec![
        Arc::new(pcm_packet(base - SECOND / 100, 600, 8192)),
        Arc::new(pcm_packet(base + SECOND / 400 + 1000, 120, 16384)),
        Arc::new(pcm_packet(base + SECOND / 50, 512, 8192)),
    ];
    let clip = Clip {
        width: 1920,
        height: 1080,
        trim_lead_ms: 0,
        mic: vec![],
        apps: vec![],
        pictures: vec![],
        sounds,
    };
    let mut stream = Pcm::new(&clip, base, raw());
    let mut block = [0.0; BLOCK * 2];
    stream.planar(0, i64::MAX, &mut block);
    assert!(block[..120].iter().all(|&s| s == 0.25));
    assert!(block[120..240].iter().all(|&s| s == 0.5));
    assert!(block[240..960].iter().all(|&s| s == 0.0));
    assert_eq!(block[BLOCK + 960], -0.25);
    stream.planar(BLOCK as i64, i64::MAX, &mut block);
    assert_eq!(block[447], 0.25);
    assert_eq!(block[448], 0.0);
}

#[test]
fn a_packet_spanning_three_blocks_preserves_the_next_jitter_correction() {
    let base = 10_000 * SECOND;
    let clip = Clip {
        width: 1280,
        height: 720,
        trim_lead_ms: 0,
        mic: vec![],
        apps: vec![],
        pictures: vec![],
        sounds: vec![
            Arc::new(pcm_packet(base, 2 * BLOCK + 16, 8192)),
            // Starts 96 samples late. Snap to the previous packet's end.
            Arc::new(pcm_packet(base + 45 * SECOND / 1000, 48, 16384)),
            // A real gap of 192 samples follows.
            Arc::new(pcm_packet(base + 48 * SECOND / 1000, 48, 4096)),
        ],
    };
    let mut pcm = Pcm::new(&clip, base, raw());
    let mut block = [0.0; 2 * BLOCK];
    for offset in [0, BLOCK] {
        pcm.planar(offset as i64, i64::MAX, &mut block);
        assert!(block[..BLOCK].iter().all(|&s| s == 0.25));
    }
    pcm.planar((2 * BLOCK) as i64, i64::MAX, &mut block);
    assert!(block[..16].iter().all(|&s| s == 0.25));
    assert!(block[16..64].iter().all(|&s| s == 0.5));
    assert!(block[64..256].iter().all(|&s| s == 0.0));
    assert!(block[256..304].iter().all(|&s| s == 0.125));
    assert!(block[304..BLOCK].iter().all(|&s| s == 0.0));
    assert!(block[BLOCK + 256..BLOCK + 304].iter().all(|&s| s == -0.125));
}

// Minimal H.264 sample headers suffice for checking MP4 timestamps. The
// independent FFmpeg round-trip below covers actual picture decoding.
fn timed_clip(end: u64) -> Clip {
    let ticks = |sample| sample * SECOND / u64::from(SAMPLE_RATE);
    let pictures = (0..end)
        .step_by(800) // 60 fps
        .map(|time| {
            let key = time % u64::from(SAMPLE_RATE) == 0;
            Arc::new(Picture {
                pts: ticks(time),
                duration: ticks((time + 800).min(end)) - ticks(time),
                key,
                data: if key {
                    vec![0, 0, 1, 7, 77, 1, 31, 0, 0, 1, 8, 2, 0, 0, 1, 0x65, 4]
                } else {
                    vec![0, 0, 1, 0x41, 4]
                },
            })
        })
        .collect();
    let sounds = (0..end)
        .step_by(480)
        .map(|time| Arc::new(pcm_packet(ticks(time), 480, 8192)))
        .collect();
    Clip {
        width: 1280,
        height: 720,
        trim_lead_ms: 0,
        mic: vec![],
        apps: vec![],
        pictures,
        sounds,
    }
}

#[test]
fn independently_scaled_pcm_is_also_the_source_of_each_solo_track() {
    let mut clip = timed_clip(48000);
    clip.mic = vec![Arc::new(mic_packet(0, 48000, 16384))];
    let mut block = Block::default();
    for (game_level, mic_level) in [(50, 25), (0, 100), (100, 0), (150, 150), (0, 0)] {
        let opt = RecordingMix {
            game_level,
            mic_level,
            ..raw()
        };
        let mut pcm = Pcm::new(&clip, 0, opt);
        pcm.read(0, 48000, &mut block);
        let Block {
            game: stereo,
            mic: mono,
            ..
        } = &mut block;
        let game = f32::from(game_level) * 0.25 / 100.;
        let voice = f32::from(mic_level) * 0.5 / 100.;
        assert!(stereo[..BLOCK].iter().all(|&s| s == game));
        assert!(stereo[BLOCK..].iter().all(|&s| s == -game));
        assert!(mono.iter().all(|&s| s == voice));
        add_voice(stereo, mono);
        assert_eq!(stereo[0], mix(game, voice));
        assert_eq!(stereo[BLOCK], mix(-game, voice));
    }
}

fn app(exe: &str, level: u8, amplitude: i16) -> AppTrack {
    AppTrack {
        exe: exe.into(),
        level,
        sounds: vec![Arc::new(pcm_packet(0, 48000, amplitude))],
    }
}

#[test]
fn each_app_uses_its_own_volume_and_joins_the_mix_once() {
    let mut clip = timed_clip(48000);
    clip.mic = vec![Arc::new(mic_packet(0, 48000, 4096))];
    clip.apps = vec![
        app("Discord.exe", 50, 8192),
        app("Music.exe", 25, 16384),
        app("Muted.exe", 0, 16384),
    ];
    let mut pcm = Pcm::new(&clip, 0, raw());
    assert_eq!(pcm.apps.len(), 2);
    let mut block = Block::default();
    pcm.read(0, 48000, &mut block);
    assert!(block.apps[..BLOCK].iter().all(|&s| s == 0.25));
    assert!(block.apps[BLOCK..].iter().all(|&s| s == -0.25));
    assert!(block.game[..BLOCK].iter().all(|&s| s == 0.25));
    let mut mixed = [0.; BLOCK * 2];
    Pcm::new(&clip, 0, raw()).planar(0, 48000, &mut mixed);
    assert_eq!((mixed[0], mixed[BLOCK]), (0.625, -0.375));
}

#[test]
fn separate_tracks_put_apps_beside_the_game_and_mic() {
    let temp = tempfile::tempdir().unwrap();
    let split = RecordingMix {
        separate_tracks: true,
        ..raw()
    };
    let tracks = |clip: Clip, mix| {
        let path = save_with_mix(clip, temp.path(), "test", Local::now(), mix).unwrap();
        let file = fs::File::open(&path).unwrap();
        let len = file.metadata().unwrap().len();
        let mp4 = mp4::Mp4Reader::read_header(file, len).unwrap();
        (2..=mp4.tracks().len() as u32)
            .map(|id| mp4.tracks()[&id].trak.mdia.hdlr.name.clone())
            .collect::<Vec<_>>()
    };
    let plain = timed_clip(48000);
    let mut clip = plain.clone();
    clip.apps = vec![app("Discord.exe", 100, 8192)];
    assert_eq!(tracks(clip.clone(), raw()).len(), 1);
    // The game and one app are enough to split, even without a mic.
    let labels = ["Reclip Mix", "Game", "Microphone", "Apps"];
    assert_eq!(tracks(clip.clone(), split), labels);
    clip.mic = vec![Arc::new(mic_packet(0, 48000, 4096))];
    assert_eq!(tracks(clip.clone(), split), labels);
    // An app at 0% is left out, which returns to the usual three tracks.
    clip.apps[0].level = 0;
    assert_eq!(tracks(clip.clone(), split), labels[..3]);
    // A single source needs no stems. An app alone still has sound.
    assert_eq!(tracks(plain.clone(), split).len(), 1);
    let mut alone = plain.clone();
    alone.sounds.clear();
    alone.apps = vec![app("Discord.exe", 100, 8192)];
    assert_eq!(tracks(alone, split).len(), 1);
    let mut silent = plain;
    silent.sounds.clear();
    assert!(tracks(silent, split).is_empty());
}

#[test]
fn mic_diagnostic_only_counts_audible_samples_in_the_selection() {
    let mut clip = timed_clip(48000);
    assert!(!voice_after_filter(&clip, raw()));
    clip.mic = vec![Arc::new(mic_packet(0, 24000, 128))];
    assert!(voice_after_filter(&clip, raw()));
    assert!(!voice_after_filter(
        &clip,
        RecordingMix {
            gate_db: Some(-30),
            ..raw()
        }
    ));
    assert!(!voice_after_filter(
        &clip,
        RecordingMix {
            mic_level: 0,
            ..raw()
        }
    ));
    clip.trim_lead_ms = 500;
    assert!(!voice_after_filter(&clip, raw()));
    clip.mic.push(Arc::new(tone(SECOND / 2, 500., 1)));
    assert!(voice_after_filter(
        &clip,
        RecordingMix {
            gate_db: Some(-45),
            ..RecordingMix::default()
        }
    ));
}

#[test]
fn final_aac_padding_cannot_contain_samples_outside_the_replay() {
    for end in [1, 799, 1023, 1024, 1025, 2047, 16000] {
        let encode = |tail: i16| {
            let mut clip = timed_clip(end);
            let mut sound = pcm_packet(0, end as usize, 8192);
            sound.pcm.extend(pcm_packet(0, BLOCK, tail).pcm);
            clip.sounds = vec![Arc::new(sound)];
            let mut voice = mic_packet(0, end as usize, 4096);
            voice.pcm.extend(mic_packet(0, BLOCK, tail).pcm);
            clip.mic = vec![Arc::new(voice)];
            let mut stream = Cursor::new(Vec::new());
            mux(&clip, &mut stream).unwrap();
            stream.into_inner()
        };
        // Even the encoded bytes, including AAC padding, must be identical.
        assert!(
            encode(0) == encode(-24_000),
            "audio leaked after sample {end}"
        );
    }
}

#[test]
fn aac_priming_and_partial_last_units_match_the_video_timeline() {
    for end in [1, 1023, 1024, 1025, 2047, 2048, 2049, 9001] {
        let clip = timed_clip(end);
        let mut stream = Cursor::new(Vec::new());
        mux(&clip, &mut stream).unwrap();
        let size = stream.position();
        stream.set_position(0);
        let mut mp4 = mp4::Mp4Reader::read_header(stream, size).unwrap();
        let units = mp4.sample_count(2).unwrap();
        assert_eq!(u64::from(units), end.div_ceil(BLOCK as u64));
        for id in 1..=units {
            let unit = mp4.read_sample(2, id).unwrap().unwrap();
            let start = u64::from(id - 1) * BLOCK as u64;
            assert_eq!(unit.start_time, start);
            assert_eq!(u64::from(unit.duration), (end - start).min(BLOCK as u64));
            assert!(!unit.bytes.is_empty());
        }
        let count = mp4.sample_count(1).unwrap();
        let last = mp4.read_sample(1, count).unwrap().unwrap();
        assert_eq!(last.start_time + u64::from(last.duration), end);
    }
}

// cargo test --release -p reclip-recorder benchmark_audio -- --ignored --nocapture
#[test]
#[ignore = "manual release benchmark with synthetic PCM and minimal video"]
fn benchmark_audio_mux() {
    for seconds in [30, 120] {
        let clip = timed_clip(seconds * u64::from(SAMPLE_RATE));
        let mut stream = BufWriter::new(tempfile::tempfile().unwrap());
        let start = std::time::Instant::now();
        mux(&clip, &mut stream).unwrap();
        stream.flush().unwrap();
        eprintln!(
            "{seconds}s, {} stereo packets, {} video frames, {:.2?}",
            clip.sounds.len(),
            clip.pictures.len(),
            start.elapsed()
        );
    }
}

#[test]
fn corrupt_input_never_publishes_a_partial_file() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("original.mp4");
    fs::write(&source, b"previous").unwrap();
    let mut clip = Clip {
        width: 1920,
        height: 1080,
        trim_lead_ms: 0,
        mic: vec![],
        apps: vec![],
        pictures: vec![Arc::new(Picture {
            pts: 0,
            duration: 333_333,
            key: true,
            data: vec![0, 0, 1, 7],
        })],
        sounds: vec![],
    };
    // Both a direct remux and a staged trim must remove all scratch data.
    for lead in [0, 1] {
        clip.trim_lead_ms = lead;
        assert!(save(clip.clone(), temp.path(), "test", Local::now()).is_err());
        assert_eq!(fs::read(&source).unwrap(), b"previous");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }
}

#[test]
fn avc_strips_annex_b_and_keeps_multiple_idr_slices() {
    let picture = Picture {
        pts: 0,
        duration: 333_333,
        key: true,
        data: vec![
            0, 0, 0, 1, 9, 16, 0, 0, 1, 7, 1, 2, 3, 0, 0, 0, 1, 8, 9, 0, 0, 1, 0x65, 4, 5, 0, 0, 1,
            0x65, 6,
        ],
    };
    let sample = avc_sample(&picture, 0, 1600, vec![0xff; 128]).unwrap();
    assert_eq!(
        sample.bytes.as_ref(),
        &[0, 0, 0, 3, 0x65, 4, 5, 0, 0, 0, 2, 0x65, 6]
    );
    assert!(sample.is_sync);
    assert_eq!(sample.duration, 1600);
}

const TEST_VIDEO: &str = "testsrc2=size=320x180:rate=30:duration=2";

fn encoded_frames(source: &str, key_interval: u32) -> Vec<Vec<u8>> {
    let output = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            source,
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-x264-params",
            &format!("keyint={key_interval}:scenecut=0:bframes=0:aud=1:repeat-headers=1"),
            "-f",
            "h264",
            "-",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut frames: Vec<Vec<u8>> = Vec::new();
    for unit in nal_units(&output.stdout) {
        if unit[0] & 31 == 9 {
            frames.push(Vec::new());
        }
        let frame = frames.last_mut().unwrap();
        frame.extend_from_slice(&[0, 0, 0, 1]);
        frame.extend_from_slice(unit);
    }
    frames
}

// Check each tone separately on each side of a real decoded stereo mix.
// Measuring both phases makes this insensitive to the encoder's delay.
fn assert_tones(path: &Path, checks: &[(usize, bool, bool)]) {
    let samples = decode_audio(path, 2);
    let frames = samples.as_chunks::<2>().0;
    for &(ms, mic, game) in checks {
        let window = &frames[ms * 48..(ms + 100) * 48];
        for (hz, present) in [(500, mic), (1000, game)] {
            let expected = if present { 5000.0..20000.0 } else { 0.0..200.0 };
            for channel in 0..2 {
                let mut a = 0.0;
                let mut b = 0.0;
                for (i, frame) in window.iter().enumerate() {
                    let v = f32::from(frame[channel]);
                    let phase = std::f32::consts::TAU * (i * hz) as f32 / SAMPLE_RATE as f32;
                    let (sin, cos) = phase.sin_cos();
                    a += v * sin;
                    b += v * cos;
                }
                let level = a.hypot(b) * 2.0 / window.len() as f32;
                assert!(
                    expected.contains(&level),
                    "{path:?}, {ms} ms, channel {channel}, {hz} Hz, level {level}"
                );
            }
        }
    }
}

#[test]
#[ignore = "requires ffmpeg with libx264 on PATH"]
fn sound_continues_across_a_still_picture_until_muted() {
    use crate::recording::{Message, Plan, Recorder};

    let temp = tempfile::tempdir().unwrap();
    let plan = Plan {
        folder: temp.path().to_owned(),
        game: "Still".into(),
        when: Local::now(),
        mix: raw(),
        apps: Vec::new(),
    };
    let (send, receive) = std::sync::mpsc::channel();
    let recorder = Recorder::start(plan, move |outcome| send.send(outcome).unwrap()).unwrap();
    let tap = recorder.tap();
    tap.send(Message::Start(320, 180));
    let mut frames = encoded_frames(TEST_VIDEO, 60).into_iter();
    // One second of motion, 35 seconds on the last P-frame, then the
    // remaining second of the same GOP. The game tone never stops.
    for tick in 0..37 * 300 {
        let pts = SECOND + tick * SECOND / 300;
        if tick == 36 * 300 {
            tap.send(Message::ClearMic);
        }
        if tick % 10 == 0 && !(300..36 * 300).contains(&tick) {
            tap.send(Message::Picture(Arc::new(Picture {
                pts,
                duration: SECOND / 30,
                key: tick == 0,
                data: frames.next().unwrap(),
            })));
        }
        if tick % 3 == 0 {
            tap.send(Message::Game(marker(pts)));
            if (3 * 300..36 * 300).contains(&tick) {
                tap.send(Message::Mic(tone(pts, 500., 1)));
            }
        }
    }
    tap.send(Message::Stop(38 * SECOND));
    recorder.join();
    let outcome = receive.recv().unwrap();
    assert_eq!(outcome.error, None);
    assert_eq!(outcome.parts.len(), 1);
    assert_eq!(outcome.parts[0].duration_ms, 37_000);
    let path = &outcome.parts[0].path;
    assert_tones(
        path,
        &[
            (1_400, false, true),
            (12_500, true, true),
            (27_000, true, true),
            (34_000, false, true),
            (36_500, false, true),
        ],
    );
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-xerror", "-i"])
        .arg(path)
        .args(["-an", "-f", "null", "-"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "requires ffmpeg with libx264 and ffprobe on PATH"]
fn mic_only_and_mixed_replays_share_one_stereo_track_through_trim() {
    use reclip_media::{ExportOptions, Quality, export, probe};

    let temp = tempfile::tempdir().unwrap();
    let mut replay = Replay::new(30);
    replay.start(320, 180);
    let base = 123_456 * SECOND;
    for (n, data) in encoded_frames(TEST_VIDEO, 30).into_iter().enumerate() {
        let key = nal_units(&data).any(|nal| nal[0] & 31 == 5);
        replay.push_picture(Picture {
            pts: base + n as u64 * SECOND / 30,
            duration: SECOND / 30,
            key,
            data,
        });
    }
    // 500 Hz mic from 250 to 1450 ms, 1 kHz playback from 600 to 1850 ms.
    for n in 25..145 {
        replay.push_mic(tone(base + n * SECOND / 100, 500.0, 1));
    }
    let solo = replay.snapshot().unwrap();
    for n in 60..185 {
        replay.push_sound(marker(base + n * SECOND / 100));
    }
    let mixed = replay.snapshot().unwrap();
    for (clip, game) in [(solo, false), (mixed, true)] {
        let path = save(clip, temp.path(), "test", Local::now()).unwrap();
        let file = fs::File::open(&path).unwrap();
        let len = file.metadata().unwrap().len();
        let mp4 = mp4::Mp4Reader::read_header(file, len).unwrap();
        assert_eq!(mp4.tracks().len(), 2);
        assert_eq!(
            mp4.tracks()[&2].channel_config().unwrap(),
            mp4::ChannelConfig::Stereo
        );
        assert_tones(
            &path,
            &[
                (50, false, false),
                (350, true, false),
                (900, true, game),
                (1600, false, game),
            ],
        );
        if game {
            let mut options = ExportOptions::from(Quality::Compact);
            let trim = export(&path, temp.path(), 300, 1800, options, |_| {}).unwrap();
            assert_eq!(probe(&trim).unwrap().audio_tracks, 1);
            assert_tones(
                &trim,
                &[(100, true, false), (600, true, true), (1300, false, true)],
            );
            options.remove_audio = true;
            let silent = export(&path, temp.path(), 300, 1800, options, |_| {}).unwrap();
            assert!(!probe(&silent).unwrap().has_audio());
        }
    }
}

#[test]
#[ignore = "requires ffmpeg with libx264 on PATH"]
fn overlapping_mp4_saves_keep_thirty_seconds_after_multiple_rollovers() {
    let frames = encoded_frames(TEST_VIDEO, 30);
    assert_eq!(frames.len(), 60);
    let mut replay = Replay::new(30);
    replay.start(320, 180);
    let base = 123_456 * SECOND;
    let mut pending = Vec::new();
    let mut n = 0;
    for save_at in [30, 34, 60, 64, 90, 94] {
        while n < save_at * 30 {
            let data = frames[n as usize % frames.len()].clone();
            let key = nal_units(&data).any(|nal| nal[0] & 31 == 5);
            replay.push_picture(Picture {
                pts: base + n * SECOND / 30,
                duration: (n + 1) * SECOND / 30 - n * SECOND / 30,
                key,
                data,
            });
            n += 1;
        }
        let clip = replay.snapshot().unwrap();
        assert_eq!(clip.pictures[0].pts, base + (save_at - 30) * SECOND);
        pending.push(clip);
    }

    // Finish these writes after the live replay has evicted the earlier GOPs.
    let temp = tempfile::tempdir().unwrap();
    for clip in pending {
        let path = save(clip, temp.path(), "rolling", Local::now()).unwrap();
        let file = fs::File::open(&path).unwrap();
        let len = file.metadata().unwrap().len();
        let mut mp4 = mp4::Mp4Reader::read_header(file, len).unwrap();
        assert_eq!(mp4.sample_count(1).unwrap(), 900);
        for index in 0..900 {
            let sample = mp4.read_sample(1, index + 1).unwrap().unwrap();
            assert_eq!(sample.start_time, u64::from(index) * 1600);
            assert_eq!(sample.duration, 1600);
            assert_eq!(sample.is_sync, index % 30 == 0);
        }
        let decode = Command::new("ffmpeg")
            .args(["-v", "error", "-xerror", "-i"])
            .arg(path)
            .args(["-f", "null", "-"])
            .output()
            .unwrap();
        assert!(
            decode.status.success(),
            "{}",
            String::from_utf8_lossy(&decode.stderr)
        );
    }
}

#[test]
#[ignore = "requires ffmpeg with libx264 and ffprobe on PATH"]
fn sparse_replay_strips_the_long_gop_lead_and_keeps_audio_in_sync() {
    // Red history must be trimmed. The brief green final picture must survive.
    let frames = encoded_frames(
        "color=blue:s=320x180:r=2:d=34.5,drawbox=color=red:t=fill:enable='lt(t,4)',drawbox=color=lime:t=fill:enable='gte(t,34)'",
        60,
    );
    assert_eq!(frames.len(), 69);
    let mut replay = Replay::new(30);
    replay.start(320, 180);
    let base = 123_456 * SECOND;
    for (n, data) in frames.into_iter().enumerate() {
        let key = nal_units(&data).any(|nal| nal[0] & 31 == 5);
        assert_eq!(key, n == 0 || n == 60);
        replay.push_picture(Picture {
            pts: base + n as u64 * SECOND / 2,
            duration: SECOND / 60,
            key,
            data,
        });
    }
    // The first marker is outside the selection. The others should be
    // audible near one second and twenty-nine seconds in the finished MP4.
    for second in [3, 5, 33] {
        for n in 0..50 {
            replay.push_sound(marker(base + second * SECOND + n * SECOND / 100));
        }
    }
    let clip = replay.snapshot().unwrap();
    assert!((4016..=4017).contains(&clip.trim_lead_ms));
    let temp = tempfile::tempdir().unwrap();
    let mut editable = clip.clone();
    let path = save(clip, temp.path(), "sparse", Local::now()).unwrap();
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    let info = reclip_media::probe(&path).unwrap();
    assert!(info.has_audio());
    assert!(info.duration_ms.abs_diff(30_000) <= 80, "{info:?}");
    let peak = audio_peaks(&path);
    assert!((0..900).step_by(100).all(|ms| peak(ms) < 100));
    assert!(peak(1_100) > 8_000 && peak(29_100) > 8_000);

    // Even a decoder ignoring MP4 edit lists must find no excluded frames.
    let decoded = Command::new("ffmpeg")
        .args(["-v", "error", "-xerror", "-ignore_editlist", "1", "-i"])
        .arg(&path)
        .args([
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
            "-",
        ])
        .output()
        .unwrap();
    assert!(decoded.status.success());
    let count = decoded.stdout.len() / 12;
    eprintln!(
        "Sparse replay saved {} ms, {count} decoded frames",
        info.duration_ms
    );
    // The capture cadence is 60 fps even though this source only changes
    // twice a second. The last green frame occupies just one 60 Hz interval.
    assert!(count >= 59);
    assert!(
        decoded
            .stdout
            .as_chunks::<3>()
            .0
            .iter()
            .all(|rgb| rgb[0] < 20 && (rgb[2] > 200 || rgb[1] > 200))
    );
    assert!(decoded.stdout[2] > 200);
    assert!(
        decoded.stdout[decoded.stdout.len() - 2] > 200,
        "lost final green frame"
    );

    // Repeat with editable tracks. A mic marker entirely before the trim
    // must never be attached, including to the isolated microphone stream.
    for second in [3, 6, 33] {
        for n in 0..50 {
            editable.mic.push(Arc::new(tone(
                base + second * SECOND + n * SECOND / 100,
                500.,
                1,
            )));
        }
    }
    let path = save_with_mix(
        editable,
        temp.path(),
        "editable",
        Local::now(),
        RecordingMix {
            separate_tracks: true,
            ..raw()
        },
    )
    .unwrap();
    use reclip_media::{ExportOptions, Quality, TrackMix, export, probe};
    let info = probe(&path).unwrap();
    assert!(info.split_audio);
    assert_eq!(info.audio_tracks, 3);
    assert!(info.duration_ms.abs_diff(30_000) <= 80);
    assert_tones(
        &path,
        &[
            (100, false, false),
            (1100, false, true),
            (2100, true, false),
            (29100, true, true),
        ],
    );
    for (game, mic) in [(100, 0), (0, 100), (0, 0)] {
        let options = ExportOptions {
            mix: Some(TrackMix::new(game, mic)),
            ..Quality::Source.into()
        };
        let out = export(&path, temp.path(), 50, 3000, options, |_| {}).unwrap();
        let result = probe(&out).unwrap();
        assert!(!result.split_audio);
        if game == 0 && mic == 0 {
            assert!(!result.has_audio());
        } else {
            assert_eq!(result.audio_tracks, 1);
            assert_tones(
                &out,
                &[
                    (50, false, false),
                    (1100, false, game == 100),
                    (2100, mic == 100, false),
                ],
            );
        }
    }
}

// Run with cargo test --release -p reclip-recorder -- --ignored --nocapture
// ffmpeg/ffprobe generate and independently verify synthetic test material only.
#[test]
#[ignore = "requires ffmpeg with libx264 and ffprobe on PATH"]
fn mp4_roundtrip() {
    let frames = encoded_frames(TEST_VIDEO, 30);
    assert_eq!(frames.len(), 60);
    let mut replay = Replay::new(20);
    replay.start(320, 180);
    let base = 123_456 * SECOND;
    for n in 0..(22 * 30) {
        let data = frames[n % 60].clone();
        let key = nal_units(&data).any(|n| n[0] & 31 == 5);
        replay.push_picture(Picture {
            pts: base + n as u64 * SECOND / 30,
            duration: SECOND / 30 + 1,
            key,
            data,
        });
    }
    for n in 0..2200 {
        if n >= 225 && !(1200..1250).contains(&n) {
            replay.push_sound(marker(base + n * SECOND / 100));
        }
    }

    let mut clip = replay.snapshot().unwrap();
    assert_eq!(clip.pictures.len(), 600);
    let temp = tempfile::tempdir().unwrap();
    let when = Local::now();
    let start = std::time::Instant::now();
    let first = save(clip.clone(), temp.path(), "test : ?ゲーム", when).unwrap();
    eprintln!("20s replay + AAC written in {:.2?}", start.elapsed());
    clip.sounds.clear();
    let second = save(clip, temp.path(), "test : ?ゲーム", when).unwrap();
    assert_ne!(first, second);
    for (path, count) in [(&first, 2), (&second, 1)] {
        let probe = Command::new("ffprobe")
            .args(["-v", "error", "-show_streams", "-of", "json"])
            .arg(path)
            .output()
            .unwrap();
        assert!(probe.status.success());
        let info: serde_json::Value = serde_json::from_slice(&probe.stdout).unwrap();
        let streams = info["streams"].as_array().unwrap();
        assert_eq!(streams.len(), count);
        assert_eq!(streams[0]["codec_name"], "h264");
        assert_eq!(streams[0]["nb_frames"], "600");
        let file = fs::File::open(path).unwrap();
        let len = file.metadata().unwrap().len();
        let header = mp4::Mp4Reader::read_header(file, len).unwrap();
        let summary = crate::check_stats::video_summary(&header.tracks()[&1]).unwrap();
        let profile = streams[0]["profile"].as_str().unwrap();
        let rate = streams[0]["bit_rate"]
            .as_str()
            .unwrap()
            .parse::<f64>()
            .unwrap()
            / 1e6;
        assert_eq!(
            summary,
            format!("H.264 {profile} · CAVLC · {rate:.2} Mbps video")
        );
        if count == 2 {
            assert_eq!(streams[1]["codec_name"], "aac");
            assert_eq!(streams[1]["sample_rate"], "48000");
        }
        for stream in streams {
            let duration = stream["duration"].as_str().unwrap().parse::<f64>().unwrap();
            assert!((duration - 20.0).abs() < 0.002);
        }
        let decode = Command::new("ffmpeg")
            .args(["-v", "error", "-xerror", "-i"])
            .arg(path)
            .args(["-f", "null", "-"])
            .output()
            .unwrap();
        assert!(
            decode.status.success(),
            "{}",
            String::from_utf8_lossy(&decode.stderr)
        );
    }
    // Exercise the exact APIs used by the editor on this recorder's output.
    let (info, preview) = reclip_media::card(&first, 160).unwrap();
    assert_eq!(
        (preview.width, preview.height, preview.bgra.len()),
        (160, 90, 160 * 90 * 4)
    );
    assert!(info.has_audio());
    assert_eq!(info.duration_ms, 20_000);
    let trimmed = reclip_media::export(
        &first,
        temp.path(),
        9_125,
        11_875,
        reclip_media::Quality::Compact,
        |_| {},
    )
    .unwrap();
    let trim_info = reclip_media::probe(&trimmed).unwrap();
    assert!(trim_info.has_audio() && trim_info.duration_ms.abs_diff(2750) < 55);
    assert_eq!(reclip_core::library::scan(temp.path()).unwrap().len(), 3);
    let peak = audio_peaks(&first);
    assert!(peak(40) < 100 && peak(300) > 8000);
    assert!(peak(10_100) < 100 && peak(10_600) > 8000 && peak(19_750) > 8000);
}

fn decode_audio(path: &Path, channels: u32) -> Vec<i16> {
    let raw = Command::new("ffmpeg")
        .args(["-v", "error", "-xerror", "-i"])
        .arg(path)
        .args([
            "-vn",
            "-ar",
            "48000",
            "-ac",
            &channels.to_string(),
            "-f",
            "s16le",
            "-",
        ])
        .output()
        .unwrap();
    assert!(
        raw.status.success(),
        "{}",
        String::from_utf8_lossy(&raw.stderr)
    );
    raw.stdout
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| i16::from_le_bytes(b))
        .collect()
}

fn audio_peaks(path: &Path) -> impl Fn(usize) -> u16 {
    let samples = decode_audio(path, 1);
    move |ms: usize| {
        samples[ms * 48..(ms + 100) * 48]
            .iter()
            .map(|s| s.unsigned_abs())
            .max()
            .unwrap()
    }
}
