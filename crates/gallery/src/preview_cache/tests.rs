use super::*;
use reclip_core::library;
use std::time::Duration;

const LENGTH: u64 = 30_000;

fn clip(directory: &Path) -> Clip {
    fs::create_dir_all(directory).unwrap();
    fs::write(directory.join("clip.mp4"), b"video").unwrap();
    library::scan(directory).unwrap().pop().unwrap()
}

fn image(n: u8) -> Frame {
    Frame {
        width: 16,
        height: 8,
        bgra: [n, 120, 210, 255].repeat(16 * 8),
    }
}

#[test]
fn persistent_previews_preserve_all_slots_and_track_levels() {
    let temp = tempfile::tempdir().unwrap();
    let clip = clip(temp.path());
    let dir = temp.path().join("cache");
    let mix = TrackMix {
        game: 100,
        mic: 0,
        apps: Some(37),
    };
    let peaks = (0..waveform_bins(LENGTH))
        .map(|i| i as u8)
        .collect::<Vec<_>>();
    {
        let cache = Cache::at(dir.clone());
        let entry = cache.entry(&clip);
        entry.save_card(&image(25), LENGTH);
        let mut sheet = Sheet::start(0, &image(0)).unwrap();
        for index in (1..CELLS).rev() {
            sheet.put(index, &image(20 * index as u8));
        }
        entry.save_strip(sheet, LENGTH);
        entry.save_peaks(LENGTH, mix, &peaks);
    }
    let cache = Cache::at(dir);
    let entry = cache.entry(&clip);
    let (card, length) = entry.card().unwrap();
    assert_eq!((card.width, card.height, length), (16, 8, LENGTH));
    assert!(card.bgra[0].abs_diff(25) < 6 && card.bgra[2].abs_diff(210) < 6);
    let cells = entry.strip(LENGTH).unwrap();
    assert_eq!(cells.len(), CELLS);
    for (index, cell) in cells.iter().enumerate() {
        assert_eq!((cell.width, cell.height), (16, 8));
        assert!(cell.bgra[0].abs_diff(20 * index as u8) < 6);
    }
    assert!(entry.strip(LENGTH / 2).is_none());
    assert_eq!(entry.peaks(LENGTH, mix), Some(peaks));
    for other in [
        TrackMix { mic: 1, ..mix },
        TrackMix { game: 0, ..mix },
        TrackMix { apps: None, ..mix },
        TrackMix {
            apps: Some(0),
            ..mix
        },
    ] {
        assert!(entry.peaks(LENGTH, other).is_none());
    }
    assert!(entry.peaks(LENGTH - 1, mix).is_none());
}

#[test]
fn checked_renames_transfer_complete_entries_and_charge_each_only_once() {
    let temp = tempfile::tempdir().unwrap();
    let clips = temp.path().join("clips");
    let file = clip(&clips);
    let dir = temp.path().join("cache");
    let cache = Cache::at(dir.clone());
    let pending = cache.maintenance(&clips, std::slice::from_ref(&file));
    let entry = cache.entry(&file);
    assert!(entry.save_card(&image(55), LENGTH));
    let mut sheet = Sheet::start(0, &image(11)).unwrap();
    for i in 1..CELLS {
        sheet.put(i, &image(i as u8));
    }
    entry.save_strip(sheet, LENGTH);
    let mix = TrackMix {
        game: 100,
        mic: 75,
        apps: None,
    };
    let peaks = vec![42; waveform_bins(LENGTH)];
    entry.save_peaks(LENGTH, mix, &peaks);
    let usage = cache.bytes().unwrap();
    let original = PARTS.map(|part| entry.load(part).unwrap().1);
    let prepare = || RenameTarget::prepare(file.clone(), clips.clone()).unwrap();
    fs::write(clips.join("other.mp4"), b"other").unwrap();
    assert!(cache.rename(prepare(), "other").is_err());
    assert_eq!(entry.saved_duration(), Some(LENGTH));
    assert_eq!(cache.bytes(), Some(usage));
    let moved = cache.rename(prepare(), "new").unwrap();
    pending.run();
    assert_eq!(cache.bytes(), Some(usage));
    assert_eq!(Index::scan(&dir).unwrap().bytes, usage);
    let destination = cache.entry(&moved);
    for (part, data) in PARTS.into_iter().zip(original) {
        assert!(!dir.join(entry.name(part)).exists());
        assert_eq!(destination.load(part).unwrap().1[HEADER..], data[HEADER..]);
    }
    assert_eq!(destination.peaks(LENGTH, mix), Some(peaks));
    assert_eq!(destination.strip(LENGTH).unwrap().len(), CELLS);
    assert!(destination.card().is_some());
}

#[test]
fn clear_and_disable_survive_restarts_and_ignore_late_writes() {
    let temp = tempfile::tempdir().unwrap();
    let clip = clip(temp.path());
    let dir = temp.path().join("cache");
    let cache = Cache::at(dir.clone());
    assert_eq!(cache.limit(), 128);
    let late = cache.entry(&clip);
    late.save_card(&image(50), LENGTH);
    assert!(late.card().is_some());
    assert!(cache.bytes().is_some_and(|bytes| bytes > 0));
    {
        let _guard = cache.0.index.lock().unwrap();
        assert_eq!(cache.bytes(), None);
    }
    let foreign = dir.join("other.card");
    fs::write(&foreign, b"keep").unwrap();
    let interrupted = dir.join(".writing-X20dta.tmp");
    let unrelated = dir.join(".writing-important.tmp");
    fs::write(&interrupted, b"partial").unwrap();
    fs::write(&unrelated, b"keep").unwrap();
    cache.configure(None).unwrap();
    assert_eq!(cache.bytes(), Some(0));
    assert!(!interrupted.exists() && unrelated.exists());
    late.save_card(&image(70), LENGTH);
    assert!(cache.entry(&clip).card().is_none());
    cache.entry(&clip).save_card(&image(150), LENGTH);
    assert!(cache.entry(&clip).card().is_some());
    cache.configure(Some(0)).unwrap();
    let disabled = Cache::at(dir.clone());
    assert_eq!(disabled.limit(), 0);
    disabled.entry(&clip).save_card(&image(3), LENGTH);
    disabled.configure(Some(64)).unwrap();
    let enabled = Cache::at(dir.clone());
    assert_eq!(enabled.limit(), 64);
    assert!(enabled.entry(&clip).card().is_none());
    assert_eq!(fs::read(foreign).unwrap(), b"keep");
    assert_eq!(fs::read(clip.path).unwrap(), b"video");
    assert!(enabled.configure(Some(u32::MAX)).is_err());
    fs::write(dir.join(BUDGET), b"x").unwrap();
    assert_eq!(Cache::at(dir.clone()).limit(), 0);
    fs::write(dir.join(BUDGET), [128, 0, 0, 0, 42]).unwrap();
    assert_eq!(Cache::at(dir).limit(), 0);
}

#[test]
fn overlapping_galleries_cannot_repopulate_a_clear_or_override_off() {
    let temp = tempfile::tempdir().unwrap();
    let file = clip(temp.path());
    let dir = temp.path().join("cache");
    let first = Cache::at(dir.clone());
    let second = Cache::at(dir.clone());
    let old = first.entry(&file);
    assert!(old.save_card(&image(3), LENGTH));
    let busy = writer_lock(&dir).unwrap();
    assert!(second.entry(&file).card().is_some());
    assert!(!second.entry(&file).save_card(&image(8), LENGTH));
    assert!(second.configure(Some(0)).is_err());
    drop(busy);
    second.configure(None).unwrap();
    assert!(!old.save_card(&image(5), LENGTH));
    assert!(!old.enabled());
    assert_eq!(first.limit(), DEFAULT_MB);
    assert!(second.entry(&file).card().is_none());
    let ongoing = first.entry(&file);
    assert!(ongoing.save_card(&image(9), LENGTH));
    second.configure(Some(0)).unwrap();
    assert!(!ongoing.save_card(&image(12), LENGTH));
    assert_eq!(first.limit(), 0);
    assert!(!first.entry(&file).save_card(&image(15), LENGTH));
    assert!(Index::scan(&dir).unwrap().entries.is_empty());
    // Clearing from the older window also keeps the newer Off preference.
    first.configure(None).unwrap();
    assert_eq!(Cache::at(dir).limit(), 0);
}

#[test]
fn invalidation_uses_unfiltered_clip_identity_and_only_the_requested_folder() {
    let temp = tempfile::tempdir().unwrap();
    let one = temp.path().join("first");
    let a = clip(&one);
    let b = clip(&temp.path().join("second"));
    let dir = temp.path().join("cache");
    let cache = Cache::at(dir.clone());
    for item in [&a, &b] {
        cache.entry(item).save_card(&image(55), LENGTH);
    }
    cache.maintenance(&one, std::slice::from_ref(&a)).run();
    assert!(cache.entry(&a).card().is_some());
    fs::write(&a.path, b"replacement").unwrap();
    assert!(!a.unchanged());
    assert!(cache.entry(&a).card().is_none());
    let files = library::scan(&one).unwrap();
    assert!(cache.entry(&files[0]).card().is_none());
    cache.maintenance(&one, &files).run();
    cache.entry(&a).save_card(&image(80), LENGTH);
    assert!(!dir.join(cache.entry(&a).name(PARTS[0])).exists());
    assert!(cache.entry(&b).card().is_some());
    fs::remove_file(&b.path).unwrap();
    cache.maintenance(b.path.parent().unwrap(), &[]).run();
    let remaining: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(remaining, ["writer.lock"]);
}

#[test]
fn delayed_maintenance_cannot_discard_a_new_clip() {
    let temp = tempfile::tempdir().unwrap();
    let file = clip(temp.path());
    let cache = Cache::at(temp.path().join("cache"));
    let stale = cache.maintenance(temp.path(), &[]);
    let current = cache.maintenance(temp.path(), std::slice::from_ref(&file));
    assert!(cache.entry(&file).save_card(&image(25), LENGTH));
    current.run();
    stale.run();
    assert!(cache.entry(&file).card().is_some());
    let previous = cache.maintenance(temp.path(), &[]);
    cache.configure(None).unwrap();
    assert!(cache.entry(&file).save_card(&image(65), LENGTH));
    previous.run();
    assert!(cache.entry(&file).card().is_some());
}

#[cfg(unix)]
#[test]
fn an_alias_to_a_clips_folder_shares_one_set_of_previews() {
    let temp = tempfile::tempdir().unwrap();
    let direct = temp.path().join("clips");
    let file = clip(&direct);
    let alias = temp.path().join("alias");
    std::os::unix::fs::symlink(&direct, &alias).unwrap();
    let other = library::scan(&alias).unwrap().pop().unwrap();
    let cache = Cache::at(temp.path().join("cache"));
    cache
        .maintenance(&alias, std::slice::from_ref(&other))
        .run();
    assert!(cache.entry(&other).save_card(&image(25), LENGTH));
    cache
        .maintenance(&direct, std::slice::from_ref(&file))
        .run();
    assert!(cache.entry(&file).card().is_some());
    cache.maintenance(&alias, &[]).run();
    assert!(cache.entry(&file).card().is_none());
}

#[test]
fn a_failed_first_seek_keeps_later_cells_at_their_real_positions() {
    let mut partial = Sheet::start(6, &image(42)).unwrap();
    partial.put(11, &image(83));
    let cells: Vec<_> = partial
        .frames()
        .map(|(index, frame)| (index, frame.bgra[0]))
        .collect();
    assert_eq!(cells, [(6, 42), (11, 83)]);
}

#[test]
fn incomplete_misplaced_damaged_and_oversized_data_are_misses() {
    let temp = tempfile::tempdir().unwrap();
    let a = clip(temp.path());
    let b = clip(&temp.path().join("another"));
    let dir = temp.path().join("cache");
    let cache = Cache::at(dir.clone());
    let entry = cache.entry(&a);
    let mut sheet = Sheet::start(0, &image(1)).unwrap();
    for _ in 1..CELLS {
        sheet.put(1, &image(3));
    }
    entry.save_strip(sheet, LENGTH);
    assert!(!entry.has_strip(LENGTH));
    entry.save_card(&image(100), LENGTH);
    let path = dir.join(entry.name(PARTS[0]));
    fs::copy(&path, dir.join(cache.entry(&b).name(PARTS[0]))).unwrap();
    assert!(cache.entry(&b).card().is_none());
    let mut data = fs::read(&path).unwrap();
    assert!(decode(&data[HEADER..], 8, 1, 1).is_none());
    data[8] ^= 1;
    fs::write(&path, data).unwrap();
    assert!(entry.card().is_none());
    File::create(&path).unwrap().set_len(MAX_ENTRY + 1).unwrap();
    assert!(entry.card().is_none());
    fs::write(&path, b"RCP").unwrap();
    assert!(entry.card().is_none());
    entry.save_card(&image(90), LENGTH);
    assert!(entry.card().is_some());
}

#[test]
fn disk_budget_evicts_oldest_and_accounts_for_replacement() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut index = Index::scan(root).unwrap();
    let name = |i: u64| format!("{:016x}-{i:016x}.card", 0);
    let date = SystemTime::UNIX_EPOCH;
    for i in 0..5 {
        fs::write(root.join(name(i)), [0; 45]).unwrap();
        index.insert(name(i), date + Duration::from_secs(i), 45);
    }
    fs::write(root.join(name(0)), [1; 15]).unwrap();
    index.insert(name(0), date + Duration::from_secs(99), 15);
    assert_eq!(index.bytes, 195);
    index.trim(root, 130).unwrap();
    assert_eq!(index.bytes, 105);
    assert_eq!(Index::scan(root).unwrap().bytes, 105);
    assert!(root.join(name(0)).exists() && !root.join(name(1)).exists());
}

#[cfg(unix)]
#[test]
fn a_linked_cache_directory_cannot_clear_other_files() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("link");
    let original = temp.path().join("0000000000000000-123456789abcdef0.card");
    fs::write(&original, b"untouched").unwrap();
    symlink(temp.path(), &dir).unwrap();
    assert!(Cache::at(dir).configure(None).is_err());
    assert!(original.exists());
}
