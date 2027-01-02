//! The push to talk key. Unlike a shortcut it is only read, never registered
//! with Windows, so the game and voice chat still get it. Settings store it as
//! readable text such as `V`, `Left Alt`, `Mouse 4` or `Pad LB`.
use std::{fmt, str::FromStr};

use serde::{Deserialize, Serialize};

use crate::{
    pads::Pads,
    shortcuts::{COMBINED, Key, MOUSE, Modifiers, MouseButton, PAD, STANDALONE, Trigger, find},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum TalkKey {
    Key(Key),
    Mouse(MouseButton),
    /// Buttons held together, using the XInput bit for each one.
    Pad(u16),
}

/// Keys that can't save a clip but are fine to hold. Punctuation has its name
/// from a US keyboard.
const HELD: &[(&str, u8)] = &[
    // AltGr also reports Left Ctrl, so look for it first.
    ("Right Alt", 0xa5),
    ("Left Alt", 0xa4),
    ("Left Shift", 0xa0),
    ("Right Shift", 0xa1),
    ("Left Ctrl", 0xa2),
    ("Right Ctrl", 0xa3),
    ("Caps Lock", 0x14),
    ("Tab", 0x09),
    ("Space", 0x20),
    ("F12", 0x7b),
    ("Pause", 0x13),
    ("Scroll Lock", 0x91),
    ("Num *", 0x6a),
    ("Num +", 0x6b),
    ("Num -", 0x6d),
    ("Num .", 0x6e),
    ("Num /", 0x6f),
    (";", 0xba),
    ("=", 0xbb),
    (",", 0xbc),
    ("-", 0xbd),
    (".", 0xbe),
    ("/", 0xbf),
    ("`", 0xc0),
    ("[", 0xdb),
    ("\\", 0xdc),
    ("]", 0xdd),
    ("'", 0xde),
    // Beside Left Shift on many European keyboards.
    ("Extra \\", 0xe2),
];

fn keys() -> impl Iterator<Item = &'static (&'static str, u8)> {
    HELD.iter().chain(STANDALONE).chain(COMBINED)
}

impl TalkKey {
    /// One button is enough here. Holding it does nothing by itself.
    pub fn pad(buttons: u16) -> Option<Self> {
        let known = PAD.iter().fold(0, |all, (_, bit)| all | bit);
        (buttons & known != 0).then_some(Self::Pad(buttons & known))
    }

    /// Whether holding this key would also press that shortcut.
    pub fn clashes(self, trigger: Trigger) -> bool {
        let plain = Modifiers::default();
        match (self, trigger) {
            (Self::Key(key), Trigger::Key(other, mods)) => key == other && mods == plain,
            (Self::Mouse(button), Trigger::Mouse(other, mods)) => button == other && mods == plain,
            (Self::Pad(buttons), Trigger::Pad(other)) => buttons & other == other,
            _ => false,
        }
    }
}

impl fmt::Display for TalkKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Key(key) => {
                f.write_str(keys().find(|(_, code)| *code == key.0).map_or("", |k| k.0))
            }
            Self::Mouse(button) => Trigger::Mouse(*button, Modifiers::default()).fmt(f),
            Self::Pad(buttons) => Trigger::Pad(*buttons).fmt(f),
        }
    }
}

impl FromStr for TalkKey {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        const INVALID: &str = "Invalid push to talk key";
        if let Some(buttons) = text.trim().strip_prefix("Pad ") {
            let mut held = 0;
            for name in buttons.split('+') {
                held |= find(PAD, name).ok_or(INVALID)?;
            }
            return Self::pad(held).ok_or(INVALID);
        }
        if let Some(button) = find(MOUSE, text) {
            return Ok(Self::Mouse(button));
        }
        [HELD, STANDALONE, COMBINED]
            .into_iter()
            .find_map(|table| find(table, text))
            .map(|code| Self::Key(Key(code)))
            .ok_or(INVALID)
    }
}

impl TryFrom<String> for TalkKey {
    type Error = &'static str;
    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<TalkKey> for String {
    fn from(key: TalkKey) -> Self {
        key.to_string()
    }
}

/// Reads keys and buttons. Nothing is hooked or blocked.
#[derive(Default)]
pub struct TalkReader {
    pads: Option<Pads>,
}

impl TalkReader {
    pub fn held(&mut self, key: TalkKey) -> bool {
        match key {
            TalkKey::Key(key) => down(key.0),
            TalkKey::Mouse(button) => down(mouse_code(button)),
            TalkKey::Pad(buttons) => {
                let pads = self.pads.get_or_insert_default().held();
                pads.iter().any(|pad| pad & buttons == buttons)
            }
        }
    }

    /// A key or mouse button that is down right now, while choosing one.
    pub fn pressed() -> Option<TalkKey> {
        let mouse = MOUSE.iter().map(|(_, button)| *button);
        let mut mouse = mouse.filter(|button| down(mouse_code(*button)));
        let mut keys = keys().filter(|(_, code)| down(*code));
        mouse
            .next()
            .map(TalkKey::Mouse)
            .or_else(|| keys.next().map(|(_, code)| TalkKey::Key(Key(*code))))
    }
}

fn mouse_code(button: MouseButton) -> u8 {
    match button {
        MouseButton::Middle => 0x04,
        MouseButton::Back => 0x05,
        MouseButton::Forward => 0x06,
    }
}

#[cfg(windows)]
fn down(code: u8) -> bool {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    // SAFETY: This only reads the state of one key.
    unsafe { GetAsyncKeyState(i32::from(code)) < 0 }
}

#[cfg(not(windows))]
fn down(_: u8) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_talk_key_survives_its_text_form() {
        let mut seen = std::collections::HashSet::new();
        let mut codes = std::collections::HashSet::new();
        for (name, code) in keys() {
            assert!(codes.insert(code), "{name} repeats a key");
            let key = TalkKey::Key(Key(*code));
            assert_eq!(key.to_string(), *name);
            assert_eq!(name.parse(), Ok(key));
            assert!(seen.insert(key.to_string()));
        }
        for (name, button) in MOUSE {
            assert_eq!(name.parse(), Ok(TalkKey::Mouse(*button)));
            assert_eq!(TalkKey::Mouse(*button).to_string(), *name);
        }
        for (name, bit) in PAD {
            let key = TalkKey::pad(*bit).unwrap();
            assert_eq!(key.to_string(), format!("Pad {name}"));
            assert_eq!(key.to_string().parse(), Ok(key));
        }
        let both = TalkKey::pad(0x0300).unwrap();
        assert_eq!(both.to_string(), "Pad LB+RB");
        let json = serde_json::to_string(&both).unwrap();
        assert_eq!(serde_json::from_str::<TalkKey>(&json).unwrap(), both);
        // The unnamed Guide bit isn't a button anyone can choose.
        assert_eq!(TalkKey::pad(0x0400), None);
        for text in [
            "",
            "Enter",
            "Escape",
            "Ctrl+V",
            "Pad",
            "Pad Q",
            "Left mouse",
        ] {
            assert!(text.parse::<TalkKey>().is_err(), "{text:?} was accepted");
        }
    }

    #[test]
    fn only_a_shortcut_the_held_key_would_press_clashes() {
        let clash = |talk: &str, trigger: &str| {
            let talk: TalkKey = talk.parse().unwrap();
            talk.clashes(trigger.parse().unwrap())
        };
        assert!(clash("F8", "F8") && !clash("F8", "Alt+F8") && !clash("F9", "F8"));
        assert!(!clash("V", "Ctrl+V"));
        assert!(clash("Mouse 4", "Mouse 4") && !clash("Mouse 4", "Ctrl+Mouse 4"));
        assert!(clash("Pad LB+RB", "Pad LB+RB") && !clash("Pad LB", "Pad LB+RB"));
        assert!(clash("Pad LB+RB+A", "Pad LB+RB") && !clash("Num 8", "F8"));
    }
}
