//! One directory of local MP4 files. A partially written export is never indexed.
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
    process::Command,
    time::SystemTime,
};

pub mod catalog;
mod delete;
pub mod previews;
mod rename;
pub use delete::DeleteTarget;
pub use rename::{RenameTarget, rename_path};
#[cfg(windows)]
mod recycle;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    pub path: PathBuf,
    pub name: String,
    pub modified: SystemTime,
    pub bytes: u64,
    /// Snapshot from the directory entry, without opening every video on Windows.
    pub identity: Option<ClipIdentity>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ClipIdentity {
    #[cfg(windows)]
    created: u64,
    #[cfg(unix)]
    device: u64,
    #[cfg(unix)]
    inode: u64,
}

fn identity(meta: &fs::Metadata) -> ClipIdentity {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    #[cfg(windows)]
    use std::os::windows::fs::MetadataExt;
    ClipIdentity {
        #[cfg(windows)]
        created: meta.creation_time(),
        #[cfg(unix)]
        device: meta.dev(),
        #[cfg(unix)]
        inode: meta.ino(),
    }
}

impl Clip {
    /// A background preview may finish after the file has been replaced.
    pub fn unchanged(&self) -> bool {
        fs::symlink_metadata(&self.path).is_ok_and(|m| self.check(&m).is_ok())
    }

    fn from_entry(path: PathBuf, meta: &fs::Metadata) -> Self {
        Self {
            name: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            path,
            modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            bytes: meta.len(),
            identity: Some(identity(meta)),
        }
    }

    /// Check that the file still matches the gallery entry. Keep this handle
    /// alive during export so Windows also blocks writes and replacement
    /// between a metadata read, the render, and any size-limit retry.
    pub fn open_for_export(&self) -> io::Result<fs::File> {
        let mut options = fs::File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_READ: u32 = 1;
            options.share_mode(FILE_SHARE_READ);
        }
        let file = options.open(&self.path)?;
        self.check(&file.metadata()?)?;
        Ok(file)
    }

    fn check(&self, meta: &fs::Metadata) -> io::Result<()> {
        if !meta.is_file()
            || meta.len() == 0
            || meta.len() != self.bytes
            || meta.modified()? != self.modified
            || self.identity != Some(identity(meta))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The clip changed since it was opened",
            ));
        }
        Ok(())
    }
}

fn published(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
        && path
            .file_name()
            .is_some_and(|name| !name.to_string_lossy().starts_with('.'))
}

pub fn scan(folder: &Path) -> io::Result<Vec<Clip>> {
    let mut clips = Vec::new();
    for entry in fs::read_dir(folder)?.flatten() {
        let path = entry.path();
        if !published(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        clips.push(Clip::from_entry(path, &meta));
    }
    clips.sort_unstable_by(|a, b| b.modified.cmp(&a.modified).then(b.name.cmp(&a.name)));
    Ok(clips)
}

fn check_recycle_target(clip: &Clip, folder: &Path) -> io::Result<()> {
    if !folder.is_absolute()
        || folder.components().any(|part| part == Component::ParentDir)
        || clip.path.parent() != Some(folder)
        || !published(&clip.path)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Select a published clip in the current folder",
        ));
    }
    #[cfg(windows)]
    recycle::check_drive(&clip.path)?;
    // Check the parent directories first so inspecting the file cannot follow a junction.
    for path in clip.path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let meta = fs::symlink_metadata(path)?;
        #[cfg(windows)]
        let linked = recycle::is_reparse_point(&meta);
        #[cfg(not(windows))]
        let linked = meta.is_symlink();
        if linked {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Cannot safely recycle through a link or junction",
            ));
        }
        if path == clip.path {
            clip.check(&meta)?;
        }
    }
    Ok(())
}

/// A candidate for automatic cleanup. Only this path can use the system bin.
pub struct RecycleTarget {
    clip: Clip,
    folder: PathBuf,
    #[cfg(windows)]
    id: windows::Win32::Storage::FileSystem::FILE_ID_INFO,
}

impl RecycleTarget {
    pub fn prepare(clip: Clip, folder: PathBuf) -> io::Result<Self> {
        check_recycle_target(&clip, &folder)?;
        Ok(Self {
            #[cfg(windows)]
            id: recycle::identity(&clip.path)?,
            clip,
            folder,
        })
    }

    /// Run on a dedicated worker. Reject replacements and unsupported
    /// locations. Never fall back to deleting the source.
    pub fn recycle(self, owner: Option<std::num::NonZeroIsize>) -> io::Result<()> {
        let clip = &self.clip;
        check_recycle_target(clip, &self.folder)?;
        #[cfg(windows)]
        recycle::move_to_bin(clip, self.id, owner)?;
        #[cfg(not(windows))]
        let _ = owner;
        #[cfg(not(windows))]
        {
            let result = Command::new("gio")
                .args(["trash", "--"])
                .arg(&clip.path)
                .output()
                .map_err(|error| {
                    io::Error::new(error.kind(), format!("Could not run gio trash ({error})"))
                })?;
            if !result.status.success() {
                let details = String::from_utf8_lossy(&result.stderr);
                return Err(io::Error::other(if details.trim().is_empty() {
                    "Could not move this clip to the Trash".to_owned()
                } else {
                    details.trim().to_owned()
                }));
            }
        }
        match fs::symlink_metadata(&clip.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
            Ok(_) => Err(io::Error::other("The clip is still in its folder")),
        }
    }
}

pub fn open_folder(folder: &Path) -> io::Result<()> {
    if !folder.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Folder is unavailable",
        ));
    }
    #[cfg(windows)]
    let mut command = Command::new("explorer.exe");
    #[cfg(not(windows))]
    let mut command = Command::new("xdg-open");
    spawn(command.arg(folder))
}

pub fn reveal(path: &Path) -> io::Result<()> {
    if !path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Clip is unavailable",
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer splits an unquoted path at a comma. Quotes can't be part
        // of a Windows filename.
        let mut target = std::ffi::OsString::from("/select,\"");
        target.push(path);
        target.push("\"");
        spawn(Command::new("explorer.exe").raw_arg(target))
    }
    #[cfg(not(windows))]
    {
        open_folder(path.parent().unwrap_or(Path::new(".")))
    }
}

fn spawn(command: &mut Command) -> io::Result<()> {
    use std::process::Stdio;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacement_after_confirmation_is_rejected_before_calling_the_shell() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("round.mp4");
        fs::write(&path, b"original").unwrap();
        let clip = scan(dir.path()).unwrap().pop().unwrap();
        let target = RecycleTarget::prepare(clip, dir.path().to_owned()).unwrap();
        fs::rename(&path, dir.path().join("original.mp4")).unwrap();
        fs::write(&path, b"replacement").unwrap();
        assert!(target.recycle(None).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"replacement");
    }

    #[test]
    fn recycling_accepts_only_current_published_files_in_the_selected_folder() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path();
        let path = folder.join("game.MP4");
        fs::write(&path, b"clip").unwrap();
        let clip = scan(folder).unwrap().pop().unwrap();
        check_recycle_target(&clip, folder).unwrap();
        assert!(check_recycle_target(&clip, &folder.join("other")).is_err());
        let mut stale = clip.clone();
        stale.identity = None;
        assert!(check_recycle_target(&stale, folder).is_err());
        stale = clip.clone();
        stale.modified = SystemTime::UNIX_EPOCH;
        assert!(check_recycle_target(&stale, folder).is_err());
        stale = clip.clone();
        stale.bytes += 1;
        assert!(check_recycle_target(&stale, folder).is_err());
        for name in [".work.mp4", "notes.txt"] {
            let mut unpublished = clip.clone();
            unpublished.path = folder.join(name);
            fs::hard_link(&path, &unpublished.path).unwrap();
            assert!(check_recycle_target(&unpublished, folder).is_err());
        }
        fs::write(&path, []).unwrap();
        assert!(check_recycle_target(&clip, folder).is_err());
        fs::remove_file(&path).unwrap();
        assert!(check_recycle_target(&clip, folder).is_err());
        fs::create_dir(&path).unwrap();
        assert!(check_recycle_target(&clip, folder).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn recycling_rejects_links_and_replaced_files_even_with_matching_size_and_time() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("clips");
        fs::create_dir(&folder).unwrap();
        let path = folder.join("game.mp4");
        let original = temp.path().join("original");
        fs::write(&path, b"clip").unwrap();
        let clip = scan(&folder).unwrap().pop().unwrap();
        let alias = temp.path().join("alias");
        symlink(&folder, &alias).unwrap();
        assert!(check_recycle_target(&scan(&alias).unwrap()[0], &alias).is_err());
        fs::rename(&path, &original).unwrap();
        symlink(&original, &path).unwrap();
        assert!(check_recycle_target(&clip, &folder).is_err());
        fs::remove_file(&path).unwrap();
        fs::write(&path, b"swap").unwrap();
        fs::File::open(&path)
            .unwrap()
            .set_modified(clip.modified)
            .unwrap();
        assert!(check_recycle_target(&clip, &folder).is_err());
        assert_eq!(fs::read(&original).unwrap(), b"clip");
    }

    #[test]
    fn exporting_a_changed_clip_requires_a_refresh() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("fixture.mp4");
        fs::write(&path, b"old video").unwrap();
        let clip = scan(folder.path()).unwrap().pop().unwrap();
        let lock = clip.open_for_export().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"old video");
        #[cfg(windows)]
        {
            assert!(fs::write(&path, b"modified").is_err());
            assert!(fs::remove_file(&path).is_err());
        }
        drop(lock);
        let mut stale = clip.clone();
        stale.modified = SystemTime::UNIX_EPOCH;
        assert!(stale.open_for_export().is_err());
        fs::write(&path, b"different video").unwrap();
        assert!(clip.open_for_export().is_err());
        assert!(scan(folder.path()).unwrap()[0].open_for_export().is_ok());
    }

    #[test]
    fn gallery_ignores_unpublished_and_empty_files() {
        let temp = tempfile::tempdir().unwrap();
        for name in [
            "saved.MP4",
            "Reclip 午後.mp4",
            ".work.mp4",
            "tmp.mp4.part",
            "notes.txt",
        ] {
            fs::write(temp.path().join(name), b"clip").unwrap();
        }
        fs::write(temp.path().join("empty.mp4"), []).unwrap();
        fs::create_dir(temp.path().join("folder.mp4")).unwrap();
        let clips = scan(temp.path()).unwrap();
        assert_eq!(clips.len(), 2);
        assert!(
            clips
                .iter()
                .any(|c| c.name == "Reclip 午後" && c.bytes == 4)
        );
        assert!(clips.iter().any(|c| c.name == "saved"));
        assert!(clips[0].modified >= clips[1].modified);
    }
}
