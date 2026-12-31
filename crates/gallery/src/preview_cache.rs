//! Disposable, local previews. The gallery owns the cache. All reads, JPEG
//! work and writes run on workers, never in the capture or paint loop.
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::SystemTime,
};

use image::{ExtendedColorType, ImageFormat, ImageReader, Limits, codecs::jpeg::JpegEncoder};
use reclip_core::library::{Clip, RenameTarget, previews};
use reclip_media::{Frame, TrackMix, waveform_bins};

pub const CARD_WIDTH: u32 = 416;
pub const CELL_WIDTH: u32 = 176;
const COLUMNS: usize = 4;
const ROWS: usize = 3;
pub const CELLS: usize = COLUMNS * ROWS;

pub const LIMITS: [u32; 5] = [0, 64, 128, 256, 512];
const DEFAULT_MB: u32 = 128;
const MB: u64 = 1_000_000;
// Bound directory scans and index memory even for tiny files.
const MAX_FILES: usize = 12_288;
const MAX_ENTRY: u64 = 2 * 1024 * 1024;
const MAGIC: &[u8; 4] = b"RCP1";
const HEADER: usize = 16;
const BUDGET: &str = "limit";
const PARTS: [&str; 3] = previews::PARTS;

/// Under CPU contention the scheduler should favor both the game and
/// foreground playback. Applies only to the gallery's own decoder workers.
pub fn lower_priority() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        // SAFETY: The pseudo-handle refers to the calling thread.
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
    }
}

#[derive(Clone, Default)]
pub struct Cache(Arc<State>);

#[derive(Default)]
struct State {
    root: Option<PathBuf>,
    limit: AtomicU32,
    generation: AtomicU64,
    folder: Mutex<Option<Arc<Folder>>>,
    // Only workers wait on this lock. Decoding, JPEG compression and file
    // reads never wait for one another. Publication and eviction are serialized.
    index: Mutex<Option<Index>>,
}

#[derive(Clone)]
struct Folder {
    path: PathBuf,
    id: u64,
}

pub struct Maintenance {
    cache: Cache,
    folder: Arc<Folder>,
    keep: HashSet<u64>,
    generation: u64,
}

struct Index {
    entries: HashMap<String, (SystemTime, u64)>,
    bytes: u64,
}

fn parts(name: &str) -> Option<(u64, u64)> {
    let (stem, part) = name.rsplit_once('.')?;
    let (dir, id) = stem.split_once('-')?;
    if !PARTS.contains(&part)
        || dir.len() != 16
        || id.len() != 16
        || !dir.bytes().chain(id.bytes()).all(|c| c.is_ascii_hexdigit())
    {
        return None;
    }
    Some((
        u64::from_str_radix(dir, 16).ok()?,
        u64::from_str_radix(id, 16).ok()?,
    ))
}

impl Index {
    fn scan(root: &Path) -> io::Result<Self> {
        let mut index = Self {
            entries: HashMap::new(),
            bytes: 0,
        };
        for file in fs::read_dir(root)? {
            let file = file?;
            let Some(name) = file.file_name().into_string().ok() else {
                continue;
            };
            let meta = match file.metadata() {
                Ok(meta) => meta,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            if !meta.is_file() {
                continue;
            }
            if parts(&name).is_some() {
                index.insert(
                    name,
                    meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    meta.len(),
                );
            } else if let Some(random) = name
                .strip_prefix(".writing-")
                .and_then(|s| s.strip_suffix(".tmp"))
                && random.len() == 6
                && random.bytes().all(|c| c.is_ascii_alphanumeric())
            {
                // A previous gallery may have quit in the middle of a write.
                if let Err(e) = fs::remove_file(file.path())
                    && e.kind() != io::ErrorKind::NotFound
                {
                    return Err(e);
                }
            }
        }
        Ok(index)
    }

    fn insert(&mut self, name: String, time: SystemTime, bytes: u64) {
        if let Some((_, previous)) = self.entries.insert(name, (time, bytes)) {
            self.bytes -= previous;
        }
        self.bytes = self.bytes.saturating_add(bytes);
    }

    fn forget(&mut self, root: &Path, key: &str) -> io::Result<()> {
        match fs::remove_file(root.join(key)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        if let Some((_, len)) = self.entries.remove(key) {
            self.bytes -= len;
        }
        Ok(())
    }

    fn trim(&mut self, root: &Path, budget: u64) -> io::Result<()> {
        if budget != 0 && self.bytes <= budget && self.entries.len() <= MAX_FILES {
            return Ok(());
        }
        // Leave headroom so a full cache doesn't need a sort on every save.
        let mut oldest: Vec<_> = self
            .entries
            .iter()
            .map(|(k, &(age, _))| (age, k.clone()))
            .collect();
        oldest.sort_unstable();
        let mut result = Ok(());
        for (_, key) in oldest {
            if budget > 0
                && self.bytes <= budget * 9 / 10
                && self.entries.len() <= MAX_FILES * 9 / 10
            {
                break;
            }
            if let Err(e) = self.forget(root, &key) {
                result = Err(e);
            }
        }
        result
    }
}

fn atomic_write(root: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    let mut temp = tempfile::Builder::new()
        .prefix(".writing-")
        .rand_bytes(6)
        .suffix(".tmp")
        .tempfile_in(root)?;
    temp.write_all(data)?;
    temp.persist(root.join(name))?;
    Ok(())
}

fn checksum(key: &str, body: &[u8]) -> [u8; 4] {
    let mut hash = crc32fast::Hasher::new();
    hash.update(key.as_bytes());
    hash.update(body);
    hash.finalize().to_le_bytes()
}

// An older gallery may still be finishing an export after the recorder
// restarts. Serialize publication with scans and settings changes across
// processes. Cache hits never take this lock.
fn writer_lock(root: &Path) -> io::Result<File> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("writer.lock"))?;
    file.try_lock()?;
    Ok(file)
}

// One tiny preference before the window opens. A damaged preference
// is treated as Off. Never guess that a disabled cache should run.
fn preference(root: &Path) -> (u32, u64) {
    let path = root.join(BUDGET);
    match path.symlink_metadata() {
        Ok(m) if m.is_file() && m.len() == 12 && previews::plain_directory(root) => {
            let mut data = [0; 12];
            if File::open(path)
                .and_then(|mut f| f.read_exact(&mut data))
                .is_err()
            {
                return (0, 0);
            }
            let limit = u32::from_le_bytes(data[..4].try_into().unwrap());
            let generation = u64::from_le_bytes(data[4..].try_into().unwrap());
            (if LIMITS.contains(&limit) { limit } else { 0 }, generation)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (DEFAULT_MB, 0),
        _ => (0, 0),
    }
}

impl Cache {
    pub fn local() -> Self {
        previews::directory().map(Self::at).unwrap_or_default()
    }

    pub(super) fn at(root: PathBuf) -> Self {
        let (limit, generation) = preference(&root);
        Self(Arc::new(State {
            root: Some(root),
            limit: limit.into(),
            generation: generation.into(),
            ..State::default()
        }))
    }

    pub fn limit(&self) -> u32 {
        self.0.limit.load(Ordering::Acquire)
    }

    /// Settings may read a ready count. Never wait for the disk or a purge.
    pub fn bytes(&self) -> Option<u64> {
        self.0.index.try_lock().ok()?.as_ref().map(|i| i.bytes)
    }

    fn budget(&self) -> u64 {
        u64::from(self.limit()) * MB
    }

    fn root(&self) -> io::Result<&Path> {
        let root = self.0.root.as_deref().ok_or(io::ErrorKind::NotFound)?;
        fs::create_dir_all(root)?;
        if !previews::plain_directory(root) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(root)
    }

    /// Called with the in-process index locked. A different gallery's Clear
    /// invalidates earlier jobs even if the disk limit stayed the same.
    fn writer(&self, root: &Path, index: &mut Option<Index>) -> io::Result<File> {
        let lock = writer_lock(root)?;
        let (limit, generation) = preference(root);
        if generation != self.0.generation.load(Ordering::Acquire) || limit != self.limit() {
            self.0.limit.store(limit, Ordering::Release);
            self.0.generation.store(generation, Ordering::Release);
            *index = None;
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok(lock)
    }

    /// Set a persistent limit, or leave the preference alone and clear all
    /// previews. In-flight work may still display its result, but cannot
    /// recreate a file after the clear.
    pub fn configure(&self, limit: Option<u32>) -> io::Result<()> {
        let mut index = self.0.index.lock().unwrap();
        let root = self.root()?;
        let _writer = writer_lock(root)?;
        let (previous, generation) = preference(root);
        let next = limit.unwrap_or(previous);
        if !LIMITS.contains(&next) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let generation = generation.wrapping_add(1);
        let mut data = [0; 12];
        data[..4].copy_from_slice(&next.to_le_bytes());
        data[4..].copy_from_slice(&generation.to_le_bytes());
        atomic_write(root, BUDGET, &data)?;
        self.0.limit.store(next, Ordering::Release);
        let result = Index::scan(root).and_then(|fresh| {
            index
                .insert(fresh)
                .trim(root, if limit.is_some() { self.budget() } else { 0 })
        });
        // Invalidate even workers that started during cleanup, before
        // allowing any of them to publish under the index lock.
        self.0.generation.store(generation, Ordering::Release);
        result
    }

    /// Only pass an unfiltered, successful directory scan. Other folders may
    /// be offline. Their previews remain subject to the same global budget.
    pub fn maintenance(&self, path: &Path, clips: &[Clip]) -> Maintenance {
        let folder = Arc::new(Folder {
            path: path.to_owned(),
            id: previews::folder_id(path),
        });
        *self.0.folder.lock().unwrap() = Some(folder.clone());
        let generation = self.0.generation.load(Ordering::Acquire);
        let keep = if self.limit() != 0 {
            clips.iter().map(previews::id).collect()
        } else {
            HashSet::new()
        };
        Maintenance {
            cache: self.clone(),
            folder,
            keep,
            generation,
        }
    }

    /// Only a checked in-app move can transfer previews. Hold the compressed
    /// bytes while the library renames the video and discards its old keys.
    /// A failed move leaves the cache intact. A cache miss never fails a move.
    pub fn rename(&self, target: RenameTarget, stem: &str) -> io::Result<Clip> {
        let old = target.original().clone();
        let source = self.entry(&old);
        let saved = PARTS.map(|part| source.load(part));
        let new = target.rename(stem)?;
        if old.path == new.path || !source.enabled() {
            return Ok(new);
        }
        // Retire any pending sweep that still knows the previous name.
        if let Some(folder) = self.0.folder.lock().unwrap().as_mut()
            && folder.id == source.folder
        {
            *folder = Arc::new((**folder).clone());
        }
        if let Some(index) = self.0.index.lock().unwrap().as_mut()
            && let Some(root) = self
                .0
                .root
                .as_deref()
                .filter(|p| previews::plain_directory(p))
        {
            for part in PARTS {
                let _ = index.forget(root, &source.name(part));
            }
        }
        // Keep the original generation so a concurrent Clear always wins.
        let destination = Entry {
            clip: &new,
            ..source
        };
        for (part, data) in PARTS.into_iter().zip(saved) {
            if let Some((duration, data)) = data {
                let _ = destination.save(part, duration, data);
            }
        }
        Ok(new)
    }

    pub fn entry<'a>(&'a self, clip: &'a Clip) -> Entry<'a> {
        let parent = clip.path.parent().unwrap_or(Path::new(""));
        let known = self
            .0
            .folder
            .lock()
            .unwrap()
            .as_ref()
            .filter(|f| f.path == parent)
            .map(|f| f.id);
        Entry {
            cache: self,
            clip,
            folder: known.unwrap_or_else(|| previews::folder_id(parent)),
            generation: self.0.generation.load(Ordering::Acquire),
        }
    }
}

impl Maintenance {
    pub fn run(self) {
        let state = &self.cache.0;
        let current = || {
            state.generation.load(Ordering::Acquire) == self.generation
                && state
                    .folder
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|f| Arc::ptr_eq(f, &self.folder))
        };
        let Some(root) = self
            .cache
            .0
            .root
            .as_deref()
            .filter(|p| previews::plain_directory(p))
        else {
            return;
        };
        let mut guard = state.index.lock().unwrap();
        if !current() {
            return;
        }
        let Ok(_writer) = self.cache.writer(root, &mut guard) else {
            return;
        };
        if guard.is_none() {
            *guard = Index::scan(root).ok();
        }
        let Some(index) = guard.as_mut() else { return };
        let _ = index.trim(root, self.cache.budget());
        if index.entries.is_empty() {
            return;
        }
        let dir = self.folder.id;
        let stale: Vec<_> = index
            .entries
            .keys()
            .filter(|key| {
                parts(key).is_some_and(|(folder, id)| dir == folder && !self.keep.contains(&id))
            })
            .cloned()
            .collect();
        for key in stale {
            if !current() {
                break;
            }
            let _ = index.forget(root, &key);
        }
    }
}

pub struct Entry<'a> {
    cache: &'a Cache,
    clip: &'a Clip,
    folder: u64,
    generation: u64,
}

impl Entry<'_> {
    pub fn enabled(&self) -> bool {
        self.cache.limit() != 0
            && self.generation == self.cache.0.generation.load(Ordering::Acquire)
    }

    fn name(&self, part: &str) -> String {
        format!("{}.{part}", previews::stem(self.folder, self.clip))
    }

    // Header: version, CRC32 covering duration and payload, duration in ms.
    // Bad/missing data simply falls back to decoding the original.
    fn load(&self, part: &str) -> Option<(u64, Vec<u8>)> {
        if !self.enabled() {
            return None;
        }
        let root = self.cache.0.root.as_deref()?;
        if !previews::plain_directory(root) {
            return None;
        }
        let key = self.name(part);
        let path = root.join(&key);
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file()
            || !(HEADER as u64..=MAX_ENTRY).contains(&meta.len())
            || !self.clip.unchanged()
        {
            return None;
        }
        let mut data = Vec::with_capacity(meta.len() as usize);
        File::open(path)
            .ok()?
            .take(MAX_ENTRY + 1)
            .read_to_end(&mut data)
            .ok()?;
        let header = data.get(..HEADER)?;
        if data.len() as u64 != meta.len()
            || &header[..4] != MAGIC
            || header[4..8] != checksum(&key, &data[8..])
        {
            return None;
        }
        let duration = u64::from_le_bytes(header[8..16].try_into().ok()?);
        if duration == 0 {
            return None;
        }
        if let Ok(mut guard) = self.cache.0.index.try_lock()
            && let Some(item) = guard.as_mut().and_then(|i| i.entries.get_mut(&key))
        {
            item.0 = SystemTime::now();
        }
        Some((duration, data))
    }

    fn save(&self, part: &str, duration: u64, mut data: Vec<u8>) -> io::Result<bool> {
        if !self.enabled()
            || duration == 0
            || data.len() as u64 > MAX_ENTRY
            || !self.clip.unchanged()
        {
            return Ok(false);
        }
        data[..4].copy_from_slice(MAGIC);
        data[8..HEADER].copy_from_slice(&duration.to_le_bytes());
        let key = self.name(part);
        let sum = checksum(&key, &data[8..]);
        data[4..8].copy_from_slice(&sum);
        let mut guard = self.cache.0.index.lock().unwrap();
        if !self.enabled() {
            return Ok(false);
        }
        let root = self.cache.root()?;
        let writer = self.cache.writer(root, &mut guard)?;
        if guard.is_none() {
            *guard = Some(Index::scan(root)?);
        }
        let index = guard.as_mut().unwrap();
        atomic_write(root, &key, &data)?;
        index.insert(key.clone(), SystemTime::now(), data.len() as u64);
        let trimmed = index.trim(root, self.cache.budget());
        drop(writer);
        drop(guard);
        // A delete or rename may have won the race during publication.
        if !self.clip.unchanged() {
            if let Some(index) = self.cache.0.index.lock().unwrap().as_mut() {
                index.forget(root, &key)?;
            }
            return Ok(false);
        }
        trimmed.map(|()| true)
    }

    pub fn card(&self) -> Option<(Frame, u64)> {
        let (duration, data) = self.load(PARTS[0])?;
        let mut images = decode(&data[HEADER..], CARD_WIDTH, 1, 1)?;
        Some((images.pop()?, duration))
    }

    // Warming an existing save shouldn't allocate pixels or decode JPEGs.
    pub fn saved_duration(&self) -> Option<u64> {
        self.load(PARTS[0]).map(|(ms, _)| ms)
    }

    pub fn has_strip(&self, duration: u64) -> bool {
        self.load(PARTS[1]).is_some_and(|(ms, _)| ms == duration)
    }

    pub fn save_card(&self, frame: &Frame, duration: u64) -> bool {
        self.enabled() && Sheet::card(frame).is_some_and(|sheet| self.save_poster(sheet, duration))
    }

    pub fn save_poster(&self, sheet: Sheet, duration: u64) -> bool {
        self.save_sheet(PARTS[0], duration, sheet)
    }

    pub fn strip(&self, duration: u64) -> Option<Vec<Frame>> {
        let (saved, data) = self.load(PARTS[1])?;
        if saved != duration {
            return None;
        }
        decode(&data[HEADER..], CELL_WIDTH, COLUMNS, ROWS)
    }

    pub fn save_strip(&self, sheet: Sheet, duration: u64) {
        if sheet.filled.count_ones() as usize == CELLS {
            self.save_sheet(PARTS[1], duration, sheet);
        }
    }

    fn save_sheet(&self, part: &str, duration: u64, sheet: Sheet) -> bool {
        if !self.enabled() {
            return false;
        }
        let mut data = vec![0; HEADER];
        if JpegEncoder::new_with_quality(&mut data, 80)
            .encode(
                &sheet.rgb,
                sheet.width as u32,
                sheet.height as u32,
                ExtendedColorType::Rgb8,
            )
            .is_ok()
        {
            return self.save(part, duration, data).unwrap_or(false);
        }
        false
    }

    pub fn peaks(&self, duration: u64, mix: TrackMix) -> Option<Vec<u8>> {
        let (saved, mut data) = self.load(PARTS[2])?;
        if duration != saved
            || data.len() != HEADER + 3 + waveform_bins(duration)
            || data[HEADER..HEADER + 3] != levels(mix)
        {
            return None;
        }
        data.drain(..HEADER + 3);
        Some(data)
    }

    pub fn save_peaks(&self, duration: u64, mix: TrackMix, peaks: &[u8]) {
        if self.enabled() && peaks.len() == waveform_bins(duration) {
            let mut data = vec![0; HEADER];
            data.extend_from_slice(&levels(mix));
            data.extend_from_slice(peaks);
            let _ = self.save(PARTS[2], duration, data);
        }
    }
}

fn levels(mix: TrackMix) -> [u8; 3] {
    [mix.game, mix.mic, mix.apps.unwrap_or(u8::MAX)]
}

/// One JPEG per whole timeline. Pack each frame as it arrives, without
/// keeping another set of GPUI images or a reader alive across clip changes.
pub struct Sheet {
    width: usize,
    height: usize,
    cols: usize,
    rows: usize,
    rgb: Vec<u8>,
    filled: u16,
}

impl Sheet {
    pub fn card(frame: &Frame) -> Option<Self> {
        Self::new(0, frame, 1, 1)
    }

    pub fn start(index: usize, frame: &Frame) -> Option<Self> {
        Self::new(index, frame, COLUMNS, ROWS)
    }

    fn new(index: usize, frame: &Frame, cols: usize, rows: usize) -> Option<Self> {
        let width = frame.width as usize * cols;
        let height = frame.height as usize * rows;
        let max = if cols == 1 { CARD_WIDTH } else { CELL_WIDTH };
        if !(2..=max).contains(&frame.width) || !(2..=max * 2).contains(&frame.height) {
            return None;
        }
        let mut sheet = Self {
            width,
            height,
            cols,
            rows,
            rgb: vec![0; width * height * 3],
            filled: 0,
        };
        sheet.put(index, frame);
        (sheet.filled != 0).then_some(sheet)
    }

    pub fn put(&mut self, index: usize, frame: &Frame) {
        let (w, h) = (frame.width as usize, frame.height as usize);
        if index >= self.cols * self.rows
            || w * self.cols != self.width
            || h * self.rows != self.height
            || frame.bgra.len() != w * h * 4
        {
            return;
        }
        let left = index % self.cols * w;
        let top = index / self.cols * h;
        for (y, row) in frame.bgra.chunks_exact(w * 4).enumerate() {
            let start = ((top + y) * self.width + left) * 3;
            for (&[b, g, r, _], rgb) in row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(self.rgb[start..start + w * 3].as_chunks_mut::<3>().0)
            {
                *rgb = [r, g, b];
            }
        }
        self.filled |= 1 << index;
    }

    /// Also used to reveal a partially prepared replay when it is opened.
    /// A missing seek must leave a gap at exactly that time.
    pub fn frames(&self) -> impl Iterator<Item = (usize, Frame)> + '_ {
        let (w, h) = (self.width / self.cols, self.height / self.rows);
        (0..self.cols * self.rows)
            .filter(|i| self.filled & (1 << i) != 0)
            .map(move |index| {
                let mut bgra = Vec::with_capacity(w * h * 4);
                let left = index % self.cols * w;
                let top = index / self.cols * h;
                for y in top..top + h {
                    let start = (y * self.width + left) * 3;
                    for &[r, g, b] in self.rgb[start..start + w * 3].as_chunks::<3>().0 {
                        bgra.extend_from_slice(&[b, g, r, 255]);
                    }
                }
                (
                    index,
                    Frame {
                        width: w as u32,
                        height: h as u32,
                        bgra,
                    },
                )
            })
    }
}

fn decode(bytes: &[u8], max: u32, cols: usize, rows: usize) -> Option<Vec<Frame>> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg);
    let mut limits = Limits::default();
    limits.max_image_width = Some(max * cols as u32);
    limits.max_image_height = Some(2 * max * rows as u32);
    limits.max_alloc = Some(8 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.into_rgb8();
    let (wide, tall) = (image.width() as usize, image.height() as usize);
    let (w, h) = (wide / cols, tall / rows);
    if w < 2 || h < 2 || wide != w * cols || tall != h * rows {
        return None;
    }
    let sheet = Sheet {
        width: wide,
        height: tall,
        cols,
        rows,
        rgb: image.into_raw(),
        filled: u16::MAX,
    };
    Some(sheet.frames().map(|(_, frame)| frame).collect())
}

#[cfg(test)]
mod tests;
