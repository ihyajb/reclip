use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use directories::BaseDirs;
use reclip_core::{
    AppSound, MAX_APPS, MAX_SECONDS, MIN_SECONDS, Settings, Shortcut, can_name, clean_name,
    valid_shortcuts,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub paused: bool,
    #[serde(default)]
    pub catalog_version: u8,
    #[serde(flatten)]
    pub settings: Settings,
}

/// Raise this when a saved game list needs a one-time change.
pub const CATALOG_VERSION: u8 = 4;

/// Versions before 0.2 stored one save key, or Off.
#[derive(Deserialize)]
struct SingleKey {
    save_key: Option<String>,
    shortcuts: Option<serde::de::IgnoredAny>,
}

impl SingleKey {
    fn upgrade(self) -> Result<Option<Vec<Shortcut>>> {
        let (Some(key), None) = (self.save_key, self.shortcuts) else {
            return Ok(None);
        };
        if key == "Off" {
            return Ok(Some(Vec::new()));
        }
        let trigger = key.parse().map_err(anyhow::Error::msg)?;
        Ok(Some(vec![Shortcut::whole_replay(trigger)]))
    }
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            paused: false,
            catalog_version: CATALOG_VERSION,
            settings: Settings::default(),
        }
    }
}

pub fn location() -> Result<PathBuf> {
    let dirs = BaseDirs::new().context("Cannot find the current user's settings folder")?;
    Ok(dirs.data_local_dir().join("Reclip").join("settings.json"))
}

pub fn load(path: &Path) -> Result<Preferences> {
    let bytes = match fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Preferences::default()),
        Err(e) => return Err(e).context("Cannot read Reclip settings"),
    };
    let mut config: Preferences =
        serde_json::from_slice(&bytes).context("Invalid Reclip settings")?;
    let old: SingleKey = serde_json::from_slice(&bytes).context("Invalid Reclip settings")?;
    let settings = &mut config.settings;
    if let Some(list) = old.upgrade().context("Invalid save key")? {
        settings.shortcuts = list;
    }
    settings.shortcuts = valid_shortcuts(&settings.shortcuts);
    // Settings saved before full recordings or screenshots can already use
    // Alt+F8 or F7. Preserve that action without claiming another global key.
    settings.settle_keys();
    settings.custom_quality = settings.custom_quality.clamped();
    settings.apps = sound_apps(&settings.apps)?;
    settings.buffer_seconds = settings.buffer_seconds.clamp(MIN_SECONDS, MAX_SECONDS);
    settings.mix = settings.mix.clamped();
    if let Some(device) = &settings.microphone_device {
        ensure!(
            !device.id.trim().is_empty() && !device.id.contains('\0') && device.id.len() <= 4096,
            "Invalid microphone ID"
        );
    }
    ensure!(
        settings.folder.is_absolute(),
        "The clips folder must be an absolute path"
    );
    ensure!(
        settings.screenshot_folder.is_absolute(),
        "The screenshots folder must be an absolute path"
    );
    let mut games: Vec<String> = Vec::new();
    for entry in &settings.games {
        let name = game(entry)?;
        if !games.iter().any(|g| g.eq_ignore_ascii_case(&name)) {
            games.push(name);
        }
    }
    if config.catalog_version == 0 {
        reclip_core::upgrade_default_games(&mut games);
    }
    if config.catalog_version < CATALOG_VERSION {
        reclip_core::replace_fivem_entry(&mut games);
        reclip_core::add_new_defaults(&mut games, config.catalog_version);
        config.catalog_version = CATALOG_VERSION;
    }
    let names = std::mem::take(&mut settings.game_names);
    settings.games = games;
    for (entry, name) in names {
        name_game(settings, &entry, &name);
    }
    Ok(config)
}

/// Resuming replaces a settings file that can't be read. Keep a copy, since
/// a typo or a newer version might be all that is wrong with it.
pub fn keep_unreadable(path: &Path) -> io::Result<PathBuf> {
    let copy = path.with_extension("invalid.json");
    fs::copy(path, &copy)?;
    Ok(copy)
}

pub fn store(path: &Path, config: &Preferences) -> Result<()> {
    store_json(path, config)
}

pub fn store_json(path: &Path, config: &impl Serialize) -> Result<()> {
    let dir = path.parent().context("Cannot find settings folder")?;
    fs::create_dir_all(dir).context("Cannot create settings folder")?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut file, config)?;
    file.as_file().sync_all()?;
    file.persist(path).context("Cannot replace settings file")?;
    Ok(())
}

pub fn check_folder(folder: &Path) -> Result<()> {
    ensure!(folder.is_absolute(), "Choose a folder with a full path");
    fs::create_dir_all(folder).with_context(|| format!("Cannot open {}", folder.display()))?;
    // Test creation on the chosen volume. Do not move/delete existing clips.
    let probe = tempfile::Builder::new()
        .prefix(".reclip-check-")
        .tempfile_in(folder)
        .with_context(|| format!("Cannot write to {}", folder.display()))?;
    probe.close()?;
    Ok(())
}

fn sound_apps(list: &[AppSound]) -> Result<Vec<AppSound>> {
    let mut apps: Vec<AppSound> = Vec::new();
    for entry in list {
        let exe = sound_app(&entry.exe)?;
        if apps.len() < MAX_APPS && !apps.iter().any(|a| a.exe.eq_ignore_ascii_case(&exe)) {
            apps.push(
                AppSound {
                    exe,
                    ..entry.clone()
                }
                .clamped(),
            );
        }
    }
    Ok(apps)
}

/// One exact program. A pattern could take in apps nobody chose.
pub fn sound_app(input: &str) -> Result<String> {
    let name = executable(input).context("Choose an app such as Discord.exe")?;
    ensure!(!name.contains('*'), "Choose one app at a time");
    ensure!(
        !crate::apps::part_of_windows(&name),
        "{name} starts other programs, so it can't be recorded on its own"
    );
    Ok(name)
}

/// Name a listed game. Built-in games keep the name they have.
pub fn name_game(settings: &mut Settings, entry: &str, name: &str) {
    let same = |game: &&String| game.eq_ignore_ascii_case(entry);
    let Some(entry) = settings.games.iter().find(same).cloned() else {
        return;
    };
    let name = clean_name(name);
    if name.is_empty() || !can_name(&entry) {
        settings.game_names.remove(&entry);
    } else {
        settings.game_names.insert(entry, name);
    }
}

/// A program, or a program and window title such as `java*.exe|Minecraft*`.
pub fn game(input: &str) -> Result<String> {
    let Some((exe, title)) = input.split_once('|') else {
        return executable(input);
    };
    let (exe, title) = (executable(exe)?, title.trim());
    ensure!(
        title.encode_utf16().count() <= 255
            && !title.chars().any(|c| c.is_control() || c == '|')
            && title.chars().filter(|c| c.is_alphanumeric()).count() >= 3,
        "Enter a window title after |, such as javaw.exe|Minecraft*"
    );
    Ok(format!("{exe}|{title}"))
}

pub fn executable(input: &str) -> Result<String> {
    let value = input.trim();
    ensure!(
        value.len() > 4
            && value.encode_utf16().count() <= 255
            && value.to_ascii_lowercase().ends_with(".exe")
            && !value
                .chars()
                .any(|c| c.is_control() || "<>:\"/\\|?".contains(c))
            // A pattern still has to name something. `*.exe` would record
            // every app on the PC.
            && (!value.contains('*')
                || value[..value.len() - 4]
                    .chars()
                    .filter(|c| c.is_alphanumeric())
                    .count()
                    >= 3)
            && !value.eq_ignore_ascii_case("reclip.exe")
            && !value.eq_ignore_ascii_case("reclip-gallery.exe"),
        "Enter a game filename such as cs2.exe or Game_*.exe"
    );
    Ok(value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_pause_and_empty_watch_list_without_touching_old_clips() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings/settings.json");
        let mut pref = load(&path).unwrap();
        assert_eq!(pref.settings.buffer_seconds, 30);
        pref.settings.folder = root.path().join("My clips 🎮");
        check_folder(&pref.settings.folder).unwrap();
        store(&path, &pref).unwrap();
        assert_eq!(load(&path).unwrap(), pref);
        let clip = pref.settings.folder.join("round.mp4");
        fs::write(&clip, b"old clip").unwrap();
        pref.paused = true;
        pref.settings.games.clear();
        pref.settings.folder = root.path().join("new");
        check_folder(&pref.settings.folder).unwrap();
        store(&path, &pref).unwrap();
        assert_eq!(load(&path).unwrap(), pref);
        assert_eq!(fs::read(&clip).unwrap(), b"old clip");
    }

    #[test]
    fn unreadable_settings_are_copied_before_they_are_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        assert!(keep_unreadable(&path).is_err());
        fs::write(&path, b"{\"games\": [\"mine.exe\",]}").unwrap();
        assert!(load(&path).is_err());
        let copy = keep_unreadable(&path).unwrap();
        store(&path, &Preferences::default()).unwrap();
        assert_eq!(copy.file_name().unwrap(), "settings.invalid.json");
        assert!(fs::read_to_string(copy).unwrap().contains("mine.exe"));
        assert!(load(&path).is_ok());
    }

    #[test]
    fn catalog_upgrades_only_apply_to_legacy_preferences() {
        let fresh = Preferences::default();
        assert_eq!(fresh.catalog_version, CATALOG_VERSION);
        let legacy: Preferences = serde_json::from_str(r#"{"games":[]}"#).unwrap();
        assert_eq!(legacy.catalog_version, 0);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, b"{\"games\":[]}").unwrap();
        let old = load(&path).unwrap();
        assert!(old.settings.games.is_empty());
        assert_eq!(old.catalog_version, fresh.catalog_version);
        store(&path, &old).unwrap();
        assert_eq!(load(&path).unwrap(), old);
        fs::write(
            &path,
            br#"{"catalog_version":1,"games":["FiveM_GTAProcess.exe","x.exe"]}"#,
        )
        .unwrap();
        let old = load(&path).unwrap();
        assert_eq!(old.settings.games, ["FiveM_*GTAProcess.exe", "x.exe"]);
        assert_eq!(old.catalog_version, CATALOG_VERSION);
        store(&path, &old).unwrap();
        assert_eq!(load(&path).unwrap(), old);
    }

    #[test]
    fn games_can_name_a_window_title() {
        assert_eq!(game("cs2.exe").unwrap(), "cs2.exe");
        assert_eq!(
            game(" javaw.exe | My Pack* ").unwrap(),
            "javaw.exe|My Pack*"
        );
        for bad in ["javaw.exe|", "javaw.exe|*", "javaw|Pack", "a.exe|Pack|2"] {
            assert!(game(bad).is_err(), "{bad}");
        }
        assert!(sound_app("javaw.exe|Minecraft*").is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let pref = Preferences::default();
        store(&path, &pref).unwrap();
        assert_eq!(load(&path).unwrap(), pref);
    }

    #[test]
    fn names_belong_to_listed_games_without_a_built_in_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            r#"{"games":["Mine.exe","cs2.exe","Empty.exe"],"game_names":{
                "mine.EXE":"My: Game ","cs2.exe":"Counter","Empty.exe":"?","Gone.exe":"Gone"}}"#,
        )
        .unwrap();
        let mut pref = load(&path).unwrap();
        let names = |pref: &Preferences| Vec::from_iter(pref.settings.game_names.clone());
        assert_eq!(names(&pref), [("Mine.exe".into(), "My Game".into())]);
        store(&path, &pref).unwrap();
        assert_eq!(load(&path).unwrap(), pref);
        name_game(&mut pref.settings, "MINE.exe", "Better");
        assert_eq!(names(&pref), [("Mine.exe".into(), "Better".into())]);
        name_game(&mut pref.settings, "Mine.exe", " ");
        assert!(names(&pref).is_empty());
    }

    #[test]
    fn audio_preferences_and_custom_game_lists_survive_an_upgrade() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(
            &path,
            r#"{"games":["My Game.exe"],"audio":"Off","mix":{"mic_level":211,"gate_db":-95}}"#,
        )
        .unwrap();
        let mut pref = load(&path).unwrap();
        assert_eq!(pref.settings.games, ["My Game.exe"]);
        assert_eq!(pref.catalog_version, CATALOG_VERSION);
        assert_eq!(pref.settings.mix.game_level, 100);
        assert_eq!(pref.settings.mix.mic_level, 150);
        assert_eq!(pref.settings.mix.gate_db, Some(-70));
        assert!(pref.settings.mix.suppression);
        assert!(!pref.settings.mic_enabled());
        pref.settings.microphone_device = Some(reclip_core::MicrophoneDevice {
            id: "{stable-id}".into(),
            name: "Headset microphone".into(),
        });
        pref.settings.mix.separate_tracks = true;
        pref.settings.save_feedback = reclip_core::SaveFeedback::Both;
        store(&path, &pref).unwrap();
        assert_eq!(load(&path).unwrap(), pref);
        fs::write(
            &path,
            r#"{"microphone_device":{"id":"a\u0000b","name":"Desk"}}"#,
        )
        .unwrap();
        assert!(load(&path).is_err());
    }

    #[test]
    fn the_single_save_key_becomes_the_first_shortcut_once() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        for key in ["F6", "F7", "F8", "F9", "F10", "F11"] {
            fs::write(&path, format!(r#"{{"save_key":"{key}"}}"#)).unwrap();
            let pref = load(&path).unwrap();
            assert_eq!(
                pref.settings.shortcuts,
                [Shortcut::whole_replay(key.parse().unwrap())]
            );
            store(&path, &pref).unwrap();
            assert_eq!(load(&path).unwrap(), pref);
        }
        fs::write(&path, r#"{"save_key":"Off"}"#).unwrap();
        let mut pref = load(&path).unwrap();
        assert!(pref.settings.shortcuts.is_empty());
        // An empty list stays empty after it is stored in the new form.
        store(&path, &pref).unwrap();
        assert_eq!(load(&path).unwrap(), pref);
        pref.settings.shortcuts = [("F9", None), ("Alt+F10", Some(30)), ("Pad View+RB", None)]
            .map(|(text, seconds)| Shortcut {
                trigger: text.parse().unwrap(),
                seconds,
            })
            .to_vec();
        store(&path, &pref).unwrap();
        assert_eq!(load(&path).unwrap(), pref);
    }

    #[test]
    fn upgrading_keeps_the_save_action_and_disarms_a_conflicting_record_key() {
        use reclip_core::{Action, Trigger};

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        for (json, seconds) in [
            (r#"{"save_key":"Alt+F8"}"#, None),
            (
                r#"{"shortcuts":[{"trigger":"alt+f8","seconds":15}]}"#,
                Some(15),
            ),
            (
                r#"{"shortcuts":[{"trigger":"Alt+F8"}],"record_key":"Alt+F8"}"#,
                None,
            ),
        ] {
            fs::write(&path, json).unwrap();
            let pref = load(&path).unwrap();
            assert_eq!(pref.settings.record_key, None);
            let binds = pref.settings.binds();
            assert_eq!(binds.len(), 2);
            assert_eq!(binds[1].action, Action::Screenshot);
            assert_eq!(binds[0].trigger, Trigger::ALT_F8);
            assert_eq!(binds[0].action, Action::Save(seconds));
            store(&path, &pref).unwrap();
            assert_eq!(load(&path).unwrap(), pref);
        }
        fs::write(&path, r#"{"save_key":"F8"}"#).unwrap();
        assert_eq!(
            load(&path).unwrap().settings.record_key,
            Some(Trigger::ALT_F8)
        );
        fs::write(&path, r#"{"save_key":"Alt+F8","record_key":"F9"}"#).unwrap();
        let settings = load(&path).unwrap().settings;
        assert_eq!(settings.record_key, Some("F9".parse().unwrap()));
        assert_eq!(settings.binds()[1].action, Action::Record);
    }

    #[test]
    fn upgrading_keeps_f7_for_whatever_used_it_before_screenshots() {
        use reclip_core::{Action, Trigger};

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        for (json, action) in [
            (r#"{"save_key":"F7"}"#, Action::Save(None)),
            (r#"{"record_key":"F7"}"#, Action::Record),
            (r#"{"save_key":"F8"}"#, Action::Screenshot),
        ] {
            fs::write(&path, json).unwrap();
            let pref = load(&path).unwrap();
            let bind = pref.settings.binds().into_iter();
            let owner = bind.filter(|bind| bind.trigger == Trigger::F7);
            assert_eq!(owner.map(|b| b.action).collect::<Vec<_>>(), [action]);
            assert!(!pref.settings.keys_clash());
            // An earlier version never asked for push to talk.
            assert_eq!(pref.settings.talk_key, None);
            store(&path, &pref).unwrap();
            assert_eq!(load(&path).unwrap(), pref);
        }
        fs::write(&path, r#"{"talk_key":"left alt","screenshot_key":"F9"}"#).unwrap();
        let mut pref = load(&path).unwrap();
        assert_eq!(pref.settings.talk_key, Some("Left Alt".parse().unwrap()));
        pref.settings.screenshot_folder = root.path().join("Shots");
        store(&path, &pref).unwrap();
        assert_eq!(load(&path).unwrap(), pref);
        for bad in [
            r#"{"talk_key":"Enter"}"#,
            r#"{"screenshot_key":"W"}"#,
            r#"{"screenshot_folder":"Shots"}"#,
        ] {
            fs::write(&path, bad).unwrap();
            assert!(load(&path).is_err(), "{bad}");
        }
    }

    #[test]
    fn chosen_apps_and_custom_quality_are_validated() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(
            &path,
            r#"{"quality":"Custom","custom_quality":{"height":720,"fps":60,"mbps":900},
                "apps":[{"exe":"Discord.exe","level":250},{"exe":"discord.EXE"},
                        {"exe":"Spotify.exe","enabled":false}]}"#,
        )
        .unwrap();
        let pref = load(&path).unwrap();
        assert_eq!(pref.settings.video(), (720, 60, 50_000_000));
        assert!(pref.settings.game_sound);
        assert_eq!(pref.settings.apps.len(), 2);
        assert_eq!(pref.settings.apps[0].level, 150);
        assert!(pref.settings.apps[0].enabled && !pref.settings.apps[1].enabled);
        store(&path, &pref).unwrap();
        assert_eq!(load(&path).unwrap(), pref);
        for name in ["Disc*.exe", "Discord", r"C:\Discord.exe", "reclip.exe"] {
            assert!(sound_app(name).is_err());
            let text = format!(r#"{{"apps":[{{"exe":"{name}"}}]}}"#);
            fs::write(&path, text).unwrap();
            assert!(load(&path).is_err());
        }
    }

    #[test]
    fn manually_edited_settings_are_validated() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        fs::write(
            &path,
            r#"{"buffer_seconds":250,"games":["GAME.Exe","game.exe"]}"#,
        )
        .unwrap();
        let mut pref = load(&path).unwrap();
        assert_eq!(pref.settings.shortcuts, [Shortcut::default()]);
        assert!(!pref.settings.hide_capture_border);
        // Settings saved by builds before update reminders still load.
        assert!(pref.settings.update_reminders);
        assert!(pref.settings.mic_enabled());
        pref.settings.microphone = false;
        pref.settings.update_reminders = false;
        pref.settings.hide_capture_border = true;
        for text in [
            r#"{"save_key":"F12"}"#,
            r#"{"shortcuts":[{"trigger":"W"}]}"#,
        ] {
            fs::write(&path, text).unwrap();
            assert!(load(&path).is_err());
        }
        assert_eq!(pref.settings.buffer_seconds, 120);
        assert_eq!(pref.settings.games, ["GAME.Exe"]);
        for name in [
            "*.exe",
            "a*b.exe",
            "**--**.exe",
            "game*",
            ".exe",
            "game",
            "dir/game.exe",
            r"C:\game.exe",
            "Reclip.exe",
        ] {
            assert!(executable(name).is_err());
        }
        assert_eq!(executable(" Game_*.exe ").unwrap(), "Game_*.exe");
    }
}
