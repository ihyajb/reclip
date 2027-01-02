use std::path::Path;

use gpui::{
    Context, Div, ElementId, Entity, FontWeight, PathPromptOptions, Role, ScrollStrategy,
    SharedString, Toggled, Window, div, prelude::*, px, relative, rgb, uniform_list,
};
use reclip_core::{
    Audio, Command, CustomQuality, GameWindow, MAX_SECONDS, MIN_SECONDS, MicStatus, Quality, State,
    can_name, clean_name, window_entry,
};

use crate::{
    Gallery, Panel,
    search_box::matching,
    sliders::{Scrollbar, Track},
    text_input::{InputEvent, TextInput},
    theme::*,
};

impl Gallery {
    pub fn quick_recorder(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        let settings = &self.snapshot.settings;
        let (height, fps, _) = settings.video();
        let source = match (settings.audio, settings.recorded_apps().count()) {
            (Audio::Game, 0) if settings.game_sound => "Game".to_owned(),
            (Audio::Game, 0) => "No game sound".into(),
            (Audio::Game, apps) => {
                let game = if settings.game_sound { "Game + " } else { "" };
                format!("{game}{apps} app{}", if apps == 1 { "" } else { "s" })
            }
            (Audio::System, _) => "All apps".into(),
            (Audio::Off, _) => "Off".into(),
        };
        let audio = match &self.snapshot.microphone {
            _ if !settings.mic_enabled() => source,
            MicStatus::Unavailable(_) => format!("{source} · mic unavailable"),
            _ => format!("{source} + mic"),
        };
        column()
            .id("quick")
            .w(px(if compact { 302. } else { 336. }))
            .h_full()
            .flex_shrink_0()
            .border_l_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .overflow_y_scroll()
            .p(px(if compact { 16. } else { 22. }))
            .gap(px(if compact { 12. } else { 19. }))
            .child(
                row()
                    .flex_shrink_0()
                    .child(title("Recorder").text_size(px(16.)))
                    .child(spacer())
                    .child(self.pause_button(cx)),
            )
            .child(rule())
            .child(self.length_control(cx))
            .child(rule())
            .child(summary("Video", format!("Up to {height}p · {fps} fps")))
            .child(summary("Audio", audio))
            .child(summary(
                "Game detection",
                if settings.auto { "Automatic" } else { "Manual" },
            ))
            .child(rule())
            .child(self.storage(cx))
            .child(spacer())
            .when(!compact, |c| {
                c.child(
                    muted("Closing the gallery leaves the recorder in the system tray.")
                        .flex_shrink_0()
                        .line_height(px(18.))
                        .text_size(px(12.)),
                )
            })
            .child(
                action("quick-settings", "Recording settings", false)
                    .child("Recording settings")
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.change_panel(Some(Panel::Recorder), window, cx)
                    })),
            )
    }

    /// What a new user should know before the first clip: whether the mic is
    /// on, which key saves and how to try it. Gone once there is a clip.
    pub fn first_steps(&self, cx: &mut Context<Self>) -> Div {
        let settings = &self.snapshot.settings;
        let silent = settings.audio == Audio::Off;
        let mic = settings.mic_enabled();
        let input = match &settings.microphone_device {
            _ if silent => "Audio is off".to_owned(),
            Some(device) => device.name.clone(),
            None => "Windows default".into(),
        };
        let key = self.snapshot.visible_key();
        let key = key.map_or_else(|| "Choose a key".into(), |key| key.to_string());
        let link = |id: &'static str, tip: &'static str, text: String| {
            action(id, tip, false)
                .h(px(28.))
                .px(px(10.))
                .min_w(px(0.))
                .flex_shrink(1.)
                .text_size(px(12.))
                .tooltip(hint(tip))
                .child(div().min_w(px(0.)).truncate().child(text))
        };
        let line = || row().h(px(44.)).px(px(14.)).gap(px(12.)).flex_shrink_0();
        let card = column()
            .w_full()
            .max_w(px(400.))
            .rounded(px(7.))
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(
                line()
                    .child(checkbox("first-mic", "Record my microphone", mic).on_click(
                        cx.listener(move |app, _, w, cx| {
                            if silent {
                                app.change_panel(Some(Panel::Audio), w, cx);
                            } else {
                                app.send(Command::SetMicrophone(!mic), cx);
                            }
                        }),
                    ))
                    .child(spacer())
                    .child(
                        link("first-input", "Choose the sound to record", input).on_click(
                            cx.listener(|app, _, w, cx| {
                                app.change_panel(Some(Panel::Audio), w, cx)
                            }),
                        ),
                    ),
            )
            .child(rule())
            .child(line().child("Save key").child(spacer()).child(
                link("first-key", "Change the keybinds", key).on_click(
                    cx.listener(|app, _, w, cx| app.change_panel(Some(Panel::Keybinds), w, cx)),
                ),
            ));
        #[cfg(windows)]
        let card = {
            let startup = self.snapshot.start_on_login;
            let ready = matches!(self.snapshot.state, State::Idle | State::Paused);
            let idle = ready && !self.checking;
            let label = if self.checking {
                "Testing…"
            } else {
                "Test recording"
            };
            let startup = checkbox("first-startup", "Start with Windows", startup).on_click(
                cx.listener(move |app, _, _, cx| app.send(Command::SetStartOnLogin(!startup), cx)),
            );
            card.child(rule())
                .child(line().child(startup))
                .child(rule())
                .child(
                    line().child("Check that it works").child(spacer()).child(
                        link(
                            "first-test",
                            "Save a five-second clip of a test window",
                            label.into(),
                        )
                        .when(!idle, |b| {
                            b.opacity(0.5)
                                .tab_stop(false)
                                .cursor(gpui::CursorStyle::Arrow)
                        })
                        .when(idle, |b| {
                            b.on_click(cx.listener(|app, _, _, cx| app.recording_check(cx)))
                        }),
                    ),
                )
        };
        card
    }

    fn pause_button(&self, cx: &mut Context<Self>) -> Button {
        let paused = matches!(self.snapshot.state, State::Paused);
        let label = if paused { "Resume" } else { "Pause" };
        action("pause-recorder", label, false)
            .h(px(30.))
            .px(px(11.))
            .text_size(px(12.))
            .child(icon(if paused { Icon::Play } else { Icon::Pause }, 13.))
            .child(label)
            .tooltip(hint(if paused {
                "Resume recording"
            } else if self.snapshot.recording.is_some() {
                "Save the full recording and pause"
            } else {
                "Pause recording and clear the replay buffer"
            }))
            .on_click(cx.listener(move |app, _, _, cx| {
                app.send(
                    if paused {
                        Command::Resume
                    } else {
                        Command::Pause
                    },
                    cx,
                )
            }))
    }

    fn length_control(&self, cx: &mut Context<Self>) -> Div {
        let seconds = self
            .buffer_preview
            .unwrap_or(self.snapshot.settings.buffer_seconds);
        let mb = self.snapshot.settings.replay_bytes(seconds) as f64 / 1e6;
        let fraction = |s: u32| {
            (s.clamp(MIN_SECONDS, MAX_SECONDS) - MIN_SECONDS) as f32
                / (MAX_SECONDS - MIN_SECONDS) as f32
        };
        column()
            .flex_shrink_0()
            .child(
                row()
                    .mb(px(5.))
                    .child(title("Replay length"))
                    .child(
                        muted(format!("~{mb:.0} MB RAM"))
                            .id("buffer-ram")
                            .ml(px(12.))
                            .text_size(px(12.))
                            .whitespace_nowrap()
                            .tooltip(hint(
                                "Estimated replay data. The encoder and app use additional memory.",
                            )),
                    )
                    .child(spacer())
                    .child(figures(format!("{seconds} s")).text_size(px(14.))),
            )
            .child(self.slider(Track::Buffer, fraction(seconds), cx).w_full())
            .child(div().relative().h(px(23.)).mx(px(10.)).children(
                [20, 30, 60, 90, 120].into_iter().map(|preset: u32| {
                    let label = format!("{preset}s");
                    control(("preset", preset), format!("Keep {preset} seconds"))
                        .absolute()
                        .left(relative(fraction(preset)))
                        .ml(px(if preset <= 30 { -12. } else { -17. }))
                        .w(px(if preset <= 30 { 24. } else { 34. }))
                        .h(px(23.))
                        .text_size(px(12.))
                        .text_color(rgb(if seconds == preset { TEXT } else { MUTED }))
                        .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
                        .child(label)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.send(Command::SetBuffer(preset), cx)
                        }))
                }),
            ))
    }

    /// A panel in front of the clips. Settings have their own page.
    pub fn dialog(&self, panel: Panel, height: f32, cx: &mut Context<Self>) -> Option<Div> {
        Some(match panel {
            Panel::Filters => self.filters_dialog(height, cx),
            Panel::Rename => self.rename_dialog(cx),
            Panel::Balance => self.balance_dialog(cx),
            Panel::Export => self.export_menu(cx),
            Panel::Delete => self.delete_dialog(cx),
            Panel::Update => self.update_dialog(cx),
            _ => return None,
        })
    }

    pub(super) fn audio_source(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        let settings = &self.snapshot.settings;
        let game = if settings.apps.iter().any(|app| app.enabled) {
            "Game + apps"
        } else {
            "Game"
        };
        row()
            .id("audio")
            .role(Role::RadioGroup)
            .aria_label("Audio source")
            .gap(px(if compact { 16. } else { 22. }))
            .children(
                [
                    (Audio::Game, game),
                    (Audio::System, "All apps"),
                    (Audio::Off, "Off"),
                ]
                .into_iter()
                .map(|(value, label)| {
                    let selected = settings.audio == value;
                    control(label, label)
                        .role(Role::RadioButton)
                        .aria_toggled(if selected {
                            Toggled::True
                        } else {
                            Toggled::False
                        })
                        .h(px(28.))
                        .gap(px(8.))
                        .text_color(rgb(if selected { TEXT } else { MUTED }))
                        .hover(|s| s.text_color(rgb(TEXT)))
                        .child(
                            row()
                                .size(px(14.))
                                .border_1()
                                .border_color(rgb(if selected { primary() } else { GUIDES }))
                                .rounded_full()
                                .justify_center()
                                .when(selected, |r| {
                                    r.child(div().size(px(8.)).rounded_full().bg(rgb(primary())))
                                }),
                        )
                        .child(label)
                        .on_click(
                            cx.listener(move |app, _, _, cx| {
                                app.send(Command::SetAudio(value), cx)
                            }),
                        )
                }),
            )
    }

    pub(super) fn recorder(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        let state = &self.snapshot;
        let settings = &state.settings;
        let (color, label) = self.status();
        let detail = match &state.state {
            State::Recording {
                width,
                height,
                fps,
                encoder,
                hardware,
                ..
            } => {
                let mode = if *hardware { "GPU" } else { "CPU" };
                format!("{width} × {height} · {fps} fps · {mode} · {encoder}")
            }
            State::Idle if self.detecting_games() => {
                "Capture starts when a known game opens.".into()
            }
            State::Idle => "Choose an open window to start buffering.".into(),
            State::Paused if state.manual => "Resume to record the selected window again.".into(),
            State::Paused if !self.detecting_games() => {
                "Resume and choose a window to record.".into()
            }
            State::Paused => "Resume to start buffering again.".into(),
            State::Suspended { game } if state.recording.is_some() => {
                format!("Restore {game} to continue the recording.")
            }
            State::Suspended { game } => format!("Restore {game} to resume buffering."),
            State::Starting { .. } => "Preparing the video encoder…".into(),
            State::Error { .. } => "Try another window or check your settings.".into(),
        };
        let quality = row()
            .p(px(3.))
            .gap(px(3.))
            .rounded(px(6.))
            .bg(rgb(WELL))
            .children(
                [
                    (Quality::Performance, "Performance"),
                    (Quality::Balanced, "Balanced"),
                    (Quality::High, "High"),
                    (Quality::Custom, "Custom"),
                ]
                .into_iter()
                .map(|(value, name)| {
                    let custom = settings.custom_quality;
                    let (height, fps, bps) = value.parameters().unwrap_or((
                        custom.height,
                        custom.fps,
                        custom.mbps * 1_000_000,
                    ));
                    segment(name, name, settings.quality == value)
                        .h(px(if compact { 42. } else { 49. }))
                        .flex_col()
                        .gap(px(1.))
                        .child(format!("{height}p  ·  {fps} fps"))
                        .child(muted(name).text_size(px(12.)))
                        .tooltip(hint(format!("Up to {height}p at {} Mbps", bps / 1_000_000)))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.send(Command::SetQuality(value), cx)
                        }))
                }),
            );
        let custom = settings.quality == Quality::Custom;
        let status = row().flex_shrink_0().gap(px(10.)).child(dot(color)).child(
            column()
                .gap(px(4.))
                .flex_1()
                .min_w(px(0.))
                .child(title(label).truncate())
                .child(
                    muted(detail.clone())
                        .truncate()
                        .id("encoder")
                        .tooltip(hint(detail)),
                ),
        );
        #[cfg(windows)]
        let status = status.when(matches!(state.state, State::Idle | State::Paused), |r| {
            let test = if settings.mic_enabled() { "Test with mic" } else { "Test recording" };
            r.child(
                action("check-recording", test, false)
                    .h(px(30.))
                    .px(px(11.))
                    .child(if self.checking {
                        "Testing…"
                    } else {
                        test
                    })
                    .tooltip(hint(if settings.audio == Audio::Off {
                        "Save a five-second clip of a test window without audio"
                    } else if settings.mic_enabled() {
                        "Save five seconds of your voice and a quiet tone. Close the test window to cancel."
                    } else {
                        "Save a five-second clip of a test window with a quiet tone"
                    }))
                    .when(self.checking, |b| {
                        b.opacity(0.6)
                            .tab_stop(false)
                            .cursor(gpui::CursorStyle::Arrow)
                            .aria_label("Recording check in progress")
                    })
                    .when(!self.checking, |b| {
                        b.on_click(cx.listener(|app, _, _, cx| app.recording_check(cx)))
                    }),
            )
        });
        let status = status
            .when(state.manual, |r| {
                r.child(
                    action("stop-manual", "Stop manual capture", false)
                        .h(px(30.))
                        .px(px(10.))
                        .child(icon(Icon::Stop, 13.))
                        .child("Stop")
                        .tooltip(hint(if settings.auto {
                            "End manual capture and return to game detection"
                        } else {
                            "End manual capture"
                        }))
                        .on_click(cx.listener(|app, _, _, cx| app.send(Command::Stop, cx))),
                )
            })
            .child(self.pause_button(cx));
        let quality_label = row().gap(px(12.)).child(title("Recording quality")).when(
            matches!(state.state, State::Recording { .. }),
            |r| {
                r.child(spacer()).child(
                    muted("Changing it clears the replay.")
                        .text_size(px(12.))
                        .text_color(rgb(ALERT)),
                )
            },
        );
        let warning = self.warning();
        let gap = if compact { 12. } else { 22. };
        column()
            .id("options")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .gap(px(gap))
            .px(px(24.))
            .py(px(gap))
            .child(status)
            .when_some(warning, |c, text| {
                c.child(
                    muted(text.to_owned())
                        .text_color(rgb(ALERT))
                        .flex_shrink_0()
                        .truncate()
                        .id("settings-warning")
                        .tooltip(hint(text.to_owned())),
                )
            })
            .child(rule())
            .child(self.length_control(cx))
            .child(
                column()
                    .gap(px(8.))
                    .flex_shrink_0()
                    .child(quality_label)
                    .child(quality)
                    .when(custom, |c| c.child(self.custom_quality(cx))),
            )
            .child(rule())
            .child(self.feedback_controls(cx))
            .when(cfg!(windows), |c| {
                c.child(self.startup_control(cx))
                    .child(self.border_control(cx))
            })
    }

    fn startup_control(&self, cx: &mut Context<Self>) -> Div {
        let startup = self.snapshot.start_on_login;
        row()
            .flex_shrink_0()
            .gap(px(12.))
            .child(
                checkbox("start-login", "Start with Windows", startup)
                    .h(px(28.))
                    .hover(|s| s.text_color(rgb(MUTED)))
                    .tooltip(hint("Disable before moving the program."))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.send(Command::SetStartOnLogin(!startup), cx)
                    })),
            )
            .child(
                muted("Opens quietly in the tray when you sign in.")
                    .text_size(px(12.))
                    .truncate()
                    .min_w(px(0.)),
            )
    }

    pub(super) fn mic_hint(&self) -> SharedString {
        let settings = &self.snapshot.settings;
        if let Some(key) = settings.push_to_talk()
            && matches!(
                self.snapshot.microphone,
                MicStatus::Starting | MicStatus::Live
            )
        {
            return format!(
                "Hold {key} to record your mic. Click to turn it off and clear its audio from the unsaved replay."
            )
            .into();
        }
        let text = match &self.snapshot.microphone {
            _ if settings.audio == Audio::Off => {
                "Audio is off. Choose Game or All apps in Settings to use your mic."
            }
            _ if !settings.microphone => "Record the selected microphone with game or app audio.",
            MicStatus::Inactive => {
                "The selected mic will turn on when recording starts. Click to turn it off."
            }
            MicStatus::Unavailable(_) => {
                "Check your Windows input and mic permissions. Reclip will retry automatically. Turning off the mic clears your voice from the unsaved replay."
            }
            MicStatus::Starting | MicStatus::Live => {
                "Turn off your mic and clear its audio from the unsaved replay. Video and game audio stay in the buffer."
            }
        };
        text.into()
    }

    /// A way to fix a blocked microphone, shown only when there is a problem.
    pub(super) fn mic_permissions(&self) -> Option<Button> {
        let blocked = cfg!(windows)
            && self.snapshot.settings.mic_enabled()
            && matches!(self.snapshot.microphone, MicStatus::Unavailable(_));
        blocked.then(|| {
            control("mic-settings", "Open Windows microphone permissions")
                .h(px(28.))
                .px(px(6.))
                .text_size(px(12.))
                .hover(|s| s.bg(rgb(HOVER)))
                .text_color(rgb(ALERT))
                .child("Mic unavailable")
                .tooltip(hint("Open Windows microphone permissions"))
                .child(icon(Icon::Reveal, 14.).text_color(rgb(MUTED)))
                .on_click(|_, _, cx| cx.open_url("ms-settings:privacy-microphone"))
        })
    }

    fn custom_quality(&self, cx: &mut Context<Self>) -> Div {
        let current = CustomQuality {
            mbps: self
                .bitrate_preview
                .unwrap_or(self.snapshot.settings.custom_quality.mbps),
            ..self.snapshot.settings.custom_quality
        };
        let limit = CustomQuality::max_fps(current.height);
        let choices = |name: &'static str| {
            row()
                .id(name)
                .flex_1()
                .role(Role::RadioGroup)
                .aria_label(name)
                .p(px(3.))
                .gap(px(2.))
                .rounded(px(6.))
                .bg(rgb(WELL))
        };
        let heights = choices("Resolution").children(CustomQuality::HEIGHTS.map(|height| {
            let label = if height == 2160 {
                "4K".to_owned()
            } else {
                format!("{height}p")
            };
            segment(("height", height), label.clone(), current.height == height)
                .h(px(25.))
                .child(label)
                .on_click(cx.listener(move |app, _, _, cx| {
                    let quality = CustomQuality {
                        height,
                        fps: current.fps.min(CustomQuality::max_fps(height)),
                        ..current
                    };
                    app.send(Command::SetCustomQuality(quality), cx)
                }))
        }));
        let rates = choices("Frame rate").children(
            CustomQuality::RATES
                .into_iter()
                .filter(|fps| *fps <= limit)
                .map(|fps| {
                    segment(("rate", fps), format!("{fps} fps"), current.fps == fps)
                        .h(px(25.))
                        .child(format!("{fps} fps"))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.send(
                                Command::SetCustomQuality(CustomQuality { fps, ..current }),
                                cx,
                            )
                        }))
                }),
        );
        let fraction = (current.mbps - CustomQuality::MIN_MBPS) as f32
            / (CustomQuality::MAX_MBPS - CustomQuality::MIN_MBPS) as f32;
        column()
            .gap(px(6.))
            .child(row().gap(px(10.)).child(heights).child(rates))
            .child(
                row()
                    .gap(px(6.))
                    .child(muted("Bitrate"))
                    .child(
                        self.slider(Track::Bitrate, fraction, cx)
                            .flex_1()
                            .min_w(px(0.)),
                    )
                    .child(
                        figures(format!("{} Mbps", current.mbps))
                            .w(px(60.))
                            .text_right(),
                    ),
            )
    }

    pub(super) fn recorded_sources(&self) -> String {
        let settings = &self.snapshot.settings;
        let mut names: Vec<_> = settings
            .game_sound
            .then(|| "the game".to_owned())
            .into_iter()
            .collect();
        names.extend(
            settings
                .recorded_apps()
                .map(|app| crate::audio::app_name(&app.exe)),
        );
        match names.as_slice() {
            [] => "No game or app sound. Tick some below.".into(),
            [one] if settings.game_sound => format!("Includes {one} and apps it launches."),
            [one] => format!("Includes {one}."),
            [first @ .., last] => format!("Includes {} and {last}.", first.join(", ")),
        }
    }

    fn border_control(&self, cx: &mut Context<Self>) -> Div {
        use reclip_core::BorderStatus::*;
        let hidden = self.snapshot.settings.hide_capture_border;
        let status = self.snapshot.border;
        let (message, color) = match status {
            Normal if hidden => ("Windows may still show the border.", MUTED),
            Normal => ("Requires permission from Windows.", MUTED),
            Requesting => ("Waiting for Windows…", MUTED),
            Denied => ("Permission denied in Windows.", ALERT),
            Restricted => ("Blocked by Windows or your organization.", ALERT),
            Unavailable => ("Windows couldn’t grant access.", ALERT),
            ChangeFailed => ("Change failed for this recording.", ALERT),
        };
        row()
            .flex_shrink_0()
            .gap(px(12.))
            .child(
                checkbox("hide-border", "Hide capture border", hidden)
                    .h(px(28.))
                    .hover(|s| s.text_color(rgb(MUTED)))
                    .tooltip(hint("Ask Windows to hide the yellow outline. Another recorder or a work policy may require it. Changing this keeps the replay buffer."))
                    .when(status == Requesting, |b| b.opacity(0.6).tab_stop(false))
                    .when(status != Requesting, |b| b.on_click(cx.listener(move |app, _, _, cx| {
                        app.send(Command::SetHideCaptureBorder(!hidden), cx)
                    }))),
            )
            .child(muted(message).text_size(px(12.)).text_color(rgb(color)).truncate().min_w(px(0.)))
            .child(spacer())
            .child(
                control("border-settings", "Open Windows screenshot border settings")
                    .h(px(28.)).px(px(6.)).text_size(px(12.))
                    .hover(|s| s.bg(rgb(HOVER)))
                    .tooltip(hint("Privacy & security → Screenshot borders"))
                    .child("Windows settings")
                    .child(icon(Icon::Reveal, 14.).text_color(rgb(MUTED)))
                    .on_click(|_, _, cx| cx.open_url("ms-settings:privacy-graphicscapturewithoutborder")),
            )
    }

    pub(super) fn storage(&self, cx: &mut Context<Self>) -> Div {
        let folder = &self.snapshot.settings.folder;
        self.folder_row(
            "Clips folder",
            folder,
            small("browse-output", "Open clips folder", Icon::Folder)
                .on_click(cx.listener(|app, _, _, cx| app.open_folder(None, cx))),
            action("change-folder", "Change clips folder", false)
                .on_click(cx.listener(|app, _, _, cx| app.pick_path(Pick::Folder, cx))),
        )
    }

    pub(super) fn screenshot_storage(&self, cx: &mut Context<Self>) -> Div {
        let folder = &self.snapshot.settings.screenshot_folder;
        self.folder_row(
            "Screenshots folder",
            folder,
            small(
                "browse-screenshots",
                "Open screenshots folder",
                Icon::Folder,
            )
            .on_click(cx.listener(|app, _, _, cx| app.open_screenshots(cx))),
            action("change-screenshots", "Change screenshots folder", false)
                .on_click(cx.listener(|app, _, _, cx| app.pick_path(Pick::Screenshots, cx))),
        )
    }

    fn folder_row(&self, name: &'static str, folder: &Path, open: Button, change: Button) -> Div {
        let folder = folder.display().to_string();
        row()
            .flex_shrink_0()
            .gap(px(8.))
            .child(
                column()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(4.))
                    .child(title(name))
                    .child(
                        muted(folder.clone())
                            .truncate()
                            .text_ellipsis_middle()
                            .id(name)
                            .tooltip(hint(folder)),
                    ),
            )
            .child(open)
            .child(change.h(px(32.)).px(px(12.)).child("Change"))
    }

    pub(super) fn games(&self, cx: &mut Context<Self>) -> Div {
        let settings = &self.snapshot.settings;
        let auto = settings.auto;
        let query = self.list_filter.read(cx).text();
        let rows = matching(&settings.games, query, |entry| {
            format!("{} {entry}", self.listed_name(entry))
        });
        let mut count = settings.games.len().to_string();
        if rows.len() < settings.games.len() {
            count = format!("{} of {count}", rows.len());
        }
        column()
            .gap(px(16.))
            .flex_1()
            .min_h(px(0.))
            .px(px(24.))
            .pt(px(21.))
            .pb(px(10.))
            .child(
                row()
                    .gap(px(12.))
                    .flex_shrink_0()
                    .child(
                        column()
                            .flex_1()
                            .gap(px(3.))
                            .child(title("Automatic game detection"))
                            .child(muted(
                                "Start buffering when a listed game opens and stop when it closes.",
                            )),
                    )
                    .child(
                        control("auto", "Automatic game detection")
                            .role(Role::Switch)
                            .aria_toggled(if auto { Toggled::True } else { Toggled::False })
                            .bg(rgb(if auto { primary() } else { BORDER }))
                            .w(px(40.))
                            .h(px(22.))
                            .px(px(3.))
                            .rounded_full()
                            .when(auto, |s| s.justify_end())
                            .when(!auto, |s| s.justify_start())
                            .child(
                                div()
                                    .size(px(16.))
                                    .bg(rgb(if auto { on_primary() } else { TEXT }))
                                    .rounded_full(),
                            )
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.send(Command::SetAuto(!auto), cx)
                            })),
                    ),
            )
            .child(rule())
            .child(
                row()
                    .gap(px(9.))
                    .flex_shrink_0()
                    .child(title("Games"))
                    .child(muted(count))
                    .child(spacer())
                    .when(self.missing_games, |r| r.child(
                        action("add-defaults", "Add missing games", false)
                            .child("Add missing games")
                            .tooltip(hint("Add all built-in game names, including any you previously removed. Keep custom entries."))
                            .on_click(cx.listener(|app,_,_,cx|app.send(Command::AddMissingGames,cx))),
                    ))
                    .child(
                        action("browse-game", "Browse for a game executable", false)
                            .child("Browse")
                            .tooltip(hint("Choose the game’s .exe"))
                            .on_click(cx.listener(|app, _, _, cx| app.pick_path(Pick::Game, cx))),
                    ),
            )
            .child(
                row()
                    .gap(px(9.))
                    .flex_shrink_0()
                    .child(
                        row()
                            .id("game-name")
                            .flex_1()
                            .min_w(px(0.))
                            .h(px(34.))
                            .px(px(10.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(rgb(WELL))
                            .child(self.game_input.clone()),
                    )
                    .child(
                        action("add-game-name", "Add this game", true)
                            .child(icon(Icon::Add, 15.).text_color(rgb(on_primary())))
                            .child("Add")
                            .on_click(cx.listener(|app, _, _, cx| app.add_typed_game(cx))),
                    ),
            )
            .child(
                muted("Matches the filename in any folder. Use * for a part that changes, such as Game_*.exe.")
                    .flex_shrink_0(),
            )
            .child(self.list_filter_box(cx).flex_shrink_0())
            .when(rows.is_empty(), |c| {
                let empty = if settings.games.is_empty() {
                    "No games added yet."
                } else {
                    "No games match."
                };
                c.child(muted(empty).py(px(22.)).text_center())
            })
            .child(
                uniform_list(
                    "known-games",
                    rows.len(),
                    cx.processor(move |app, range: std::ops::Range<usize>, _, cx| {
                        let games = &app.snapshot.settings.games;
                        rows[range]
                            .iter()
                            .filter_map(|&row| Some(app.game_row(games.get(row)?, cx)))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.games_scroll)
                .with_decoration(Scrollbar::new(&self.games_scroll, cx))
                .flex_1()
                .w_full(),
            )
    }

    fn listed_name<'a>(&'a self, entry: &'a str) -> &'a str {
        let given = self.snapshot.settings.game_names.get(entry);
        given.map_or_else(|| reclip_core::game_label(entry), String::as_str)
    }

    fn game_row(&self, exe: &str, cx: &mut Context<Self>) -> Div {
        let naming = Named::Entry(exe.to_owned());
        if self.naming.as_ref().is_some_and(|n| n.row == naming) {
            return self.name_editor(42., cx).border_b_1();
        }
        let game = exe.to_owned();
        let shown = game.replace('|', "  ·  ");
        let (name, entry) = (self.listed_name(exe).to_owned(), game.clone());
        row()
            .w_full()
            .h(px(42.))
            .pr(px(10.))
            .border_b_1()
            .border_color(rgb(BORDER))
            .gap(px(11.))
            .child(div().flex_1().min_w(px(0.)).truncate().child(name.clone()))
            .child(
                figures(shown.clone())
                    .text_color(rgb(MUTED))
                    .max_w(px(276.))
                    .truncate()
                    .id((ElementId::from("exe-name"), game.clone()))
                    .tooltip(hint(shown)),
            )
            .when(can_name(exe), |r| {
                r.child(
                    small(
                        (ElementId::from("name"), game.clone()),
                        "Change the name for new clips",
                        Icon::Pencil,
                    )
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.ask_name(naming.clone(), &entry, &name, window, cx)
                    })),
                )
            })
            .child(
                small(
                    (ElementId::from("remove"), game.clone()),
                    format!("Remove {game}"),
                    Icon::Close,
                )
                .on_click(
                    cx.listener(move |app, _, _, cx| {
                        app.send(Command::RemoveGame(game.clone()), cx)
                    }),
                ),
            )
    }

    pub(super) fn windows(&self, cx: &mut Context<Self>) -> Div {
        let windows = &self.snapshot.windows;
        let query = self.list_filter.read(cx).text();
        let rows = matching(windows, query, |w| format!("{} {}", w.title, w.exe));
        column()
            .gap(px(13.))
            .flex_1()
            .min_h(px(0.))
            .px(px(24.))
            .pt(px(21.))
            .pb(px(10.))
            .child(
                row()
                    .flex_shrink_0()
                    .gap(px(12.))
                    .child(
                        column()
                            .flex_1()
                            .gap(px(3.))
                            .child(title("Record a window"))
                            .child(muted(
                                "Recording starts a new buffer. Use + to remember a game and name its clips.",
                            )),
                    )
                    .child(
                        action("reload-windows", "Refresh windows", false)
                            .child(icon(Icon::Refresh, 15.))
                            .child("Refresh")
                            .on_click(cx.listener(|app, _, _, cx| app.send(Command::Refresh, cx))),
                    ),
            )
            .child(self.list_filter_box(cx).flex_shrink_0())
            .when(rows.is_empty(), |c| {
                let empty = if windows.is_empty() {
                    "Open a game and refresh to see its window."
                } else {
                    "No windows match."
                };
                c.child(muted(empty).py(px(32.)).text_center())
            })
            .child(
                uniform_list(
                    "windows-list",
                    rows.len(),
                    cx.processor(move |app, range: std::ops::Range<usize>, _, cx| {
                        let windows = &app.snapshot.windows;
                        rows[range]
                            .iter()
                            .filter_map(|&row| Some(app.window_row(windows.get(row)?, cx)))
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.windows_scroll)
                .with_decoration(Scrollbar::new(&self.windows_scroll, cx))
                .flex_1()
                .w_full(),
            )
    }

    fn window_row(&self, target: &GameWindow, cx: &mut Context<Self>) -> Div {
        let known =
            reclip_core::window_lookup(&self.snapshot.settings.games)(&target.exe, &target.title);
        let naming = Named::Window(target.hwnd, target.pid);
        if self.naming.as_ref().is_some_and(|n| n.row == naming) {
            return self.name_editor(64., cx).border_t_1();
        }
        let entry = window_entry(&target.exe, &target.title);
        let suggestion = target.title.clone();
        let selected = target.clone();
        row()
            .gap(px(10.))
            .h(px(64.))
            .w_full()
            .pr(px(10.))
            .flex_shrink_0()
            .border_t_1()
            .border_color(rgb(BORDER))
            .child(
                column()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(3.))
                    .child(title(target.title.clone()).text_size(px(14.)).truncate())
                    .child(muted(format!("{}   ·   PID {}", target.exe, target.pid)).truncate()),
            )
            .when(known, |r| {
                r.child(icon(Icon::Check, 18.).mx(px(8.)).text_color(rgb(primary())))
            })
            .when(!known, |r| {
                r.child(
                    small(
                        window_id("add-game", target),
                        "Add to known games",
                        Icon::Add,
                    )
                    .on_click(cx.listener(move |app, _, window, cx| {
                        if can_name(&entry) {
                            app.ask_name(naming.clone(), &entry, &suggestion, window, cx);
                        } else {
                            app.send(Command::AddGame(entry.clone()), cx);
                        }
                    })),
                )
            })
            .child(
                action(
                    window_id("record", target),
                    format!("Record {}", selected.title),
                    false,
                )
                .h(px(32.))
                .child("Record")
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.send(Command::Record(selected.clone()), cx);
                    app.change_panel(None, window, cx);
                })),
            )
    }

    pub(super) fn name_field(window: &mut Window, cx: &mut Context<Self>) -> Entity<TextInput> {
        let input = cx.new(|cx| TextInput::new("Name for its clips", cx));
        cx.subscribe_in(&input, window, |app, _, event, w, cx| match event {
            InputEvent::Changed => cx.notify(),
            InputEvent::Cancel => app.finish_name(false, w, cx),
            InputEvent::Submit => app.finish_name(true, w, cx),
        })
        .detach();
        input
    }

    fn ask_name(
        &mut self,
        row: Named,
        entry: &str,
        suggestion: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.naming = Some(Naming {
            row,
            entry: entry.to_owned(),
        });
        self.name_input.update(cx, |input, cx| {
            input.set_text(clean_name(suggestion), cx);
            input.focus(true, window, cx);
        });
        cx.notify();
    }

    fn finish_name(&mut self, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Naming { entry, .. }) = self.naming.take() else {
            return;
        };
        if keep {
            let name = self.name_input.read(cx).text().to_owned();
            self.send(Command::NameGame { entry, name }, cx);
        }
        window.focus(&self.panel_focus, cx);
        cx.notify();
    }

    /// Takes the place of the row whose game gets a name.
    fn name_editor(&self, height: f32, cx: &mut Context<Self>) -> Div {
        let Some(Naming { row: target, entry }) = &self.naming else {
            return div();
        };
        let label = match target {
            Named::Window(..) => "Add",
            Named::Entry(_) => "Save",
        };
        row()
            .gap(px(9.))
            .h(px(height))
            .w_full()
            .pr(px(10.))
            .flex_shrink_0()
            .border_color(rgb(BORDER))
            .child(
                row()
                    .id("name-game")
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(34.))
                    .px(px(10.))
                    .rounded(px(5.))
                    .border_1()
                    .border_color(rgb(GUIDES))
                    .bg(rgb(WELL))
                    .gap(px(11.))
                    .child(self.name_input.clone())
                    .child(
                        figures(entry.replace('|', "  ·  "))
                            .text_color(rgb(MUTED))
                            .max_w(px(276.))
                            .truncate(),
                    ),
            )
            .child(
                action("cancel-name", "Cancel", false)
                    .child("Cancel")
                    .on_click(cx.listener(|app, _, w, cx| app.finish_name(false, w, cx))),
            )
            .child(
                action("confirm-name", label, true)
                    .child(label)
                    .on_click(cx.listener(|app, _, w, cx| app.finish_name(true, w, cx))),
            )
    }

    pub(super) fn game_field(window: &mut Window, cx: &mut Context<Self>) -> Entity<TextInput> {
        let input = cx.new(|cx| TextInput::new("Game.exe", cx));
        cx.subscribe_in(&input, window, |app, _, event, w, cx| {
            if app.panel != Some(Panel::Games) {
                return;
            }
            match event {
                InputEvent::Changed => cx.notify(),
                InputEvent::Cancel => app.change_panel(None, w, cx),
                InputEvent::Submit => app.add_typed_game(cx),
            }
        })
        .detach();
        input
    }

    fn typed_game(&self, cx: &Context<Self>) -> Option<String> {
        with_extension(self.game_input.read(cx).text())
    }

    // The recorder checks the name. Keep the text until it is in the list so
    // a rejected one can be corrected.
    fn add_typed_game(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.typed_game(cx) else {
            return;
        };
        if self.listed(&name).is_some() {
            self.show(format!("{name} is already in the list."), None, false, cx);
            self.confirm_typed_game(cx);
        } else {
            self.send(Command::AddGame(name), cx);
        }
    }

    fn listed(&self, name: &str) -> Option<usize> {
        let mut games = self.snapshot.settings.games.iter();
        games.position(|game| game.eq_ignore_ascii_case(name))
    }

    pub(super) fn confirm_typed_game(&mut self, cx: &mut Context<Self>) {
        if self.panel == Some(Panel::Games)
            && let Some(at) = self.typed_game(cx).and_then(|name| self.listed(&name))
        {
            // The new game might not match the filter.
            self.clear_list_filter(cx);
            self.games_scroll.scroll_to_item(at, ScrollStrategy::Center);
            self.game_input
                .update(cx, |input, cx| input.set_text(String::new(), cx));
        }
    }

    pub(super) fn pick_path(&mut self, pick: Pick, cx: &mut Context<Self>) {
        let program = matches!(pick, Pick::Game | Pick::App);
        if pick == Pick::Folder && self.saving_library {
            self.show(
                "Saving your library. Try changing folders again in a moment.",
                None,
                false,
                cx,
            );
            return;
        }
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: program,
            directories: !program,
            multiple: false,
            prompt: Some(
                match pick {
                    Pick::Game => "Add game",
                    Pick::App => "Add app",
                    Pick::Folder | Pick::Screenshots => "Use folder",
                }
                .into(),
            ),
        });
        cx.spawn(async move |view, cx| {
            let selection = result.await;
            let _ = view.update(cx, |app, cx| match selection {
                Ok(Ok(Some(paths))) => {
                    let Some(path) = paths.into_iter().next() else {
                        return;
                    };
                    if pick == Pick::Screenshots {
                        app.send(Command::SetScreenshotFolder(path), cx);
                    } else if !program {
                        app.send(Command::SetFolder(path), cx);
                    } else if path
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                        && let Some(exe) = path.file_name().and_then(|name| name.to_str())
                    {
                        app.send(
                            if pick == Pick::App {
                                Command::AddApp(exe.into())
                            } else {
                                Command::AddGame(exe.into())
                            },
                            cx,
                        );
                    } else {
                        app.show("Choose a program ending in .exe.", None, true, cx);
                    }
                }
                Ok(Ok(None)) => {}
                _ => app.show("Couldn't open the system file picker.", None, true, cx),
            });
        })
        .detach();
    }
}

/// The row of a game that is getting a name.
#[derive(Clone, PartialEq, Eq)]
enum Named {
    Window(u64, u32),
    Entry(String),
}

pub(super) struct Naming {
    row: Named,
    entry: String,
}

/// What a file dialog is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Pick {
    Game,
    App,
    Folder,
    Screenshots,
}

fn with_extension(name: &str) -> Option<String> {
    let name = name.trim();
    if let Some((exe, title)) = name.split_once('|') {
        return Some(format!("{}|{}", with_extension(exe)?, title.trim()));
    }
    if name.is_empty() {
        None
    } else if name.to_ascii_lowercase().ends_with(".exe") {
        Some(name.into())
    } else {
        Some(format!("{name}.exe"))
    }
}

// Windows can reorder while the user holds the mouse button. GPUI must
// associate the press with the original process and window, never a row index.
fn window_id(action: &'static str, window: &GameWindow) -> ElementId {
    (
        ElementId::from((action, window.hwnd)),
        window.pid.to_string(),
    )
        .into()
}

fn summary(name: &'static str, value: impl Into<gpui::SharedString>) -> Div {
    row()
        .gap(px(7.))
        .flex_shrink_0()
        .child(muted(name))
        .child(spacer())
        .child(div().font_weight(FontWeight::SEMIBOLD).child(value.into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_games_can_leave_out_the_extension() {
        assert_eq!(with_extension("  "), None);
        assert_eq!(with_extension(" Game_* ").unwrap(), "Game_*.exe");
        assert_eq!(with_extension("cs2.EXE").unwrap(), "cs2.EXE");
        assert_eq!(with_extension("javaw | Pack*").unwrap(), "javaw.exe|Pack*");
        assert_eq!(with_extension(" |Pack*"), None);
    }

    #[test]
    fn control_identity_survives_title_changes_but_rejects_reused_handles() {
        let mut window = GameWindow {
            hwnd: 23,
            pid: 51,
            exe: "Game.exe".into(),
            title: "Lobby".into(),
        };
        let original = window_id("record", &window);
        window.title = "Playing".into();
        assert_eq!(original, window_id("record", &window));
        assert_ne!(original, window_id("add-game", &window));
        window.pid += 1;
        assert_ne!(original, window_id("record", &window));
        window.pid -= 1;
        window.hwnd += 1;
        assert_ne!(original, window_id("record", &window));
    }
}
