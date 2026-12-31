//! Join two of our own disposable, finalized MP4s without copying video.
//! The video can come from the encoder or the platform's long-GOP trim.
//! Only the AAC tracks are round-tripped through the mp4 crate.
use std::{
    fs::File,
    io::{self, BufReader, Cursor, Read, Seek, SeekFrom, Write},
};

use anyhow::{Context, Result, bail, ensure};
use mp4::{BoxHeader, BoxType, MoovBox, ReadBox, WriteBox};

pub(super) const LABELS: [&str; 4] = ["Reclip Mix", "Game", "Microphone", "Apps"];
pub(super) const MARKER: &[u8; 16] = b"\x00\x00\x00\x10freeRCL7MIX1";
// The fourth track needs its own marker. Versions before 0.2 then play the mix
// instead of refusing the file.
pub(super) const APPS_MARKER: &[u8; 16] = b"\x00\x00\x00\x10freeRCL8MIX1";

#[derive(Clone, Copy)]
struct Atom {
    kind: BoxType,
    start: u64,
    body: u64,
    end: u64,
    to_eof: bool,
}

impl Atom {
    fn payload(self, bytes: &[u8]) -> &[u8] {
        &bytes[self.body as usize..self.end as usize]
    }
}

// Seek over media payloads. BoxHeader subtracts the extended size word,
// so even a 64-bit box has a payload of header.size - 8 bytes.
fn atoms(reader: &mut (impl Read + Seek), mut start: u64, end: u64) -> Result<Vec<Atom>> {
    let mut result = Vec::new();
    while start < end {
        reader.seek(SeekFrom::Start(start))?;
        let header = BoxHeader::read(reader)?;
        let body = reader.stream_position()?;
        let to_eof = header.size == 0;
        let next = if to_eof {
            end
        } else {
            (body - 8)
                .checked_add(header.size)
                .context("MP4 size overflow")?
        };
        ensure!(body <= next && next <= end, "Invalid MP4 box length");
        result.push(Atom {
            kind: header.name,
            start,
            body,
            end: next,
            to_eof,
        });
        start = next;
    }
    Ok(result)
}

fn one(atoms: &[Atom], kind: BoxType) -> Result<Atom> {
    let mut matches = atoms.iter().filter(|a| a.kind == kind);
    let found = matches.next().with_context(|| format!("Missing {kind}"))?;
    ensure!(matches.next().is_none(), "Multiple {kind} boxes");
    Ok(*found)
}

struct Stage {
    len: u64,
    moov: Atom,
    media: Vec<Atom>,
    last: Atom,
}

impl Stage {
    fn read(file: &mut File) -> Result<Self> {
        let len = file.metadata()?.len();
        let top = atoms(file, 0, len)?;
        let moov = one(&top, BoxType::MoovBox)?;
        ensure!(
            moov.end - moov.body <= 16 * 1024 * 1024,
            "Unexpectedly large replay index"
        );
        ensure!(
            !top.iter().any(|a| a.kind == BoxType::MoofBox),
            "Fragmented replay"
        );
        let last = *top.last().context("Empty MP4")?;
        let media: Vec<_> = top
            .into_iter()
            .filter(|a| a.kind == BoxType::MdatBox)
            .collect();
        ensure!(!media.is_empty(), "Missing MP4 media");
        Ok(Self {
            len,
            moov,
            media,
            last,
        })
    }

    // The new audio mdats are contiguous, even when the source had gaps.
    fn relocate(&self, offset: u64, mut destination: u64) -> Result<u64> {
        for mdat in &self.media {
            if (mdat.body..mdat.end).contains(&offset) {
                return Ok(destination + (offset - mdat.start));
            }
            destination += mdat.end - mdat.start;
        }
        bail!("Audio chunk outside media")
    }
}

// Only locate the movie header, video ID and alternate group. Keep the exact
// video sample descriptions, edit list, chunk offsets and any private boxes.
fn video_headers(movie: &mut [u8]) -> Result<(&mut [u8], u32, u16)> {
    let mut cursor = Cursor::new(&*movie);
    let children = atoms(&mut cursor, 0, movie.len() as u64)?;
    ensure!(!children.iter().any(|a| a.to_eof), "Open-ended movie child");
    let mvhd = one(&children, BoxType::MvhdBox)?;
    let track = one(&children, BoxType::TrakBox)?;
    let parts = atoms(&mut cursor, track.body, track.end)?;
    let tkhd = one(&parts, BoxType::TkhdBox)?.payload(movie);
    let mdia = one(&parts, BoxType::MdiaBox)?;
    let handler = one(&atoms(&mut cursor, mdia.body, mdia.end)?, BoxType::HdlrBox)?;
    ensure!(
        handler.payload(movie).get(8..12) == Some(b"vide"),
        "Expected a video track"
    );
    let (id, group) = match tkhd.first() {
        Some(0) if tkhd.len() >= 84 => (12, 34),
        Some(1) if tkhd.len() >= 96 => (20, 46),
        _ => bail!("Invalid video track header"),
    };
    let id = u32::from_be_bytes(tkhd[id..id + 4].try_into()?);
    let group = u16::from_be_bytes(tkhd[group..group + 2].try_into()?);
    Ok((&mut movie[mvhd.body as usize..mvhd.end as usize], id, group))
}

pub(super) fn attach(video: &mut File, audio: &mut File) -> Result<()> {
    let v = Stage::read(video)?;
    let a = Stage::read(audio)?;
    let mut movie = vec![0; (v.moov.end - v.moov.body) as usize];
    video.seek(SeekFrom::Start(v.moov.body))?;
    video.read_exact(&mut movie)?;
    let (header, video_id, video_group) = video_headers(&mut movie)?;
    let (scale, next_id) = match header.first() {
        Some(0) if header.len() >= 100 => (12, 96),
        Some(1) if header.len() >= 112 => (20, 108),
        _ => bail!("Invalid movie header"),
    };
    let timescale = u32::from_be_bytes(header[scale..scale + 4].try_into()?);
    ensure!(timescale > 0 && video_id > 0, "Invalid video timing or ID");
    audio.seek(SeekFrom::Start(a.moov.body))?;
    let mut sound = MoovBox::read_box(
        &mut BufReader::new(&mut *audio),
        a.moov.end - a.moov.body + 8,
    )?;
    let marker = match sound.traks.len() {
        3 => MARKER,
        4 => APPS_MARKER,
        _ => bail!("Invalid replay audio layout"),
    };
    ensure!(sound.mvhd.timescale > 0, "Invalid replay audio timing");
    let next = video_id
        .checked_add(sound.traks.len() as u32 + 1)
        .context("Track ID overflow")?;
    header[next_id..next_id + 4].copy_from_slice(&next.to_be_bytes());
    let append = if v.moov.end == v.len {
        v.moov.start
    } else {
        v.len
    };
    // Convert absolute durations once. Preserve each mdhd and the AAC sample clock.
    let from = u128::from(sound.mvhd.timescale);
    let ticks = |duration: u64| {
        u64::try_from((u128::from(duration) * u128::from(timescale) + from / 2) / from)
    };
    let audio_duration = ticks(sound.mvhd.duration)?;
    if header[0] == 1 {
        let duration = u64::from_be_bytes(header[24..32].try_into()?);
        header[24..32].copy_from_slice(&duration.max(audio_duration).to_be_bytes());
    } else {
        let duration = u32::from_be_bytes(header[16..20].try_into()?);
        header[16..20].copy_from_slice(&duration.max(audio_duration.try_into()?).to_be_bytes());
    }

    for (i, (track, label)) in sound.traks.iter_mut().zip(LABELS).enumerate() {
        let tkhd = &mut track.tkhd;
        ensure!(
            tkhd.track_id == i as u32 + 1 && track.edts.is_none(),
            "Unexpected replay audio order"
        );
        tkhd.track_id += video_id;
        tkhd.alternate_group = if video_group == 1 { 2 } else { 1 };
        // All of them are available for playback. Enable only the mix by default.
        tkhd.flags = 0x6 | u32::from(i == 0);
        track.mdia.hdlr.name = label.into();

        tkhd.duration = ticks(tkhd.duration)?;
        tkhd.version = u8::from(tkhd.duration > u64::from(u32::MAX));

        let table = &mut track.mdia.minf.stbl;
        let aac = table.stsd.mp4a.as_mut().context("Expected AAC")?;
        ensure!(
            aac.channelcount == if i == 2 { 1 } else { 2 }
                && track.mdia.hdlr.handler_type.value == *b"soun",
            "Incorrect AAC channel layout"
        );
        aac.esds
            .as_mut()
            .context("Missing AAC descriptor")?
            .es_desc
            .es_id = tkhd.track_id.try_into()?;
        if let Some(small) = table.stco.take() {
            ensure!(table.co64.is_none(), "Duplicate audio chunk table");
            table.co64.get_or_insert_default().entries =
                small.entries.into_iter().map(u64::from).collect();
        }
        let offsets = table.co64.as_mut().context("Missing audio chunk table")?;
        for offset in &mut offsets.entries {
            *offset = a.relocate(*offset, append)?;
        }
        if let Ok(small) = (&*offsets).try_into() {
            table.stco = Some(small);
            table.co64 = None;
        }
    }
    for track in sound.traks {
        track.write_box(&mut movie)?;
    }

    if append == v.len {
        // Fast-start video. Keep mdat at its existing position and replace
        // the old index with padding. An mdat extending to EOF now needs a size.
        if v.last.to_eof {
            ensure!(v.last.body == v.last.start + 8, "Invalid final MP4 box");
            video.seek(SeekFrom::Start(v.last.start))?;
            video.write_all(&u32::try_from(v.last.end - v.last.start)?.to_be_bytes())?;
        }
        video.seek(SeekFrom::Start(v.moov.start + 4))?;
        video.write_all(b"free")?;
    } else {
        video.set_len(append)?;
    }
    video.seek(SeekFrom::Start(append))?;
    for mdat in a.media {
        ensure!(!mdat.to_eof, "Open-ended audio media");
        audio.seek(SeekFrom::Start(mdat.start))?;
        let bytes = mdat.end - mdat.start;
        ensure!(
            io::copy(&mut audio.take(bytes), video)? == bytes,
            "Incomplete audio"
        );
    }
    BoxHeader::new(BoxType::MoovBox, movie.len() as u64 + 8).write(video)?;
    video.write_all(&movie)?;
    video.write_all(marker)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{AacStream, BLOCK, SAMPLE_RATE, mp4_config};
    use super::*;
    use mp4::{AvcConfig, Mp4Reader, Mp4Sample, Mp4Writer, TrackConfig};
    use std::process::Command;

    fn audio(samples: u64, tracks: &[(u32, usize)]) -> Result<File> {
        let mut file = tempfile::tempfile()?;
        let mut writer = Mp4Writer::write_start(&mut file, &mp4_config()?)?;
        for &(id, channels) in tracks {
            let mut track = AacStream::add(&mut writer, id, (channels as u32, 160_000))?;
            let mut block = vec![0.; channels * BLOCK];
            for t in (0..samples).step_by(BLOCK) {
                for (i, value) in block.iter_mut().enumerate() {
                    let phase = std::f32::consts::TAU * (t + (i % BLOCK) as u64) as f32
                        / SAMPLE_RATE as f32;
                    *value = 0.1 * (phase * 250. * id as f32).sin();
                }
                track.encode(&block, &mut writer, samples)?;
            }
            track.finish(&mut writer, samples)?;
        }
        writer.write_end()?;
        Ok(file)
    }

    #[test]
    fn rust_video_keeps_its_samples_and_every_audio_track() -> Result<()> {
        joins(&[(1, 2), (2, 2), (3, 1)], MARKER)?;
        joins(&[(1, 2), (2, 2), (3, 1), (4, 2)], APPS_MARKER)?;
        assert!(joins(&[(1, 2), (2, 2)], MARKER).is_err());
        Ok(())
    }

    fn joins(tracks: &[(u32, usize)], expected: &[u8; 16]) -> Result<()> {
        let mut video = tempfile::tempfile()?;
        let mut writer = Mp4Writer::write_start(&mut video, &mp4_config()?)?;
        let mut track = TrackConfig::from(AvcConfig {
            width: 320,
            height: 180,
            seq_param_set: vec![7, 77, 1, 31],
            pic_param_set: vec![8, 2],
        });
        track.timescale = SAMPLE_RATE;
        writer.add_track(&track)?;
        let picture = Mp4Sample {
            start_time: 0,
            duration: 1600,
            rendering_offset: 0,
            is_sync: true,
            bytes: vec![0, 0, 0, 2, 0x65, 4].into(),
        };
        writer.write_sample(1, &picture)?;
        writer.write_end()?;

        let mut audio = audio(1600, tracks)?;
        attach(&mut video, &mut audio)?;
        video.seek(SeekFrom::End(-16))?;
        let mut marker = [0; 16];
        video.read_exact(&mut marker)?;
        assert_eq!(&marker, expected);
        video.rewind()?;
        audio.rewind()?;
        let mut joined = Mp4Reader::read_header(&video, video.metadata()?.len())?;
        let mut source = Mp4Reader::read_header(&audio, audio.metadata()?.len())?;
        let count = tracks.len() as u32;
        assert_eq!(joined.moov.mvhd.next_track_id, count + 2);
        assert_eq!(joined.read_sample(1, 1)?.unwrap().bytes, picture.bytes);
        for id in 2..=count + 1 {
            assert_eq!(
                joined.tracks()[&id].trak.mdia.hdlr.name,
                LABELS[id as usize - 2]
            );
            let header = &joined.tracks()[&id].trak.tkhd;
            assert_eq!(header.alternate_group, 1);
            assert_eq!(header.duration, 1600);
            assert_eq!(header.flags & 1, u32::from(id == 2));
            for n in 1..=2 {
                assert_eq!(
                    joined.read_sample(id, n)?.unwrap().bytes,
                    source.read_sample(id - 1, n)?.unwrap().bytes
                );
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires ffmpeg with libx264 and ffprobe on PATH"]
    fn split_tracks_keep_trimmed_video_and_its_edit_list() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("trim.mp4");
        let tracks = [(1, 2), (2, 2), (3, 1), (4, 2)];
        for (layout, scale, count) in [
            ("faststart", 1000u64, 3),
            ("0", 10_000_000, 4),
            ("faststart", 2_000_000_000, 4),
        ] {
            let mut sound = audio(108_000, &tracks[..count])?;
            let output = Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-loglevel",
                    "error",
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=s=160x96:r=24:d=2.25",
                    "-c:v",
                    "libx264",
                    "-threads",
                    "1",
                    "-use_editlist",
                    "1",
                    "-movie_timescale",
                    &scale.to_string(),
                    "-movflags",
                    layout,
                ])
                .arg(&path)
                .output()?;
            ensure!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let mut video = File::options().read(true).write(true).open(&path)?;
            let stage = Stage::read(&mut video)?;
            assert_eq!(
                stage.moov.start < stage.media[0].start,
                layout == "faststart"
            );
            let index = atoms(&mut video, stage.moov.body, stage.moov.end)?;
            let track = one(&index, BoxType::TrakBox)?;
            one(&atoms(&mut video, track.body, track.end)?, BoxType::EdtsBox)?;
            let before = std::fs::read(&path)?;
            attach(&mut video, &mut sound)?;
            let index = Stage::read(&mut video)?.moov;
            let after = std::fs::read(&path)?;
            let current = atoms(&mut video, index.body, index.end)?
                .into_iter()
                .find(|a| a.kind == BoxType::TrakBox)
                .context("Missing video")?;
            video.rewind()?;
            let parsed = Mp4Reader::read_header(&video, after.len() as u64)?;
            assert_eq!(u64::from(parsed.moov.mvhd.timescale), scale);
            for track in &parsed.moov.traks[1..] {
                assert_eq!(track.tkhd.duration, scale * 9 / 4);
                assert_eq!(track.mdia.mdhd.duration, 108_000);
            }
            assert_eq!(track.payload(&before), current.payload(&after));
            for mdat in &stage.media {
                assert_eq!(mdat.payload(&before), mdat.payload(&after));
            }
            drop(video);

            let probe = Command::new("ffprobe")
                .args(["-v", "error", "-show_streams", "-of", "json"])
                .arg(&path)
                .output()?;
            ensure!(
                probe.status.success(),
                "{}",
                String::from_utf8_lossy(&probe.stderr)
            );
            let info: serde_json::Value = serde_json::from_slice(&probe.stdout)?;
            let streams = info["streams"].as_array().unwrap();
            assert_eq!(streams.len(), 1 + count);
            for (index, label) in LABELS[..count].iter().enumerate() {
                let audio = &streams[index + 1];
                assert_eq!(audio["tags"]["handler_name"], *label);
                assert_eq!(audio["disposition"]["default"], u32::from(index == 0));
                assert_eq!(audio["channels"], if index == 2 { 1 } else { 2 });
                assert_eq!(audio["duration_ts"], 108_000);
            }
            let check = Command::new("ffmpeg")
                .args(["-nostdin", "-loglevel", "error", "-xerror", "-i"])
                .arg(&path)
                .args(["-map", "0", "-f", "null", "-"])
                .output()?;
            ensure!(
                check.status.success(),
                "{}",
                String::from_utf8_lossy(&check.stderr)
            );
        }
        Ok(())
    }
}
