//! Shared only so deletion and storage cleanup can forget derived images even
//! when the gallery isn't running. No preview data lives beside the originals.
use super::Clip;
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
};

pub const PARTS: [&str; 3] = ["card", "strip", "peaks"];

pub fn directory() -> Option<PathBuf> {
    let base = directories::BaseDirs::new()?;
    Some(base.data_local_dir().join("Reclip").join("previews"))
}

/// These are disposable lookup keys, never authority to move or delete clips.
/// Hashing the OS path directly also distinguishes non-Unicode filenames.
fn hash(value: impl Hash) -> u64 {
    let mut state = DefaultHasher::new();
    value.hash(&mut state);
    state.finish()
}

pub fn folder_id(folder: &Path) -> u64 {
    // Resolve aliases once per scan. Deleting through another route to the
    // same clips folder should forget those previews too.
    let resolved = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_owned());
    #[cfg(windows)]
    let resolved = super::catalog::dos_key(&resolved).unwrap_or(resolved);
    hash(resolved)
}

pub fn id(clip: &Clip) -> u64 {
    hash((
        clip.path.file_name(),
        clip.bytes,
        clip.modified,
        clip.identity,
    ))
}

pub fn stem(folder: u64, clip: &Clip) -> String {
    format!("{folder:016x}-{:016x}", id(clip))
}

pub fn plain_directory(path: &Path) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    #[cfg(windows)]
    if super::recycle::is_reparse_point(&meta) {
        return false;
    }
    meta.is_dir() && !meta.is_symlink()
}

pub(super) fn discard(clip: &Clip) {
    if let Some(root) = directory().filter(|d| plain_directory(d)) {
        let name = stem(folder_id(clip.path.parent().unwrap_or(Path::new(""))), clip);
        for part in PARTS {
            let _ = fs::remove_file(root.join(format!("{name}.{part}")));
        }
    }
}
