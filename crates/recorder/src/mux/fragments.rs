//! A long recording on disk. While it runs, the file is a fragmented MP4, so a
//! crash or power cut costs only the last few seconds. Finishing appends one
//! ordinary index and turns everything before it into plain media data. The
//! result is a regular MP4 without copying any video.
use std::{
    collections::VecDeque,
    fs::File,
    io::{Cursor, Read, Seek, SeekFrom, Write},
};

use anyhow::{Context, Result, bail, ensure};
use mp4::{BoxHeader, BoxType, MoovBox, Mp4Sample, Mp4Writer, ReadBox, TrackConfig, WriteBox};

use super::{
    Samples, mp4_config,
    split::{APPS_MARKER, LABELS, MARKER},
};
use crate::replay::SAMPLE_RATE;

/// Replaced by the header of one large media box once the index is written.
const PLACEHOLDER: &[u8; 16] = b"\x00\x00\x00\x10free\0\0\0\0\0\0\0\0";
const BOOKMARK: &[u8; 4] = b"RCBM";
const SOURCES: &[u8; 4] = b"RCSR";
/// The last picture in an earlier fragment stays on screen through this time.
const HOLD_UNTIL: &[u8; 4] = b"RCHD";
/// Chapter lists store their count in one byte.
pub const MAX_BOOKMARKS: usize = 255;
/// Start a new fragment on a keyframe after this long, or without one after
/// the second. Long keyframe intervals must not hold footage in memory.
const FRAGMENT: u64 = 2 * SAMPLE_RATE as u64;
const LONG_FRAGMENT: u64 = 10 * SAMPLE_RATE as u64;
const FRAGMENT_BYTES: usize = 16 * 1024 * 1024;
/// Ask Windows to put the footage on the drive every few fragments.
const SYNC_EVERY: u32 = 5;
/// After a power cut the end of a file can be full of zeros.
const CHECKED_FRAGMENTS: usize = 12;
const SYNC_SAMPLE: u32 = 0x0200_0000;
const DELTA_SAMPLE: u32 = 0x0101_0000;

#[derive(Default)]
struct Track {
    sizes: Vec<u32>,
    /// Runs of samples with the same duration.
    times: Vec<(u32, u32)>,
    keys: Vec<u32>,
    /// The position and sample count of each run of media data.
    chunks: Vec<(u64, u32)>,
    duration: u64,
}

impl Track {
    fn add(&mut self, sample: &Entry, video: bool) {
        self.sizes.push(sample.size);
        if video && sample.key {
            self.keys.push(self.sizes.len() as u32);
        }
        match self.times.last_mut() {
            Some((count, duration)) if *duration == sample.duration => *count += 1,
            _ => self.times.push((1, sample.duration)),
        }
        self.duration += u64::from(sample.duration);
    }

    /// Only the last sample gets longer, even if it was part of a run.
    fn hold_until(&mut self, end: u64) -> Result<()> {
        let (count, duration) = self.times.last_mut().context("No picture to hold")?;
        ensure!(end >= self.duration, "Invalid picture end");
        let start = self.duration - u64::from(*duration);
        let longer = u32::try_from(end - start).context("The last picture was held too long")?;
        if *count == 1 {
            *duration = longer;
        } else {
            *count -= 1;
            self.times.push((1, longer));
        }
        self.duration = end;
        Ok(())
    }
}

struct Entry {
    size: u32,
    duration: u32,
    key: bool,
}

#[derive(Default)]
struct Pending {
    samples: Vec<Entry>,
    data: Vec<u8>,
    duration: u64,
}

pub struct Writer {
    file: File,
    movie: MoovBox,
    tracks: Vec<Track>,
    pending: Vec<Pending>,
    marks: Vec<u64>,
    /// Bookmarks that are already in the file.
    marked: usize,
    /// Which of game, microphone and apps were heard at all.
    sources: [bool; 3],
    stored_sources: [bool; 3],
    held: bool,
    media: u64,
    end: u64,
    sequence: u32,
}

/// Collects the track descriptions before the file is started.
pub struct Setup(Mp4Writer<Cursor<Vec<u8>>>);

impl Setup {
    pub fn new(video: &TrackConfig) -> Result<Self> {
        let mut writer = Mp4Writer::write_start(Cursor::new(Vec::new()), &mp4_config()?)?;
        writer.add_track(video)?;
        Ok(Self(writer))
    }

    /// The file must be new and empty.
    pub fn start(mut self, mut file: File) -> Result<Writer> {
        self.0.write_end()?;
        let bytes = self.0.into_writer().into_inner();
        let mut movie = None;
        let mut at = 0;
        let mut media = 0;
        while let Some(atom) = Atom::read(&mut Cursor::new(&bytes), at, bytes.len() as u64)? {
            match &atom.kind {
                b"ftyp" => {
                    file.write_all(&bytes[..atom.end as usize])?;
                    media = atom.end;
                }
                b"moov" => movie = Some(read_movie(&mut Cursor::new(&bytes), &atom)?),
                _ => {}
            }
            at = atom.end;
        }
        let movie = movie.context("Missing movie header")?;
        ensure!(media > 0, "Missing file type");
        file.write_all(PLACEHOLDER)?;
        let initial = initial_movie(&movie)?;
        file.write_all(&initial)?;
        Ok(Writer {
            tracks: movie.traks.iter().map(|_| Track::default()).collect(),
            pending: movie.traks.iter().map(|_| Pending::default()).collect(),
            movie,
            file,
            marks: Vec::new(),
            marked: 0,
            sources: [false; 3],
            stored_sources: [false; 3],
            held: false,
            end: media + PLACEHOLDER.len() as u64 + initial.len() as u64,
            media,
            sequence: 0,
        })
    }
}

impl Samples for Setup {
    fn add(&mut self, config: &TrackConfig) -> Result<()> {
        Ok(self.0.add_track(config)?)
    }

    fn put(&mut self, _: u32, _: &Mp4Sample) -> Result<()> {
        bail!("The recording has not started")
    }
}

impl Samples for Writer {
    fn add(&mut self, _: &TrackConfig) -> Result<()> {
        bail!("The recording has already started")
    }

    fn put(&mut self, track: u32, sample: &Mp4Sample) -> Result<()> {
        let index = (track as usize).wrapping_sub(1);
        ensure!(index < self.pending.len(), "Unknown track");
        if index == 0 {
            let video = &self.pending[0];
            let bytes: usize = self.pending.iter().map(|p| p.data.len()).sum();
            if (sample.is_sync && video.duration >= FRAGMENT)
                || video.duration >= LONG_FRAGMENT
                || bytes >= FRAGMENT_BYTES
            {
                self.flush()?;
            }
        }
        let track = &mut self.pending[index];
        track.samples.push(Entry {
            size: sample.bytes.len().try_into()?,
            duration: sample.duration,
            key: sample.is_sync,
        });
        track.data.extend_from_slice(&sample.bytes);
        track.duration += u64::from(sample.duration);
        Ok(())
    }
}

impl Writer {
    pub fn bytes(&self) -> u64 {
        self.end
    }

    /// A still picture may already be on disk. Extend its presentation time
    /// in the index instead of feeding a duplicate P-frame to the decoder.
    pub fn extend_still(&mut self, start: u64, end: u64) -> Result<bool> {
        let video = &mut self.tracks[0];
        if start >= video.duration {
            return Ok(false);
        }
        ensure!(
            self.pending[0].samples.is_empty(),
            "Unexpected pending picture"
        );
        if end > video.duration {
            video.hold_until(end)?;
            self.held = true;
        }
        Ok(true)
    }

    /// Remember a moment, in samples from the start of the recording.
    pub fn mark(&mut self, time: u64) {
        if self.marks.len() < MAX_BOOKMARKS {
            self.marks.push(time);
        }
    }

    pub fn heard(&mut self, sources: [bool; 3]) {
        for (known, new) in self.sources.iter_mut().zip(sources) {
            *known |= new;
        }
    }

    /// Notes for a later recovery. Players skip these.
    fn notes(&mut self, bytes: &mut Vec<u8>) {
        if self.held {
            put_box(bytes, b"free", |b| {
                b.extend_from_slice(HOLD_UNTIL);
                b.extend_from_slice(&self.tracks[0].duration.to_be_bytes());
            });
        }
        for time in &self.marks[self.marked..] {
            put_box(bytes, b"free", |b| {
                b.extend_from_slice(BOOKMARK);
                b.extend_from_slice(&time.to_be_bytes());
            });
        }
        if self.sources != self.stored_sources {
            put_box(bytes, b"free", |b| {
                b.extend_from_slice(SOURCES);
                b.extend(self.sources.map(u8::from));
            });
        }
    }

    pub fn flush(&mut self) -> Result<()> {
        let mut bytes = Vec::new();
        self.notes(&mut bytes);
        let media: usize = self.pending.iter().map(|p| p.data.len()).sum();
        let mut offsets = Vec::new();
        if self.pending.iter().any(|p| !p.samples.is_empty()) {
            let moof = bytes.len();
            self.fragment(&mut bytes);
            let length = u32::try_from(media + 8)?;
            bytes.extend_from_slice(&length.to_be_bytes());
            bytes.extend_from_slice(b"mdat");
            // The data offsets count from the start of the fragment.
            let mut data = bytes.len() - moof;
            for (index, track) in self.pending.iter().enumerate() {
                if track.samples.is_empty() {
                    continue;
                }
                let field = self.offset_field(&bytes, moof, index)?;
                bytes[field..field + 4].copy_from_slice(&u32::try_from(data)?.to_be_bytes());
                offsets.push((index, self.end + (moof + data) as u64));
                data += track.data.len();
            }
        }
        if bytes.is_empty() {
            return Ok(());
        }
        // Write the buffered tracks in order, avoiding a second copy of
        // every encoded frame while the fragment goes to disk.
        let result = self.file.write_all(&bytes).and_then(|()| {
            for track in &self.pending {
                self.file.write_all(&track.data)?;
            }
            Ok(())
        });
        if let Err(error) = result {
            // Leave a clean end behind, so what is there can still be finished.
            let _ = self.file.set_len(self.end);
            let _ = self.file.seek(SeekFrom::Start(self.end));
            return Err(error).context("Cannot write the recording");
        }
        self.end += (bytes.len() + media) as u64;
        self.held = false;
        self.marked = self.marks.len();
        self.stored_sources = self.sources;
        for (index, offset) in offsets {
            let pending = &mut self.pending[index];
            let track = &mut self.tracks[index];
            track.chunks.push((offset, pending.samples.len() as u32));
            for sample in pending.samples.drain(..) {
                track.add(&sample, index == 0);
            }
            pending.data.clear();
            pending.duration = 0;
        }
        self.sequence += 1;
        if self.sequence.is_multiple_of(SYNC_EVERY) {
            self.file
                .sync_data()
                .context("Cannot flush the recording to disk")?;
        }
        Ok(())
    }

    /// Describe the pending samples. The data offsets are filled in afterwards.
    fn fragment(&self, bytes: &mut Vec<u8>) {
        put_box(bytes, b"moof", |b| {
            put_box(b, b"mfhd", |b| put_words(b, &[0, self.sequence + 1]));
            for (index, pending) in self.pending.iter().enumerate() {
                if pending.samples.is_empty() {
                    continue;
                }
                put_box(b, b"traf", |b| {
                    put_box(b, b"tfhd", |b| put_words(b, &[0x2_0000, index as u32 + 1]));
                    put_box(b, b"tfdt", |b| {
                        put_words(b, &[0x100_0000]);
                        b.extend_from_slice(&self.tracks[index].duration.to_be_bytes());
                    });
                    put_box(b, b"trun", |b| {
                        put_words(b, &[0x701, pending.samples.len() as u32, 0]);
                        for sample in &pending.samples {
                            let flags = if sample.key {
                                SYNC_SAMPLE
                            } else {
                                DELTA_SAMPLE
                            };
                            put_words(b, &[sample.duration, sample.size, flags]);
                        }
                    });
                });
            }
        });
    }

    /// Where the data offset of one track is in a fragment built above.
    fn offset_field(&self, bytes: &[u8], moof: usize, track: usize) -> Result<usize> {
        let mut at = moof + 8 + 16;
        for pending in &self.pending[..track] {
            if !pending.samples.is_empty() {
                at += traf_size(pending.samples.len());
            }
        }
        let field = at + 8 + 16 + 20 + 16;
        ensure!(
            bytes.get(field - 12..field - 8) == Some(b"trun"),
            "Invalid recording fragment"
        );
        Ok(field)
    }

    /// Write the index and turn the file into an ordinary MP4. The recording
    /// stays recoverable until the last step, which replaces 16 bytes.
    pub fn finish(mut self) -> Result<u64> {
        self.flush()?;
        self.pending.clear();
        let duration = self.tracks[0].duration;
        ensure!(duration > 0, "The recording is empty");
        let index = self.index(duration)?;
        self.file.sync_data()?;
        self.file.seek(SeekFrom::Start(self.end))?;
        let appended = self
            .file
            .write_all(&index)
            .and_then(|()| self.file.sync_data());
        if let Err(error) = appended {
            let _ = self.file.set_len(self.end);
            return Err(error).context("Cannot write the index of the recording");
        }
        let mut header = [0; 16];
        header[3] = 1;
        header[4..8].copy_from_slice(b"mdat");
        header[8..].copy_from_slice(&(self.end - self.media).to_be_bytes());
        self.file.seek(SeekFrom::Start(self.media))?;
        self.file.write_all(&header)?;
        self.file
            .sync_all()
            .context("Could not flush the recording to disk")?;
        Ok(duration)
    }

    fn index(&mut self, duration: u64) -> Result<Vec<u8>> {
        // One source alone needs no track of its own. Apps come last, so
        // leaving them out keeps the positions the editor expects.
        let split = self.sources.iter().filter(|&&used| used).count() > 1;
        let heard = self.sources.contains(&true);
        let kept = match self.tracks.len() {
            0 | 1 => 1,
            _ if !heard => 1,
            2 => 2,
            _ if !split => 2,
            all if self.sources[2] => all,
            all => all - 1,
        };
        let stems = kept > 2;
        self.movie.traks.truncate(kept);
        let long = u8::from(duration > u64::from(u32::MAX));
        let header = &mut self.movie.mvhd;
        header.version = long;
        header.duration = duration;
        header.timescale = SAMPLE_RATE;
        header.next_track_id = kept as u32 + 1;
        // Build the final index in one buffer. Long recordings can have
        // millions of samples, so move each track's tables and release them
        // before assembling the next one.
        let mut index = Vec::from(*b"\0\0\0\0moov");
        header.write_box(&mut index)?;
        for (position, (mut trak, track)) in self
            .movie
            .traks
            .drain(..)
            .zip(self.tracks.drain(..))
            .enumerate()
        {
            trak.tkhd.version = long;
            trak.tkhd.duration = track.duration;
            trak.mdia.mdhd.version = long;
            trak.mdia.mdhd.duration = track.duration;
            if stems && position > 0 {
                trak.tkhd.alternate_group = 1;
                // Every track can be played. Enable only the mix by default.
                trak.tkhd.flags = 0x6 | u32::from(position == 1);
                trak.mdia.hdlr.name = LABELS[position - 1].into();
            }
            let table = &mut trak.mdia.minf.stbl;
            table
                .stts
                .entries
                .resize_with(track.times.len(), Default::default);
            for (entry, &(count, duration)) in table.stts.entries.iter_mut().zip(&track.times) {
                entry.sample_count = count;
                entry.sample_delta = duration;
            }
            if position == 0 {
                table.stss.get_or_insert_default().entries = track.keys;
            } else {
                table.stss = None;
            }
            table.stsz.sample_size = 0;
            table.stsz.sample_count = track.sizes.len().try_into()?;
            table.stsz.sample_sizes = track.sizes;
            table.stsc.entries.clear();
            let mut first_sample = 1;
            let mut previous = 0;
            for (chunk, &(_, samples)) in track.chunks.iter().enumerate() {
                if samples != previous {
                    let runs = table.stsc.entries.len();
                    table.stsc.entries.resize_with(runs + 1, Default::default);
                    let run = &mut table.stsc.entries[runs];
                    run.first_chunk = chunk as u32 + 1;
                    run.samples_per_chunk = samples;
                    run.sample_description_index = 1;
                    run.first_sample = first_sample;
                    previous = samples;
                }
                first_sample += samples;
            }
            table.stco = None;
            table.co64.get_or_insert_default().entries =
                track.chunks.iter().map(|&(offset, _)| offset).collect();
            if let Some(aac) = &mut table.stsd.mp4a
                && let Some(esds) = &mut aac.esds
            {
                esds.es_desc.es_id = trak.tkhd.track_id.try_into()?;
                esds.es_desc.dec_config.buffer_size_db =
                    table.stsz.sample_sizes.iter().copied().max().unwrap_or(0);
            }
            trak.write_box(&mut index)?;
        }
        self.marks.retain(|&time| time <= duration);
        self.marks.sort_unstable();
        if !self.marks.is_empty() {
            chapters(&mut index, &self.marks);
        }
        let size = u32::try_from(index.len())?;
        index[..4].copy_from_slice(&size.to_be_bytes());
        if stems {
            index.extend_from_slice(if kept == 5 { APPS_MARKER } else { MARKER });
        }
        Ok(index)
    }
}

/// The chapter list most players understand. Times are in 100 ns.
fn chapters(bytes: &mut Vec<u8>, marks: &[u64]) {
    put_box(bytes, b"udta", |b| {
        put_box(b, b"chpl", |b| {
            put_words(b, &[0x100_0000, 0]);
            b.push(marks.len().min(MAX_BOOKMARKS) as u8);
            for (index, &time) in marks.iter().take(MAX_BOOKMARKS).enumerate() {
                let time = u128::from(time) * 10_000_000 / u128::from(SAMPLE_RATE);
                b.extend_from_slice(&(time as u64).to_be_bytes());
                let name = format!("Bookmark {}", index + 1);
                b.push(name.len() as u8);
                b.extend_from_slice(name.as_bytes());
            }
        });
    });
}

fn traf_size(samples: usize) -> usize {
    8 + 16 + 20 + 20 + 12 * samples
}

fn put_words(bytes: &mut Vec<u8>, words: &[u32]) {
    for word in words {
        bytes.extend_from_slice(&word.to_be_bytes());
    }
}

fn put_box(bytes: &mut Vec<u8>, kind: &[u8; 4], body: impl FnOnce(&mut Vec<u8>)) {
    let start = bytes.len();
    bytes.extend_from_slice(&[0; 4]);
    bytes.extend_from_slice(kind);
    body(bytes);
    let size = (bytes.len() - start) as u32;
    bytes[start..start + 4].copy_from_slice(&size.to_be_bytes());
}

/// The movie header at the start of a running recording. It names the tracks
/// and says that fragments follow.
fn initial_movie(movie: &MoovBox) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    movie.mvhd.write_box(&mut body)?;
    for trak in &movie.traks {
        trak.write_box(&mut body)?;
    }
    put_box(&mut body, b"mvex", |b| {
        for trak in &movie.traks {
            put_box(b, b"trex", |b| {
                put_words(b, &[0, trak.tkhd.track_id, 1, 0, 0, 0]);
            });
        }
    });
    let mut bytes = Vec::with_capacity(body.len() + 8);
    bytes.extend_from_slice(&u32::try_from(body.len() + 8)?.to_be_bytes());
    bytes.extend_from_slice(b"moov");
    bytes.append(&mut body);
    Ok(bytes)
}

struct Atom {
    kind: [u8; 4],
    start: u64,
    body: u64,
    end: u64,
}

impl Atom {
    /// `None` at the end, or if what follows is cut off or isn't a box.
    fn read(reader: &mut (impl Read + Seek), start: u64, limit: u64) -> Result<Option<Self>> {
        if limit.saturating_sub(start) < 8 {
            return Ok(None);
        }
        reader.seek(SeekFrom::Start(start))?;
        let mut header = [0; 8];
        reader.read_exact(&mut header)?;
        let mut size = u64::from(u32::from_be_bytes(header[..4].try_into()?));
        let mut body = start + 8;
        if size == 1 && limit - start >= 16 {
            let mut large = [0; 8];
            reader.read_exact(&mut large)?;
            size = u64::from_be_bytes(large);
            body += 8;
        }
        let kind = header[4..].try_into()?;
        Ok(start
            .checked_add(size)
            .filter(|&end| end >= body && end <= limit)
            .map(|end| Self {
                kind,
                start,
                body,
                end,
            }))
    }

    fn bytes(&self, reader: &mut (impl Read + Seek)) -> Result<Vec<u8>> {
        ensure!(self.end - self.body <= 64 << 20, "Unexpectedly large box");
        reader.seek(SeekFrom::Start(self.body))?;
        let mut bytes = vec![0; (self.end - self.body) as usize];
        reader.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

fn read_movie(reader: &mut (impl Read + Seek), atom: &Atom) -> Result<MoovBox> {
    reader.seek(SeekFrom::Start(atom.start))?;
    let header = BoxHeader::read(reader)?;
    ensure!(header.name == BoxType::MoovBox, "Expected a movie header");
    Ok(MoovBox::read_box(reader, header.size)?)
}

pub enum Recovered {
    /// The recording had been finished. Only its name was missing.
    Complete,
    Finished,
    /// It stopped before any footage reached the drive.
    Empty,
}

/// Finish a recording that was interrupted by a crash or power cut.
pub fn recover(mut file: File) -> Result<Recovered> {
    let length = written(&mut file)?;
    if length == 0 {
        return Ok(Recovered::Empty);
    }
    let kind = Atom::read(&mut file, 0, length)?
        .filter(|a| &a.kind == b"ftyp")
        .context("Not a recording")?;
    let media = kind.end;
    let initial = media + PLACEHOLDER.len() as u64;
    if let Some(first) = Atom::read(&mut file, media, length)?
        && &first.kind == b"mdat"
        && first.body == initial
        && first.end > initial
        && Atom::read(&mut file, first.end, length)?.is_some_and(|a| &a.kind == b"moov")
    {
        return Ok(Recovered::Complete);
    }
    // A torn final write may have replaced the 'free' tag with 'mdat'
    // without its size. The original movie and fragments start at a fixed
    // offset in either case. Never delete a file we cannot identify.
    let atom = Atom::read(&mut file, initial, length)?
        .filter(|a| &a.kind == b"moov")
        .context("Missing initial recording index")?;
    // The initial index contains just codec configuration, no samples.
    // A damaged size must not send the parser through the whole recording.
    ensure!(
        atom.end - initial <= 1 << 20,
        "Unexpected initial index size"
    );
    let movie = read_movie(&mut file, &atom)?;
    // Reclip starts with video and a mix, optionally followed by the game,
    // mic and apps. Check that layout before touching the file in place.
    ensure!(
        movie.mvex.is_some()
            && matches!(movie.traks.len(), 2 | 5)
            && movie.traks.iter().enumerate().all(|(index, track)| {
                track.tkhd.track_id as usize == index + 1
                    && track.mdia.mdhd.timescale == SAMPLE_RATE
                    && &track.mdia.hdlr.handler_type.value
                        == if index == 0 { b"vide" } else { b"soun" }
            }),
        "Not a recording"
    );
    let mut writer = Writer {
        tracks: movie.traks.iter().map(|_| Track::default()).collect(),
        pending: movie.traks.iter().map(|_| Pending::default()).collect(),
        movie,
        marks: Vec::new(),
        marked: 0,
        sources: [false; 3],
        stored_sources: [false; 3],
        held: false,
        media,
        end: atom.end,
        sequence: 0,
        file,
    };
    writer.scan(length)?;
    if writer.tracks[0].sizes.is_empty() {
        ensure!(
            length == atom.end,
            "The recording has no complete fragments"
        );
        return Ok(Recovered::Empty);
    }
    writer.file.set_len(writer.end)?;
    writer.marked = writer.marks.len();
    writer.stored_sources = writer.sources;
    writer.finish()?;
    Ok(Recovered::Finished)
}

/// The length without the zeros that a power cut can leave at the end, where
/// Windows had made room for data that never arrived.
fn written(file: &mut File) -> Result<u64> {
    const CHUNK: u64 = 1 << 20;
    /// Real footage can end in a few zeros.
    const CHANCE: u64 = 64;
    let length = file.metadata()?.len();
    let mut end = length;
    let mut chunk = Vec::new();
    while end > 0 {
        let start = end.saturating_sub(CHUNK);
        chunk.resize((end - start) as usize, 0);
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut chunk)?;
        if let Some(last) = chunk.iter().rposition(|&b| b != 0) {
            end = start + last as u64 + 1;
            break;
        }
        end = start;
    }
    Ok(if length - end < CHANCE { length } else { end })
}

/// One fragment found while recovering.
struct Found {
    end: u64,
    runs: Vec<(usize, u64, Vec<Entry>)>,
    marks: Vec<u64>,
    sources: [bool; 3],
    hold_until: Option<u64>,
}

impl Writer {
    /// Rebuild the index from every complete fragment.
    fn scan(&mut self, length: u64) -> Result<()> {
        // Only the last few fragments need checking. Fold earlier runs into
        // the index as we go, without keeping a second copy of every sample.
        let mut found = VecDeque::new();
        let mut at = self.end;
        let (mut marks, mut sources) = (Vec::new(), [false; 3]);
        let mut hold_until = None;
        while let Some(atom) = Atom::read(&mut self.file, at, length)? {
            match &atom.kind {
                b"free" => {
                    let note = atom.bytes(&mut self.file)?;
                    if let Some(time) = note.strip_prefix(BOOKMARK)
                        && let Ok(time) = time.try_into()
                    {
                        marks.push(u64::from_be_bytes(time));
                    } else if let Some([game, mic, apps]) = note.strip_prefix(SOURCES) {
                        sources = [*game != 0, *mic != 0, *apps != 0];
                    } else if let Some(end) = note.strip_prefix(HOLD_UNTIL)
                        && let Ok(end) = end.try_into()
                    {
                        hold_until = Some(u64::from_be_bytes(end));
                    } else {
                        break;
                    }
                    at = atom.end;
                }
                b"moof" => {
                    let Some(data) = Atom::read(&mut self.file, atom.end, length)?
                        .filter(|a| &a.kind == b"mdat")
                    else {
                        break;
                    };
                    let bytes = atom.bytes(&mut self.file)?;
                    let Some(runs) = read_fragment(&bytes, self.tracks.len(), atom.start, &data)
                    else {
                        break;
                    };
                    found.push_back(Found {
                        end: data.end,
                        runs,
                        marks: std::mem::take(&mut marks),
                        sources,
                        hold_until: hold_until.take(),
                    });
                    if found.len() > CHECKED_FRAGMENTS
                        && let Some(fragment) = found.pop_front()
                    {
                        self.include(fragment)?;
                    }
                    at = data.end;
                }
                // A crash while finishing leaves a second index here.
                _ => break,
            }
        }
        let mut sample = Vec::new();
        for fragment in found {
            if !self.intact(&fragment, &mut sample)? {
                break;
            }
            self.include(fragment)?;
        }
        self.marks.truncate(MAX_BOOKMARKS);
        Ok(())
    }

    fn include(&mut self, fragment: Found) -> Result<()> {
        // A torn final fragment must not lengthen the previous one.
        if let Some(end) = fragment.hold_until {
            self.tracks[0].hold_until(end)?;
        }
        for (index, offset, samples) in fragment.runs {
            let track = &mut self.tracks[index];
            track.chunks.push((offset, samples.len() as u32));
            for sample in &samples {
                track.add(sample, index == 0);
            }
        }
        self.marks.extend(fragment.marks);
        self.sources = fragment.sources;
        self.end = fragment.end;
        self.sequence += 1;
        Ok(())
    }

    /// Check that the samples made it to the drive, not just their sizes.
    fn intact(&mut self, fragment: &Found, bytes: &mut Vec<u8>) -> Result<bool> {
        for (index, offset, samples) in &fragment.runs {
            self.file.seek(SeekFrom::Start(*offset))?;
            for sample in samples {
                // Don't allocate gigabytes based on an unverified length.
                // Return an error so the original file stays untouched.
                ensure!(
                    sample.size <= 64 << 20,
                    "Unexpectedly large recording sample"
                );
                bytes.resize(sample.size as usize, 0);
                self.file.read_exact(bytes)?;
                let valid = if *index == 0 {
                    let mut rest = bytes.as_slice();
                    while let Some((size, unit)) = rest.split_first_chunk::<4>() {
                        let size = u32::from_be_bytes(*size) as usize;
                        if size == 0 || size > unit.len() || unit[0] & 0x80 != 0 {
                            break;
                        }
                        rest = &unit[size..];
                    }
                    rest.is_empty()
                } else {
                    bytes.iter().any(|&b| b != 0)
                };
                if !valid {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

/// Read back exactly what `fragment` writes. Anything else ends the recovery.
fn read_fragment(
    bytes: &[u8],
    tracks: usize,
    start: u64,
    data: &Atom,
) -> Option<Vec<(usize, u64, Vec<Entry>)>> {
    let word =
        |bytes: &[u8], at: usize| Some(u32::from_be_bytes(*bytes.get(at..)?.first_chunk::<4>()?));
    let mut rest = bytes.get(16..)?;
    let mut runs = Vec::new();
    let mut expected = data.body;
    while !rest.is_empty() {
        let size = word(rest, 0)? as usize;
        let traf = rest.get(..size)?;
        let index = (word(traf, 20)? as usize).checked_sub(1)?;
        let count = word(traf, 56)? as usize;
        if index >= tracks
            || traf.get(4..8)? != b"traf"
            || traf.get(48..52)? != b"trun"
            || traf_size(count) != size
        {
            return None;
        }
        let offset = start + u64::from(word(traf, 60)?);
        if offset != expected {
            return None;
        }
        let samples = traf[64..]
            .as_chunks::<12>()
            .0
            .iter()
            .map(|entry| {
                Some(Entry {
                    duration: word(entry, 0)?,
                    size: word(entry, 4)?,
                    key: word(entry, 8)? == SYNC_SAMPLE,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        expected += samples.iter().map(|s| u64::from(s.size)).sum::<u64>();
        runs.push((index, offset, samples));
        rest = &rest[size..];
    }
    (expected == data.end && !runs.is_empty()).then_some(runs)
}
