//! Permanent deletion requires separate, explicit confirmation in the gallery.
//! Automatic cleanup uses RecycleTarget and has no permanent-delete fallback.
use super::{Clip, check_recycle_target};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// Keep the original file identity alive across the dialog without blocking
/// playback or another app's edits. Dropping this value simply cancels.
pub struct DeleteTarget {
    clip: Clip,
    folder: PathBuf,
    original: fs::File,
}

fn check(clip: &Clip, folder: &Path) -> io::Result<()> {
    check_recycle_target(clip, folder).map_err(|e| match e.kind() {
        io::ErrorKind::Unsupported => io::Error::new(
            e.kind(),
            "Deletion requires a local folder without links or junctions.",
        ),
        io::ErrorKind::NotFound => io::Error::new(
            e.kind(),
            "The clip moved. Refresh your clips and try again.",
        ),
        _ => e,
    })
}

fn validate(clip: &Clip, meta: &fs::Metadata) -> io::Result<()> {
    clip.check(meta)?;
    if meta.permissions().readonly() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "The clip is read-only.",
        ));
    }
    Ok(())
}

impl DeleteTarget {
    pub fn prepare(clip: Clip, folder: PathBuf) -> io::Result<Self> {
        check(&clip, &folder)?;
        let mut options = fs::File::options();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            use windows::Win32::Storage::FileSystem::{
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
            };
            options
                .access_mode(FILE_READ_ATTRIBUTES.0)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0);
        }
        #[cfg(unix)]
        options.read(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_PATH | libc::O_NOFOLLOW);
        }
        let original = options.open(&clip.path)?;
        validate(&clip, &original.metadata()?)?;
        #[cfg(windows)]
        super::recycle::file_id(&original)?;
        Ok(Self {
            clip,
            folder,
            original,
        })
    }

    /// Run only after the user confirms and our media readers have closed.
    pub fn delete_permanently(self) -> io::Result<()> {
        check(&self.clip, &self.folder)?;
        self.remove()?;
        super::previews::discard(&self.clip);
        Ok(())
    }

    #[cfg(windows)]
    fn remove(&self) -> io::Result<()> {
        use super::recycle;
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows::Win32::{
            Foundation::{ERROR_SHARING_VIOLATION, HANDLE},
            Storage::FileSystem::{
                DELETE, FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
                FILE_DISPOSITION_INFO_EX, FILE_DISPOSITION_INFO_EX_FLAGS,
                FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
                FileDispositionInfoEx, SetFileInformationByHandle,
            },
        };
        // Deny other writers and renames from the final identity check to
        // deletion. Never pass the path to a second delete operation.
        let file = fs::File::options()
            .access_mode((DELETE | FILE_READ_ATTRIBUTES).0)
            .share_mode(FILE_SHARE_READ.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(&self.clip.path)
            .map_err(|e| {
                if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32) {
                    io::Error::other("The clip is in use. Close other players and try again.")
                } else {
                    e
                }
            })?;
        validate(&self.clip, &file.metadata()?)?;
        if recycle::file_id(&file)? != recycle::file_id(&self.original)? {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The clip was replaced during confirmation.",
            ));
        }
        // Remove the name even if a scanner holds a delete-sharing reader.
        // A deferred deletion would bring the clip back on the next scan.
        let disposition = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_INFO_EX_FLAGS(
                FILE_DISPOSITION_FLAG_DELETE.0 | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS.0,
            ),
        };
        // SAFETY: The validated file and correctly sized disposition structure
        // live through the call. Only the opened link is marked for deletion.
        unsafe {
            SetFileInformationByHandle(
                HANDLE(file.as_raw_handle()),
                FileDispositionInfoEx,
                (&raw const disposition).cast(),
                size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
            )?;
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn remove(&self) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        // Linux unlinks by name. First take the entry into a private folder
        // and verify its identity there so a last-moment swap cannot delete
        // another file. Never let a directory guard recursively delete it.
        let parent = fs::File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&self.folder)?;
        let root = PathBuf::from(format!("/proc/self/fd/{}", parent.as_raw_fd()));
        let name = self.clip.path.file_name().unwrap();
        let source = root.join(name);
        validate(&self.clip, &self.original.metadata()?)?;
        let temp = tempfile::Builder::new()
            .prefix(".reclip-delete-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(&root)?
            .keep();
        let staged = temp.join(name);
        let result = no_replace(&source, &staged).and_then(|()| {
            let removal = fs::symlink_metadata(&staged)
                .and_then(|meta| validate(&self.clip, &meta))
                .and_then(|()| fs::remove_file(&staged));
            if removal.is_err() && no_replace(&staged, &source).is_err() {
                let recovery = self.folder.join(temp.file_name().unwrap()).join(name);
                return Err(io::Error::other(format!(
                    "Couldn’t restore the file. Check {}",
                    recovery.display()
                )));
            }
            removal
        });
        let _ = fs::remove_dir(temp); // Only succeeds if empty.
        result
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    fn remove(&self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(target_os = "linux")]
fn no_replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: Both NUL-terminated paths outlive the no-overwrite rename.
    let status = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use super::*;
    use crate::library::scan;

    fn setup() -> (tempfile::TempDir, Clip) {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("Last lap 🎮.MP4"), b"clip").unwrap();
        let clip = scan(folder.path()).unwrap().pop().unwrap();
        (folder, clip)
    }

    fn prepare(clip: &Clip) -> DeleteTarget {
        DeleteTarget::prepare(clip.clone(), clip.path.parent().unwrap().to_owned()).unwrap()
    }

    #[test]
    fn only_a_confirmed_delete_removes_the_selected_name() {
        let (folder, clip) = setup();
        let export = folder.path().join("Last lap - Trim.mp4");
        fs::write(&export, b"cut").unwrap();
        let alias = folder.path().join("another name.mp4");
        fs::hard_link(&clip.path, &alias).unwrap();
        drop(prepare(&clip));
        assert_eq!(fs::read(&clip.path).unwrap(), b"clip");
        prepare(&clip).delete_permanently().unwrap();
        assert!(!clip.path.try_exists().unwrap());
        assert_eq!(fs::read(&alias).unwrap(), b"clip");
        assert_eq!(fs::read(&export).unwrap(), b"cut");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[test]
    fn never_deletes_a_replacement_even_with_matching_name_length_and_time() {
        let (folder, clip) = setup();
        let target = prepare(&clip);
        let original = folder.path().join("renamed.mp4");
        fs::rename(&clip.path, &original).unwrap();
        fs::write(&clip.path, b"else").unwrap();
        fs::File::options()
            .write(true)
            .open(&clip.path)
            .unwrap()
            .set_modified(clip.modified)
            .unwrap();
        assert!(target.delete_permanently().is_err());
        assert_eq!(fs::read(original).unwrap(), b"clip");
        assert_eq!(fs::read(&clip.path).unwrap(), b"else");
    }

    #[test]
    fn neither_read_only_nor_modified_files_can_be_deleted() {
        let (_folder, clip) = setup();
        let target = prepare(&clip);
        let previous = fs::metadata(&clip.path).unwrap().permissions();
        let mut permissions = previous.clone();
        permissions.set_readonly(true);
        fs::set_permissions(&clip.path, permissions).unwrap();
        assert!(target.delete_permanently().is_err());
        assert!(
            DeleteTarget::prepare(clip.clone(), clip.path.parent().unwrap().to_owned()).is_err()
        );
        fs::set_permissions(&clip.path, previous).unwrap();
        let target = prepare(&clip);
        fs::write(&clip.path, b"new edit").unwrap();
        assert!(target.delete_permanently().is_err());
        assert_eq!(fs::read(&clip.path).unwrap(), b"new edit");
    }

    #[cfg(windows)]
    #[test]
    fn an_open_reader_that_shares_deletes_cannot_leave_a_ghost_thumbnail() {
        use std::io::Read;
        let (folder, clip) = setup();
        let mut reader = fs::File::open(&clip.path).unwrap();
        prepare(&clip).delete_permanently().unwrap();
        assert!(scan(folder.path()).unwrap().is_empty());
        let mut contents = Vec::new();
        reader.read_to_end(&mut contents).unwrap();
        assert_eq!(contents, b"clip");
    }

    #[cfg(windows)]
    #[test]
    fn a_replacement_with_identical_scan_metadata_still_has_a_different_file_id() {
        let (folder, clip) = setup();
        let mut target = prepare(&clip);
        let original = folder.path().join("original.bin");
        fs::rename(&clip.path, &original).unwrap();
        fs::write(&clip.path, b"else").unwrap();
        // Simulate preserved creation and modification timestamps. Only
        // checking the original Windows file handle distinguishes the swap.
        target.clip = scan(folder.path()).unwrap().pop().unwrap();
        let error = target.delete_permanently().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read(clip.path).unwrap(), b"else");
        assert_eq!(fs::read(original).unwrap(), b"clip");
    }

    #[cfg(windows)]
    #[test]
    fn an_export_blocks_deletion_until_it_releases_the_file() {
        let (_folder, clip) = setup();
        let reader = clip.open_for_export().unwrap();
        let target = prepare(&clip);
        assert!(target.delete_permanently().is_err());
        assert_eq!(fs::read(&clip.path).unwrap(), b"clip");
        drop(reader);
        prepare(&clip).delete_permanently().unwrap();
        assert!(!clip.path.try_exists().unwrap());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn symlinks_and_a_last_moment_swap_leave_both_files_intact() {
        use std::os::unix::fs::symlink;
        let (folder, clip) = setup();
        let alias = folder.path().join("alias");
        symlink(folder.path(), &alias).unwrap();
        assert!(
            DeleteTarget::prepare(scan(&alias).unwrap().pop().unwrap(), alias.clone()).is_err()
        );
        fs::remove_file(alias).unwrap();
        let target = prepare(&clip);
        let late = prepare(&clip);
        let original = folder.path().join("original.mp4");
        fs::rename(&clip.path, &original).unwrap();
        symlink(&original, &clip.path).unwrap();
        assert!(target.delete_permanently().is_err());
        assert!(clip.path.is_symlink());
        fs::remove_file(&clip.path).unwrap();
        fs::write(&clip.path, b"swap").unwrap();
        // Exercise the private recheck after the last public validation.
        assert!(late.remove().is_err());
        assert_eq!(fs::read(&clip.path).unwrap(), b"swap");
        assert_eq!(fs::read(&original).unwrap(), b"clip");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    }
}
