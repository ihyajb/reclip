//! Change one filename without replacing another clip or touching the video bytes.
use super::{Clip, check_recycle_target};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn reserved(stem: &str) -> bool {
    let base = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|digit| {
            matches!(
                digit,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

/// Preview the output path while typing. No filesystem work is needed.
pub fn rename_path(clip: &Clip, stem: &str) -> io::Result<PathBuf> {
    let mut name = stem;
    while name
        .as_bytes()
        .last_chunk::<4>()
        .is_some_and(|s| s.eq_ignore_ascii_case(b".mp4"))
    {
        name = &name[..name.len() - 4];
    }
    if name.trim().is_empty() {
        return Err(invalid("Enter a clip name."));
    }
    if name.starts_with('.') || name.ends_with(['.', ' ']) {
        return Err(invalid(
            "Don't start with a dot or end with a dot or space.",
        ));
    }
    if name
        .chars()
        .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
    {
        return Err(invalid(
            "Use a filename without < > : \" / \\ | ? * or control characters.",
        ));
    }
    if reserved(name) {
        return Err(invalid(
            "Windows reserves that filename. Choose another name.",
        ));
    }
    if name.encode_utf16().count() > 251 || (cfg!(unix) && name.len() > 251) {
        return Err(invalid("The filename is too long. Try a shorter name."));
    }
    let original = clip.path.file_stem().and_then(|s| s.to_str());
    if original == Some(stem) || original == Some(name) {
        return Ok(clip.path.clone());
    }
    Ok(clip.path.with_file_name(format!("{name}.mp4")))
}

// Apply the same folder, local drive, junction and identity checks as deletion.
fn check(clip: &Clip, folder: &Path) -> io::Result<()> {
    check_recycle_target(clip, folder).map_err(|error| match error.kind() {
        io::ErrorKind::Unsupported => io::Error::new(
            error.kind(),
            "Rename requires a local folder without links or junctions.",
        ),
        io::ErrorKind::NotFound => io::Error::new(
            error.kind(),
            "The clip moved. Refresh your clips and try again.",
        ),
        _ => error,
    })
}

/// Prepare when the dialog opens, before a player has released the source.
/// Only a confirmed rename requests exclusive access to the filename.
pub struct RenameTarget {
    clip: Clip,
    folder: PathBuf,
    #[cfg(windows)]
    id: windows::Win32::Storage::FileSystem::FILE_ID_INFO,
    #[cfg(target_os = "linux")]
    _original: fs::File,
}

impl RenameTarget {
    pub fn prepare(clip: Clip, folder: PathBuf) -> io::Result<Self> {
        check(&clip, &folder)?;
        #[cfg(target_os = "linux")]
        let original = {
            use std::os::unix::fs::OpenOptionsExt;
            // Pin the inode through confirmation so it cannot be reused.
            let f = fs::File::options()
                .read(true)
                .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
                .open(&clip.path)?;
            clip.check(&f.metadata()?)?;
            f
        };
        Ok(Self {
            #[cfg(windows)]
            id: super::recycle::identity(&clip.path)?,
            #[cfg(target_os = "linux")]
            _original: original,
            clip,
            folder,
        })
    }

    pub fn original(&self) -> &Clip {
        &self.clip
    }

    /// Rename on a worker after any active preview has released the file.
    pub fn rename(self, stem: &str) -> io::Result<Clip> {
        let path = rename_path(&self.clip, stem)?;
        check(&self.clip, &self.folder)?;
        if path == self.clip.path {
            #[cfg(windows)]
            self.check_id(super::recycle::identity(&self.clip.path)?)?;
            return Ok(self.clip);
        }
        self.move_file(&path).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => io::Error::new(
                error.kind(),
                "A clip with that name already exists. Choose another name.",
            ),
            _ => error,
        })?;
        super::previews::discard(&self.clip);
        Ok(Clip {
            name: path.file_stem().unwrap().to_string_lossy().into_owned(),
            path,
            ..self.clip
        })
    }

    #[cfg(target_os = "linux")]
    fn move_file(&self, path: &Path) -> io::Result<()> {
        use std::{
            ffi::CString,
            os::{
                fd::AsRawFd,
                unix::{ffi::OsStrExt, fs::OpenOptionsExt},
            },
        };
        let dir = fs::File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&self.folder)?;
        let old = CString::new(self.clip.path.file_name().unwrap().as_bytes())?;
        let new = CString::new(path.file_name().unwrap().as_bytes())?;
        self.clip.check(&fs::symlink_metadata(&self.clip.path)?)?;
        let fd = dir.as_raw_fd();
        // SAFETY: Both NUL-terminated basenames and the directory handle
        // live through the call. Unsupported filesystems fail closed.
        if unsafe { libc::renameat2(fd, old.as_ptr(), fd, new.as_ptr(), libc::RENAME_NOREPLACE) }
            == 0
        {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    #[cfg(not(any(windows, target_os = "linux")))]
    fn move_file(&self, _: &Path) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Safe rename is unavailable on this platform.",
        ))
    }
}

#[cfg(windows)]
mod win {
    use super::super::recycle;
    use super::{Path, RenameTarget, fs, io};
    use std::{
        ffi::OsString,
        mem::offset_of,
        os::windows::{
            ffi::{OsStrExt, OsStringExt},
            fs::OpenOptionsExt,
            io::AsRawHandle,
        },
    };
    use windows::Win32::{
        Foundation::{ERROR_SHARING_VIOLATION, HANDLE},
        Storage::FileSystem::{
            DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO,
            FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FileRenameInfo, FindClose, FindFirstFileW, SetFileInformationByHandle,
            WIN32_FIND_DATAW,
        },
    };
    use windows_core::HSTRING;

    /// A successful case-only change on some filesystems is a no-op.
    /// Inspect just that directory entry before reporting success.
    fn spelling(path: &Path) -> io::Result<OsString> {
        let mut data = WIN32_FIND_DATAW::default();
        // SAFETY: Search for one literal filename and close the search handle.
        unsafe {
            let search = FindFirstFileW(&HSTRING::from(path), &mut data)?;
            FindClose(search)?;
        }
        let end = data
            .cFileName
            .iter()
            .position(|&u| u == 0)
            .unwrap_or(data.cFileName.len());
        Ok(OsString::from_wide(&data.cFileName[..end]))
    }

    fn move_handle(file: &fs::File, path: &Path) -> io::Result<()> {
        let text: Vec<_> = path.as_os_str().encode_wide().collect();
        let bytes = size_of_val(text.as_slice());
        // FILE_RENAME_INFO ends in a variable-length UTF-16 array.
        // Pointer-sized words ensure proper alignment. Leave the root
        // handle, ReplaceIfExists and the trailing NUL zeroed.
        let size = size_of::<FILE_RENAME_INFO>() + bytes;
        let mut words = vec![0usize; size.div_ceil(size_of::<usize>())];
        let data = words.as_mut_ptr().cast::<u8>();
        // SAFETY: The aligned allocation holds the fixed header plus the
        // full path. Both it and the validated file outlive this call.
        unsafe {
            (*data.cast::<FILE_RENAME_INFO>()).FileNameLength = bytes as u32;
            data.add(offset_of!(FILE_RENAME_INFO, FileName))
                .cast::<u16>()
                .copy_from_nonoverlapping(text.as_ptr(), text.len());
            SetFileInformationByHandle(
                HANDLE(file.as_raw_handle()),
                FileRenameInfo,
                data.cast(),
                size as u32,
            )
            .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xffff))
        }
    }

    impl RenameTarget {
        pub(super) fn check_id(&self, id: FILE_ID_INFO) -> io::Result<()> {
            if self.id != id {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "The clip was replaced while you were editing its name.",
                ));
            }
            Ok(())
        }
        pub(super) fn move_file(&self, path: &Path) -> io::Result<()> {
            // Deny directory replacement through the rename. The source
            // handle also denies writes and other renames until it closes.
            let dir = fs::File::options()
                .access_mode(FILE_READ_ATTRIBUTES.0)
                .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
                .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
                .open(&self.folder)?;
            if recycle::is_reparse_point(&dir.metadata()?) {
                return Err(io::Error::other("Cannot rename through a junction."));
            }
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
            self.clip.check(&file.metadata()?)?;
            self.check_id(recycle::file_id(&file)?)?;

            // Never follow a link at the destination. Only an alias of this
            // exact directory entry may exist. The OS still atomically
            // refuses replacement if a competitor appears after this check.
            let alias = match fs::symlink_metadata(path) {
                Ok(meta)
                    if !recycle::is_reparse_point(&meta)
                        && spelling(path)? == self.clip.path.file_name().unwrap() =>
                {
                    true
                }
                Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => return Err(error),
            };
            move_handle(&file, path)?;
            if alias && spelling(path)? != path.file_name().unwrap() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "This drive kept the same spelling. Change more than the capitalization.",
                ));
            }
            Ok(())
        }
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests {
    use super::*;
    use crate::library::scan;

    fn fixture() -> (tempfile::TempDir, Clip) {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join("Round 1.MP4"), b"clip").unwrap();
        let clip = scan(folder.path()).unwrap().pop().unwrap();
        (folder, clip)
    }

    fn prepare(clip: &Clip) -> RenameTarget {
        RenameTarget::prepare(clip.clone(), clip.path.parent().unwrap().to_owned()).unwrap()
    }

    #[test]
    fn name_preview_rejects_hidden_reserved_and_escaping_names() {
        let (folder, clip) = fixture();
        for input in [
            "",
            "  ",
            ".",
            "..",
            "/",
            ".secret",
            ".mp4",
            "x.",
            "x ",
            "x .mp4",
            "a*b",
            "x|y",
            "foo\rbar",
            "a\nb",
            "a\u{0}b",
            "?",
            "a\"b",
            "../game",
            r"sub\dir",
            "C:alt",
            "clip:stream.mp4",
            "NUL",
            "aux .jpg",
            "prn",
            "Con.Ini",
            "conin$",
            "COM1",
            "lpt³",
            "com².tmp",
        ] {
            assert_eq!(
                rename_path(&clip, input).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "{input:?}"
            );
        }
        assert!(rename_path(&clip, &"x".repeat(252)).is_err());
        assert!(rename_path(&clip, &"🐉".repeat(126)).is_err());
        assert!(rename_path(&clip, &"x".repeat(251)).is_ok());
        assert!(rename_path(&clip, "Comfort 2.0").is_ok());
        assert_eq!(
            rename_path(&clip, "MVP.Mp4.mp4").unwrap(),
            folder.path().join("MVP.mp4")
        );
        assert_eq!(rename_path(&clip, "Round 1").unwrap(), clip.path);
    }

    #[test]
    fn rename_preserves_identity_and_the_underlying_bytes() {
        let (folder, clip) = fixture();
        assert_eq!(prepare(&clip).rename("Round 1").unwrap(), clip);
        let name = "Part 2. 水の都 🎮";
        let renamed = prepare(&clip).rename(name).unwrap();
        assert!(!clip.path.try_exists().unwrap());
        assert_eq!(renamed.name, name);
        assert_eq!(renamed.identity, clip.identity);
        assert_eq!(renamed.modified, clip.modified);
        assert_eq!(renamed.path, folder.path().join(format!("{name}.mp4")));
        assert_eq!(fs::read(&renamed.path).unwrap(), b"clip");
        assert_eq!(scan(folder.path()).unwrap(), [renamed]);
    }

    #[test]
    fn case_only_is_either_preserved_on_disk_or_reported() {
        let (folder, clip) = fixture();
        let expected = match prepare(&clip).rename("ROUND 1") {
            Ok(renamed) => {
                assert_eq!(renamed.name, "ROUND 1");
                renamed
            }
            Err(error) if cfg!(windows) => {
                assert_eq!(error.kind(), io::ErrorKind::Unsupported, "{error}");
                clip
            }
            Err(error) => panic!("{error}"),
        };
        assert_eq!(scan(folder.path()).unwrap(), [expected]);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn competing_filename_and_replacement_leave_every_file_intact() {
        let (folder, clip) = fixture();
        let target = prepare(&clip);
        let other = folder.path().join("other.mp4");
        fs::write(&other, b"else").unwrap();
        assert_eq!(
            target.rename("other").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let target = prepare(&clip);
        let previous = folder.path().join("moved.mp4");
        fs::rename(&clip.path, &previous).unwrap();
        fs::rename(&other, &clip.path).unwrap();
        let f = fs::File::options().write(true).open(&clip.path).unwrap();
        f.set_modified(clip.modified).unwrap();
        drop(f);
        assert!(target.rename("new").is_err());
        assert_eq!(fs::read(&clip.path).unwrap(), b"else");
        assert_eq!(fs::read(previous).unwrap(), b"clip");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[test]
    fn simultaneous_renames_cannot_overwrite_the_winner() {
        use std::{sync::Barrier, thread};
        let (folder, first) = fixture();
        fs::write(folder.path().join("second.mp4"), b"next").unwrap();
        let second = scan(folder.path())
            .unwrap()
            .into_iter()
            .find(|c| c != &first)
            .unwrap();
        let barrier = Barrier::new(2);
        let targets = [prepare(&first), prepare(&second)];
        let [a, b] = thread::scope(|scope| {
            let jobs = targets.map(|target| {
                let start = &barrier;
                scope.spawn(move || {
                    start.wait();
                    target.rename("winner")
                })
            });
            jobs.map(|job| job.join().unwrap())
        });
        assert_ne!(a.is_ok(), b.is_ok());
        let (winner, loser, original) = if a.is_ok() {
            (b"clip", b"next", second)
        } else {
            (b"next", b"clip", first)
        };
        assert_eq!(fs::read(folder.path().join("winner.mp4")).unwrap(), winner);
        assert_eq!(fs::read(original.path).unwrap(), loser);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
    }

    #[test]
    fn changes_after_open_and_mismatched_directories_are_rejected() {
        let (folder, clip) = fixture();
        let other = tempfile::tempdir().unwrap();
        assert!(RenameTarget::prepare(clip.clone(), other.path().to_owned()).is_err());
        let target = prepare(&clip);
        fs::write(&clip.path, b"edited").unwrap();
        assert!(target.rename("new").is_err());
        assert!(RenameTarget::prepare(clip.clone(), folder.path().to_owned()).is_err());
        assert_eq!(fs::read(&clip.path).unwrap(), b"edited");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn directory_and_leaf_symlinks_never_redirect_a_rename() {
        use std::os::unix::fs::symlink;
        let (folder, clip) = fixture();
        let alias = folder.path().join("linked");
        symlink(folder.path(), &alias).unwrap();
        let linked = Clip {
            path: alias.join("Round 1.MP4"),
            ..clip.clone()
        };
        assert!(RenameTarget::prepare(linked, alias).is_err());
        let target = prepare(&clip);
        let original = folder.path().join("original.mp4");
        fs::rename(&clip.path, &original).unwrap();
        symlink(&original, &clip.path).unwrap();
        assert!(target.rename("bad").is_err());
        assert!(clip.path.is_symlink());
        assert_eq!(fs::read(original).unwrap(), b"clip");
    }
    #[cfg(windows)]
    #[test]
    fn active_export_blocks_rename_without_holding_a_write_lock_during_editing() {
        let (_folder, clip) = fixture();
        let reader = clip.open_for_export().unwrap();
        let target = prepare(&clip);
        assert!(target.rename("changed").is_err());
        assert_eq!(fs::read(&clip.path).unwrap(), b"clip");
        drop(reader);
        prepare(&clip).rename("changed").unwrap();
    }
}
