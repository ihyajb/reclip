//! A crash or power cut during a save or export can leave its unfinished file
//! behind. Remove those at startup. Finished clips, recovery files and anything
//! with an unfamiliar name are never touched.
use crate::{Input, recording};
use std::{
    fs, io,
    path::Path,
    sync::mpsc::Sender,
    time::{Duration, SystemTime},
};

const AGE: Duration = Duration::from_secs(60 * 60);

/// The name `tempfile` gives our staged files and folders, and nothing else.
/// Recovery files have a longer prefix, such as `.reclip-restore-`.
fn staged(name: &str, prefix: &str, suffix: &str) -> bool {
    name.strip_prefix(prefix)
        .and_then(|rest| rest.strip_suffix(suffix))
        .is_some_and(|id| id.len() == 6 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
}

/// Another Reclip process may still be saving or exporting here.
fn abandoned(path: &Path, now: SystemTime) -> io::Result<bool> {
    let mut options = fs::File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    let modified = options.open(path)?.metadata()?.modified()?;
    Ok(now.duration_since(modified).is_ok_and(|age| age > AGE))
}

fn remove(path: &Path, now: SystemTime) -> bool {
    abandoned(path, now).unwrap_or(false) && fs::remove_file(path).is_ok()
}

fn clean(folder: &Path, suffix: &str, now: SystemTime) -> io::Result<usize> {
    let mut removed = 0;
    for entry in fs::read_dir(folder)?.flatten() {
        let name = entry.file_name();
        let (Some(name), Ok(kind)) = (name.to_str(), entry.file_type()) else {
            continue;
        };
        if kind.is_file() && staged(name, ".reclip-", suffix) {
            removed += usize::from(remove(&entry.path(), now));
        } else if kind.is_dir() && staged(name, ".reclip-", "") {
            removed += clean_stage(&entry.path(), now).unwrap_or(0);
        }
    }
    Ok(removed)
}

/// An export or precise trim works in its own folder. Take that away only if
/// it holds nothing except our abandoned video.
fn clean_stage(folder: &Path, now: SystemTime) -> io::Result<usize> {
    let modified = fs::symlink_metadata(folder)?.modified()?;
    if now.duration_since(modified).is_ok_and(|age| age <= AGE) {
        return Ok(0);
    }
    let entries = fs::read_dir(folder)?.collect::<io::Result<Vec<_>>>()?;
    let ours = entries.iter().all(|entry| {
        entry.file_type().is_ok_and(|kind| kind.is_file())
            && entry
                .file_name()
                .to_str()
                .is_some_and(|name| staged(name, ".tmp", ".mp4"))
            && abandoned(&entry.path(), now).unwrap_or(false)
    });
    if !ours {
        return Ok(0);
    }
    let removed = entries
        .iter()
        .filter(|entry| remove(&entry.path(), now))
        .count();
    // This fails if anything else has appeared in the meantime.
    fs::remove_dir(folder)?;
    Ok(removed)
}

/// Run away from the controller. A clips folder can be on a slow drive.
pub fn start(folder: &Path, screenshots: &Path, tx: Sender<Input>) {
    let (folder, screenshots) = (folder.to_owned(), screenshots.to_owned());
    let _ = std::thread::Builder::new()
        .name("leftovers".into())
        .spawn(move || {
            crate::platform::writer_priority();
            let recovered = recording::recover_all(&folder);
            if !recovered.is_empty() {
                let _ = tx.send(Input::Recovered(recovered));
            }
            let now = SystemTime::now();
            let clips = clean(&folder, ".part", now);
            let pictures = clean(&screenshots, ".png.part", now);
            // Precise trims stage their input in system temp.
            let temp = clean(&std::env::temp_dir(), ".mp4", now);
            let removed = [clips, pictures, temp].into_iter().flatten().sum::<usize>();
            if removed > 0 {
                reclip_core::log::write(format_args!("Removed {removed} unfinished files"));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_old_unused_staging_files_are_removed() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let old = SystemTime::now() + 2 * AGE;
        let keep = [
            "2026-12-29 20-37-05 Game.mp4",
            ".reclip-restore-abc123.mp4",
            ".reclip-delete-abc123",
            ".reclip-abc123.mp4",
            ".reclip-abcdefg.part",
            ".reclip-abc.123.part",
            "reclip-abc123.part",
            "other.part",
        ];
        for name in keep.iter().chain(&[".reclip-HJnMqZ.part"]) {
            fs::write(root.join(name), b"video").unwrap();
        }
        // A finished export stage, one holding a user file, and a recovery.
        for (stage, file) in [
            (".reclip-stage1", ".tmpAbC123.mp4"),
            (".reclip-stage2", "holiday.mp4"),
            (".reclip-delete-stage3", ".tmpAbC123.mp4"),
        ] {
            fs::create_dir(root.join(stage)).unwrap();
            fs::write(root.join(stage).join(file), b"video").unwrap();
        }
        // Nothing here is an hour old yet.
        assert_eq!(clean(root, ".part", SystemTime::now()).unwrap(), 0);
        assert!(root.join(".reclip-HJnMqZ.part").exists());
        // A save in progress holds its file open, however long it takes.
        #[cfg(windows)]
        {
            let busy = tempfile::Builder::new()
                .prefix(".reclip-")
                .suffix(".part")
                .tempfile_in(root)
                .unwrap();
            assert_eq!(clean(root, ".part", old).unwrap(), 2);
            assert!(busy.path().exists());
        }
        #[cfg(not(windows))]
        assert_eq!(clean(root, ".part", old).unwrap(), 2);
        assert!(!root.join(".reclip-HJnMqZ.part").exists());
        assert!(!root.join(".reclip-stage1").exists());
        for name in keep {
            assert!(root.join(name).exists(), "{name}");
        }
        assert!(root.join(".reclip-stage2/holiday.mp4").exists());
        assert!(root.join(".reclip-delete-stage3/.tmpAbC123.mp4").exists());
        assert!(clean(&root.join("missing"), ".part", old).is_err());
    }
}
