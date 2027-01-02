//! Types shared across Reclip's two processes. Only the gallery needs a renderer.
mod audio;
mod color;
pub mod icons;
pub mod library;
pub mod log;
pub mod pads;
mod shortcuts;
mod talk;
pub use audio::{
    AppList, AppSound, AppStatus, AudioLevels, InputList, MAX_APPS, MicrophoneDevice, RecordingMix,
    SaveFeedback,
};
pub use color::Color;
pub use shortcuts::{
    Action, Bind, Key, MAX_SHORTCUTS, Modifiers, MouseButton, SAVE_LENGTHS, Shortcut, Trigger,
    valid_shortcuts,
};
pub use talk::{TalkKey, TalkReader};
pub mod updates;

use std::path::{Path, PathBuf};

use directories::UserDirs;
use serde::{Deserialize, Serialize};

/// The installed version used in Settings, the command line and update checks.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MIN_SECONDS: u32 = 20;
pub const MAX_SECONDS: u32 = 120;
pub const SAMPLE_RATE: u32 = 48_000;
pub const PCM_FRAME: usize = 4; // interleaved stereo, signed 16-bit little endian
pub const MIC_FRAME: usize = 2; // mono, signed 16-bit little endian

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub folder: PathBuf,
    pub screenshot_folder: PathBuf,
    pub buffer_seconds: u32,
    pub auto: bool,
    pub games: Vec<String>,
    /// What the user calls games without a built-in name, by their entry above.
    pub game_names: GameNames,
    pub quality: Quality,
    /// Used when the quality is Custom, and remembered otherwise.
    pub custom_quality: CustomQuality,
    pub audio: Audio,
    /// With the Game source, whether to record the game itself.
    pub game_sound: bool,
    /// With the Game source, other apps to record alongside it.
    pub apps: Vec<AppSound>,
    pub microphone: bool,
    pub microphone_device: Option<MicrophoneDevice>,
    pub mix: RecordingMix,
    pub save_feedback: SaveFeedback,
    pub shortcuts: Vec<Shortcut>,
    /// Starts and stops a full recording.
    pub record_key: Option<Trigger>,
    pub screenshot_key: Option<Trigger>,
    /// Record the microphone only while this is held. None keeps it open.
    pub talk_key: Option<TalkKey>,
    pub hide_capture_border: bool,
    pub update_reminders: bool,
    /// Install a newer release when Reclip opens, before anything records.
    pub auto_update: bool,
    /// Explain in the editor why a clip's audio can't be adjusted.
    pub audio_tip: bool,
    /// Main buttons and selections in the gallery.
    pub accent: Color,
}

impl Settings {
    /// Preserve the promise of silent recording for existing Audio Off profiles.
    pub fn mic_enabled(&self) -> bool {
        self.microphone && self.audio != Audio::Off
    }

    /// The key that opens the microphone, if it is recorded at all.
    pub fn push_to_talk(&self) -> Option<TalkKey> {
        self.talk_key.filter(|_| self.mic_enabled())
    }

    /// Maximum height, frames per second and target bits per second.
    pub fn video(&self) -> (u32, u32, u32) {
        self.quality.parameters().unwrap_or_else(|| {
            let custom = self.custom_quality.clamped();
            (custom.height, custom.fps, custom.mbps * 1_000_000)
        })
    }

    /// Apps to record besides the game. All apps already includes them.
    pub fn recorded_apps(&self) -> impl Iterator<Item = &AppSound> {
        self.apps
            .iter()
            .filter(|app| app.enabled && self.audio == Audio::Game)
    }

    pub fn set_mix(&mut self, mix: RecordingMix) {
        // Older clips keep one track, which is worth explaining again.
        self.audio_tip |= mix.separate_tracks && !self.mix.separate_tracks;
        self.mix = mix.clamped();
    }

    /// Sounds that can have their own track: the game or all apps, the
    /// microphone, and the listed apps together.
    pub fn sound_sources(&self) -> usize {
        let game = match self.audio {
            Audio::Off => false,
            Audio::System => true,
            Audio::Game => self.game_sound,
        };
        [
            game && self.mix.game_level != 0,
            self.mic_enabled() && self.mix.mic_level != 0,
            self.recorded_apps().any(|app| app.level != 0),
        ]
        .into_iter()
        .filter(|&used| used)
        .count()
    }

    /// Nominal size of an hour of full recording, with every audio track.
    pub fn hourly_bytes(&self) -> u64 {
        let (_, _, video_bps) = self.video();
        let audio_bps = match self.audio {
            Audio::Off => 0,
            _ if self.mix.separate_tracks && self.sound_sources() > 1 => 512_000,
            _ => 160_000,
        };
        u64::from(video_bps + audio_bps) / 8 * 3600
    }

    /// Nominal payload of the unsaved replay. The extra keyframe and any GPU
    /// surfaces, encoder allocations and saves in progress are separate.
    pub fn replay_bytes(&self, seconds: u32) -> u64 {
        let (_, _, video_bps) = self.video();
        let stereo = match self.audio {
            Audio::Off => 0,
            Audio::System => 1,
            Audio::Game => usize::from(self.game_sound) + self.recorded_apps().count(),
        };
        let frame = stereo * PCM_FRAME + usize::from(self.mic_enabled()) * MIC_FRAME;
        let pcm = u64::from(SAMPLE_RATE) * frame as u64;
        (u64::from(video_bps / 8) + pcm) * u64::from(seconds)
    }
}

impl Default for Settings {
    fn default() -> Self {
        let dirs = UserDirs::new();
        let folder = |known: fn(&UserDirs) -> Option<&Path>, name: &str| {
            dirs.as_ref()
                .map(|dirs| {
                    known(dirs).map_or_else(|| dirs.home_dir().join(name), Path::to_path_buf)
                })
                .unwrap_or_else(|| PathBuf::from(name))
                .join("Reclip")
        };
        Self {
            folder: folder(UserDirs::video_dir, "Videos"),
            screenshot_folder: folder(UserDirs::picture_dir, "Pictures"),
            buffer_seconds: 30,
            auto: true,
            games: DEFAULT_GAMES
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            game_names: GameNames::new(),
            quality: Quality::Balanced,
            custom_quality: CustomQuality::default(),
            audio: Audio::Game,
            game_sound: true,
            apps: Vec::new(),
            microphone: true,
            microphone_device: None,
            mix: RecordingMix::default(),
            save_feedback: SaveFeedback::default(),
            shortcuts: vec![Shortcut::default()],
            record_key: Some(Trigger::ALT_F8),
            screenshot_key: Some(Trigger::F7),
            talk_key: None,
            hide_capture_border: false,
            update_reminders: true,
            auto_update: false,
            audio_tip: true,
            accent: Color::default(),
        }
    }
}

mod games;
pub use games::{
    DEFAULT_GAMES, GameNames, add_new_defaults, can_name, clean_name, game_label, game_lookup,
    known_label, program_lookup, replace_fivem_entry, upgrade_default_games, window_entry,
    window_label, window_lookup,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    Performance,
    Balanced,
    High,
    Custom,
}

impl Quality {
    /// Maximum height, frames per second and target bits per second of a preset.
    pub fn parameters(self) -> Option<(u32, u32, u32)> {
        match self {
            Self::Performance => Some((720, 30, 5_000_000)),
            Self::Balanced => Some((1080, 60, 12_000_000)),
            Self::High => Some((1440, 60, 20_000_000)),
            Self::Custom => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomQuality {
    pub height: u32,
    pub fps: u32,
    /// Megabits per second.
    pub mbps: u32,
}

impl CustomQuality {
    pub const HEIGHTS: [u32; 5] = [480, 720, 1080, 1440, 2160];
    pub const RATES: [u32; 4] = [30, 60, 90, 120];
    pub const MIN_MBPS: u32 = 1;
    pub const MAX_MBPS: u32 = 50;

    /// H.264 decoders on phones, TVs and older PCs stop at 4K60.
    pub fn max_fps(height: u32) -> u32 {
        if height > 1440 { 60 } else { 120 }
    }

    pub fn clamped(self) -> Self {
        let height = self.height.clamp(360, 2160) & !1;
        Self {
            height,
            fps: self.fps.clamp(15, Self::max_fps(height)),
            mbps: self.mbps.clamp(Self::MIN_MBPS, Self::MAX_MBPS),
        }
    }
}

impl Default for CustomQuality {
    fn default() -> Self {
        Self {
            height: 720,
            fps: 60,
            mbps: 7,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Audio {
    Game,
    System,
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameWindow {
    pub hwnd: u64,
    pub pid: u32,
    pub title: String,
    pub exe: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Paused,
    Suspended {
        game: String,
    },
    #[default]
    Idle,
    Starting {
        game: String,
    },
    Recording {
        game: String,
        encoder: String,
        hardware: bool,
        width: u32,
        height: u32,
        fps: u32,
    },
    Error {
        message: String,
    },
}

/// Status for the settings UI only. Never persist a grant or assume the
/// border is invisible. Another capture session or workplace policy can win.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BorderStatus {
    #[default]
    Normal,
    Requesting,
    Denied,
    Restricted,
    Unavailable,
    ChangeFailed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MicStatus {
    #[default]
    Inactive,
    Starting,
    Live,
    Unavailable(String),
}

/// A full recording that is being written to disk.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingStatus {
    pub seconds: u32,
    pub bytes: u64,
    pub bookmarks: u32,
    /// Nothing is being added, for example while the game is minimized.
    pub waiting: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    pub microphone: MicStatus,
    #[serde(default)]
    pub inputs: InputList,
    /// Running apps to choose from, only while the picker is open.
    #[serde(default)]
    pub sound_apps: AppList,
    /// One entry for each of the settings' apps, in the same order.
    #[serde(default)]
    pub app_status: Vec<AppStatus>,
    #[serde(default)]
    pub testing_input: bool,
    #[serde(default)]
    pub start_on_login: bool,
    #[serde(default)]
    pub updates: updates::UpdateInfo,
    #[serde(default)]
    pub border: BorderStatus,
    pub settings: Settings,
    pub windows: Vec<GameWindow>,
    pub state: State,
    pub buffered_ms: u64,
    /// Present during a full recording. There is no replay to save meanwhile.
    #[serde(default)]
    pub recording: Option<RecordingStatus>,
    /// The buffered footage predates an interruption. Nothing is being added
    /// to it, and new footage will replace it.
    #[serde(default)]
    pub held: bool,
    pub manual: bool,
    pub saving: bool,
    /// A second snapshot is waiting behind the current write.
    #[serde(default)]
    pub save_queued: bool,
    pub notice: Option<String>,
    #[serde(default)]
    pub notice_is_error: bool,
    pub warning: Option<String>,
    pub saved: Option<PathBuf>,
    /// The latest screenshot.
    #[serde(default)]
    pub screenshot: Option<PathBuf>,
    /// Shortcuts that another program is holding while Reclip needs them.
    #[serde(default)]
    pub busy_shortcuts: Vec<Trigger>,
}

impl Snapshot {
    pub fn can_save(&self) -> bool {
        self.state != State::Paused && self.buffered_ms > 0 && !self.save_queued
    }

    /// A full recording needs a game that is being captured.
    pub fn can_record(&self) -> bool {
        self.recording.is_none() && matches!(self.state, State::Recording { .. })
    }

    /// The key that starts and stops a full recording, if it works.
    pub fn record_key(&self) -> Option<String> {
        self.settings
            .record_key
            .filter(|key| {
                !key.saves_replay(&self.settings.shortcuts) && !self.busy_shortcuts.contains(key)
            })
            .map(|key| key.to_string())
    }

    /// A shortcut the user set up doesn't work. The keys that Reclip starts
    /// with for recording and screenshots are only marked beside their setting.
    pub fn shortcut_conflict(&self) -> bool {
        self.conflicts().next().is_some()
    }

    pub fn conflicts(&self) -> impl Iterator<Item = &Trigger> {
        let own = [
            (Trigger::ALT_F8, Action::Record),
            (Trigger::F7, Action::Screenshot),
        ];
        let binds = self.settings.binds();
        self.busy_shortcuts.iter().filter(move |&&busy| {
            let mut ours = binds.iter().filter(|bind| bind.trigger == busy);
            !ours.any(|bind| own.contains(&(bind.trigger, bind.action)))
        })
    }

    /// The first working shortcut that saves the whole replay, as Save replay does.
    pub fn visible_key(&self) -> Option<String> {
        self.settings
            .shortcuts
            .iter()
            .find(|s| s.seconds.is_none() && !self.busy_shortcuts.contains(&s.trigger))
            .map(|s| s.trigger.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Command {
    /// Save the most recent seconds, or the whole replay. During a full
    /// recording this adds a bookmark instead.
    Save(Option<u32>),
    ToggleRecording,
    Bookmark,
    /// Save the game's next picture to the screenshots folder.
    Screenshot,
    Pause,
    Resume,
    Record(GameWindow),
    Stop,
    SetAuto(bool),
    SetBuffer(u32),
    SetAudio(Audio),
    SetGameSound(bool),
    /// Record another app beside the game, by the filename of its program.
    AddApp(String),
    /// Change whether a listed app is recorded.
    SetAppEnabled(String, bool),
    SetAppLevel(String, u8),
    RemoveApp(String),
    /// Refresh the running apps while the picker is open.
    ListApps,
    SetMicrophone(bool),
    SelectMicrophone(Option<MicrophoneDevice>),
    SetMix(RecordingMix),
    WatchAudio(bool),
    RefreshInputs,
    TestInput(bool),
    SetStartOnLogin(bool),
    SetSaveFeedback(SaveFeedback),
    AddMissingGames,
    SetShortcuts(Vec<Shortcut>),
    SetRecordKey(Option<Trigger>),
    SetScreenshotKey(Option<Trigger>),
    SetTalkKey(Option<TalkKey>),
    /// Release every shortcut so the gallery can hear a new one being pressed.
    EditShortcuts(bool),
    SetHideCaptureBorder(bool),
    SetUpdateReminders(bool),
    SetAccent(Color),
    /// Stays hidden until separate audio tracks are turned on again.
    HideAudioTip,
    CheckForUpdates,
    DismissUpdate(updates::Release),
    SetAutoUpdate(bool),
    /// Download this release, then close and reopen Reclip.
    InstallUpdate(updates::Release),
    /// Stop a download, or skip the wait for updates at startup.
    CancelUpdate,
    SetQuality(Quality),
    /// Also switches to the custom quality.
    SetCustomQuality(CustomQuality),
    SetFolder(PathBuf),
    SetScreenshotFolder(PathBuf),
    /// Notification from the gallery, never a request to remove a file.
    ClipDeleted(PathBuf),
    ClipRenamed {
        old: PathBuf,
        new: PathBuf,
    },
    StorageChanged,
    AddGame(String),
    /// Name a game, and add it if it is missing. Without a name, clips use the
    /// program's filename.
    NameGame {
        entry: String,
        name: String,
    },
    RemoveGame(String),
    /// Send a live list of open windows only while the picker is visible.
    WatchWindows(bool),
    Refresh,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_on_separate_tracks_brings_back_the_audio_tip() {
        let mut settings = Settings {
            audio_tip: false,
            ..Default::default()
        };
        let mut mix = settings.mix;
        mix.mic_level = 80;
        settings.set_mix(mix);
        assert!(!settings.audio_tip && settings.mix.mic_level == 80);
        mix.separate_tracks = true;
        settings.set_mix(mix);
        assert!(settings.audio_tip);
        settings.audio_tip = false;
        mix.mic_level = 90;
        settings.set_mix(mix);
        assert!(!settings.audio_tip);
    }

    #[test]
    fn only_audible_sources_can_have_their_own_track() {
        let mut settings = Settings::default();
        assert_eq!(settings.sound_sources(), 2);
        settings.apps = vec![AppSound {
            exe: "Discord.exe".into(),
            enabled: true,
            level: 100,
        }];
        assert_eq!(settings.sound_sources(), 3);
        settings.apps[0].level = 0;
        settings.mix.mic_level = 0;
        assert_eq!(settings.sound_sources(), 1);
        settings.game_sound = false;
        assert_eq!(settings.sound_sources(), 0);
        // All apps already includes the game and the listed ones.
        settings.apps[0].level = 100;
        settings.audio = Audio::System;
        assert_eq!(settings.sound_sources(), 1);
        settings.mix.mic_level = 100;
        assert_eq!(settings.sound_sources(), 2);
        settings.audio = Audio::Off;
        assert_eq!(settings.sound_sources(), 0);
    }

    #[test]
    fn a_busy_writer_can_accept_one_more_live_replay() {
        let mut state = Snapshot {
            state: State::Recording {
                game: "Test".into(),
                encoder: "H.264".into(),
                hardware: true,
                width: 1280,
                height: 720,
                fps: 30,
            },
            ..Default::default()
        };
        assert!(!state.can_save());
        state.buffered_ms = 30_000;
        assert!(state.can_save());
        state.saving = true;
        assert!(state.can_save());
        state.save_queued = true;
        assert!(!state.can_save());
        state.save_queued = false;
        assert!(state.can_save());
        // A minimized, closed or failed game leaves its last footage behind.
        for ended in [
            State::Idle,
            State::Suspended {
                game: "Test".into(),
            },
            State::Error {
                message: "Capture stopped".into(),
            },
        ] {
            state.state = ended;
            assert!(state.can_save());
        }
        state.state = State::Paused;
        assert!(!state.can_save());
    }

    #[test]
    fn the_save_button_shows_a_working_key_for_the_whole_replay() {
        let mut state = Snapshot::default();
        assert_eq!(state.visible_key().as_deref(), Some("F8"));
        state.busy_shortcuts = vec![Trigger::F8];
        assert!(state.shortcut_conflict());
        assert_eq!(state.visible_key(), None);
        let entry = |text: &str, seconds| Shortcut {
            trigger: text.parse().unwrap(),
            seconds,
        };
        // A shorter save does something else, so never show its key there.
        state.settings.shortcuts = vec![
            entry("F9", Some(30)),
            entry("F8", None),
            entry("Alt+F10", None),
        ];
        assert_eq!(state.visible_key().as_deref(), Some("Alt+F10"));
        state.busy_shortcuts.clear();
        assert_eq!(state.visible_key().as_deref(), Some("F8"));
        state.settings.shortcuts.truncate(1);
        assert_eq!(state.visible_key(), None);
        assert!(!state.shortcut_conflict());
    }

    #[test]
    fn the_record_button_only_advertises_a_working_record_key() {
        let mut state = Snapshot::default();
        assert_eq!(state.record_key().as_deref(), Some("Alt+F8"));
        state.busy_shortcuts.push(Trigger::ALT_F8);
        assert!(state.record_key().is_none());
        state.busy_shortcuts.clear();
        // An older recorder may send a snapshot with both actions on one key.
        state.settings.shortcuts = vec![Shortcut::whole_replay(Trigger::ALT_F8)];
        assert_eq!(state.visible_key().as_deref(), Some("Alt+F8"));
        assert!(state.record_key().is_none());
        assert_eq!(state.settings.binds()[0].action, Action::Save(None));
    }

    #[test]
    fn a_busy_default_key_warns_only_when_the_user_chose_it() {
        let mut state = Snapshot {
            busy_shortcuts: vec![Trigger::ALT_F8, Trigger::F7],
            ..Default::default()
        };
        assert!(!state.shortcut_conflict());
        state.settings.screenshot_key = None;
        state.settings.record_key = Some(Trigger::F7);
        state.busy_shortcuts = vec![Trigger::F7];
        assert!(state.shortcut_conflict());
    }

    #[test]
    fn push_to_talk_never_turns_the_microphone_on() {
        let mut settings = Settings {
            talk_key: Some("V".parse().unwrap()),
            ..Default::default()
        };
        assert!(settings.push_to_talk().is_some());
        settings.microphone = false;
        assert!(settings.push_to_talk().is_none() && !settings.mic_enabled());
        assert!(settings.screenshot_folder.ends_with("Reclip"));
        assert_ne!(settings.screenshot_folder, settings.folder);
    }

    #[test]
    fn custom_quality_reaches_720p60_at_seven_megabits_and_stays_in_range() {
        let mut settings = Settings {
            quality: Quality::Custom,
            ..Default::default()
        };
        assert_eq!(settings.video(), (720, 60, 7_000_000));
        settings.custom_quality = CustomQuality {
            height: 9000,
            fps: 1000,
            mbps: 0,
        };
        assert_eq!(settings.video(), (2160, 60, 1_000_000));
        settings.custom_quality = CustomQuality {
            height: 1,
            fps: 0,
            mbps: 900,
        };
        assert_eq!(settings.video(), (360, 15, 50_000_000));
        for height in CustomQuality::HEIGHTS {
            for fps in CustomQuality::RATES {
                let chosen = CustomQuality {
                    height,
                    fps,
                    mbps: 7,
                };
                assert_eq!(
                    chosen.clamped() == chosen,
                    fps <= CustomQuality::max_fps(height)
                );
            }
        }
        // A preset ignores the remembered custom values.
        settings.quality = Quality::High;
        assert_eq!(settings.video(), (1440, 60, 20_000_000));
    }

    #[test]
    fn only_the_game_source_records_chosen_apps() {
        let mut settings = Settings {
            microphone: false,
            quality: Quality::Performance,
            ..Default::default()
        };
        let base = settings.replay_bytes(20);
        settings.apps = vec![AppSound::new("Discord.exe"), AppSound::new("Spotify.exe")];
        settings.apps[1].enabled = false;
        assert_eq!(settings.recorded_apps().count(), 1);
        assert_eq!(settings.replay_bytes(20), base + 20 * 192_000);
        settings.game_sound = false;
        assert_eq!(settings.replay_bytes(20), base);
        for audio in [Audio::System, Audio::Off] {
            settings.audio = audio;
            assert_eq!(settings.recorded_apps().count(), 0);
        }
    }

    #[test]
    fn replay_estimate_includes_live_length_and_uncompressed_audio() {
        let mut settings = Settings::default();
        assert!(settings.mic_enabled());
        assert_eq!(settings.replay_bytes(settings.buffer_seconds), 53_640_000);
        settings.microphone = false;
        assert!(!settings.mic_enabled());
        assert_eq!(settings.replay_bytes(settings.buffer_seconds), 50_760_000);
        settings.quality = Quality::High;
        settings.audio = Audio::System;
        assert_eq!(settings.replay_bytes(120), 323_040_000);
        settings.microphone = true;
        settings.audio = Audio::Off;
        assert!(!settings.mic_enabled());
        assert_eq!(settings.replay_bytes(120), 300_000_000);
        settings.quality = Quality::Performance;
        assert_eq!(settings.replay_bytes(20), 12_500_000);
    }
}
