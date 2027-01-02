//! Global shortcuts that save a replay, record or take a screenshot. Settings store them as
//! readable text such as `Alt+F10`, `Mouse 4` or `Pad View+RB`.
use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::TalkKey;

pub const MAX_SHORTCUTS: usize = 6;
/// Offered in the gallery beside the whole replay.
pub const SAVE_LENGTHS: [u32; 5] = [10, 15, 30, 60, 90];
const MIN_SAVE: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shortcut {
    pub trigger: Trigger,
    /// Save only the most recent seconds. None saves the whole replay.
    #[serde(default)]
    pub seconds: Option<u32>,
}

impl Shortcut {
    pub const fn whole_replay(trigger: Trigger) -> Self {
        Self {
            trigger,
            seconds: None,
        }
    }
}

impl Default for Shortcut {
    fn default() -> Self {
        Self::whole_replay(Trigger::F8)
    }
}

/// What a global shortcut does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Save the most recent seconds, or the whole replay. During a full
    /// recording the same press adds a bookmark.
    Save(Option<u32>),
    /// Start or stop a full recording.
    Record,
    Screenshot,
}

impl Action {
    pub fn command(self) -> crate::Command {
        match self {
            Self::Save(seconds) => crate::Command::Save(seconds),
            Self::Record => crate::Command::ToggleRecording,
            Self::Screenshot => crate::Command::Screenshot,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bind {
    pub trigger: Trigger,
    pub action: Action,
}

impl crate::Settings {
    /// Every shortcut to hold while there is something to record. A trigger
    /// works once, and saving a replay comes first.
    pub fn binds(&self) -> Vec<Bind> {
        let saves = self.shortcuts.iter().map(|s| Bind {
            trigger: s.trigger,
            action: Action::Save(s.seconds),
        });
        let record = self.record_key.map(|trigger| Bind {
            trigger,
            action: Action::Record,
        });
        let screenshot = self.screenshot_key.map(|trigger| Bind {
            trigger,
            action: Action::Screenshot,
        });
        let mut binds: Vec<Bind> = Vec::new();
        for bind in saves.chain(record).chain(screenshot) {
            if binds.iter().all(|known| known.trigger != bind.trigger) {
                binds.push(bind);
            }
        }
        binds
    }

    /// Whether one key would do two things.
    pub fn keys_clash(&self) -> bool {
        let binds = self.binds();
        let chosen = self.shortcuts.len()
            + usize::from(self.record_key.is_some())
            + usize::from(self.screenshot_key.is_some());
        let talk = |key: TalkKey| binds.iter().any(|bind| key.clashes(bind.trigger));
        binds.len() != chosen || self.talk_key.is_some_and(talk)
    }

    /// Let go of keys that clash, for example because a new version brought
    /// its own default for one already in use. Saving comes first.
    pub fn settle_keys(&mut self) {
        let binds = self.binds();
        let keeps = |action| binds.iter().any(|bind| bind.action == action);
        if !keeps(Action::Record) {
            self.record_key = None;
        }
        if !keeps(Action::Screenshot) {
            self.screenshot_key = None;
        }
        self.talk_key = self
            .talk_key
            .filter(|key| binds.iter().all(|bind| !key.clashes(bind.trigger)));
    }
}

/// Drop repeated triggers and keep lengths within the replay's own limits.
pub fn valid_shortcuts(list: &[Shortcut]) -> Vec<Shortcut> {
    let mut valid: Vec<Shortcut> = Vec::new();
    for entry in list {
        if valid.len() < MAX_SHORTCUTS && valid.iter().all(|s| s.trigger != entry.trigger) {
            valid.push(Shortcut {
                seconds: entry.seconds.map(|s| s.clamp(MIN_SAVE, crate::MAX_SECONDS)),
                ..*entry
            });
        }
    }
    valid
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// A Windows virtual key that Reclip can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key(pub(crate) u8);

impl Key {
    pub fn code(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Middle,
    Back,
    Forward,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Trigger {
    Key(Key, Modifiers),
    Mouse(MouseButton, Modifiers),
    /// Buttons held together, using the XInput bit for each one.
    Pad(u16),
}

/// Keys that games and typing rarely need on their own.
pub(crate) const STANDALONE: &[(&str, u8)] = &[
    ("F1", 0x70),
    ("F2", 0x71),
    ("F3", 0x72),
    ("F4", 0x73),
    ("F5", 0x74),
    ("F6", 0x75),
    ("F7", 0x76),
    ("F8", 0x77),
    ("F9", 0x78),
    ("F10", 0x79),
    ("F11", 0x7a),
    // Windows keeps F12 for debuggers.
    ("F13", 0x7c),
    ("F14", 0x7d),
    ("F15", 0x7e),
    ("F16", 0x7f),
    ("F17", 0x80),
    ("F18", 0x81),
    ("F19", 0x82),
    ("F20", 0x83),
    ("F21", 0x84),
    ("F22", 0x85),
    ("F23", 0x86),
    ("F24", 0x87),
    ("Insert", 0x2d),
    ("Home", 0x24),
    ("End", 0x23),
    ("Page Up", 0x21),
    ("Page Down", 0x22),
    ("Num 0", 0x60),
    ("Num 1", 0x61),
    ("Num 2", 0x62),
    ("Num 3", 0x63),
    ("Num 4", 0x64),
    ("Num 5", 0x65),
    ("Num 6", 0x66),
    ("Num 7", 0x67),
    ("Num 8", 0x68),
    ("Num 9", 0x69),
];

/// A registered key never reaches the game or a text field. These need Ctrl
/// or Alt so ordinary typing and movement keep working.
pub(crate) const COMBINED: &[(&str, u8)] = &[
    ("Delete", 0x2e),
    ("Up", 0x26),
    ("Down", 0x28),
    ("Left", 0x25),
    ("Right", 0x27),
    ("0", 0x30),
    ("1", 0x31),
    ("2", 0x32),
    ("3", 0x33),
    ("4", 0x34),
    ("5", 0x35),
    ("6", 0x36),
    ("7", 0x37),
    ("8", 0x38),
    ("9", 0x39),
    ("A", 0x41),
    ("B", 0x42),
    ("C", 0x43),
    ("D", 0x44),
    ("E", 0x45),
    ("F", 0x46),
    ("G", 0x47),
    ("H", 0x48),
    ("I", 0x49),
    ("J", 0x4a),
    ("K", 0x4b),
    ("L", 0x4c),
    ("M", 0x4d),
    ("N", 0x4e),
    ("O", 0x4f),
    ("P", 0x50),
    ("Q", 0x51),
    ("R", 0x52),
    ("S", 0x53),
    ("T", 0x54),
    ("U", 0x55),
    ("V", 0x56),
    ("W", 0x57),
    ("X", 0x58),
    ("Y", 0x59),
    ("Z", 0x5a),
];

/// XInput button bits in the order they are shown.
pub(crate) const PAD: &[(&str, u16)] = &[
    ("View", 0x0020),
    ("Menu", 0x0010),
    ("LB", 0x0100),
    ("RB", 0x0200),
    ("LS", 0x0040),
    ("RS", 0x0080),
    ("Up", 0x0001),
    ("Down", 0x0002),
    ("Left", 0x0004),
    ("Right", 0x0008),
    ("A", 0x1000),
    ("B", 0x2000),
    ("X", 0x4000),
    ("Y", 0x8000),
];

pub(crate) const MOUSE: &[(&str, MouseButton)] = &[
    ("Middle mouse", MouseButton::Middle),
    ("Mouse 4", MouseButton::Back),
    ("Mouse 5", MouseButton::Forward),
];

fn squeeze(name: &str) -> String {
    name.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase()
}

pub(crate) fn find<T: Copy>(table: &[(&str, T)], name: &str) -> Option<T> {
    let name = squeeze(name);
    table
        .iter()
        .find(|(label, _)| squeeze(label) == name)
        .map(|&(_, value)| value)
}

impl Trigger {
    pub const F8: Self = Self::Key(
        Key(0x77),
        Modifiers {
            ctrl: false,
            alt: false,
            shift: false,
        },
    );

    /// Takes a screenshot unless the user picks another key.
    pub const F7: Self = Self::Key(
        Key(0x76),
        Modifiers {
            ctrl: false,
            alt: false,
            shift: false,
        },
    );

    /// Starts and stops a full recording unless the user picks another key.
    pub const ALT_F8: Self = Self::Key(
        Key(0x77),
        Modifiers {
            ctrl: false,
            alt: true,
            shift: false,
        },
    );

    /// Accept a key by name, ignoring case and spaces. The error explains what
    /// to press instead.
    pub fn key(name: &str, mods: Modifiers) -> Result<Self, &'static str> {
        if let Some(code) = find(STANDALONE, name) {
            if code == 0x73 && mods.alt {
                return Err("Alt+F4 closes the game. Choose another shortcut.");
            }
            return Ok(Self::Key(Key(code), mods));
        }
        match find(COMBINED, name) {
            Some(code) if mods.ctrl || mods.alt => Ok(Self::Key(Key(code), mods)),
            Some(_) => Err("Add Ctrl or Alt so this key still works in the game."),
            None if squeeze(name) == "f12" => Err("Windows reserves F12. Choose another key."),
            None => Err("Reclip can't use that key. Try a function key or a combo like Alt+F10."),
        }
    }

    /// A single controller button would save during ordinary play.
    pub fn pad(buttons: u16) -> Result<Self, &'static str> {
        let known = PAD.iter().fold(0, |all, (_, bit)| all | bit);
        if (buttons & known).count_ones() < 2 {
            return Err("Hold two or more controller buttons together.");
        }
        Ok(Self::Pad(buttons & known))
    }

    pub fn saves_replay(self, shortcuts: &[Shortcut]) -> bool {
        shortcuts.iter().any(|save| save.trigger == self)
    }

    /// Windows tells us about keys. Buttons have to be read regularly.
    pub fn polled(self) -> bool {
        !matches!(self, Self::Key(..))
    }
}

impl fmt::Display for Trigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let prefix = |f: &mut fmt::Formatter<'_>, mods: &Modifiers| {
            for (held, name) in [
                (mods.ctrl, "Ctrl+"),
                (mods.alt, "Alt+"),
                (mods.shift, "Shift+"),
            ] {
                if held {
                    f.write_str(name)?;
                }
            }
            Ok(())
        };
        match self {
            Self::Key(key, mods) => {
                prefix(f, mods)?;
                let mut names = STANDALONE.iter().chain(COMBINED);
                f.write_str(names.find(|(_, code)| *code == key.0).map_or("", |k| k.0))
            }
            Self::Mouse(button, mods) => {
                prefix(f, mods)?;
                f.write_str(MOUSE.iter().find(|(_, b)| b == button).map_or("", |b| b.0))
            }
            Self::Pad(buttons) => {
                f.write_str("Pad ")?;
                let held = PAD.iter().filter(|(_, bit)| buttons & bit != 0);
                for (index, (name, _)) in held.enumerate() {
                    if index > 0 {
                        f.write_str("+")?;
                    }
                    f.write_str(name)?;
                }
                Ok(())
            }
        }
    }
}

impl FromStr for Trigger {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        const INVALID: &str = "Invalid shortcut";
        if let Some(buttons) = text.trim().strip_prefix("Pad ") {
            let mut held = 0;
            for name in buttons.split('+') {
                held |= find(PAD, name).ok_or(INVALID)?;
            }
            return Self::pad(held);
        }
        let mut mods = Modifiers::default();
        let mut parts = text.split('+').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                return match find(MOUSE, part) {
                    Some(button) => Ok(Self::Mouse(button, mods)),
                    None => Self::key(part, mods),
                };
            }
            match squeeze(part).as_str() {
                "ctrl" => mods.ctrl = true,
                "alt" => mods.alt = true,
                "shift" => mods.shift = true,
                _ => return Err(INVALID),
            }
        }
        Err(INVALID)
    }
}

impl TryFrom<String> for Trigger {
    type Error = &'static str;
    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<Trigger> for String {
    fn from(trigger: Trigger) -> Self {
        trigger.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_trigger_survives_its_text_form() {
        let mods = [
            Modifiers::default(),
            Modifiers {
                ctrl: true,
                ..Default::default()
            },
            Modifiers {
                alt: true,
                shift: true,
                ..Default::default()
            },
            Modifiers {
                ctrl: true,
                alt: true,
                shift: true,
            },
        ];
        let mut seen = std::collections::HashSet::new();
        for mods in mods {
            for (name, code) in STANDALONE.iter().chain(COMBINED) {
                let Ok(trigger) = Trigger::key(name, mods) else {
                    continue;
                };
                assert!(seen.insert(trigger.to_string()), "{trigger} repeats");
                assert_eq!(trigger.to_string().parse(), Ok(trigger));
                assert_eq!(trigger, Trigger::Key(Key(*code), mods));
            }
            for (_, button) in MOUSE {
                let trigger = Trigger::Mouse(*button, mods);
                assert_eq!(trigger.to_string().parse(), Ok(trigger));
            }
        }
        for (a, first) in PAD {
            for (b, second) in PAD.iter().filter(|(b, _)| b != a) {
                let trigger = Trigger::pad(first | second).unwrap();
                assert_eq!(trigger.to_string().parse(), Ok(trigger), "{a} and {b}");
            }
        }
        assert_eq!(Trigger::F8.to_string(), "F8");
        assert_eq!(Trigger::pad(0x0220).unwrap().to_string(), "Pad View+RB");
        let combo: Trigger = "alt + f10".parse().unwrap();
        assert_eq!(combo.to_string(), "Alt+F10");
        let json = serde_json::to_string(&combo).unwrap();
        assert_eq!(json, "\"Alt+F10\"");
        assert_eq!(serde_json::from_str::<Trigger>(&json).unwrap(), combo);
    }

    #[test]
    fn typing_reserved_and_unknown_keys_are_refused_with_a_reason() {
        let plain = Modifiers::default();
        let shift = Modifiers {
            shift: true,
            ..plain
        };
        let alt = Modifiers { alt: true, ..plain };
        assert!(Trigger::key("w", plain).unwrap_err().contains("Ctrl"));
        assert!(Trigger::key("w", shift).is_err());
        assert!(Trigger::key("w", alt).is_ok());
        assert!(Trigger::key("F12", alt).unwrap_err().contains("F12"));
        assert!(Trigger::key("f4", alt).is_err());
        assert!(Trigger::key("f4", plain).is_ok());
        assert!(Trigger::key("pageup", plain).is_ok());
        for text in [
            "", "+", "F8+", "Hyper+F8", "Ctrl", "Pad A", "Pad", "Pad A+Q", "Space",
        ] {
            assert!(text.parse::<Trigger>().is_err(), "{text:?} was accepted");
        }
        assert!(Trigger::pad(0x1000).is_err());
        // The unnamed Guide bit doesn't count as a second button.
        assert!(Trigger::pad(0x1400).is_err());
    }

    #[test]
    fn saved_lists_drop_repeats_and_impossible_lengths() {
        let entry = |text: &str, seconds| Shortcut {
            trigger: text.parse().unwrap(),
            seconds,
        };
        let list = valid_shortcuts(&[
            entry("F8", None),
            entry("Alt+F10", Some(900)),
            entry("f8", Some(30)),
            entry("Mouse 4", Some(0)),
        ]);
        assert_eq!(
            list,
            [
                entry("F8", None),
                entry("Alt+F10", Some(120)),
                entry("Mouse 4", Some(5)),
            ]
        );
        let many: Vec<_> = (1..=10)
            .map(|n| entry(&format!("Ctrl+F{n}"), None))
            .collect();
        assert_eq!(valid_shortcuts(&many).len(), MAX_SHORTCUTS);
        assert!(valid_shortcuts(&[]).is_empty());
    }

    #[test]
    fn a_key_has_one_job_and_saving_comes_first() {
        let mut settings = crate::Settings::default();
        assert!(!settings.keys_clash());
        let actions = |settings: &crate::Settings| -> Vec<_> {
            settings.binds().iter().map(|b| b.action).collect()
        };
        let all = [Action::Save(None), Action::Record, Action::Screenshot];
        assert_eq!(actions(&settings), all);
        // Someone may have used F7 before screenshots existed.
        settings.record_key = Some(Trigger::F7);
        assert!(settings.keys_clash());
        settings.settle_keys();
        assert_eq!(settings.record_key, Some(Trigger::F7));
        assert_eq!(settings.screenshot_key, None);
        assert!(!settings.keys_clash());
        settings.shortcuts.push(Shortcut::whole_replay(Trigger::F7));
        settings.talk_key = Some("F8".parse().unwrap());
        settings.settle_keys();
        assert_eq!((settings.record_key, settings.talk_key), (None, None));
        assert_eq!(settings.shortcuts.len(), 2);
        settings.talk_key = Some("Left Alt".parse().unwrap());
        settings.settle_keys();
        assert!(settings.talk_key.is_some() && !settings.keys_clash());
    }
}
