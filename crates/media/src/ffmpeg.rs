//! Non-Windows development backend. No commands are invoked from the packaged
//! Windows gallery. Local FFmpeg lets us exercise the UI and export pipeline in
//! development without a Windows GPU or game capture session.
use std::{
    io::{BufRead, BufReader},
    ops::Range,
    path::Path,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use super::{
    Frame, Info, TrackMix,
    export::{Codec, Encoding},
};

pub(super) type Source = std::path::PathBuf;

pub(super) fn available(codec: Codec) -> Result<()> {
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-codecs"])
        .output()
        .context("Can't query local FFmpeg codecs")?;
    ensure!(output.status.success(), "FFmpeg could not list codecs");
    check_listing(codec, &String::from_utf8_lossy(&output.stdout))
}

fn check_listing(codec: Codec, listing: &str) -> Result<()> {
    let encoder = match codec {
        Codec::Hevc => "libx265",
        Codec::Av1 => "libsvtav1",
    };
    let supported = listing.lines().any(|line| {
        let mut fields = line.split_ascii_whitespace();
        fields.next().is_some_and(|flags| flags.starts_with("DEV"))
            && fields
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case(codec.name()))
            && fields.any(|word| word.trim_end_matches(')') == encoder)
    });
    ensure!(
        supported,
        "FFmpeg needs {encoder} and a compatible {} decoder",
        codec.name()
    );
    Ok(())
}

#[test]
fn codec_listing_requires_decode_and_the_exact_software_encoder() {
    let listings = [
        (
            " DEV.L. hevc HEVC (encoders: libx265 hevc_nvenc)",
            Codec::Hevc,
        ),
        (
            " DEV.L. av1 AV1 (encoders: libaom-av1 libsvtav1)",
            Codec::Av1,
        ),
    ];
    for (line, codec) in listings {
        assert!(check_listing(codec, line).is_ok());
        assert!(check_listing(codec, &line.replace("DEV", ".EV")).is_err());
        assert!(check_listing(codec, &line.replace("DEV", "D.V")).is_err());
        assert!(check_listing(codec, &line.replace("lib", "other-lib")).is_err());
    }
}

pub(super) fn open(
    path: &Path,
    expected: Option<Codec>,
    split: Option<usize>,
) -> Result<(Info, Source)> {
    let path = std::path::absolute(path)?;
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            // Skip potentially large tags and codec side data. Only request
            // metadata needed by the gallery, player and export checks.
            "-show_entries",
            "format=duration,format_name:stream=codec_type,codec_name,duration,width,height,avg_frame_rate,channels,sample_rate",
            "-of",
            "json",
        ])
        .arg(&path)
        .output()
        .context("Install ffprobe for non-Windows development")?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let doc: Value = serde_json::from_slice(&output.stdout)?;
    let streams = doc["streams"].as_array().context("No streams")?;
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video")
        .context("No video stream")?;
    if let Some(codec) = expected {
        codec.verify(
            video["codec_name"]
                .as_str()
                .context("Missing video codec")?,
        )?;
        ensure!(
            doc["format"]["format_name"]
                .as_str()
                .is_some_and(|name| name.split(',').any(|format| format == "mp4")),
            "Expected an MP4 container"
        );
    }
    let duration = video["duration"]
        .as_str()
        .or_else(|| doc["format"]["duration"].as_str())
        .context("No duration")?
        .parse::<f64>()?;
    let fps = video["avg_frame_rate"]
        .as_str()
        .and_then(|s| s.split_once('/'))
        .and_then(|(n, d)| Some(n.parse::<f64>().ok()? / d.parse::<f64>().ok()?))
        .unwrap_or(30.0);
    let audio = streams.iter().filter(|s| s["codec_type"] == "audio");
    if let Some(tracks) = split {
        ensure!(
            audio
                .clone()
                .map(|stream| {
                    if stream["codec_name"] == "aac" && stream["sample_rate"] == "48000" {
                        stream["channels"].as_u64().unwrap_or_default() as u32
                    } else {
                        0
                    }
                })
                .eq(super::SPLIT_TRACKS[..tracks].iter().map(|t| t.0)),
            "Unexpected Reclip audio layout. Can't identify the microphone track."
        );
    }
    Ok((
        Info {
            duration_ms: (duration * 1000.0).round() as u64,
            width: video["width"].as_u64().unwrap_or(0) as u32,
            height: video["height"].as_u64().unwrap_or(0) as u32,
            fps,
            bytes: 0,
            audio_tracks: audio.count().try_into()?,
            split_audio: split.is_some(),
        },
        path,
    ))
}

fn ffmpeg() -> Command {
    ffmpeg_with_decoder_threads("2")
}

fn ffmpeg_with_decoder_threads(threads: &str) -> Command {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-threads",
        threads,
        "-filter_threads",
        "1",
    ]);
    cmd
}

fn seconds(ms: u64) -> String {
    format!("{:.6}", ms as f64 / 1000.0)
}

fn decode(path: &Path, ms: u64, size: (u32, u32), info: &Info) -> Command {
    // Accurate input seeking drops any frames preceding -ss. Compensate for
    // fractional source frame timestamps rounded to integer milliseconds.
    let target = ms.min(
        info.duration_ms
            .saturating_sub((1000.0 / info.fps).round() as u64),
    );
    let mut cmd = ffmpeg();
    cmd.args(["-ss", &seconds(target.saturating_sub(1))]);
    raw_video(cmd, path, size, "")
}

fn raw_video(mut cmd: Command, path: &Path, (w, h): (u32, u32), filters: &str) -> Command {
    cmd.arg("-i").arg(path).args([
        "-map",
        "0:v:0",
        "-an",
        "-vf",
        &format!("{filters}scale={w}:{h}:flags=bilinear"),
        "-f",
        "rawvideo",
        "-pix_fmt",
        "bgra",
        "-threads",
        "1",
    ]);
    cmd
}

pub(super) struct ThumbnailSource(Source);

impl ThumbnailSource {
    pub(super) fn new(source: Source) -> Result<Self> {
        Ok(Self(source))
    }

    pub(super) fn read(
        &self,
        ms: u64,
        size: (u32, u32),
        _info: &Info,
        _keyframe: bool,
    ) -> Result<Frame> {
        // An average frame period can cover an entire burst of action
        // after a long still. Keep the frames before the seek point and
        // take the one visible at time zero on the shifted millisecond
        // clock. Trim inside the filter so a long hold doesn't generate
        // thousands of duplicate frames before the output limit is checked.
        let mut cmd = ffmpeg();
        cmd.args(["-noaccurate_seek", "-ss", &seconds(ms)]);
        let filter = "fps=1000:start_time=0:round=near:eof_action=pass,trim=end_frame=1,";
        thumbnail(raw_video(cmd, &self.0, size, filter), ms, size)
    }
}

fn thumbnail(mut cmd: Command, ms: u64, (width, height): (u32, u32)) -> Result<Frame> {
    let output = cmd.args(["-frames:v", "1", "pipe:1"]).output()?;
    ensure!(
        output.status.success() && output.stdout.len() == (width * height * 4) as usize,
        "Can't decode frame at {ms} ms. {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(Frame {
        width,
        height,
        bgra: output.stdout,
    })
}

/// Select only the requested stems. Pan a mono mic to the center at its
/// recorded level. Remove any seek preroll independently on every input.
fn remix(cmd: &mut Command, mix: TrackMix) {
    let stems: Vec<_> = mix
        .stems()
        .map(|(index, level)| {
            let pan = match super::SPLIT_TRACKS[index as usize].0 {
                1 => "pan=stereo|c0=c0|c1=c0,",
                _ => "",
            };
            (
                index,
                format!("[0:a:{index}]atrim=start=0,{pan}volume={level}/100"),
            )
        })
        .collect();
    let filter = if let [(_, only)] = &stems[..] {
        format!("{only}[out]")
    } else {
        let chains: String = stems.iter().map(|(n, f)| format!("{f}[s{n}];")).collect();
        let inputs: String = stems.iter().map(|(n, _)| format!("[s{n}]")).collect();
        format!(
            "{chains}{inputs}amix=inputs={}:normalize=0[out]",
            stems.len()
        )
    };
    cmd.args([
        "-filter_complex_threads",
        "1",
        "-filter_complex",
        &filter,
        "-map",
        "[out]",
    ]);
}

pub(super) fn render(
    path: &Path,
    output: &Path,
    range: Range<u64>,
    encoding: &Encoding,
    control: &super::ExportControl,
    mut progress: impl FnMut(u8),
) -> Result<()> {
    let ms = range.end - range.start;
    let mut cmd = ffmpeg();
    cmd.args(["-ss", &seconds(range.start)]);
    // A frame at 966.67 ms is shown as 967 ms. For a cut away from
    // zero, accurate input seeking would discard it before the filters
    // get a chance to round. Keep the seek preroll until the trim filter
    // and remove it separately for audio, without any audio tolerance.
    let rate = if range.start > 0 {
        cmd.arg("-noaccurate_seek");
        format!(
            "trim=start=-0.0005:end={},fps={:.6}:start_time=0",
            seconds(ms),
            encoding.fps
        )
    } else {
        format!("fps={:.6}", encoding.fps)
    };
    cmd.arg("-i").arg(std::path::absolute(path)?).args([
        "-t",
        &seconds(ms),
        "-map",
        "0:v:0",
        "-map_metadata",
        "-1",
        // Drop excess frames before scaling on 60 -> 30 fps exports.
        "-vf",
        &format!(
            "{rate}:eof_action=pass,scale={}:{}:flags=bicubic",
            encoding.width, encoding.height
        ),
    ]);
    match encoding.codec {
        None => cmd.args(["-c:v", "libx264", "-preset", "veryfast"]),
        Some(Codec::Hevc) => cmd.args([
            "-c:v",
            "libx265",
            "-preset",
            "fast",
            "-g",
            "250",
            "-x265-params",
            "pools=2:frame-threads=1:log-level=error",
            "-tag:v",
            "hvc1",
        ]),
        // The SVT library otherwise prints its configuration independently
        // of FFmpeg's error-only log level on every export.
        Some(Codec::Av1) => cmd.env("SVT_LOG", "1").args([
            "-c:v",
            "libsvtav1",
            "-preset",
            "8",
            "-g",
            "250",
            "-svtav1-params",
            "lp=2",
        ]),
    };
    cmd.args([
        "-threads",
        "2",
        "-b:v",
        &encoding.video_bps.to_string(),
        "-pix_fmt",
        "yuv420p",
    ]);
    if encoding.audio_bps > 0 {
        if let Some(mix) = encoding.mix {
            remix(&mut cmd, mix);
        } else {
            cmd.args(["-map", "0:a:0?"]);
        }
        if encoding.codec.is_some() {
            cmd.args(["-ac", "2"]);
        }
        if range.start > 0 && encoding.mix.is_none() {
            cmd.args(["-af", "atrim=start=0"]);
        }
        cmd.args([
            "-c:a",
            "aac",
            "-b:a",
            &encoding.audio_bps.to_string(),
            "-ar",
            "48000",
        ]);
    } else {
        cmd.arg("-an");
    }
    control.check()?;
    let mut child = Process(
        cmd.args(["-movflags", "+faststart", "-progress", "pipe:1", "-y"])
            .arg(std::path::absolute(output)?)
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let out = child.0.stdout.take().expect("progress piped");
    for line in BufReader::new(out).lines().map_while(Result::ok) {
        // Dropping Process also terminates and reaps this child on cancel.
        control.check()?;
        if let Some(us) = line
            .strip_prefix("out_time_us=")
            .and_then(|s| s.parse::<u64>().ok())
        {
            progress((us / 10 / ms).min(100) as u8);
        }
    }
    ensure!(
        child.0.wait()?.success(),
        "FFmpeg could not encode this clip"
    );
    Ok(())
}

use std::{
    io::{ErrorKind, Read},
    process::Child,
    time::{Duration, Instant},
};

use super::player::{HOVER_FPS, HOVER_MS, HOVER_PERIOD, Playback, Worker};

/// Stop and reap development processes on pause, seek, clip switch, cancel or
/// error. Keep stderr separate from the gallery's command protocol.
pub(super) struct Process(Child);

impl Process {
    pub(super) fn interrupt(&mut self) {
        let _ = self.0.kill();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.interrupt();
        let _ = self.0.wait();
    }
}

/// Read only the requested audio stream. A socket timeout keeps cancellation
/// effective even when the development decoder stops producing output.
pub(super) struct AudioReader {
    process: Process,
    pipe: std::os::unix::net::UnixStream,
    pub rate: u32,
    channels: usize,
    position: i64,
}

impl AudioReader {
    pub fn open(path: &Path, index: u32, _: Option<usize>, duration_ms: u64) -> Result<Self> {
        use std::os::{fd::OwnedFd, unix::net::UnixStream};
        let channels = if index == 2 { 1 } else { 2 };
        let (pipe, writer) = UnixStream::pair()?;
        pipe.set_read_timeout(Some(Duration::from_millis(50)))?;
        let process = Process(
            ffmpeg_with_decoder_threads("1")
                .args(["-protocol_whitelist", "file,pipe", "-f", "mp4", "-i"])
                .arg(std::path::absolute(path)?)
                .args([
                    "-map",
                    &format!("0:a:{index}"),
                    "-vn",
                    "-sn",
                    "-dn",
                    // Match the clip clock, including initial silence and gaps.
                    // Leave the microphone mono until mixing to preserve gain.
                    "-af",
                    "aresample=48000:async=1:first_pts=0",
                    "-ac",
                    &channels.to_string(),
                    "-t",
                    &seconds(duration_ms),
                    "-f",
                    "s16le",
                    "pipe:1",
                ])
                .stdout(Stdio::from(OwnedFd::from(writer)))
                .stderr(Stdio::null())
                .spawn()?,
        );
        Ok(Self {
            process,
            pipe,
            rate: 48_000,
            channels,
            position: 0,
        })
    }

    pub fn read(
        &mut self,
        block: &mut super::waveform::Block,
        stop: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let mut buf = [0; 16 * 1024];
        let mut len = 0;
        while len < buf.len() {
            if stop() {
                return Ok(false);
            }
            match self.pipe.read(&mut buf[len..]) {
                Ok(0) => {
                    while !stop() {
                        if let Some(status) = self.process.0.try_wait()? {
                            ensure!(status.success(), "Cannot decode waveform audio");
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    break;
                }
                Ok(n) => len += n,
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::Interrupted | ErrorKind::WouldBlock | ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
        }
        if len == 0 {
            return Ok(false);
        }
        block.set(self.position, self.channels, &buf[..len])?;
        self.position += (len / (self.channels * 2)) as i64;
        Ok(true)
    }
}

struct Running {
    video: Process,
    audio: Option<PreviewAudio>,
    start: Instant,
    offset: u64,
    next: u64,
}

struct PreviewAudio {
    _player: Process,
    _mixer: Option<Process>,
}

fn audio(
    path: &Path,
    info: &Info,
    mix: Option<TrackMix>,
    cursor: &Playback,
) -> Result<Option<PreviewAudio>> {
    if !info.has_audio()
        || cursor.muted
        || cursor.volume == 0.0
        || mix.is_some_and(TrackMix::silent)
    {
        return Ok(None);
    }
    // ffplay is optional in a headless development environment.
    let mut player = Command::new("ffplay");
    player
        .args([
            "-nostats",
            "-loglevel",
            "quiet",
            "-nodisp",
            "-vn",
            "-autoexit",
            "-volume",
            &(cursor.volume * 100.0).round().to_string(),
        ])
        .stdout(Stdio::null());
    let at = seconds(cursor.position);
    let duration = seconds(cursor.end.saturating_sub(cursor.position));
    let mixer = if let Some(balance) = mix {
        // Only a custom mix needs a separate FFmpeg process. PCM crosses a
        // bounded pipe and both processes stop on seek, pause or clip switch.
        let mut cmd = ffmpeg();
        cmd.args(["-ss", &at, "-i"]).arg(path);
        remix(&mut cmd, balance);
        let mut mixer = Process(
            cmd.args(["-t", &duration, "-f", "wav", "pipe:1"])
                .stdout(Stdio::piped())
                .spawn()
                .context("Can't preview the audio mix")?,
        );
        player
            .arg("pipe:0")
            .stdin(mixer.0.stdout.take().expect("piped audio"));
        Some(mixer)
    } else {
        player
            .args(["-ss", &at, "-t", &duration])
            .arg(path)
            .stdin(Stdio::null());
        None
    };
    Ok(player.spawn().ok().map(|child| PreviewAudio {
        _player: Process(child),
        _mixer: mixer,
    }))
}

fn read_frame(child: &mut Process, (width, height): (u32, u32)) -> Result<Option<Frame>> {
    let pipe = child.0.stdout.as_mut().expect("video piped");
    let frame = read_image(pipe, (width, height))?;
    if frame.is_none() {
        ensure!(child.0.wait()?.success(), "Can't decode the preview");
    }
    Ok(frame)
}

fn read_image(pipe: &mut impl Read, (width, height): (u32, u32)) -> Result<Option<Frame>> {
    let mut bgra = vec![0; (width * height * 4) as usize];
    match pipe.read_exact(&mut bgra) {
        Ok(()) => Ok(Some(Frame {
            width,
            height,
            bgra,
        })),
        Err(err) if err.kind() == ErrorKind::UnexpectedEof => Ok(None),
        Err(err) => Err(err).context("Can't decode the preview"),
    }
}

fn hover(path: &Path, info: &Info, size: (u32, u32), worker: &Worker) -> Result<()> {
    let (width, height) = size;
    let ms = info.duration_ms.min(HOVER_MS);
    let fps = info.fps.min(HOVER_FPS as f64);
    let period = HOVER_PERIOD.max(Duration::from_secs_f64(1.0 / fps));
    let frames = (ms as f64 * fps / 1000.).ceil() as u64;
    let filter = format!(
        "fps={fps:.6}:start_time=0:round=up:eof_action=pass,scale={width}:{height}:flags=fast_bilinear"
    );
    // Disable audio on both sides and discard frames before scaling. Bound
    // input duration and output count even if the gallery stops polling.
    let mut video = Process(
        ffmpeg_with_decoder_threads("1")
            .args(["-an", "-sn", "-dn", "-t", &seconds(ms), "-i"])
            .arg(path)
            .args([
                "-map",
                "0:v:0",
                "-an",
                "-vf",
                &filter,
                "-frames:v",
                &frames.to_string(),
                "-threads",
                "1",
                "-pix_fmt",
                "bgra",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let mut pipe = video.0.stdout.take().expect("video piped");
    let _decoder = worker.watch_hover_decoder(video);
    if worker.closed() {
        return Ok(());
    }
    let Some(mut frame) = read_image(&mut pipe, size)? else {
        ensure!(worker.closed(), "No hover frame");
        return Ok(());
    };
    let start = Instant::now();
    let deadline = start + Duration::from_millis(ms);
    while !worker.closed() {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let position = now.duration_since(start).as_millis() as u64;
        worker.publish_at(position, true, Some(frame));
        worker.wait(Some(period.min(deadline - now)));
        if worker.closed() || Instant::now() >= deadline {
            break;
        }
        let Some(image) = read_image(&mut pipe, size)? else {
            break;
        };
        frame = image;
    }
    Ok(())
}

pub(super) fn play(
    path: Source,
    info: &Info,
    size: (u32, u32),
    mix: Option<TrackMix>,
    worker: &Worker,
) -> Result<()> {
    if worker.hover {
        return hover(&path, info, size, worker);
    }
    let mut cursor = Playback::new(info.duration_ms);
    let mut running: Option<Running> = None;
    let mut size = size;
    let mut first = true;
    let fps = info.fps.min(30.0);
    loop {
        let request = worker.take();
        if request.closed {
            return Ok(());
        }
        let old = cursor;
        let resize = request.preview_width.map(|width| info.preview_size(width));
        let seek = cursor.apply(request);
        if let Some(next) = resize
            && next != size
        {
            first |= next.0 > size.0;
            size = next;
            running = None;
        }
        if seek || !cursor.playing {
            running = None;
        }
        if !cursor.playing {
            let frame = if first || seek {
                let cmd = decode(&path, cursor.position, size, info);
                Some(thumbnail(cmd, cursor.position, size)?)
            } else {
                None
            };
            first = false;
            worker.publish(&cursor, frame);
            worker.wait(None);
            continue;
        }
        first = false;
        let Some(run) = running.as_mut() else {
            let mut video = Process(
                decode(&path, cursor.position, size, info)
                    .args(["-r", &format!("{fps:.6}"), "-fps_mode", "cfr", "pipe:1"])
                    .stdout(Stdio::piped())
                    .spawn()?,
            );
            let frame = read_frame(&mut video, size)?.context("No video frame at this position")?;
            running = Some(Running {
                video,
                audio: audio(&path, info, mix, &cursor)?,
                start: Instant::now(),
                offset: cursor.position,
                next: 1,
            });
            worker.publish(&cursor, Some(frame));
            continue;
        };
        if old.muted != cursor.muted || old.volume != cursor.volume || old.end != cursor.end {
            run.audio = audio(&path, info, mix, &cursor)?;
        }
        let frame_ms = (run.next as f64 * 1000.0 / fps).round() as u64;
        let position = (run.offset + frame_ms).min(cursor.end);
        let delay =
            Duration::from_millis(position - run.offset).saturating_sub(run.start.elapsed());
        if !delay.is_zero() {
            worker.wait(Some(delay));
            continue;
        }
        let frame = if position < cursor.end {
            read_frame(&mut run.video, size)?
        } else {
            None
        };
        run.next += 1;
        if cursor.advance(position, frame.is_none()) {
            running = None;
        }
        worker.publish(&cursor, frame);
    }
}
