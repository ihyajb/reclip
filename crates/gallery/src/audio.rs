//! Audio settings and per-clip balance. Capture and preview changes have
//! separate lifetimes, so lowering a saved voice never changes future clips.
use gpui::{Context, Div, Role, div, prelude::*, px, relative, rgb, rgba};
use reclip_core::{
    AppSound, AppStatus, Audio, AudioLevels, Command, MAX_APPS, RecordingMix, SaveFeedback,
    Settings, State,
};
use reclip_media::TrackMix;

use crate::{Gallery, Panel, panels::Pick, sliders::Track, theme::*};

/// A list that temporarily replaces the audio settings.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Picker {
    Input,
    App,
}

/// A readable name for a program. Most already have one.
pub(super) fn app_name(exe: &str) -> String {
    let name = exe.len().checked_sub(4).and_then(|at| exe.get(..at));
    let name = name.unwrap_or(exe);
    match name.to_ascii_lowercase().as_str() {
        "steamwebhelper" => "Steam chat".into(),
        "ts3client_win64" => "TeamSpeak 3".into(),
        "ms-teams" => "Microsoft Teams".into(),
        "msedge" => "Microsoft Edge".into(),
        "chrome" | "firefox" | "brave" | "opera" | "vivaldi" | "mumble" | "steam" => {
            let mut chars = name.chars();
            let first = chars.next().map(|c| c.to_ascii_uppercase());
            first.into_iter().chain(chars).collect()
        }
        _ => name.into(),
    }
}

/// What to say about a clip with one audio track, and whether the settings
/// can change that for new clips.
fn one_track_text(settings: &Settings) -> (&'static str, bool) {
    if !settings.mix.separate_tracks {
        let note = "One audio track. To adjust game and mic in new clips, turn on Keep separate audio tracks.";
        (note, true)
    } else if settings.sound_sources() < 2 {
        let note = "One audio track. Separate tracks need two sounds, such as game and mic.";
        (note, true)
    } else {
        let note =
            "This clip was saved with one audio track. New clips can keep game and mic separate.";
        (note, false)
    }
}

#[derive(Default)]
pub(super) struct AudioPanel {
    pub levels: AudioLevels,
    pub choosing: Option<Picker>,
    preview: Option<RecordingMix>,
    // Repeated arrow keys may outrun the settings round trip. Calculate
    // each nudge from the last accepted local value until the recorder
    // publishes it. Intermediate snapshots may be coalesced.
    pub pending: Option<RecordingMix>,
    // The same two steps for one app's volume, by its place in the list.
    app_preview: Option<(usize, u8)>,
    app_pending: Option<(usize, u8)>,
    balance: TrackMix,
}

impl AudioPanel {
    /// Hold the volume just sent until the recorder publishes it.
    pub fn sent_app(&mut self, apps: &[AppSound], exe: &str, level: u8) {
        let index = apps.iter().position(|app| app.exe == exe);
        self.app_pending = index.map(|index| (index, level));
    }

    /// Stop holding a volume once the recorder has it, or the app is gone.
    pub fn confirm_app(&mut self, apps: &[AppSound]) {
        if let Some((index, level)) = self.app_pending
            && apps.get(index).is_none_or(|app| app.level == level)
        {
            self.app_pending = None;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Knob {
    Game,
    Mic,
    Gate,
    /// By its place in the settings.
    App(u8),
    ClipGame,
    ClipMic,
    ClipApps,
}

const APP_IDS: [&str; MAX_APPS] = [
    "app-level-1",
    "app-level-2",
    "app-level-3",
    "app-level-4",
    "app-level-5",
    "app-level-6",
];

impl Knob {
    pub(super) fn label(self) -> (&'static str, &'static str) {
        match self {
            Self::Game => ("game-level", "Recorded game volume"),
            Self::Mic => ("mic-level", "Recorded microphone volume"),
            Self::Gate => ("threshold", "Gate threshold in decibels"),
            Self::App(index) => (
                APP_IDS[usize::from(index) % MAX_APPS],
                "Recorded app volume",
            ),
            Self::ClipGame => ("clip-game", "Game audio for this clip"),
            Self::ClipMic => ("clip-mic", "Microphone audio for this clip"),
            Self::ClipApps => ("clip-apps", "Other apps for this clip"),
        }
    }
    pub(super) fn bounds(self) -> (f64, f64) {
        match self {
            Self::Game | Self::Mic | Self::App(_) => (0., RecordingMix::MAX_LEVEL as f64),
            Self::Gate => (RecordingMix::MIN_GATE as f64, RecordingMix::MAX_GATE as f64),
            Self::ClipGame | Self::ClipMic | Self::ClipApps => (0., 100.),
        }
    }

    fn fraction(self, value: i32) -> f32 {
        let (min, max) = self.bounds();
        ((value as f64 - min) / (max - min)).clamp(0., 1.) as f32
    }

    fn value_at(self, fraction: f32) -> i32 {
        let (min, max) = self.bounds();
        (min + (max - min) * f64::from(fraction.clamp(0., 1.))).round() as i32
    }
}

fn reading(db: i8, live: bool) -> Div {
    let fraction = ((db as f32 + 72.) / 72.).clamp(0., 1.);
    let color = if db >= -2 {
        RECORDING
    } else if db >= -9 {
        ALERT
    } else {
        GOOD
    };
    row()
        .flex_1()
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .h(px(5.))
                .rounded_full()
                .bg(rgb(BORDER))
                .overflow_hidden()
                .when(live, |bar| {
                    bar.child(div().w(relative(fraction)).h_full().bg(rgb(color)))
                }),
        )
        .child(
            figures(if live && db > -96 {
                format!("{db} dB")
            } else {
                "— dB".into()
            })
            .w(px(54.))
            .text_right()
            .text_color(rgb(MUTED)),
        )
}

impl Gallery {
    fn knob_value(&self, knob: Knob) -> i32 {
        let mix = self
            .audio
            .preview
            .or(self.audio.pending)
            .unwrap_or(self.snapshot.settings.mix);
        match knob {
            Knob::Game => mix.game_level.into(),
            Knob::Mic => mix.mic_level.into(),
            Knob::Gate => mix.gate_db.unwrap_or(RecordingMix::DEFAULT_GATE).into(),
            Knob::App(index) => {
                let index = usize::from(index);
                let local = self.audio.app_preview.or(self.audio.app_pending);
                match local {
                    Some((at, level)) if at == index => level.into(),
                    _ => {
                        let app = self.snapshot.settings.apps.get(index);
                        app.map_or(100, |app| app.level.into())
                    }
                }
            }
            Knob::ClipGame => self.audio.balance.game.into(),
            Knob::ClipMic => self.audio.balance.mic.into(),
            Knob::ClipApps => self.audio.balance.apps.unwrap_or(100).into(),
        }
    }

    pub(super) fn drag_audio(&mut self, knob: Knob, fraction: f32) {
        let value = knob.value_at(fraction);
        let pending = || self.audio.pending.unwrap_or(self.snapshot.settings.mix);
        match knob {
            Knob::Game => self.audio.preview.get_or_insert_with(pending).game_level = value as u8,
            Knob::Mic => self.audio.preview.get_or_insert_with(pending).mic_level = value as u8,
            Knob::Gate => {
                self.audio.preview.get_or_insert_with(pending).gate_db = Some(value as i8)
            }
            Knob::App(index) => {
                self.audio.app_preview = Some((usize::from(index), value as u8));
            }
            Knob::ClipGame => self.audio.balance.game = value as u8,
            Knob::ClipMic => self.audio.balance.mic = value as u8,
            Knob::ClipApps => self.audio.balance.apps = Some(value as u8),
        }
    }

    pub(super) fn nudge_audio(&mut self, knob: Knob, step: i32, cx: &mut Context<Self>) {
        self.drag_audio(knob, knob.fraction(self.knob_value(knob) + step));
        self.commit_audio(cx);
    }

    pub(super) fn commit_audio(&mut self, cx: &mut Context<Self>) {
        if let Some(value) = self.audio.preview.take()
            && value != self.audio.pending.unwrap_or(self.snapshot.settings.mix)
        {
            self.send(Command::SetMix(value), cx);
        }
        if let Some((index, level)) = self.audio.app_preview.take()
            && let Some(app) = self.snapshot.settings.apps.get(index)
        {
            let pending = self.audio.app_pending.filter(|(at, _)| *at == index);
            if level != pending.map_or(app.level, |(_, level)| level) {
                self.send(Command::SetAppLevel(app.exe.clone(), level), cx);
            }
        }
    }

    fn audio_slider(&self, knob: Knob, name: &'static str, cx: &mut Context<Self>) -> Div {
        let value = self.knob_value(knob);
        let text = if knob == Knob::Gate {
            format!("{value} dB")
        } else {
            format!("{value}%")
        };
        row()
            .flex_shrink_0()
            .gap(px(6.))
            .child(div().w(px(112.)).child(name))
            .child(
                self.slider(Track::Audio(knob), knob.fraction(value), cx)
                    .flex_1()
                    .min_w(px(0.)),
            )
            .child(figures(text).w(px(54.)).text_right())
    }

    /// One recorded sound: what it is, how loud it is saved and what it is
    /// picking up now. The same columns line up for the game, mic and apps.
    fn sound_row(
        &self,
        knob: Knob,
        name: Div,
        meter: Div,
        remove: Option<Button>,
        cx: &mut Context<Self>,
    ) -> Div {
        let value = self.knob_value(knob);
        row()
            .h(px(30.))
            .flex_shrink_0()
            .gap(px(8.))
            .child(name.w(px(154.)).min_w(px(116.)).flex_shrink(1.))
            .child(
                self.slider(Track::Audio(knob), knob.fraction(value), cx)
                    .flex_1()
                    .min_w(px(130.)),
            )
            .child(figures(format!("{value}%")).w(px(40.)).text_right())
            .child(
                meter
                    .flex_grow(0.)
                    .flex_shrink(1.)
                    .flex_basis(px(178.))
                    .min_w(px(126.))
                    .pl(px(10.)),
            )
            .child(match remove {
                Some(button) => row().flex_none().w(px(30.)).child(button),
                None => row().flex_none().w(px(30.)),
            })
    }

    fn app_row(&self, index: usize, app: &AppSound, cx: &mut Context<Self>) -> Div {
        let status = self.snapshot.app_status.get(index);
        let recording = matches!(self.snapshot.state, State::Recording { .. });
        let (note, detail, color) = match status {
            _ if !app.enabled || !recording => ("", String::new(), MUTED),
            Some(AppStatus::NotRunning) => (
                "Not running",
                "Reclip picks it up when it opens.".into(),
                MUTED,
            ),
            Some(AppStatus::InGame) if !self.snapshot.settings.game_sound => (
                "Not recorded",
                "The game started this app. Turn on Game to record it.".into(),
                ALERT,
            ),
            Some(AppStatus::InApp(outer)) => {
                let outer = app_name(outer);
                (
                    "Part of another app",
                    format!(
                        "{outer} started this app, so it is recorded with {outer}'s sound and volume."
                    ),
                    MUTED,
                )
            }
            Some(AppStatus::HoldsApp(inner)) => {
                let inner = app_name(inner);
                (
                    "Can't separate",
                    format!(
                        "It started {inner}, which is turned off. Turn on {inner} or remove it from the list."
                    ),
                    ALERT,
                )
            }
            Some(AppStatus::InGame) => (
                "Part of the game",
                "The game started this app, so it is recorded with the game's sound.".into(),
                MUTED,
            ),
            Some(AppStatus::HoldsGame) => (
                "Can't separate",
                format!(
                    "{} started the game. Recording it would add the game's sound a second time.",
                    app_name(&app.exe)
                ),
                ALERT,
            ),
            Some(AppStatus::Unavailable(reason)) => ("Unavailable", reason.clone(), ALERT),
            _ => ("", String::new(), MUTED),
        };
        let meter = if note.is_empty() {
            let live = recording && app.enabled && status == Some(&AppStatus::Live);
            let level = self.audio.levels.apps_db.get(index);
            reading(level.copied().unwrap_or(-96), live)
        } else {
            row().child(
                muted(note)
                    .text_size(px(12.))
                    .text_color(rgb(color))
                    .id(("app-status", index))
                    .tooltip(hint(detail)),
            )
        };
        let name = app_name(&app.exe);
        let (enabled, exe) = (app.enabled, app.exe.clone());
        let toggle = exe.clone();
        let tick = tick(("app", index), name.clone(), app.enabled)
            .w_full()
            .tooltip(hint(if app.enabled {
                format!("{exe}. Turning it off removes it from the unsaved replay.")
            } else {
                exe.clone()
            }))
            .on_click(cx.listener(move |app, _, _, cx| {
                app.send(Command::SetAppEnabled(toggle.clone(), !enabled), cx)
            }));
        let remove = small(("remove-app", index), format!("Remove {name}"), Icon::Close).on_click(
            cx.listener(move |app, _, _, cx| app.send(Command::RemoveApp(exe.clone()), cx)),
        );
        self.sound_row(
            Knob::App(index as u8),
            row().child(tick),
            meter,
            Some(remove),
            cx,
        )
    }

    fn app_list(&self, cx: &mut Context<Self>) -> Button {
        let list = &self.snapshot.sound_apps;
        let added = |exe: &&String| {
            let mut apps = self.snapshot.settings.apps.iter();
            !apps.any(|app| app.exe.eq_ignore_ascii_case(exe))
        };
        let choices: Vec<_> = list.apps.iter().filter(added).cloned().collect();
        let empty = choices.is_empty();
        column()
            .id("app-list")
            .flex_1()
            .min_h(px(0.))
            .px(px(24.))
            .py(px(16.))
            .gap(px(10.))
            .overflow_y_scroll()
            .child(
                row()
                    .gap(px(9.))
                    .flex_shrink_0()
                    .child(
                        small("apps-back", "Back to audio", Icon::Back).on_click(cx.listener(
                            |app, _, _, cx| {
                                app.audio.choosing = None;
                                cx.notify();
                            },
                        )),
                    )
                    .child(title("Add an app"))
                    .child(spacer())
                    .when(list.loading, |r| r.child(muted("Checking apps…")))
                    .child(
                        small("refresh-apps", "Refresh apps (F5)", Icon::Refresh)
                            .on_click(cx.listener(|app, _, _, cx| app.send(Command::ListApps, cx))),
                    )
                    .child(
                        action("browse-app", "Browse for a program", false)
                            .h(px(30.))
                            .child("Browse")
                            .tooltip(hint("Choose the .exe of an app that isn't open"))
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.audio.choosing = None;
                                app.pick_path(Pick::App, cx)
                            })),
                    ),
            )
            .child(muted(
                "Recorded only during a game, and only from the apps you add.",
            ))
            .child(rule())
            .when_some(list.error.clone(), |c, message| {
                c.child(muted(message).text_color(rgb(ALERT)))
            })
            .children(choices.into_iter().enumerate().map(|(index, exe)| {
                let name = app_name(&exe);
                control(("add-app", index), format!("Add {name}"))
                    .h(px(38.))
                    .w_full()
                    .justify_start()
                    .px(px(12.))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(div().flex_1().truncate().child(name))
                    .child(figures(exe.clone()).text_color(rgb(MUTED)))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.send(Command::AddApp(exe.clone()), cx);
                        app.audio.choosing = None;
                        cx.notify();
                    }))
            }))
            .when(empty && !list.loading && list.error.is_none(), |c| {
                c.child(muted("Open the app you want to record, then press F5."))
            })
    }

    fn sound_rows(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.snapshot;
        let settings = &state.settings;
        let levels = self.audio.levels;
        let recording = matches!(state.state, State::Recording { .. });
        let chosen = settings.audio == Audio::Game;
        let live = settings.mic_enabled()
            && (state.testing_input || matches!(state.microphone, reclip_core::MicStatus::Live));
        let game = if chosen {
            let on = settings.game_sound;
            row().child(
                tick("game-sound", "Game", on)
                    .tooltip(hint(
                        "Record the game and apps it launches. Changing this clears the replay.",
                    ))
                    .on_click(
                        cx.listener(move |app, _, _, cx| app.send(Command::SetGameSound(!on), cx)),
                    ),
            )
        } else {
            row().child("App volume")
        };
        let game_live =
            recording && settings.audio != Audio::Off && (!chosen || settings.game_sound);
        let mic = settings.mic_enabled();
        let silent = settings.audio == Audio::Off;
        let mic_name = tick("mic-sound", "Microphone", mic)
            .tooltip(hint(self.mic_hint()))
            .when(silent, |b| b.opacity(0.6).tab_stop(false))
            .when(!silent, |b| {
                b.on_click(
                    cx.listener(move |app, _, _, cx| app.send(Command::SetMicrophone(!mic), cx)),
                )
            });
        column()
            .flex_shrink_0()
            .gap(px(4.))
            .child(self.sound_row(
                Knob::Game,
                game,
                reading(levels.game_db, game_live),
                None,
                cx,
            ))
            .child(self.sound_row(
                Knob::Mic,
                row().child(mic_name),
                reading(levels.mic_db, live),
                None,
                cx,
            ))
            .when(chosen, |c| {
                let apps = settings.apps.iter().enumerate();
                let full = settings.apps.len() >= MAX_APPS;
                c.children(apps.map(|(index, app)| self.app_row(index, app, cx)))
                    .when(!full, |c| {
                        c.child(
                            row()
                                .pt(px(4.))
                                .gap(px(12.))
                                .child(
                                    action("add-app", "Add an app", false)
                                        .h(px(28.))
                                        .child(icon(Icon::Add, 14.))
                                        .child("Add app")
                                        .on_click(cx.listener(|app, _, _, cx| {
                                            app.audio.choosing = Some(Picker::App);
                                            app.send(Command::ListApps, cx);
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    muted("Record Discord, music or another app too.")
                                        .text_size(px(12.)),
                                ),
                        )
                    })
            })
    }

    fn input_list(&self, cx: &mut Context<Self>) -> Button {
        let inputs = &self.snapshot.inputs;
        let chosen = &self.snapshot.settings.microphone_device;
        let entries = std::iter::once(None).chain(inputs.devices.iter().map(Some));
        column()
            .id("input-list")
            .flex_1()
            .min_h(px(0.))
            .px(px(24.))
            .py(px(16.))
            .gap(px(10.))
            .overflow_y_scroll()
            .child(
                row()
                    .gap(px(9.))
                    .flex_shrink_0()
                    .child(
                        small("input-back", "Back to audio", Icon::Back).on_click(cx.listener(
                            |app, _, _, cx| {
                                app.audio.choosing = None;
                                cx.notify();
                            },
                        )),
                    )
                    .child(title("Microphone input"))
                    .child(spacer())
                    .when(inputs.loading, |r| r.child(muted("Checking devices…")))
                    .child(
                        small(
                            "refresh-inputs",
                            "Refresh input devices (F5)",
                            Icon::Refresh,
                        )
                        .on_click(
                            cx.listener(|app, _, _, cx| app.send(Command::RefreshInputs, cx)),
                        ),
                    ),
            )
            .child(muted(
                "Changing input clears the microphone from the unsaved replay.",
            ))
            .child(rule())
            .when_some(inputs.error.clone(), |c, msg| {
                c.child(muted(msg).text_color(rgb(ALERT)))
            })
            .children(entries.enumerate().map(|(index, device)| {
                let name = device
                    .map_or("Windows default", |device| device.name.as_str())
                    .to_owned();
                let id = device.map(|d| &d.id);
                let active = chosen.as_ref().map(|d| &d.id) == id;
                let option = device.cloned();
                control(("input", index), name.clone())
                    .h(px(41.))
                    .justify_start()
                    .w_full()
                    .px(px(12.))
                    .when(active, |b| b.bg(rgb(TINT)))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .child(div().flex_1().truncate().child(name.clone()))
                    .tooltip(hint(name))
                    .when(active, |b| b.child(icon(Icon::Check, 17.)))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if !active {
                            app.send(Command::SelectMicrophone(option.clone()), cx);
                        }
                        app.audio.choosing = None;
                        cx.notify();
                    }))
            }))
            .when(
                !inputs.loading && inputs.devices.is_empty() && inputs.error.is_none(),
                |c| {
                    c.child(muted(
                        "No active inputs found. Connect a microphone and press F5.",
                    ))
                },
            )
    }

    pub(super) fn audio_settings(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        match self.audio.choosing {
            Some(Picker::Input) => return self.input_list(cx),
            Some(Picker::App) => return self.app_list(cx),
            None => {}
        }
        let state = &self.snapshot;
        let settings = &state.settings;
        let mix = self
            .audio
            .preview
            .or(self.audio.pending)
            .unwrap_or(settings.mix);
        let device = settings.microphone_device.as_ref();
        let unavailable = !matches!(state.microphone, reclip_core::MicStatus::Live)
            && !state.testing_input
            && device.is_some_and(|mic| {
                !state.inputs.loading && !state.inputs.devices.iter().any(|m| m.id == mic.id)
            });
        let name = device
            .map_or("Windows default", |d| d.name.as_str())
            .to_string();
        let game_on =
            settings.audio != Audio::Off && matches!(state.state, State::Recording { .. });
        let test = settings.mic_enabled() && matches!(state.state, State::Idle | State::Paused);
        let monitor_label = if state.testing_input {
            "Stop test"
        } else {
            "Test input"
        };
        let gate = mix.gate_db.is_some();
        let gap = if compact {
            8.
        } else if state.warning.is_some() {
            11.
        } else {
            14.
        };
        let measuring = if state.testing_input {
            "Listening for 30 seconds. Nothing is saved."
        } else if settings.audio == Audio::Off {
            "Switch audio on to record from your microphone."
        } else if unavailable {
            "Input unavailable. Reconnect it or choose another device."
        } else if state.inputs.test_error.is_some() {
            "Can't test this mic. Check the device and Windows microphone permissions."
        } else if matches!(state.microphone, reclip_core::MicStatus::Unavailable(_)) {
            "Mic unavailable. Check device access or select another input."
        } else if settings.mic_enabled() && mix.mic_level == 0 {
            "At 0%, no mic audio is saved. Use Mic off to clear the buffer."
        } else if settings.push_to_talk().is_some() {
            "Your mic is recorded only while you hold the push to talk key."
        } else if game_on {
            "Input meters show sound before volume and noise filtering."
        } else {
            "Meters show input levels during recording or a microphone test."
        };
        let source = row()
            .flex_shrink_0()
            .gap(px(20.))
            .child(title("Audio source"))
            .child(self.audio_source(true, cx));
        let included = match settings.audio {
            Audio::Off => "Clips will be silent, including your mic.".to_owned(),
            Audio::Game => self.recorded_sources(),
            Audio::System => "Includes calls and notifications on the default output.".into(),
        };
        let picker = action("mic-device", "Choose microphone", false)
            .flex_1()
            .flex_shrink(1.)
            .min_w(px(0.))
            .justify_start()
            .child(
                div()
                    .flex_1()
                    .truncate()
                    .child(name.clone())
                    .when(unavailable, |s| s.text_color(rgb(ALERT))),
            )
            .tooltip(hint(name))
            .child(icon(Icon::Down, 16.))
            .on_click(cx.listener(|app, _, _, cx| {
                // Never monitor the previous input behind the picker.
                app.send(Command::TestInput(false), cx);
                app.audio.choosing = Some(Picker::Input);
                app.send(Command::RefreshInputs, cx);
                cx.notify();
            }));
        let devices = row()
            .flex_shrink_0()
            .gap(px(10.))
            .child(div().w(px(112.)).child("Mic input"))
            .child(picker)
            .children(self.mic_permissions())
            .when(test, |r| {
                r.child(
                    action("test-input", monitor_label, false)
                        .child(monitor_label)
                        .tooltip(hint(if state.testing_input {
                            "Stop the mic test now"
                        } else {
                            "Show mic levels for up to 30 seconds without saving any audio"
                        }))
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.send(Command::TestInput(!app.snapshot.testing_input), cx)
                        })),
                )
            });
        let suppression = checkbox("suppress-noise", "Noise suppression", mix.suppression)
            .on_click(cx.listener(move |app, _, _, cx| {
                app.send(
                    Command::SetMix(RecordingMix {
                        suppression: !mix.suppression,
                        ..mix
                    }),
                    cx,
                )
            }));
        let gate_toggle =
            checkbox("use-gate", "Noise gate", gate).on_click(cx.listener(move |app, _, _, cx| {
                let gate_db = (!gate).then_some(RecordingMix::DEFAULT_GATE);
                app.send(Command::SetMix(RecordingMix { gate_db, ..mix }), cx)
            }));
        let tracks = checkbox(
            "save-stems",
            "Keep separate audio tracks",
            mix.separate_tracks,
        )
        .on_click(cx.listener(move |app, _, _, cx| {
            let separate_tracks = !mix.separate_tracks;
            app.send(
                Command::SetMix(RecordingMix {
                    separate_tracks,
                    ..mix
                }),
                cx,
            )
        }));
        let help = |text: &'static str| muted(text).text_size(px(12.));
        let option = || column().flex_shrink_0().gap(px(6.));
        let gate_help = if gate {
            "Raise the threshold to block more sound. Lower it if quiet words disappear."
        } else {
            "Mute the microphone between phrases when the input falls below a threshold."
        };
        let track_help = "Save the mix plus game, mic and app tracks for editing. Adds about 1 MB per 30 seconds.";
        column()
            .id("audio-controls")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .gap(px(gap))
            .px(px(24.))
            .py(px(if compact { 10. } else { 18. }))
            .child(
                column().flex_shrink_0().gap(px(2.)).child(source).child(
                    row()
                        .gap(px(12.))
                        .text_size(px(12.))
                        .child(muted(included).text_size(px(12.)).min_w(px(0.)).truncate())
                        .child(spacer())
                        .when(matches!(state.state, State::Recording { .. }), |r| {
                            r.child(
                                muted("Changing it clears the replay.")
                                    .flex_shrink_0()
                                    .text_size(px(12.))
                                    .text_color(rgb(ALERT)),
                            )
                        }),
                ),
            )
            .when_some(state.warning.as_ref(), |c, message| {
                c.child(
                    muted(message.clone())
                        .text_color(rgb(ALERT))
                        .text_size(px(12.))
                        .flex_shrink_0()
                        .truncate()
                        .id("audio-warning")
                        .tooltip(hint(message.clone())),
                )
            })
            .child(devices)
            .child(
                help(measuring)
                    .flex_shrink_0()
                    .id("input-status")
                    .when(unavailable || state.inputs.test_error.is_some(), |s| {
                        s.text_color(rgb(ALERT))
                    })
                    .when_some(state.inputs.test_error.clone(), |s, e| s.tooltip(hint(e))),
            )
            .child(rule())
            .child(self.sound_rows(cx))
            .child(rule())
            .child(option().child(suppression).child(help(
                "Reduce steady background sounds such as fans and air conditioning.",
            )))
            .child(
                option()
                    .child(gate_toggle)
                    .when(gate, |c| {
                        c.child(self.audio_slider(Knob::Gate, "Threshold", cx))
                    })
                    .child(help(gate_help)),
            )
            .child(rule())
            .child(option().child(tracks).child(help(track_help)))
    }

    pub(super) fn feedback_controls(&self, cx: &mut Context<Self>) -> Div {
        let feedback = self.snapshot.settings.save_feedback;
        let choices = [
            (SaveFeedback::Notification, "Overlay"),
            (SaveFeedback::Sound, "Sound"),
            (SaveFeedback::Both, "Both"),
            (SaveFeedback::Off, "Off"),
        ];
        let buttons = row()
            .flex_1()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(6.))
            .bg(rgb(WELL))
            .children(choices.map(|(choice, name)| {
                segment(("feedback", choice as usize), name, choice == feedback)
                    .h(px(28.))
                    .child(name)
                    .tooltip(hint(match choice {
                        SaveFeedback::Notification => "Show a Clip saved overlay over the game",
                        SaveFeedback::Sound => "Play a short sound after saving",
                        SaveFeedback::Both => "Show the overlay and play a sound",
                        SaveFeedback::Off => "Only report errors",
                    }))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.send(Command::SetSaveFeedback(choice), cx)
                    }))
            }));
        column()
            .flex_shrink_0()
            .gap(px(8.))
            .child(title("On save"))
            .child(buttons)
    }

    pub(super) fn mix_bar(&self, balance: TrackMix, cx: &mut Context<Self>) -> Div {
        let label = if self.export_options.remove_audio {
            "Exports are silent".to_owned()
        } else if balance.silent() {
            "All tracks muted".into()
        } else if balance.unity() && balance.apps.is_some() {
            "Game, microphone and apps · Export shares one mix".into()
        } else if balance.unity() {
            "Game and microphone · Export shares one mix".into()
        } else {
            let apps = balance.apps.map(|level| format!("Apps {level}%  ·  "));
            format!(
                "Game {}%  ·  Mic {}%  ·  {}Export shares one mix",
                balance.game,
                balance.mic,
                apps.unwrap_or_default()
            )
        };
        row()
            .h(px(36.))
            .gap(px(10.))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(icon(Icon::Volume, 15.).text_color(rgb(MUTED)))
            .child(muted(label).text_size(px(12.)).flex_1().truncate())
            .child(
                action("mix", "Adjust game and microphone audio", false)
                    .h(px(26.))
                    .text_size(px(12.))
                    .child("Adjust audio")
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.audio.balance = balance;
                        app.change_panel(Some(Panel::Balance), window, cx);
                    })),
            )
    }

    /// Why a clip with one audio track has no Adjust audio button.
    pub(super) fn one_track_note(&self, cx: &mut Context<Self>) -> Option<Div> {
        let settings = &self.snapshot.settings;
        if !settings.audio_tip {
            return None;
        }
        let (note, fix) = one_track_text(settings);
        Some(
            row()
                .h(px(36.))
                .gap(px(10.))
                .border_b_1()
                .border_color(rgb(BORDER))
                .child(icon(Icon::Info, 15.).text_color(rgb(MUTED)))
                .child(
                    muted(note)
                        .text_size(px(12.))
                        .flex_1()
                        .min_w(px(0.))
                        .truncate(),
                )
                .when(fix, |r| {
                    r.child(
                        action("one-track", "Open audio settings", false)
                            .h(px(26.))
                            .text_size(px(12.))
                            .child("Audio settings")
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.change_panel(Some(Panel::Audio), window, cx)
                            })),
                    )
                })
                .child(
                    small("hide-one-track", "Don’t show this again", Icon::Close)
                        .size(px(26.))
                        .on_click(cx.listener(|app, _, _, cx| app.send(Command::HideAudioTip, cx))),
                ),
        )
    }

    pub(super) fn balance_dialog(&self, cx: &mut Context<Self>) -> Div {
        let balance = self.audio.balance;
        let apps = balance.apps.is_some();
        let only = |game, mic, level| TrackMix {
            game,
            mic,
            apps: apps.then_some(level),
        };
        let mut presets = vec![
            (only(100, 100, 100), "Recorded mix"),
            (only(100, 0, 0), "Game only"),
            (only(0, 100, 0), "Mic only"),
        ];
        if apps {
            presets.push((only(0, 0, 100), "Apps only"));
        }
        let silent = self.export_options.remove_audio;
        let choices = row()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(6.))
            .bg(rgb(WELL))
            .children(presets.into_iter().map(|(value, label)| {
                segment(label, label, balance == value)
                    .child(label)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.audio.balance = value;
                        cx.notify();
                    }))
            }));
        let hint = if silent {
            "Remove audio from exports is on. You can hear this mix here, but exports will stay silent."
        } else {
            "Exports use this mix. Copying the original file shares every track."
        };
        let cancel = action("cancel-mix", "Cancel", false)
            .child("Cancel")
            .on_click(cx.listener(|app, _, w, cx| app.change_panel(None, w, cx)));
        let apply = action("apply-mix", "Apply and play", true)
            .child("Apply and play")
            .on_click(cx.listener(|app, _, w, cx| {
                let mix = app.audio.balance;
                app.change_panel(None, w, cx);
                if let Some(editor) = app.editor.as_mut() {
                    app.export_options.mix = Some(mix);
                    editor.apply_mix(mix, app.volume, app.muted, cx);
                    cx.notify();
                }
            }));
        let dialog = column()
            .id("mix-dialog")
            .track_focus(&self.panel_focus)
            .tab_group()
            .role(Role::Dialog)
            .aria_label("Adjust clip audio")
            .occlude()
            .w(px(490.))
            .rounded(px(10.))
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .shadow_lg()
            .p(px(22.))
            .gap(px(16.))
            .child(title("Clip audio").text_size(px(18.)))
            .child(choices)
            .child(self.audio_slider(Knob::ClipGame, "Game", cx))
            .child(self.audio_slider(Knob::ClipMic, "Microphone", cx))
            .when(apps, |c| {
                c.child(self.audio_slider(Knob::ClipApps, "Other apps", cx))
            })
            .child(
                muted(hint)
                    .line_height(px(18.))
                    .text_size(px(13.))
                    .when(silent, |s| s.text_color(rgb(ALERT))),
            )
            .child(row().gap(px(9.)).justify_end().child(cancel).child(apply));
        row()
            .absolute()
            .inset_0()
            .justify_center()
            .child(
                div()
                    .id("backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(SCRIM))
                    .on_click(cx.listener(|app, _, window, cx| app.change_panel(None, window, cx))),
            )
            .child(dialog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_one_track_note_says_what_to_change() {
        let mut settings = Settings::default();
        let (note, fix) = one_track_text(&settings);
        assert!(fix && note.contains("turn on Keep separate audio tracks"));
        settings.mix.separate_tracks = true;
        let (note, fix) = one_track_text(&settings);
        assert!(!fix && note.contains("New clips"));
        settings.microphone = false;
        let (note, fix) = one_track_text(&settings);
        assert!(fix && note.contains("two sounds"));
    }

    #[test]
    fn audio_knobs_reach_every_value_and_clamp_mouse_positions() {
        for knob in [
            Knob::Game,
            Knob::Mic,
            Knob::Gate,
            Knob::App(5),
            Knob::ClipGame,
            Knob::ClipMic,
            Knob::ClipApps,
        ] {
            let (min, max) = knob.bounds();
            assert_eq!(knob.value_at(-1.), min as i32);
            assert_eq!(knob.value_at(2.), max as i32);
            for i in (min as i32)..=(max as i32) {
                assert_eq!(knob.value_at(knob.fraction(i)), i);
            }
        }
    }

    #[test]
    fn programs_have_readable_names() {
        for (exe, name) in [
            ("Discord.exe", "Discord"),
            ("chrome.EXE", "Chrome"),
            ("steamwebhelper.exe", "Steam chat"),
            ("é.exe", "é"),
            ("odd", "odd"),
        ] {
            assert_eq!(app_name(exe), name);
        }
    }

    #[test]
    fn a_volume_is_held_until_the_recorder_has_it() {
        let app = |level| AppSound {
            level,
            ..AppSound::new("Discord.exe")
        };
        let mut panel = AudioPanel {
            app_pending: Some((0, 80)),
            ..Default::default()
        };
        panel.confirm_app(&[app(100)]);
        assert!(panel.app_pending.is_some());
        panel.sent_app(&[app(100)], "Discord.exe", 100);
        assert_eq!(panel.app_pending, Some((0, 100)));
        panel.sent_app(&[app(100)], "Discord.exe", 80);
        panel.confirm_app(&[app(80)]);
        assert!(panel.app_pending.is_none());
        panel.app_pending = Some((1, 80));
        panel.confirm_app(&[app(100)]);
        assert!(panel.app_pending.is_none());
    }
}
