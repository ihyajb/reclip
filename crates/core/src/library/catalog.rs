//! Library metadata stays in the user's local app data. Only a recorder save
//! can issue a receipt. A date prefix or matching game name never grants
//! permission to recycle an MP4.
use super::{Clip, ClipIdentity, RecycleTarget, published, scan};
use directories::BaseDirs;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, TryLockError},
    io::{self, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

pub const GB: u64 = 1_000_000_000;
pub const MAX_GB: u32 = 9999;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Receipt {
    volume: u64,
    id: [u8; 16],
}

/// Keep a read handle on the MP4 the writer actually finished. Publication
/// changes its name. A path alone cannot authorize a future recycle.
pub struct Recording {
    file: File,
    receipt: Option<Receipt>,
    bytes: u64,
    modified: SystemTime,
}

impl Recording {
    /// Called while the muxer's own handle is still open. Use a separate
    /// read-only handle so Windows can finalize timestamps on writer close.
    pub fn staged(writer: File, path: &Path) -> io::Result<Self> {
        // A volume without file IDs still supports labels and favorites.
        // It cannot supply a cleanup receipt.
        let receipt = Receipt::from_file(&writer).ok();
        let file = File::open(path)?;
        if Receipt::from_file(&file).ok() != receipt {
            return Err(invalid("The staged recording changed"));
        }
        let bytes = writer.metadata()?.len();
        drop(writer);
        let modified = file.metadata()?.modified()?;
        Ok(Self {
            file,
            receipt,
            bytes,
            modified,
        })
    }
}

impl Receipt {
    #[cfg(windows)]
    fn directory(path: &Path) -> io::Result<Self> {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO, FILE_READ_ATTRIBUTES, FileIdInfo,
                GetFileInformationByHandleEx,
            },
        };
        super::recycle::check_drive(path)?;
        let folder = File::options()
            .access_mode(FILE_READ_ATTRIBUTES.0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(path)?;
        let mut id = FILE_ID_INFO::default();
        // Both the directory handle and the correctly sized output live through this call.
        unsafe {
            GetFileInformationByHandleEx(
                HANDLE(folder.as_raw_handle()),
                FileIdInfo,
                (&raw mut id).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )?;
        }
        Ok(Self {
            volume: id.VolumeSerialNumber,
            id: id.FileId.Identifier,
        })
    }

    #[cfg(unix)]
    fn directory(path: &Path) -> io::Result<Self> {
        Self::from_file(&File::open(path)?)
    }

    fn from_file(file: &File) -> io::Result<Self> {
        #[cfg(windows)]
        {
            let id = super::recycle::file_id(file)?;
            Ok(Self {
                volume: id.VolumeSerialNumber,
                id: id.FileId.Identifier,
            })
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = file.metadata()?;
            Ok(Self {
                volume: meta.dev(),
                id: u128::from(meta.ino()).to_le_bytes(),
            })
        }
    }

    #[cfg(windows)]
    fn read(clip: &Clip) -> io::Result<Self> {
        let id = super::recycle::identity(&clip.path)?;
        Ok(Self {
            volume: id.VolumeSerialNumber,
            id: id.FileId.Identifier,
        })
    }

    #[cfg(unix)]
    fn read(clip: &Clip) -> io::Result<Self> {
        let id = clip
            .identity
            .ok_or_else(|| invalid("Missing file identity"))?;
        Ok(Self {
            volume: id.device,
            id: u128::from(id.inode).to_le_bytes(),
        })
    }

    fn matches(&self, target: &RecycleTarget) -> bool {
        #[cfg(windows)]
        {
            target.id.VolumeSerialNumber == self.volume && target.id.FileId.Identifier == self.id
        }
        #[cfg(unix)]
        {
            Self::read(&target.clip).is_ok_and(|id| id == *self)
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Entry {
    identity: ClipIdentity,
    modified: SystemTime,
    bytes: u64,
    game: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recording_time: Option<String>,
    favorite: bool,
    receipt: Option<Receipt>,
}

impl Entry {
    fn new(clip: &Clip) -> io::Result<Self> {
        Ok(Self {
            identity: clip
                .identity
                .ok_or_else(|| invalid("Missing file identity"))?,
            bytes: clip.bytes,
            modified: clip.modified,
            game: None,
            recording_time: None,
            favorite: false,
            receipt: None,
        })
    }

    fn matches(&self, clip: &Clip) -> bool {
        self.bytes == clip.bytes
            && self.modified == clip.modified
            && Some(self.identity) == clip.identity
    }
}

#[derive(Default, Serialize, Deserialize)]
pub struct Catalog {
    version: u8,
    #[serde(rename = "folder")]
    directory: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder_id: Option<Receipt>,
    #[serde(skip)]
    cleanup_unavailable: bool,
    #[serde(skip)]
    replaced: bool,
    // Keep matching the spelling used by the current directory scan.
    #[serde(skip)]
    folder: PathBuf,
    limit_gb: Option<u32>,
    files: BTreeMap<String, Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pruned_through: Option<String>,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub total: u64,
    pub favorites: usize,
    pub replays: usize,
    pub replay_bytes: u64,
}

#[derive(Default)]
pub struct Plan<'a> {
    /// Oldest first. The newest unprotected recording is never a candidate.
    pub clips: Vec<&'a Clip>,
    pub bytes: u64,
    pub remaining: u64,
}

fn key(clip: &Clip) -> io::Result<&str> {
    clip.path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| invalid("The clip needs a valid Unicode filename"))
}

impl Catalog {
    fn entry(&self, clip: &Clip) -> Option<&Entry> {
        if clip.path.parent()? != self.folder {
            return None;
        }
        self.files
            .get(key(clip).ok()?)
            .filter(|record| record.matches(clip))
    }

    pub fn favorite(&self, clip: &Clip) -> bool {
        self.entry(clip).is_some_and(|entry| entry.favorite)
    }

    pub fn recording_time(&self, clip: &Clip) -> Option<&str> {
        self.entry(clip)?.recording_time.as_deref()
    }

    pub fn game(&self, clip: &Clip) -> Option<&str> {
        self.entry(clip)?.game.as_deref()
    }

    pub fn eligible(&self, clip: &Clip) -> bool {
        !self.cleanup_unavailable
            && self
                .entry(clip)
                .is_some_and(|entry| entry.receipt.is_some() && !entry.favorite)
    }

    pub fn cleanup_available(&self) -> bool {
        !self.cleanup_unavailable
    }

    /// The limit was set for another folder at the same path.
    pub fn folder_replaced(&self) -> bool {
        self.replaced
    }

    /// The preference survives temporary loss of the clips drive.
    pub fn configured_limit_gb(&self) -> Option<u32> {
        self.limit_gb
    }

    pub fn limit_gb(&self) -> Option<u32> {
        self.configured_limit_gb()
            .filter(|_| self.cleanup_available())
    }

    // A missing entry cannot be recycled. This upper bound lets a gallery
    // close or tray save skip the directory walk when the folder is in budget.
    fn may_need_cleanup(&self, limit: u64) -> bool {
        let mut bytes = 0u64;
        let mut count = 0;
        for file in self
            .files
            .values()
            .filter(|f| f.receipt.is_some() && !f.favorite)
        {
            count += 1;
            bytes = bytes.saturating_add(file.bytes);
            if count > 1 && bytes > limit {
                return true;
            }
        }
        false
    }

    pub fn usage(&self, clips: &[Clip]) -> Usage {
        let mut usage = Usage::default();
        for clip in clips {
            usage.total = usage.total.saturating_add(clip.bytes);
            if let Some(entry) = self.entry(clip) {
                if entry.favorite {
                    usage.favorites += 1;
                } else if !self.cleanup_unavailable && entry.receipt.is_some() {
                    usage.replays += 1;
                    usage.replay_bytes = usage.replay_bytes.saturating_add(clip.bytes);
                }
            }
        }
        usage
    }

    /// The directory scan is independent of the current gallery filter or
    /// sort order. A manual rename removes a receipt but keeps the game label.
    pub fn plan<'a>(&self, newest_first: &'a [Clip], limit_gb: u32) -> Plan<'a> {
        let limit = if (1..=MAX_GB).contains(&limit_gb) {
            u64::from(limit_gb) * GB
        } else {
            u64::MAX
        };
        self.plan_bytes(newest_first, limit)
    }

    fn plan_bytes<'a>(&self, newest_first: &'a [Clip], limit: u64) -> Plan<'a> {
        let mut result = Plan {
            remaining: self.usage(newest_first).replay_bytes,
            ..Plan::default()
        };
        if result.remaining <= limit {
            return result;
        }
        let mut eligible = newest_first.iter().filter(|c| self.eligible(c));
        eligible.next();
        for clip in eligible.rev() {
            if result.remaining <= limit {
                break;
            }
            result.clips.push(clip);
            result.bytes = result.bytes.saturating_add(clip.bytes);
            result.remaining = result.remaining.saturating_sub(clip.bytes);
        }
        result
    }

    // Amortize stale metadata removal. Never probe thousands of clip paths
    // while holding the catalog write lock for a single replay.
    fn prune_batch(&mut self) {
        use std::ops::Bound::{Excluded, Unbounded};
        if self.files.len() < 512 {
            return;
        }
        let start = self.pruned_through.as_deref().map_or(Unbounded, Excluded);
        let mut entries = self.files.range::<str, _>((start, Unbounded));
        let batch: Vec<_> = entries
            .by_ref()
            .take(4)
            .map(|(name, _)| name.clone())
            .collect();
        self.pruned_through = entries.next().and_then(|_| batch.last().cloned());
        for name in batch {
            let path = self.folder.join(&name);
            if path.parent() != Some(self.folder.as_path())
                || matches!(fs::symlink_metadata(&path), Err(e) if e.kind() == io::ErrorKind::NotFound)
            {
                self.files.remove(&name);
            }
        }
    }

    fn keep_entry(&mut self, clip: &Clip) -> io::Result<&mut Entry> {
        let item = self
            .files
            .entry(key(clip)?.to_owned())
            .or_insert(Entry::new(clip)?);
        if !item.matches(clip) {
            *item = Entry::new(clip)?;
        }
        Ok(item)
    }
}

// RecycleTarget checks each ancestor again immediately before the move.
// Check the folder route once here, so Storage cannot enable a limit on a
// junction or link that the worker will always have to reject.
fn direct_route(folder: &Path) -> bool {
    if folder
        .components()
        .any(|part| part == std::path::Component::ParentDir)
    {
        return false;
    }
    folder.ancestors().all(|path| {
        fs::symlink_metadata(path).is_ok_and(|m| {
            #[cfg(windows)]
            {
                !super::recycle::is_reparse_point(&m)
            }
            #[cfg(not(windows))]
            {
                !m.is_symlink()
            }
        })
    })
}

#[cfg(windows)]
pub(super) fn dos_key(path: &Path) -> io::Result<PathBuf> {
    use windows::Win32::Storage::FileSystem::GetLongPathNameW;
    use windows_core::HSTRING;
    let text = path
        .to_str()
        .ok_or_else(|| invalid("The folder needs a valid Unicode name"))?;
    // canonicalize returns verbatim paths. Use the same DOS key when the
    // drive is offline, and expand any remaining short (8.3) components.
    let dos = text
        .strip_prefix(r"\\?\")
        .filter(|s| s.as_bytes().get(1) == Some(&b':'))
        .unwrap_or(text);
    if dos.contains('~') {
        let input = HSTRING::from(dos);
        // SAFETY: The zero-terminated input lives through both calls. The
        // second call receives the exact number of available UTF-16 units.
        let count = unsafe { GetLongPathNameW(&input, None) };
        if count > 0 {
            let mut long = vec![0u16; count as usize];
            let written = unsafe { GetLongPathNameW(&input, Some(&mut long)) };
            if written > 0 && written < count {
                let name = String::from_utf16(&long[..written as usize])
                    .map_err(|_| invalid("The folder needs a valid Unicode name"))?;
                return Ok(PathBuf::from(name.to_uppercase()));
            }
        }
    }
    Ok(PathBuf::from(dos.to_uppercase()))
}

/// One atomic file per clips folder. The path checksum only selects a
/// location. The full path and schema version must also match on every load.
pub struct Store {
    directory: PathBuf,
    folder_id: Option<Receipt>,
    linked_route: bool,
    folder: PathBuf,
    path: PathBuf,
}

impl Store {
    pub fn for_folder(folder: &Path) -> io::Result<Self> {
        let base = BaseDirs::new().ok_or_else(|| invalid("Cannot locate your library settings"))?;
        Self::at(
            folder,
            &base.data_local_dir().join("Reclip").join("libraries"),
        )
    }

    fn at(folder: &Path, root: &Path) -> io::Result<Self> {
        if !folder.is_absolute() {
            return Err(invalid("Choose an absolute path for clips"));
        }
        // All live routes to one folder share favorites, receipts and locks.
        // Preserve ordinary path keys if the drive is temporarily unavailable.
        // Alias resolution never grants permission to recycle through a link.
        let folder_id = Receipt::directory(folder).ok();
        let resolved = folder_id.and_then(|_| fs::canonicalize(folder).ok());
        let linked_route = resolved.is_none() || !direct_route(folder);
        let directory = match resolved {
            Some(path) => path,
            None => std::path::absolute(folder)?,
        };
        #[cfg(windows)]
        let directory = dos_key(&directory)?;
        let directory: PathBuf = directory.components().collect();
        let hash = directory
            .as_os_str()
            .as_encoded_bytes()
            .iter()
            .fold(0xcbf29ce484222325_u64, |h, b| {
                (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)
            });
        Ok(Self {
            directory,
            folder_id,
            linked_route,
            folder: folder.to_path_buf(),
            path: root.join(format!("{hash:016x}.json")),
        })
    }

    pub fn load(&self) -> io::Result<Catalog> {
        // An open reader can otherwise prevent atomic replacement on Windows.
        let _lock = self.lock("lock", File::try_lock_shared)?;
        self.read()
    }

    fn read(&self) -> io::Result<Catalog> {
        let file = match File::open(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(Catalog {
                    version: 1,
                    directory: self.directory.clone(),
                    folder_id: self.folder_id,
                    cleanup_unavailable: self.folder_id.is_none() || self.linked_route,
                    folder: self.folder.clone(),
                    ..Default::default()
                });
            }
            Err(e) => return Err(e),
        };
        let mut catalog: Catalog = serde_json::from_reader(BufReader::new(file))
            .map_err(|_| invalid("Cannot read the library settings for this folder"))?;
        if catalog.version != 1
            || catalog.directory != self.directory
            || catalog.limit_gb.is_some_and(|n| !(1..=MAX_GB).contains(&n))
        {
            return Err(invalid(
                "These library settings don't match the clips folder or version",
            ));
        }
        self.match_folder(&mut catalog);
        catalog.folder.clone_from(&self.folder);
        Ok(catalog)
    }

    /// A different folder at the same path can be another drive, or the same
    /// one made again. Labels and stars are checked per file and keep working.
    /// A limit set for the old folder never applies to the new one. Keep it
    /// paused, in case the old folder returns, until the user turns it off.
    fn match_folder(&self, catalog: &mut Catalog) {
        let replaced = matches!(
            (catalog.folder_id, self.folder_id),
            (Some(stored), Some(current)) if stored != current
        );
        let paused = replaced && catalog.limit_gb.is_some();
        catalog.replaced = paused;
        if replaced && !paused {
            for entry in catalog.files.values_mut() {
                entry.receipt = None;
            }
        }
        if !paused {
            catalog.folder_id = self.folder_id.or(catalog.folder_id);
        }
        catalog.cleanup_unavailable = paused || self.folder_id.is_none() || self.linked_route;
    }

    fn parent(&self) -> io::Result<&Path> {
        self.path
            .parent()
            .ok_or_else(|| invalid("Missing library folder"))
    }

    // Lock stable siblings, not the JSON file that gets atomically replaced.
    // Never block the next replay indefinitely if another process hangs.
    fn lock(
        &self,
        extension: &str,
        acquire: fn(&File) -> Result<(), TryLockError>,
    ) -> io::Result<File> {
        fs::create_dir_all(self.parent()?)?;
        let file = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.path.with_extension(extension))?;
        let start = Instant::now();
        loop {
            match acquire(&file) {
                Ok(()) => return Ok(file),
                Err(TryLockError::Error(error)) => return Err(error),
                Err(TryLockError::WouldBlock) if start.elapsed() < Duration::from_millis(500) => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "The library is busy. Please try again.",
                    ));
                }
            }
        }
    }

    // Reserve gallery edits against cleanup even across separate processes.
    // The recorder does not need this lock, so an in-flight shell operation
    // never prevents a new MP4 from being published or indexed.
    fn update(&self, change: impl FnOnce(&mut Catalog) -> io::Result<()>) -> io::Result<Catalog> {
        let _reservation = self.lock("cleanup", File::try_lock_shared)?;
        self.edit(change).map(|(catalog, ())| catalog)
    }

    fn edit<T>(
        &self,
        change: impl FnOnce(&mut Catalog) -> io::Result<T>,
    ) -> io::Result<(Catalog, T)> {
        let parent = self.parent()?;
        let _lock = self.lock("lock", File::try_lock)?;
        let mut catalog = self.read()?;
        let value = change(&mut catalog)?;
        let mut staged = tempfile::NamedTempFile::new_in(parent)?;
        {
            let mut stream = BufWriter::new(staged.as_file_mut());
            serde_json::to_writer(&mut stream, &catalog)?;
            stream.flush()?;
        }
        staged.as_file().sync_all()?;
        staged.persist(&self.path).map_err(|e| e.error)?;
        Ok((catalog, value))
    }

    fn validate(&self, clip: &Clip) -> io::Result<()> {
        if clip.path.parent() != Some(&self.folder) || !published(&clip.path) {
            return Err(invalid("Select a clip in the current folder"));
        }
        clip.check(&fs::symlink_metadata(&clip.path)?)
    }

    fn check_receipt(&self, clip: &Clip, receipt: Receipt) -> io::Result<()> {
        self.validate(clip)?;
        if Receipt::read(clip)? != receipt {
            return Err(invalid("The recording has been replaced"));
        }
        Ok(())
    }

    pub fn set_limit(&self, gb: Option<u32>) -> io::Result<Catalog> {
        if gb.is_some_and(|n| !(1..=MAX_GB).contains(&n)) {
            return Err(invalid("Choose a limit between 1 and 9999 GB"));
        }
        if gb.is_some() && (self.folder_id.is_none() || self.linked_route) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Safe cleanup is unavailable for this folder",
            ));
        }
        self.update(|c| {
            if gb.is_some() && c.replaced {
                return Err(invalid(
                    "The clips folder has been replaced. Turn off the old limit first.",
                ));
            }
            c.limit_gb = gb;
            self.match_folder(c);
            Ok(())
        })
    }

    pub fn set_favorite(&self, clip: &Clip, favorite: bool) -> io::Result<Catalog> {
        self.set_favorites(&[(clip.clone(), favorite)])
    }

    /// Commit queued stars together in input order. A stale selection must
    /// neither transfer its star to a replacement nor discard unrelated edits.
    pub fn set_favorites(&self, choices: &[(Clip, bool)]) -> io::Result<Catalog> {
        if choices.is_empty() {
            return self.load();
        }
        self.update(|c| {
            let mut applied = false;
            let mut stale = None;
            for (clip, favorite) in choices {
                let name = match self.validate(clip).and_then(|_| key(clip)) {
                    Ok(name) => name,
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::InvalidData | io::ErrorKind::NotFound
                        ) =>
                    {
                        stale = Some(e);
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                let entry = c.keep_entry(clip)?;
                entry.favorite = *favorite;
                if !favorite
                    && entry.receipt.is_none()
                    && entry.game.is_none()
                    && entry.recording_time.is_none()
                {
                    c.files.remove(name);
                }
                applied = true;
            }
            if !applied && let Some(error) = stale {
                return Err(error);
            }
            Ok(())
        })
    }

    /// Forget manually deleted files without dropping a newly saved clip
    /// that reused the same filename while the catalog was locked.
    pub fn deleted(&self, clips: &[Clip]) -> io::Result<()> {
        if clips.is_empty() || !self.path.try_exists()? {
            return Ok(());
        }
        self.update(|catalog| {
            for clip in clips {
                if catalog.entry(clip).is_some() && !clip.path.try_exists()? {
                    catalog.files.remove(key(clip)?);
                }
            }
            Ok(())
        })
        .map(drop)
    }

    pub fn renamed(&self, old: &Clip, new: &Clip, game: Option<&str>) -> io::Result<Catalog> {
        self.update(|c| {
            self.validate(new)?;
            if old.path.parent() != Some(self.folder.as_path())
                || old.modified != new.modified
                || old.bytes != new.bytes
                || old.identity != new.identity
            {
                return Err(invalid("The original clip changed during rename"));
            }
            if old.path == new.path {
                return Ok(());
            }
            let favorite = c.favorite(old) || c.favorite(new);
            let time = c
                .recording_time(old)
                .or_else(|| {
                    let prefix = old.name.get(..20)?;
                    prefix
                        .bytes()
                        .enumerate()
                        .all(|(i, b)| match i {
                            4 | 7 | 13 | 16 => b == b'-',
                            10 | 19 => b == b' ',
                            _ => b.is_ascii_digit(),
                        })
                        .then(|| &prefix[..19])
                })
                .map(str::to_owned);
            // The gallery may not have been able to read the label.
            let game = game.or_else(|| c.game(old)).map(str::to_owned);
            if c.entry(old).is_some() {
                c.files.remove(key(old)?);
            }
            let mut entry = Entry::new(new)?;
            entry.favorite = favorite;
            entry.recording_time = time;
            entry.game = game;
            c.files.insert(key(new)?.to_owned(), entry);
            Ok(())
        })
    }

    /// Called on the writer thread after publishing an original replay.
    /// Imported files, recording checks and exports never receive receipts.
    pub fn recorded(&self, path: &Path, game: &str, original: Recording) -> io::Result<bool> {
        let clip = Clip::from_entry(path.to_path_buf(), &original.file.metadata()?);
        self.edit(|c| {
            let receipt = original.receipt.filter(|_| !c.cleanup_unavailable);
            if let Some(receipt) = receipt {
                self.check_receipt(&clip, receipt)?;
            } else {
                self.validate(&clip)?;
            }
            if clip.bytes != original.bytes || clip.modified != original.modified {
                return Err(invalid("The published recording changed"));
            }
            let entry = c.keep_entry(&clip)?;
            entry.game = Some(game.to_owned());
            entry.receipt = receipt;
            c.prune_batch();
            // A directory scan is only worth doing when the tracked files
            // could exceed the chosen budget. The default does no scan.
            Ok(c.limit_gb()
                .is_some_and(|gb| c.may_need_cleanup(u64::from(gb) * GB)))
        })
        .map(|(_, dirty)| dirty)
    }

    /// Runs in the tray only. The controller cancels this worker before
    /// reopening the gallery. Never hold the catalog write lock while waiting
    /// for the shell, whose completion can depend on another process.
    pub fn cleanup(&self, cancelled: impl Fn() -> bool) -> io::Result<usize> {
        if !self.path.try_exists()? {
            return Ok(0);
        }
        self.clean_with(GB, cancelled, |target| target.recycle(None))
    }

    fn clean_with(
        &self,
        unit: u64,
        cancelled: impl Fn() -> bool,
        mut recycle: impl FnMut(RecycleTarget) -> io::Result<()>,
    ) -> io::Result<usize> {
        if cancelled() {
            return Ok(0);
        }
        let _reservation = self.lock("cleanup", File::try_lock)?;
        let catalog = self.load()?;
        let Some(limit) = catalog.limit_gb() else {
            return Ok(0);
        };
        let budget = u64::from(limit) * unit;
        if cancelled() || !catalog.may_need_cleanup(budget) {
            return Ok(0);
        }
        let files = scan(&self.folder)?;
        let plan = catalog.plan_bytes(&files, budget);
        let Some((newest, keep)) = files.iter().find_map(|clip| {
            let entry = catalog.entry(clip)?;
            (!entry.favorite).then_some((clip, entry.receipt?))
        }) else {
            return Ok(0);
        };
        let mut recycled = Vec::new();
        let mut result = Ok(());
        for clip in plan.clips {
            if cancelled() {
                break;
            }
            let Some(receipt) = catalog.entry(clip).and_then(|e| e.receipt) else {
                break;
            };
            let target = match RecycleTarget::prepare(clip.clone(), self.folder.clone()) {
                Ok(t) if receipt.matches(&t) => t,
                Ok(_) => {
                    result = Err(invalid("An older recording changed. Cleanup stopped."));
                    break;
                }
                Err(error) => {
                    result = Err(error);
                    break;
                }
            };
            // The newest file may have been moved in Explorer since the
            // scan. Do not recycle the last remaining replay from a stale plan.
            if let Err(error) = self.check_receipt(newest, keep) {
                result = Err(error);
                break;
            }
            if cancelled() {
                break;
            }
            if let Err(error) = recycle(target) {
                result = Err(error);
                break;
            }
            super::previews::discard(clip);
            recycled.push(clip);
        }
        drop(catalog);
        if !recycled.is_empty() {
            self.edit(|c| {
                for clip in &recycled {
                    if c.entry(clip).is_some() && matches!(clip.path.try_exists(), Ok(false)) {
                        c.files.remove(key(clip)?);
                    }
                }
                Ok(())
            })?;
        }
        result.map(|()| recycled.len())
    }
}

impl Store {
    /// A manually renamed source no longer has the timestamp and game in
    /// its filename. Keep its exports discoverable even after the original
    /// moves away. Never transfer favorite or automatic-cleanup status.
    pub fn label_export(&self, source: &Clip, destination: &Path) -> io::Result<()> {
        if destination == source.path {
            return Err(invalid("Choose a separate file for export"));
        }
        let clip = Clip::from_entry(
            destination.to_path_buf(),
            &fs::symlink_metadata(destination)?,
        );
        self.update(|catalog| {
            self.validate(&clip)?;
            let time = catalog
                .recording_time(source)
                .ok_or_else(|| invalid("The recording date is unavailable"))?
                .to_owned();
            let game = catalog.game(source).map(str::to_owned);
            let output = catalog.keep_entry(&clip)?;
            if output.receipt.is_some() {
                return Err(invalid("The exported file changed"));
            }
            output.recording_time = Some(time);
            output.game = game;
            Ok(())
        })
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc, time::Duration};

    fn library() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path(), &dir.path().join("catalog")).unwrap();
        (dir, store)
    }

    fn file(store: &Store, name: &str, order: u64) -> Clip {
        let path = store.folder.join(format!("{name}.mp4"));
        fs::write(&path, [1; 600]).unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000 + order))
            .unwrap();
        let meta = fs::metadata(&path).unwrap();
        Clip::from_entry(path, &meta)
    }

    fn proof(clip: &Clip) -> Recording {
        Recording::staged(File::open(&clip.path).unwrap(), &clip.path).unwrap()
    }

    #[test]
    fn exported_highlights_keep_labels_but_never_gain_ownership_or_a_star() {
        let (_dir, store) = library();
        let original = recording(&store, "2026-12-30 12-32-11 My Game", 1);
        store.set_favorite(&original, true).unwrap();
        let renamed = super::super::RenameTarget::prepare(original.clone(), store.folder.clone())
            .unwrap()
            .rename("Last corner")
            .unwrap();
        store.renamed(&original, &renamed, Some("My Game")).unwrap();
        let highlight = file(&store, "Last corner - Trim", 2);
        store.label_export(&renamed, &highlight.path).unwrap();
        let copy = file(&store, "Last corner - Trim - Export", 3);
        store.label_export(&highlight, &copy.path).unwrap();
        fs::remove_file(&renamed.path).unwrap();
        let c = store.load().unwrap();
        for clip in [&highlight, &copy] {
            assert_eq!(c.game(clip), Some("My Game"));
            assert_eq!(c.recording_time(clip), Some("2026-12-30 12-32-11"));
            assert!(!c.favorite(clip));
            assert!(!c.eligible(clip));
        }
        let replacement = recording(&store, "New replay", 4);
        assert!(store.label_export(&copy, &replacement.path).is_err());
        assert!(store.load().unwrap().eligible(&replacement));
    }

    fn recording(store: &Store, name: &str, order: u64) -> Clip {
        let clip = file(store, name, order);
        assert!(!store.recorded(&clip.path, "My Game", proof(&clip)).unwrap());
        clip
    }

    #[test]
    fn a_manual_delete_forgets_the_star_and_preserves_reused_names() {
        let (_dir, store) = library();
        let clip = recording(&store, "favorite", 1);
        store.set_favorite(&clip, true).unwrap();
        let other = recording(&store, "another", 2);
        store.deleted(std::slice::from_ref(&clip)).unwrap();
        assert!(store.load().unwrap().favorite(&clip));
        fs::remove_file(&clip.path).unwrap();
        store.deleted(std::slice::from_ref(&clip)).unwrap();
        let catalog = store.load().unwrap();
        assert!(!catalog.files.contains_key(key(&clip).unwrap()));
        assert!(catalog.eligible(&other));
        let replacement = recording(&store, "favorite", 3);
        store.deleted(std::slice::from_ref(&clip)).unwrap();
        assert!(store.load().unwrap().eligible(&replacement));
    }

    #[test]
    fn the_limit_is_per_folder_and_keeps_imports_renames_favorites_and_the_newest() {
        let (dir, store) = library();
        let import = file(&store, "2026-01-01 00-00-00 Other Game", 0);
        let export = file(&store, "2026-01-01 00-00-00 My Game - Export", 1);
        let favorite = recording(&store, "favorite", 2);
        let renamed = recording(&store, "renamed", 3);
        let mut new = renamed.clone();
        new.path.set_file_name("highlights.mp4");
        new.name = "highlights".into();
        fs::rename(&renamed.path, &new.path).unwrap();
        // Even if the gallery couldn't read the label.
        store.renamed(&renamed, &new, None).unwrap();
        let first = recording(&store, "one", 4);
        let second = recording(&store, "two", 5);
        let newest = recording(&store, "three", 6);
        store.set_favorite(&favorite, true).unwrap();
        let c = store.load().unwrap();
        assert_eq!(c.game(&new), Some("My Game"));
        assert_eq!(c.limit_gb(), None);
        assert_eq!(store.clean_with(1, || false, |_| panic!()).unwrap(), 0);
        assert!(store.set_limit(Some(0)).is_err());
        assert!(store.set_limit(Some(MAX_GB + 1)).is_err());
        store.set_limit(Some(1)).unwrap();
        let other = dir.path().join("other");
        fs::create_dir(&other).unwrap();
        let other = Store::at(&other, &dir.path().join("catalog")).unwrap();
        assert!(other.load().unwrap().limit_gb().is_none());
        let list = scan(&store.folder).unwrap();
        assert_eq!(
            c.usage(&list),
            Usage {
                total: 4200,
                favorites: 1,
                replays: 3,
                replay_bytes: 1800
            }
        );
        assert!(c.plan(&list, 1).clips.is_empty());
        assert_eq!(c.plan_bytes(&list, 1200).clips, [&first]);
        assert_eq!(c.plan_bytes(&list, 0).clips, [&first, &second]);
        assert_eq!(store.clean_with(1, || true, |_| panic!()).unwrap(), 0);
        // A fake bin keeps each MP4 for verification without invoking the shell.
        let mut moved = Vec::new();
        let n = store
            .clean_with(
                1,
                || false,
                |target| {
                    fs::rename(&target.clip.path, target.clip.path.with_extension("in-bin"))?;
                    moved.push(target.clip);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(n, 2);
        assert_eq!(moved, [first, second]);
        for protected in [import, export, new, favorite, newest] {
            assert!(protected.path.is_file());
        }
        assert_eq!(store.load().unwrap().files.len(), 3);
    }

    #[test]
    fn foreign_or_changed_files_cannot_inherit_a_cleanup_receipt() {
        let (_dir, store) = library();
        let old = recording(&store, "old", 1);
        let latest = recording(&store, "latest", 2);
        store.set_limit(Some(1)).unwrap();
        // Reproduce a colliding directory entry with a different file ID.
        store
            .edit(|c| {
                c.files.get_mut(key(&old)?).unwrap().receipt = Some(Receipt::read(&latest)?);
                Ok(())
            })
            .unwrap();
        assert!(store.clean_with(1, || false, |_| panic!()).is_err());
        assert!(old.path.is_file());
        fs::write(&old.path, b"replacement").unwrap();
        assert!(store.set_favorite(&old, true).is_err());
        assert_eq!(store.clean_with(1, || false, |_| panic!()).unwrap(), 0);
        fs::write(&store.path, b"invalid").unwrap();
        assert!(store.cleanup(|| false).is_err());
        assert!(store.set_limit(None).is_err());
        assert_eq!(fs::read(&store.path).unwrap(), b"invalid");
    }

    #[test]
    fn partial_cleanup_stops_on_failure_and_rechecks_each_file() {
        let (_dir, store) = library();
        let first = recording(&store, "one", 1);
        let second = recording(&store, "two", 2);
        let last = recording(&store, "three", 3);
        store.set_limit(Some(1)).unwrap();
        let err = store
            .clean_with(
                1,
                || false,
                |t| {
                    assert_eq!(t.clip, first);
                    Err(io::Error::other("bin unavailable"))
                },
            )
            .unwrap_err();
        assert_eq!(err.to_string(), "bin unavailable");
        let changed = store.clean_with(
            1,
            || false,
            |t| {
                assert_eq!(t.clip, first);
                fs::rename(&first.path, first.path.with_extension("in-bin"))?;
                fs::write(&second.path, b"replacement")?;
                Ok(())
            },
        );
        assert!(changed.is_err());
        assert_eq!(fs::read(&second.path).unwrap(), b"replacement");
        assert!(last.path.is_file());
        assert!(!store.load().unwrap().eligible(&first));
    }

    #[test]
    fn simultaneous_saves_and_stars_merge_and_rename_keeps_the_favorite() {
        let (_dir, store) = library();
        let store = Arc::new(store);
        let mut workers = vec![];
        let clips: Vec<_> = (0..6).map(|i| file(&store, &i.to_string(), i)).collect();
        let reader = store.clone();
        workers.push(std::thread::spawn(move || {
            for _ in 0..16 {
                reader.load().unwrap();
            }
        }));
        for clip in &clips {
            for save in [true, false] {
                let store = store.clone();
                let target = clip.clone();
                workers.push(std::thread::spawn(move || {
                    if save {
                        store.recorded(&target.path, "A", proof(&target)).unwrap();
                    } else {
                        store.set_favorite(&target, true).unwrap();
                    }
                }));
            }
        }
        for thread in workers {
            thread.join().unwrap();
        }
        let c = store.load().unwrap();
        for clip in &clips {
            assert!(c.favorite(clip));
            assert_eq!(c.game(clip), Some("A"));
        }
        let old = &clips[0];
        let mut new = old.clone();
        new.path.set_file_name("The win.mp4");
        fs::rename(&old.path, &new.path).unwrap();
        let saved = store.renamed(old, &new, Some("A")).unwrap();
        assert!(!saved.favorite(old) && saved.favorite(&new));
        let latest = store.set_favorite(&new, false).unwrap();
        assert!(!latest.eligible(&new));
        assert_eq!(latest.game(&new), Some("A"));
    }

    #[test]
    fn a_replacement_after_publication_never_receives_a_receipt() {
        let (_dir, store) = library();
        let mut staged = tempfile::NamedTempFile::new_in(&store.folder).unwrap();
        staged.write_all(&[1; 600]).unwrap();
        staged.as_file().sync_all().unwrap();
        let (writer, staged) = staged.into_parts();
        let proof = Recording::staged(writer, &staged).unwrap();
        let path = store.folder.join("saved.mp4");
        staged.persist_noclobber(&path).unwrap();
        fs::rename(&path, path.with_extension("original")).unwrap();
        let replacement = file(&store, "saved", 1);
        assert!(store.recorded(&path, "My Game", proof).is_err());
        assert!(!store.load().unwrap().eligible(&replacement));
        assert!(path.exists());
    }

    #[test]
    fn aliases_share_favorites_and_cleanup_settings() {
        let (dir, store) = library();
        let old = recording(&store, "old", 1);
        recording(&store, "latest", 2);
        store.set_limit(Some(1)).unwrap();
        let alias = Store::at(&dir.path().join("."), &dir.path().join("catalog")).unwrap();
        let aliased = scan(&alias.folder).unwrap().pop().unwrap();
        let catalog = alias.set_favorite(&aliased, true).unwrap();
        assert_eq!(catalog.limit_gb(), Some(1));
        assert!(store.load().unwrap().favorite(&old));
        assert_eq!(store.clean_with(1, || false, |_| panic!()).unwrap(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn starring_through_a_link_protects_the_original_but_cannot_enable_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let top = root.path().join("videos");
        let folder = top.join("Clips");
        let alias = root.path().join("alias");
        let data = root.path().join("metadata");
        fs::create_dir_all(&folder).unwrap();
        std::os::unix::fs::symlink(&top, &alias).unwrap();
        let direct = Store::at(&folder, &data).unwrap();
        let old = recording(&direct, "old", 1);
        recording(&direct, "latest", 2);
        direct.set_limit(Some(1)).unwrap();
        let linked = Store::at(&alias.join("Clips"), &data).unwrap();
        assert_eq!(linked.path, direct.path);
        assert!(!linked.load().unwrap().cleanup_available());
        assert!(linked.set_limit(Some(1)).is_err());
        assert_eq!(linked.clean_with(1, || false, |_| panic!()).unwrap(), 0);
        let item = scan(&linked.folder).unwrap().pop().unwrap();
        linked.set_favorite(&item, true).unwrap();
        assert!(direct.load().unwrap().favorite(&old));
        assert_eq!(direct.clean_with(1, || false, |_| panic!()).unwrap(), 0);
    }

    #[cfg(windows)]
    #[test]
    fn a_short_folder_alias_cannot_split_the_cleanup_catalog() {
        use windows::Win32::Storage::FileSystem::GetShortPathNameW;
        use windows_core::HSTRING;
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Recorded game clips");
        let data = root.path().join("metadata");
        fs::create_dir(&folder).unwrap();
        let mut buf = [0u16; 1024];
        // SAFETY: The input and output buffers stay alive for the call.
        let n =
            unsafe { GetShortPathNameW(&HSTRING::from(folder.as_path()), Some(&mut buf)) } as usize;
        if n == 0 || n >= buf.len() {
            return;
        } // Some volumes don't issue short names.
        let short = PathBuf::from(String::from_utf16(&buf[..n]).unwrap());
        let direct = Store::at(&folder, &data).unwrap();
        let old = recording(&direct, "old", 1);
        recording(&direct, "latest", 2);
        direct.set_limit(Some(1)).unwrap();
        let alias = Store::at(&short, &data).unwrap();
        assert_eq!(alias.path, direct.path);
        let item = scan(&short).unwrap().pop().unwrap();
        alias.set_favorite(&item, true).unwrap();
        assert!(direct.load().unwrap().favorite(&old));
        assert_eq!(direct.clean_with(1, || false, |_| panic!()).unwrap(), 0);
    }

    #[test]
    fn cleanup_reserves_gallery_edits_but_allows_new_recordings() {
        let (_dir, store) = library();
        let old = recording(&store, "old", 1);
        recording(&store, "latest", 2);
        store.set_limit(Some(1)).unwrap();
        let extra = file(&store, "extra", 3);
        let moved = store
            .clean_with(
                1,
                || false,
                |target| {
                    assert_eq!(target.clip, old);
                    // A second process cannot report a successful favorite while
                    // the shell is already recycling that file.
                    let error = store.set_favorite(&old, true).err().unwrap();
                    assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
                    store.recorded(&extra.path, "My Game", proof(&extra))?;
                    fs::rename(&old.path, old.path.with_extension("in-bin"))
                },
            )
            .unwrap();
        assert_eq!(moved, 1);
        assert!(store.load().unwrap().eligible(&extra));
        assert!(store.set_favorite(&extra, true).unwrap().favorite(&extra));
    }

    #[test]
    fn cleanup_preserves_the_last_replay_if_the_newest_was_moved() {
        let (_dir, store) = library();
        let oldest = recording(&store, "oldest", 1);
        let middle = recording(&store, "middle", 2);
        let latest = recording(&store, "latest", 3);
        store.set_limit(Some(1)).unwrap();
        let result = store.clean_with(
            1,
            || false,
            |target| {
                assert_eq!(target.clip, oldest);
                fs::rename(&oldest.path, oldest.path.with_extension("in-bin"))?;
                fs::rename(&latest.path, latest.path.with_extension("external"))
            },
        );
        assert!(result.is_err());
        assert!(middle.path.exists());
        assert!(!store.load().unwrap().eligible(&oldest));
    }

    #[test]
    fn a_rename_cannot_erase_metadata_for_a_reused_filename() {
        let (_dir, store) = library();
        let old = recording(&store, "save", 1);
        let mut moved = old.clone();
        moved.path.set_file_name("favorite.mp4");
        fs::rename(&old.path, &moved.path).unwrap();
        let replacement = recording(&store, "save", 2);
        store.set_favorite(&replacement, true).unwrap();
        let c = store.renamed(&old, &moved, Some("My Game")).unwrap();
        assert!(c.favorite(&replacement));
        assert!(!c.favorite(&moved));
        assert!(!c.eligible(&moved));
    }

    #[test]
    fn unavailable_file_ids_leave_metadata_readable_and_never_authorize_cleanup() {
        let (_dir, mut store) = library();
        let star = recording(&store, "keep", 1);
        store.set_favorite(&star, true).unwrap();
        store.set_limit(Some(1)).unwrap();
        let id = store.folder_id.take();
        let catalog = store.load().unwrap();
        assert!(catalog.favorite(&star));
        assert_eq!(catalog.limit_gb(), None);
        assert_eq!(catalog.configured_limit_gb(), Some(1));
        assert!(!catalog.cleanup_available());
        assert!(store.set_limit(Some(1)).is_err());
        assert_eq!(store.clean_with(1, || false, |_| panic!()).unwrap(), 0);
        let clip = recording(&store, "missing id", 2);
        store.folder_id = id;
        let catalog = store.load().unwrap();
        assert_eq!(catalog.limit_gb(), Some(1));
        assert_eq!(catalog.game(&clip), Some("My Game"));
        assert!(!catalog.eligible(&clip));
    }

    #[cfg(windows)]
    #[test]
    fn windows_folder_case_cannot_split_a_favorite_from_its_recording() {
        let (dir, store) = library();
        let clip = recording(&store, "clip", 1);
        let upper = PathBuf::from(dir.path().to_str().unwrap().to_uppercase());
        let alias = Store::at(&upper, &dir.path().join("catalog")).unwrap();
        assert_eq!(alias.path, store.path);
        let aliased = scan(&upper).unwrap().pop().unwrap();
        alias.set_favorite(&aliased, true).unwrap();
        assert!(store.load().unwrap().favorite(&clip));
    }

    #[test]
    fn offline_storage_keeps_metadata_without_enabling_cleanup_on_a_replacement_drive() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("clips");
        let parked = root.path().join("offline");
        let data = root.path().join("settings");
        fs::create_dir(&folder).unwrap();
        let store = Store::at(&folder, &data).unwrap();
        let star = recording(&store, "favorite", 1);
        store.set_favorite(&star, true).unwrap();
        store.set_limit(Some(1)).unwrap();
        fs::rename(&folder, &parked).unwrap();
        let offline = Store::at(&folder, &data).unwrap();
        assert!(offline.load().unwrap().favorite(&star));
        assert_eq!(offline.cleanup(|| false).unwrap(), 0);
        fs::create_dir(&folder).unwrap();
        let replacement = Store::at(&folder, &data).unwrap();
        assert_eq!(
            replacement.clean_with(1, || false, |_| panic!()).unwrap(),
            0
        );
        // The new folder still has labels and stars.
        let saved = recording(&replacement, "saved", 2);
        let catalog = replacement.set_favorite(&saved, true).unwrap();
        assert!(catalog.favorite(&saved) && catalog.game(&saved) == Some("My Game"));
        assert!(catalog.folder_replaced() && !catalog.cleanup_available());
        assert_eq!(catalog.limit_gb(), None);
        assert_eq!(catalog.configured_limit_gb(), Some(1));
        assert!(replacement.set_limit(Some(2)).is_err());
        fs::remove_file(&saved.path).unwrap();
        fs::remove_dir(&folder).unwrap();
        fs::rename(&parked, &folder).unwrap();
        let restored = Store::at(&folder, &data).unwrap().load().unwrap();
        assert_eq!(restored.limit_gb(), Some(1));
        assert!(restored.cleanup_available());
        assert!(restored.favorite(&star));
    }

    #[test]
    fn a_recreated_folder_starts_over_once_the_old_limit_is_off() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("clips");
        let data = root.path().join("settings");
        fs::create_dir(&folder).unwrap();
        let old = Store::at(&folder, &data).unwrap();
        let clip = recording(&old, "old", 1);
        assert!(old.set_limit(Some(1)).unwrap().eligible(&clip));
        // Keep the old folder around so its ID can't be reused.
        fs::rename(&folder, root.path().join("moved")).unwrap();
        fs::create_dir(&folder).unwrap();
        let store = Store::at(&folder, &data).unwrap();
        assert!(!store.load().unwrap().cleanup_available());
        let catalog = store.set_limit(None).unwrap();
        assert!(catalog.cleanup_available());
        assert!(catalog.files.values().all(|entry| entry.receipt.is_none()));
        let new = recording(&store, "new", 2);
        assert!(store.set_limit(Some(1)).unwrap().eligible(&new));
    }

    #[test]
    fn queued_stars_keep_valid_edits_in_order_and_reject_replacements() {
        let (_dir, store) = library();
        let one = recording(&store, "one", 1);
        let two = recording(&store, "two", 2);
        let stale = recording(&store, "stale", 3);
        fs::rename(&stale.path, stale.path.with_extension("backup")).unwrap();
        let replacement = file(&store, "stale", 4);
        let updated = store
            .set_favorites(&[
                (one.clone(), true),
                (stale.clone(), true),
                (two.clone(), true),
                (one.clone(), false),
            ])
            .unwrap();
        assert!(!updated.favorite(&one));
        assert!(updated.eligible(&one));
        assert!(updated.favorite(&two));
        assert!(!updated.favorite(&replacement));
        assert!(store.set_favorites(&[(stale, true)]).is_err());
        assert!(store.set_favorites(&[]).unwrap().favorite(&two));
    }

    #[test]
    fn stale_checks_are_bounded_and_resume_after_the_last_key() {
        let (_dir, store) = library();
        let kept = recording(&store, "0000", 1);
        let mut catalog = store.load().unwrap();
        for i in 1..520 {
            catalog
                .files
                .insert(format!("{i:04}.mp4"), Entry::new(&kept).unwrap());
        }
        catalog.prune_batch();
        assert_eq!(catalog.files.len(), 517);
        catalog.prune_batch();
        assert_eq!(catalog.files.len(), 513);
        assert!(catalog.eligible(&kept));
    }
}
