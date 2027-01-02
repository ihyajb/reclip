//! Choose the keys, mouse buttons and controller combinations that save a
//! replay, record, take a screenshot or open the microphone. While one is being chosen the
//! recorder lets go of its own keys, so one that is already in use can still be
//! pressed here.
use std::time::Duration;

use gpui::{
    Context, Div, KeyDownEvent, MouseButton, MouseDownEvent, NavigationDirection, Role, Task,
    Toggled, div, prelude::*, px, rgb,
};
use reclip_core::{
    Command, MAX_SHORTCUTS, Modifiers, MouseButton as Button, SAVE_LENGTHS, Settings, Shortcut,
    TalkKey, TalkReader, Trigger, pads::Pads,
};

use crate::{Gallery, theme::*};

type Pressed = Result<Trigger, &'static str>;

/// Which keybind the next press belongs to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Save(usize),
    NewSave,
    Record,
    Screenshot,
    Talk,
}

pub(super) struct Listening {
    target: Target,
    /// Why the last press can't be used.
    problem: Option<&'static str>,
    // Stops reading controllers and held keys when dropped.
    _reader: Task<()>,
}

/// Buttons go down one after another. Take the most that were held together
/// once the first is let go.
#[derive(Default)]
struct Chord(u16);

impl Chord {
    fn update(&mut self, held: u16) -> Option<u16> {
        if held & self.0 == self.0 {
            self.0 = held;
            return None;
        }
        // Wait for the rest to come up before starting again.
        let chord = std::mem::replace(&mut self.0, 0);
        (chord != 0).then_some(chord)
    }
}

/// What the reader found while listening.
enum Heard {
    Chord(u16),
    /// Any single key can open the mic, even one that sends no key press.
    Held(TalkKey),
}

/// Take the first key once everything is up again. Its release must not do
/// something else in the gallery.
#[derive(Default)]
struct Single(Option<TalkKey>);

impl Single {
    fn update(&mut self, down: Option<TalkKey>) -> Option<TalkKey> {
        match down {
            Some(key) => {
                self.0.get_or_insert(key);
                None
            }
            None => self.0.take(),
        }
    }
}

/// The number pad types ordinary digits, so ask Windows which key it was.
#[cfg(windows)]
fn numpad_digit() -> Option<String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
    // SAFETY: Reads the state that belongs to the current key message.
    (0..=9)
        .find(|digit| unsafe { GetKeyState(0x60 + digit) } < 0)
        .map(|digit| format!("Num {digit}"))
}

#[cfg(not(windows))]
fn numpad_digit() -> Option<String> {
    None
}

fn key_trigger(event: &KeyDownEvent) -> Pressed {
    let mods = event.keystroke.modifiers;
    if mods.platform {
        return Err("Windows keeps shortcuts with the Windows key.");
    }
    let name = numpad_digit().unwrap_or_else(|| event.keystroke.key.clone());
    Trigger::key(&name, held(&mods))
}

fn held(mods: &gpui::Modifiers) -> Modifiers {
    Modifiers {
        ctrl: mods.control,
        alt: mods.alt,
        shift: mods.shift,
    }
}

/// Put a pressed shortcut in its row, keeping that row's length.
fn replace(
    list: &[Shortcut],
    row: Option<usize>,
    trigger: Trigger,
    seconds: Option<u32>,
) -> Result<Vec<Shortcut>, &'static str> {
    let taken = |(index, entry): (usize, &Shortcut)| entry.trigger == trigger && Some(index) != row;
    if list.iter().enumerate().any(taken) {
        return Err("Another keybind already uses that.");
    }
    let mut list = list.to_vec();
    match row {
        Some(row) => {
            list.get_mut(row)
                .ok_or("That keybind was removed.")?
                .trigger = trigger
        }
        None => list.push(Shortcut { trigger, seconds }),
    }
    Ok(list)
}

/// What the recorder should change for a pressed shortcut. One trigger can't
/// do two things.
fn assign(settings: &Settings, target: Target, trigger: Trigger) -> Result<Command, &'static str> {
    let mut changed = settings.clone();
    let list = &settings.shortcuts;
    let length = new_length(list, settings.buffer_seconds);
    let command = match target {
        Target::Record => {
            changed.record_key = Some(trigger);
            Command::SetRecordKey(Some(trigger))
        }
        Target::Screenshot => {
            changed.screenshot_key = Some(trigger);
            Command::SetScreenshotKey(Some(trigger))
        }
        Target::Save(_) | Target::NewSave => {
            let row = match target {
                Target::Save(row) => Some(row),
                _ => None,
            };
            changed.shortcuts = replace(list, row, trigger, length)?;
            Command::SetShortcuts(changed.shortcuts.clone())
        }
        Target::Talk => return Err("Hold one key for push to talk."),
    };
    allowed(&changed, command)
}

fn assign_talk(settings: &Settings, key: TalkKey) -> Result<Command, &'static str> {
    let changed = Settings {
        talk_key: Some(key),
        ..settings.clone()
    };
    allowed(&changed, Command::SetTalkKey(Some(key)))
}

fn allowed(changed: &Settings, command: Command) -> Result<Command, &'static str> {
    if changed.keys_clash() {
        return Err("Another keybind already uses that.");
    }
    Ok(command)
}

/// A second shortcut is most useful for a shorter clip.
fn new_length(list: &[Shortcut], replay: u32) -> Option<u32> {
    let whole = list.iter().any(|s| s.seconds.is_none());
    whole.then_some(if replay > 30 { 30 } else { 15 })
}

impl Gallery {
    fn listen(&mut self, target: Target, cx: &mut Context<Self>) {
        let (send, chords) = async_channel::bounded(1);
        let timer = cx.background_executor().clone();
        let reader = cx.background_executor().spawn(async move {
            let mut pads: Pads = Default::default();
            let mut held: [Chord; 4] = Default::default();
            let mut single = Single::default();
            // A button that is already down belongs to something else.
            let mut idle = false;
            loop {
                timer.timer(Duration::from_millis(16)).await;
                let now = pads.held();
                let down = (target == Target::Talk).then(TalkReader::pressed).flatten();
                if !idle {
                    idle = now == [0; 4] && down.is_none();
                    continue;
                }
                if let Some(key) = single.update(down)
                    && send.send(Heard::Held(key)).await.is_err()
                {
                    return;
                }
                for (pad, buttons) in held.iter_mut().zip(now) {
                    if let Some(chord) = pad.update(buttons) {
                        idle = false;
                        if send.send(Heard::Chord(chord)).await.is_err() {
                            return;
                        }
                    }
                }
            }
        });
        let reader = cx.spawn(async move |view, cx| {
            let _reader = reader;
            while let Ok(heard) = chords.recv().await {
                let updated = view.update(cx, |app, cx| match heard {
                    Heard::Held(key) => app.hear_talk(key, cx),
                    Heard::Chord(chord) if target == Target::Talk => {
                        if let Some(key) = TalkKey::pad(chord) {
                            app.hear_talk(key, cx);
                        }
                    }
                    Heard::Chord(chord) => app.hear(Trigger::pad(chord), cx),
                });
                if updated.is_err() {
                    return;
                }
            }
        });
        self.listening = Some(Listening {
            target,
            problem: None,
            _reader: reader,
        });
        self.send(Command::EditShortcuts(true), cx);
        cx.notify();
    }

    pub(super) fn stop_listening(&mut self, cx: &mut Context<Self>) {
        if self.listening.take().is_some() {
            self.send(Command::EditShortcuts(false), cx);
            cx.notify();
        }
    }

    /// Take every key while listening, including the ones the gallery uses.
    pub(super) fn hear_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        if self.listening.is_none() {
            return false;
        }
        if event.keystroke.key == "escape" {
            self.stop_listening(cx);
        } else if self.listening_for(Target::Talk) {
            // The reader takes the key once it is released.
            if matches!(event.keystroke.key.as_str(), "enter" | "backspace") {
                let problem = "Reclip can't use that key. Try another one.";
                self.settle(Err(problem), cx);
            }
        } else if !event.is_held {
            self.hear(key_trigger(event), cx);
        }
        true
    }

    pub(super) fn hear_button(
        &mut self,
        event: &MouseDownEvent,
        _: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let button = match event.button {
            MouseButton::Middle => Button::Middle,
            MouseButton::Navigate(NavigationDirection::Back) => Button::Back,
            MouseButton::Navigate(NavigationDirection::Forward) => Button::Forward,
            _ => return,
        };
        if self.listening_for(Target::Talk) {
            cx.stop_propagation();
        } else if self.listening.is_some() {
            self.hear(Ok(Trigger::Mouse(button, held(&event.modifiers))), cx);
            cx.stop_propagation();
        }
    }

    fn hear(&mut self, pressed: Pressed, cx: &mut Context<Self>) {
        let Some(listening) = &self.listening else {
            return;
        };
        let settings = &self.snapshot.settings;
        let target = listening.target;
        let change = pressed.and_then(|trigger| assign(settings, target, trigger));
        self.settle(change, cx);
    }

    fn hear_talk(&mut self, key: TalkKey, cx: &mut Context<Self>) {
        let change = assign_talk(&self.snapshot.settings, key);
        self.settle(change, cx);
    }

    /// Use what was pressed, or say why it can't be and keep listening.
    fn settle(&mut self, change: Result<Command, &'static str>, cx: &mut Context<Self>) {
        let Some(listening) = &mut self.listening else {
            return;
        };
        match change {
            Ok(command) => {
                self.send(command, cx);
                self.stop_listening(cx);
            }
            Err(problem) => {
                listening.problem = Some(problem);
                cx.notify();
            }
        }
    }

    fn listening_for(&self, target: Target) -> bool {
        self.listening.as_ref().is_some_and(|l| l.target == target)
    }

    /// Shows a keybind. A click waits for a new one.
    fn key_button(
        &self,
        id: impl Into<gpui::ElementId>,
        target: Target,
        trigger: Option<Trigger>,
        cx: &mut Context<Self>,
    ) -> crate::theme::Button {
        let name = trigger.map_or_else(|| "Not set".into(), |t| t.to_string());
        let busy = trigger.is_some_and(|t| self.snapshot.busy_shortcuts.contains(&t));
        self.chooser(id, target, name, busy, cx)
    }

    fn chooser(
        &self,
        id: impl Into<gpui::ElementId>,
        target: Target,
        name: String,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> crate::theme::Button {
        let listening = self.listening_for(target);
        let label = if listening {
            "Press a key…".to_owned()
        } else {
            name.clone()
        };
        action(id, format!("Change {name}"), false)
            .w(px(176.))
            .when(listening, |b| b.border_color(rgb(primary())))
            .when(busy, |b| b.text_color(rgb(ALERT)))
            .child(div().truncate().child(label))
            .tooltip(hint(if busy {
                format!("Another program is using {name}")
            } else {
                format!("{name}. Click, then press a new key.")
            }))
            .on_click(cx.listener(move |app, _, _, cx| {
                if listening {
                    app.stop_listening(cx);
                } else {
                    app.listen(target, cx);
                }
            }))
    }

    fn shortcut_row(&self, index: usize, entry: Option<Shortcut>, cx: &mut Context<Self>) -> Div {
        let target = entry.map_or(Target::NewSave, |_| Target::Save(index));
        let name = entry.map(|e| e.trigger.to_string()).unwrap_or_default();
        let key = self.key_button(("shortcut", index), target, entry.map(|e| e.trigger), cx);
        let Some(entry) = entry else {
            return row().h(px(34.)).gap(px(12.)).child(key).child(
                muted("Keyboard, middle or side mouse button, or two controller buttons")
                    .text_size(px(12.))
                    .truncate(),
            );
        };
        let mut lengths: Vec<Option<u32>> = SAVE_LENGTHS.map(Some).into();
        if entry.seconds.is_some() && !lengths.contains(&entry.seconds) {
            lengths.push(entry.seconds);
            lengths.sort();
        }
        lengths.push(None);
        let replay = self.snapshot.settings.buffer_seconds;
        let choices = row()
            .id(("lengths", index))
            .flex_1()
            .role(Role::RadioGroup)
            .aria_label(format!("Clip length for {name}"))
            .bg(rgb(WELL))
            .rounded(px(6.))
            .p(px(3.))
            .gap(px(2.))
            .children(lengths.into_iter().enumerate().map(|(at, seconds)| {
                let selected = entry.seconds == seconds;
                let label = seconds.map_or("Full".into(), |s| format!("{s} s"));
                let long = seconds.is_some_and(|s| s >= replay);
                segment(
                    (gpui::ElementId::from(("length", index)), at.to_string()),
                    label.clone(),
                    selected,
                )
                .h(px(26.))
                .role(Role::RadioButton)
                .aria_toggled(if selected {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .when(long && !selected, |b| b.opacity(0.5))
                .child(label)
                .tooltip(hint(match seconds {
                    None => format!("Save the whole replay, up to {replay} seconds"),
                    Some(_) if long => {
                        format!("Your replay keeps {replay} seconds, so this saves all of it")
                    }
                    Some(s) => format!("Save about the last {s} seconds"),
                }))
                .on_click(cx.listener(move |app, _, _, cx| {
                    let mut list = app.snapshot.settings.shortcuts.clone();
                    if let Some(changed) = list.iter_mut().find(|s| s.trigger == entry.trigger) {
                        changed.seconds = seconds;
                        app.send(Command::SetShortcuts(list), cx);
                    }
                }))
            }));
        row()
            .h(px(34.))
            .gap(px(10.))
            .child(key)
            .child(choices)
            .child(
                small(
                    ("remove-shortcut", index),
                    format!("Remove {name}"),
                    Icon::Close,
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.stop_listening(cx);
                    let mut list = app.snapshot.settings.shortcuts.clone();
                    list.retain(|s| s.trigger != entry.trigger);
                    app.send(Command::SetShortcuts(list), cx);
                })),
            )
    }

    fn save_shortcuts(&self, cx: &mut Context<Self>) -> Div {
        let list = &self.snapshot.settings.shortcuts;
        let adding = self.listening_for(Target::NewSave);
        let note = self.key_note(
            |target| matches!(target, Target::Save(_) | Target::NewSave),
            list.iter().map(|s| s.trigger),
            if list.is_empty() {
                "Without a keybind, use Save replay in the gallery or tray.".into()
            } else {
                "During a full recording these add a bookmark instead.".into()
            },
        );
        let mut rows = column().gap(px(6.)).children(
            list.iter()
                .enumerate()
                .map(|(index, entry)| self.shortcut_row(index, Some(*entry), cx)),
        );
        if adding {
            rows = rows.child(self.shortcut_row(list.len(), None, cx));
        }
        column()
            .flex_shrink_0()
            .gap(px(8.))
            .child(
                row()
                    .h(px(28.))
                    .child(title("Save replay"))
                    .child(spacer())
                    .when(list.len() < MAX_SHORTCUTS && !adding, |r| {
                        r.child(
                            action("add-shortcut", "Add keybind", false)
                                .h(px(28.))
                                .child(icon(Icon::Add, 14.))
                                .child("Add keybind")
                                .on_click(
                                    cx.listener(|app, _, _, cx| app.listen(Target::NewSave, cx)),
                                ),
                        )
                    }),
            )
            .child(rows)
            .child(note)
    }

    /// The line below a group: what to press, what went wrong or how it works.
    fn key_note(
        &self,
        ours: impl Fn(Target) -> bool,
        mut triggers: impl Iterator<Item = Trigger>,
        about: String,
    ) -> Div {
        let listening = self.listening.as_ref().filter(|l| ours(l.target));
        let busy = &self.snapshot.busy_shortcuts;
        let (note, alert) = if let Some(listening) = listening {
            match listening.problem {
                Some(problem) => (problem.to_owned(), true),
                None => (
                    "Press a key, a mouse button or a controller combo. Esc cancels.".into(),
                    false,
                ),
            }
        } else if let Some(trigger) = triggers.find(|t| busy.contains(t)) {
            (
                format!("{trigger} is in use by another program. Choose a different one."),
                true,
            )
        } else {
            (about, false)
        };
        muted(note)
            .text_size(px(12.))
            .when(alert, |t| t.text_color(rgb(ALERT)))
    }

    /// A heading, one key with its use and a button that removes it.
    fn single_key(
        &self,
        heading: &'static str,
        key: crate::theme::Button,
        about: &'static str,
        remove: Option<crate::theme::Button>,
        note: Div,
    ) -> Div {
        column()
            .flex_shrink_0()
            .gap(px(8.))
            .child(row().h(px(28.)).child(title(heading)))
            .child(
                row()
                    .h(px(34.))
                    .gap(px(10.))
                    .child(key)
                    .child(muted(about).text_size(px(12.)))
                    .child(spacer())
                    .children(remove),
            )
            .child(note)
    }

    fn remove_key(
        &self,
        id: &'static str,
        command: Command,
        cx: &mut Context<Self>,
    ) -> crate::theme::Button {
        small(id, "Remove this keybind", Icon::Close).on_click(cx.listener(move |app, _, _, cx| {
            app.stop_listening(cx);
            app.send(command.clone(), cx);
        }))
    }

    fn screenshot_keybind(&self, cx: &mut Context<Self>) -> Div {
        let key = self.snapshot.settings.screenshot_key;
        let note = self.key_note(
            |target| target == Target::Screenshot,
            key.into_iter(),
            "Saves a PNG at the game's own size. Choose its folder in Storage.".into(),
        );
        self.single_key(
            "Screenshot",
            self.key_button("screenshot-key", Target::Screenshot, key, cx),
            "Save a picture of the game",
            key.map(|_| {
                let remove = Command::SetScreenshotKey(None);
                self.remove_key("remove-screenshot-key", remove, cx)
            }),
            note,
        )
    }

    fn talk_keybind(&self, cx: &mut Context<Self>) -> Div {
        let settings = &self.snapshot.settings;
        let key = settings.talk_key;
        let problem = self
            .listening
            .as_ref()
            .filter(|l| l.target == Target::Talk)
            .map(|l| l.problem);
        let (note, alert) = match (problem, key) {
            (Some(Some(problem)), _) => (problem.to_owned(), true),
            (Some(None), _) => (
                "Press and release any key, side mouse button or controller button. Esc cancels."
                    .into(),
                false,
            ),
            (None, Some(_)) if !settings.mic_enabled() => (
                "Your mic is off, so nothing is recorded from it.".into(),
                false,
            ),
            (None, Some(key)) => (
                format!("Your mic is recorded only while you hold {key}. The game still gets it."),
                false,
            ),
            (None, None) => ("Without a key, your mic is always recorded.".into(), false),
        };
        let name = key.map_or_else(|| "Not set".into(), |key| key.to_string());
        self.single_key(
            "Push to talk",
            self.chooser("talk-key", Target::Talk, name, false, cx),
            "Hold to record your mic",
            key.map(|_| self.remove_key("remove-talk-key", Command::SetTalkKey(None), cx)),
            muted(note)
                .text_size(px(12.))
                .when(alert, |t| t.text_color(rgb(ALERT))),
        )
    }

    fn record_keybind(&self, cx: &mut Context<Self>) -> Div {
        let settings = &self.snapshot.settings;
        let key = settings
            .record_key
            .filter(|t| !t.saves_replay(&settings.shortcuts));
        let hourly = settings.hourly_bytes() as f64 / 1e9;
        let note = self.key_note(
            |target| target == Target::Record,
            key.into_iter(),
            if key.is_none() && Trigger::ALT_F8.saves_replay(&settings.shortcuts) {
                "Alt+F8 saves a replay. Choose another key here or use Record and Stop in Reclip."
                    .into()
            } else {
                format!(
                    "Records to your clips folder until you stop it, about {hourly:.1} GB an hour. \
                     The replay pauses meanwhile."
                )
            },
        );
        self.single_key(
            "Full recording",
            self.key_button("record-key", Target::Record, key, cx),
            "Start and stop",
            key.map(|_| self.remove_key("remove-record-key", Command::SetRecordKey(None), cx)),
            note,
        )
    }

    pub(super) fn keybinds(&self, compact: bool, cx: &mut Context<Self>) -> crate::theme::Button {
        let group = |name: &'static str, items: &[(&'static str, &'static str)]| {
            column()
                .min_w(px(0.))
                .flex_1()
                .gap(px(if compact { 5. } else { 13. }))
                .child(title(name).mb(px(3.)))
                .children(items.iter().map(|&(label, binding)| {
                    row()
                        .gap(px(5.))
                        .child(muted(label))
                        .child(spacer())
                        .child(figures(binding))
                }))
        };
        column()
            .id("keybinds")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .gap(px(if compact { 12. } else { 21. }))
            .px(px(24.))
            .py(px(if compact { 12. } else { 21. }))
            .child(self.save_shortcuts(cx))
            .child(self.record_keybind(cx))
            .child(self.screenshot_keybind(cx))
            .child(self.talk_keybind(cx))
            .child(
                muted(
                    "These work in the game, only while Reclip is capturing. \
                     Mouse and controller buttons still reach the game.",
                )
                .flex_shrink_0()
                .text_size(px(12.)),
            )
            .child(rule())
            .child(
                row()
                    .flex_shrink_0()
                    .items_start()
                    .gap(px(38.))
                    .child(group(
                        "Playback & trim",
                        &[
                            ("Play or pause", "Space"),
                            ("Fullscreen", "F / F11 / Esc"),
                            ("Step a frame", "← / →"),
                            ("Move a second", "Shift + ← / →"),
                            ("Mark start or end", "I / O"),
                            ("Go to an edge", "Home / End"),
                            ("Next bookmark", "B"),
                            ("Previous bookmark", "Shift+B"),
                            ("Zoom the timeline", "+ / − / wheel"),
                            ("Show the whole clip", "0"),
                            ("Loop selection", "L"),
                            ("Mute preview", "M"),
                            ("Reset selection", "R"),
                            ("Undo or redo", "Ctrl+Z / Ctrl+Y"),
                        ],
                    ))
                    .child(group(
                        "Files & navigation",
                        &[
                            ("Export MP4", "Ctrl+E"),
                            #[cfg(windows)]
                            ("Export and copy", "Ctrl+Shift+E"),
                            ("Find clips", "Ctrl+F"),
                            ("Select clips", "Ctrl / Shift + click"),
                            ("Select all", "Ctrl+A"),
                            #[cfg(windows)]
                            ("Copy clips", "Ctrl+C"),
                            ("Favorite", "Ctrl+D"),
                            ("Rename clip", "F2"),
                            ("Delete permanently", "Delete"),
                            ("Back to clips", "Ctrl+L"),
                            ("Clips folder", "Ctrl+O"),
                            ("Refresh list", "F5"),
                            ("Settings", "Ctrl+,"),
                            ("Keybinds", "F1"),
                            ("Close panel or player", "Esc"),
                        ],
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str, seconds: Option<u32>) -> Shortcut {
        Shortcut {
            trigger: text.parse().unwrap(),
            seconds,
        }
    }

    #[test]
    fn a_new_shortcut_keeps_the_others_and_refuses_repeats() {
        let list = [entry("F8", None), entry("Alt+F10", Some(30))];
        let f9 = "F9".parse().unwrap();
        let changed = replace(&list, Some(1), f9, None).unwrap();
        assert_eq!(changed, [list[0], entry("F9", Some(30))]);
        assert_eq!(replace(&list, None, f9, Some(15)).unwrap().len(), 3);
        assert!(replace(&list, Some(1), Trigger::F8, None).is_err());
        assert!(replace(&list, None, Trigger::F8, None).is_err());
        // Pressing the same one again changes nothing.
        assert_eq!(replace(&list, Some(0), Trigger::F8, None).unwrap(), list);
        assert!(replace(&list, Some(7), f9, None).is_err());
        assert_eq!(new_length(&[], 120), None);
        assert_eq!(new_length(&list, 120), Some(30));
        assert_eq!(new_length(&list, 30), Some(15));
    }

    #[test]
    fn a_key_either_saves_or_records() {
        let mut settings = Settings {
            shortcuts: vec![entry("F8", None)],
            ..Settings::default()
        };
        let f9: Trigger = "F9".parse().unwrap();
        assert!(assign(&settings, Target::Record, Trigger::F8).is_err());
        assert!(assign(&settings, Target::Save(0), Trigger::ALT_F8).is_err());
        assert!(assign(&settings, Target::NewSave, Trigger::ALT_F8).is_err());
        let same = Some(Trigger::ALT_F8);
        for key in [Some(f9), same] {
            let change = assign(&settings, Target::Record, key.unwrap());
            assert_eq!(change, Ok(Command::SetRecordKey(key)));
        }
        // F7 takes screenshots, and push to talk can't share a key either.
        assert!(assign(&settings, Target::NewSave, Trigger::F7).is_err());
        assert!(assign(&settings, Target::Record, Trigger::F7).is_err());
        assert!(assign(&settings, Target::Screenshot, Trigger::F8).is_err());
        let change = assign(&settings, Target::Screenshot, f9);
        assert_eq!(change, Ok(Command::SetScreenshotKey(Some(f9))));
        let talk = |key: &str| assign_talk(&settings, key.parse().unwrap());
        assert!(talk("F8").is_err() && talk("F7").is_err() && talk("V").is_ok());
        let held = Settings {
            talk_key: Some("F9".parse().unwrap()),
            ..settings.clone()
        };
        assert!(assign(&held, Target::NewSave, f9).is_err());
        settings.record_key = None;
        let list = vec![entry("Alt+F8", None)];
        assert_eq!(
            assign(&settings, Target::Save(0), Trigger::ALT_F8),
            Ok(Command::SetShortcuts(list))
        );
    }

    #[test]
    fn a_held_key_counts_once_everything_is_released() {
        let [alt, v] = ["Left Alt", "V"].map(|key| key.parse::<TalkKey>().unwrap());
        let mut single = Single::default();
        let steps = [None, Some(alt), Some(alt), Some(v)];
        assert!(steps.iter().all(|&down| single.update(down).is_none()));
        assert_eq!(single.update(None), Some(alt));
        assert_eq!(single.update(None), None);
    }

    #[test]
    fn a_controller_combo_is_read_when_the_first_button_comes_up() {
        let mut chord = Chord::default();
        let steps = [0, 0x20, 0x220, 0x220];
        assert!(steps.iter().all(|&held| chord.update(held).is_none()));
        assert_eq!(chord.update(0x200), Some(0x220));
        assert_eq!(chord.update(0), None);
        assert_eq!(chord.update(0x1000), None);
        assert_eq!(chord.update(0), Some(0x1000));
    }
}
