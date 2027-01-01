use gpui::{
    Context, Div, KeyDownEvent, MouseButton, MouseMoveEvent, MouseUpEvent, ObjectFit, Role, Window,
    div, img, prelude::*, px, rgb,
};
use reclip_core::{Command, State};

use crate::{
    Gallery, Panel, Toast,
    audio::Picker,
    editor::{Edit, Editor},
    theme::*,
    timeline::Marker,
    titlebar,
};

impl Gallery {
    pub fn detecting_games(&self) -> bool {
        self.snapshot.settings.auto && !self.snapshot.settings.games.is_empty()
    }

    pub fn status(&self) -> (u32, String) {
        let snapshot = &self.snapshot;
        let seconds = snapshot.settings.buffer_seconds;
        if !self.connected {
            return (MUTED, "Connecting…".into());
        }
        if let Some(recording) = &snapshot.recording {
            // The timer is on the stop button.
            return match &snapshot.state {
                State::Recording { game, .. } if !recording.waiting => {
                    (RECORDING, format!("Recording  ·  {game}"))
                }
                State::Suspended { game } => (ALERT, format!("Game minimized · {game}")),
                _ => (ALERT, "Recording on hold".into()),
            };
        }
        match &snapshot.state {
            State::Paused if snapshot.manual => (ALERT, "Window paused".into()),
            State::Paused => (ALERT, "Paused".into()),
            State::Suspended { game } => (ALERT, format!("Game minimized · {game}")),
            State::Idle if self.detecting_games() => (MUTED, "Waiting for a game".into()),
            State::Idle => (MUTED, "Choose a window".into()),
            State::Error { .. } => (ALERT, "Recorder error".into()),
            State::Starting { game } => (ACCENT, format!("Starting {game}")),
            State::Recording { game, .. } if snapshot.buffered_ms == 0 || snapshot.held => {
                (ALERT, format!("Waiting for frames · {game}"))
            }
            State::Recording { game, .. } => {
                let buffered = (snapshot.buffered_ms / 1000).min(u64::from(seconds));
                let time = if buffered < u64::from(seconds) {
                    format!("{buffered}/{seconds}s")
                } else {
                    format!("{seconds}s")
                };
                (RECORDING, format!("{time}  ·  {game}"))
            }
        }
    }

    pub fn warning(&self) -> Option<&str> {
        if let Some(message) = &self.library_error {
            return Some(message);
        }
        if let State::Error { message } = &self.snapshot.state {
            Some(message)
        } else {
            self.snapshot
                .warning
                .as_deref()
                .or(self.clips.warning.as_deref())
        }
    }

    pub(super) fn preview(&self, editor: &Editor, cx: &mut Context<Self>) -> Div {
        let mut screen = column()
            .relative()
            .flex_1()
            .min_h(px(0.))
            .min_w(px(0.))
            .items_center()
            .justify_center()
            .overflow_hidden()
            .bg(rgb(if self.fullscreen.is_some() {
                0
            } else {
                0x050505
            }));
        if let Some(info) = &editor.info {
            screen = screen.child(editor.measure_preview(info, self.fullscreen.is_some(), cx));
        }
        if let Some(reason) = &editor.error {
            screen = screen.child(
                column()
                    .items_center()
                    .gap(px(8.))
                    .px(px(22.))
                    .max_w(px(540.))
                    .child(icon(Icon::Alert, 22.).text_color(rgb(ALERT)))
                    .child(title("Can't preview this clip"))
                    .child(
                        muted("Check that the MP4 is complete and plays on this computer.")
                            .text_center()
                            .id("preview-error")
                            .tooltip(hint(reason.clone())),
                    ),
            );
        } else if let Some(image) = &editor.frame {
            screen = screen
                .child(
                    img(image.clone())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .child(
                    div()
                        .id("toggle-preview")
                        .absolute()
                        .inset_0()
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|app, event: &gpui::MouseDownEvent, _, cx| {
                                if event.click_count == 2
                                    && let Some(e) = &mut app.editor
                                {
                                    // Restore as soon as the second press is known,
                                    // even if the button stays down for a while.
                                    e.restore_video_click();
                                    cx.notify();
                                }
                            }),
                        )
                        .on_click(cx.listener(Self::video_click)),
                );
        } else {
            screen = screen.child(muted("Opening clip…"));
        }
        screen
    }

    fn clips_view(
        &self,
        editor: &Editor,
        sidebar: f32,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        row()
            .flex_1()
            .min_h(px(0.))
            .when(sidebar > 0., |r| r.child(self.sidebar(sidebar, cx)))
            .child(
                column()
                    .h_full()
                    .flex_1()
                    .min_w(px(0.))
                    .child(self.preview(editor, cx))
                    .child(self.trimmer(editor, compact, cx)),
            )
    }

    fn empty(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        let paused = matches!(self.snapshot.state, State::Paused);
        let unavailable = self.library_error.is_some();
        let busy = self.scanning || !self.connected || self.snapshot.saving;
        let trigger = self
            .snapshot
            .visible_key()
            .map_or_else(|| "choose Save replay".into(), |key| format!("press {key}"));
        let (heading, explanation, label) = if self.snapshot.save_queued {
            ("Saving two replays…", String::new(), "")
        } else if self.snapshot.saving {
            ("Saving replay…", String::new(), "")
        } else if busy {
            ("Opening clips…", String::new(), "")
        } else if unavailable {
            (
                "Clips folder unavailable",
                self.library_error.clone().unwrap_or_default(),
                "Change folder",
            )
        } else if self.snapshot.held && self.can_save() {
            (
                "Last replay ready",
                "Capture has stopped. You can still save the last footage until new footage replaces it."
                    .into(),
                "Save replay",
            )
        } else if let State::Error { .. } = &self.snapshot.state {
            (
                "Recording unavailable",
                "Choose a different window, or check the recorder settings.".into(),
                "Choose a window",
            )
        } else if paused {
            (
                "Recording paused",
                if self.snapshot.manual {
                    "Resume to record the selected window again."
                } else if self.detecting_games() {
                    "Resume recording to start buffering games again."
                } else {
                    "Resume and choose a window to record."
                }
                .into(),
                "Resume recording",
            )
        } else if let State::Suspended { game } = &self.snapshot.state
            && self.snapshot.recording.is_none()
        {
            (
                "Game minimized",
                format!("Restore {game} to resume buffering."),
                "Choose a window",
            )
        } else if self.snapshot.recording.is_some() {
            (
                "Recording",
                "The video appears here once you stop.".into(),
                "Stop recording",
            )
        } else if self.can_save() {
            (
                "Replay ready",
                format!(
                    "During a game, {trigger} to keep the last {} seconds.",
                    self.snapshot.settings.buffer_seconds
                ),
                "Save replay",
            )
        } else if let State::Starting { game } | State::Recording { game, .. } =
            &self.snapshot.state
        {
            (
                "Starting replay buffer",
                format!("Once {game} starts recording, {trigger} to save a clip."),
                "Choose a window",
            )
        } else if self.detecting_games() {
            (
                "No clips yet",
                format!(
                    "Open a known game, then {trigger} to save the last {} seconds.",
                    self.snapshot.settings.buffer_seconds
                ),
                "Choose a window",
            )
        } else {
            (
                "No clips yet",
                format!("Choose a window, then {trigger} to save."),
                "Choose a window",
            )
        };
        row()
            .flex_1()
            .min_h(px(0.))
            .child(
                column()
                    .flex_1()
                    .h_full()
                    .min_w(px(0.))
                    .px(px(22.))
                    .items_center()
                    .justify_center()
                    .child(
                        title(heading)
                            .text_size(px(22.))
                            .line_height(px(29.))
                            .text_center(),
                    )
                    .when(!busy, |c| {
                        c.child(
                            muted(explanation)
                                .mt(px(9.))
                                .text_size(px(14.))
                                .line_height(px(21.))
                                .max_w(px(320.))
                                .text_center(),
                        )
                        .child(
                            row()
                                .mt(px(22.))
                                .gap(px(9.))
                                .child(action("first-clip", label, true).child(label).on_click(
                                    cx.listener(|app, event: &gpui::ClickEvent, w, cx| {
                                        if event.click_count() != 1 {
                                            return;
                                        }
                                        if app.library_error.is_some() {
                                            app.pick_path(crate::panels::Pick::Folder, cx);
                                        } else if app.snapshot.recording.is_some()
                                            && !matches!(app.snapshot.state, State::Error { .. })
                                        {
                                            app.send(Command::ToggleRecording, cx);
                                        } else if app.can_save() {
                                            app.send(Command::Save(None), cx);
                                        } else if matches!(app.snapshot.state, State::Paused) {
                                            app.send(Command::Resume, cx);
                                        } else {
                                            app.change_panel(Some(Panel::Windows), w, cx);
                                        }
                                    }),
                                ))
                                .child(
                                    action(
                                        "manage",
                                        if unavailable { "Retry" } else { "Known games" },
                                        false,
                                    )
                                    .child(if unavailable { "Retry" } else { "Known games" })
                                    .on_click(cx.listener(
                                        |app, _, w, cx| {
                                            if app.library_error.is_some() {
                                                app.refresh_clips(cx);
                                            } else {
                                                app.change_panel(Some(Panel::Games), w, cx);
                                            }
                                        },
                                    )),
                                ),
                        )
                    })
                    .when(!busy && !unavailable, |c| {
                        c.child(self.first_steps(cx).mt(px(if compact { 24. } else { 34. })))
                    }),
            )
            .child(self.quick_recorder(compact, cx))
    }

    fn banner(&self, message: &str, cx: &mut Context<Self>) -> Button {
        control("warning", message.to_owned())
            .h(px(36.))
            .gap(px(10.))
            .px(px(16.))
            .justify_start()
            .rounded(px(0.))
            .bg(rgb(HOVER))
            .text_color(rgb(ALERT))
            .tooltip(hint(message.to_owned()))
            .child(icon(Icon::Alert, 16.).text_color(rgb(ALERT)))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .child(message.to_owned()),
            )
            .child("Settings")
            .on_click(cx.listener(|app, _, w, cx| {
                let panel = if app.library_error.is_some() {
                    Panel::Storage
                } else if app.snapshot.shortcut_conflict() {
                    Panel::Keybinds
                } else {
                    Panel::Recorder
                };
                app.change_panel(Some(panel), w, cx)
            }))
    }

    fn notice(&self, toast: &Toast, sidebar: f32, cx: &mut Context<Self>) -> Div {
        let (glyph, color) = if toast.error {
            (Icon::Alert, ALERT)
        } else if toast.file.is_some() {
            (Icon::Check, GOOD)
        } else {
            (Icon::Info, ACCENT)
        };
        row()
            .absolute()
            .top(px(if self.panel.is_some() {
                titlebar::HEIGHT + 6.
            } else if self.warning().is_some() {
                102.
            } else {
                66.
            }))
            .left(px(if self.panel.is_some() && !self.in_settings() {
                0.
            } else {
                sidebar
            }))
            .right_0()
            .justify_center()
            .child(
                row()
                    .id("toast")
                    .occlude()
                    .bg(rgb(WELL))
                    .rounded(px(7.))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .shadow_lg()
                    .gap(px(12.))
                    .pl(px(16.))
                    .pr(px(6.))
                    .py(px(6.))
                    .child(icon(glyph, 18.).text_color(rgb(color)))
                    .child(
                        div()
                            .max_w(px(if toast.file.is_some() { 338. } else { 430. }))
                            .line_clamp(3)
                            .child(toast.message.clone()),
                    )
                    .when_some(toast.file.clone(), |r, path| {
                        #[cfg(windows)]
                        let r = {
                            let file = path.clone();
                            r.child(
                                action(clip_id("copy-output", &path), "Copy file", false)
                                    .h(px(30.))
                                    .child("Copy file")
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.copy_files(vec![file.clone()], cx)
                                    })),
                            )
                        };
                        r.child(
                            action(clip_id("show-output", &path), "Show in folder", false)
                                .h(px(30.))
                                .child("Show in folder")
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.open_folder(Some(path.clone()), cx)
                                })),
                        )
                    })
                    .child(
                        small("dismiss", "Dismiss", Icon::Close).on_click(cx.listener(
                            |app, _, _, cx| {
                                app.toast = None;
                                cx.notify();
                            },
                        )),
                    ),
            )
    }

    // Register release on the permanent root. A fast click can finish before
    // GPUI has painted the drag overlay, particularly on a busy GPU.
    fn finish_drag(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.button == MouseButton::Left && self.drag.is_some() {
            let resume = matches!(
                self.drag,
                Some(crate::sliders::Drag::Slider { resume: true, .. })
            );
            self.drag_to(event.position, cx);
            self.release(cx);
            if resume
                && window.is_visible()
                && self
                    .editor
                    .as_ref()
                    .is_some_and(|e| !e.playing && !e.trim.restart_on_play())
            {
                self.edit(Edit::Play, cx);
            }
            cx.stop_propagation();
        }
    }

    // Let focused volume and replay sliders consume cursor keys first.
    // Other shortcuts run in capture so Space still controls playback.
    fn frame_keys(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if self.panel.is_none()
            && !mods.alt
            && !mods.platform
            && !mods.control
            && matches!(key, "left" | "right")
            && self.editor.is_some()
        {
            self.edit(
                Edit::Step {
                    forward: key == "right",
                    coarse: mods.shift,
                },
                cx,
            );
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    fn keyboard(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.hear_key(event, cx) {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if mods.alt || mods.platform {
            return;
        }
        if mods.control
            && key == "f"
            && self.panel.is_none()
            && self.editor.is_none()
            && !self.clips.files.is_empty()
        {
            // The search field gives up its place while clips are picked.
            self.picks.clear();
            self.search
                .update(cx, |input, cx| input.focus(true, window, cx));
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        if mods.control && key == "f" && self.panel.is_some_and(Panel::has_filter) {
            self.list_filter
                .update(cx, |input, cx| input.focus(true, window, cx));
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        // Printable keys, caret movement, text deletion and the field's
        // Enter / Escape actions must reach its input handler first.
        if key != "tab"
            && [
                &self.search,
                &self.rename_input,
                &self.storage.input,
                &self.game_input,
                &self.name_input,
                &self.list_filter,
            ]
            .iter()
            .any(|field| field.read(cx).focused(window))
        {
            return;
        }
        if self.fullscreen_key(event, window, cx) || (event.is_held && key == "escape") {
            window.prevent_default();
            cx.stop_propagation();
            return;
        }
        let arrows = self.panel == Some(Panel::Export) && matches!(key, "up" | "down");
        if key == "tab" || arrows {
            self.browse.cursor = None;
            if (key == "tab" && mods.shift) || key == "up" {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            // Keep focus inside a dialog. The title bar works beside settings.
            if self.panel.is_some()
                && !self.in_settings()
                && !self.panel_focus.contains_focused(window, cx)
            {
                window.focus(&self.panel_focus, cx);
                window.focus_next(cx);
            }
        } else if key == "escape" {
            if self.panel == Some(Panel::Audio) && self.audio.choosing.take().is_some() {
                window.focus(&self.panel_focus, cx);
                cx.notify();
            } else if self.panel.is_some() {
                self.change_panel(None, window, cx);
            } else {
                self.toast = None;
                if self.editor.is_some() {
                    self.show_library(cx);
                } else if !self.picks.is_empty() {
                    self.picks.clear();
                } else {
                    self.browse.cursor = None;
                }
                window.focus(&self.focus, cx);
                cx.notify();
            }
        } else if let Some(panel) = self.panel {
            match (key, panel) {
                ("," | "l", _) if mods.control && panel.is_settings() && !event.is_held => {
                    self.change_panel(None, window, cx);
                    if key == "l" {
                        self.show_library(cx);
                    }
                }
                ("f5", Panel::Windows) => self.send(Command::Refresh, cx),
                ("f5", Panel::Audio) if self.audio.choosing == Some(Picker::App) => {
                    self.send(Command::ListApps, cx)
                }
                ("f5", Panel::Audio) => self.send(Command::RefreshInputs, cx),
                _ => return,
            }
        } else if mods.control {
            if event.is_held {
                return;
            }
            match key {
                "," => self.change_panel(Some(Panel::Recorder), window, cx),
                "l" => self.show_library(cx),
                "a" if self.editor.is_none() && !self.clips.is_empty() => self.pick_all(window, cx),
                #[cfg(windows)]
                "c" if self.editor.is_none() => {
                    let mut files = self.picked();
                    if files.is_empty() {
                        files.extend(self.selected_clip());
                    }
                    if files.is_empty() {
                        return;
                    }
                    self.copy_files(files.into_iter().map(|clip| clip.path).collect(), cx)
                }
                "d" if self.editor.is_none() && !self.picks.is_empty() => self.star_picks(cx),
                "d" => {
                    if let Some(clip) = self.selected_clip() {
                        self.toggle_favorite(clip, cx)
                    }
                }
                "o" => self.open_folder(None, cx),
                "e" => self.export(mods.shift, cx),
                "z" if mods.shift => self.edit(Edit::Redo, cx),
                "z" => self.edit(Edit::Undo, cx),
                "y" => self.edit(Edit::Redo, cx),
                _ => return,
            }
        } else if self.editor.is_none()
            && !self.clips.is_empty()
            && self.browse_key(key, event.is_held, mods.shift, window, cx)
        {
            // The library consumed the key.
        } else {
            if event.is_held {
                if key == "space" {
                    window.prevent_default();
                    cx.stop_propagation();
                }
                return;
            }
            match key {
                "delete" if !mods.shift => {
                    if let Some(editor) = &self.editor {
                        self.ask_delete(vec![editor.clip.clone()], window, cx);
                    }
                }
                "f2" => {
                    if let Some(clip) = self.selected_clip() {
                        self.ask_rename(clip, window, cx)
                    }
                }
                "f1" => self.change_panel(Some(Panel::Keybinds), window, cx),
                "f5" => self.refresh_clips(cx),
                "space" if self.editor.is_some() => self.edit(Edit::Play, cx),
                "b" if self.editor.is_some() => self.edit(
                    Edit::Bookmark {
                        forward: !mods.shift,
                    },
                    cx,
                ),
                "=" | "+" => self.zoom_timeline(1.6, None, cx),
                "-" => self.zoom_timeline(1. / 1.6, None, cx),
                "0" => self.whole_timeline(cx),
                "i" => self.edit(Edit::Mark(Marker::In), cx),
                "o" => self.edit(Edit::Mark(Marker::Out), cx),
                "home" => self.edit(Edit::Start, cx),
                "end" => self.edit(Edit::End, cx),
                "l" => self.edit(Edit::Loop, cx),
                "r" => self.edit(Edit::Reset, cx),
                "m" => self.edit(Edit::Mute, cx),
                _ => return,
            }
        }
        window.prevent_default();
        cx.stop_propagation();
    }
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.clear_outside_hover(window, cx);
        self.sync_fullscreen(window, cx);
        self.sync_preview_visibility(window.is_visible(), cx);
        let watching = self.fullscreen.is_some();
        let viewport = window.viewport_size();
        let width = f32::from(viewport.width);
        let settings = self.panel.filter(|panel| !watching && panel.is_settings());
        let menu = if settings.is_some() {
            Self::settings_menu_width(width)
        } else {
            0.
        };
        let sidebar = if !watching && settings.is_none() && self.editor.is_some() && width >= 948. {
            (width * 0.235).clamp(265., 318.)
        } else {
            0.
        };
        let compact = width - sidebar < 766. || viewport.height < px(640.);
        if self.sidebar_visible != (sidebar > 0.) {
            self.sidebar_visible = sidebar > 0.;
            self.request_previews(cx);
        }
        let mut content = column().relative().flex_1().min_h(px(0.));
        if let Some(panel) = settings {
            let height = f32::from(viewport.height) - titlebar::HEIGHT;
            content = content.child(self.settings_page(panel, menu, height, cx));
        } else if watching && let Some(editor) = &self.editor {
            content = content.child(self.fullscreen_view(editor, cx));
        } else {
            if let Some(message) = self.warning()
                && (self.library_error.is_none() || !self.clips.files.is_empty())
            {
                content = content.child(self.banner(message, cx));
            } else {
                content = content.children(self.update_banner(cx));
            }
            content = match &self.editor {
                Some(editor) => content.child(self.clips_view(editor, sidebar, compact, cx)),
                None if self.clips.files.is_empty() => content.child(self.empty(compact, cx)),
                None => content.child(self.collection(width, f32::from(viewport.height), cx)),
            };
        }
        // Keep the active job reachable even if a rescan, a folder change
        // or a preview error removes the timeline.
        if let Some(task) = &self.exporting
            && (settings.is_some()
                || self
                    .editor
                    .as_ref()
                    .is_none_or(|e| e.info.is_none() || e.error.is_some()))
        {
            content = content.child(self.export_progress(task, compact, cx).px(px(16.)));
        }
        column()
            .id("reclip")
            .role(Role::Application)
            .aria_label("Reclip")
            .relative()
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .font_family(FONT)
            .text_size(px(13.))
            .line_height(px(19.))
            .text_color(rgb(TEXT))
            .bg(rgb(CANVAS))
            .capture_key_down(cx.listener(Self::keyboard))
            .on_key_down(cx.listener(Self::frame_keys))
            .capture_any_mouse_up(cx.listener(Self::finish_drag))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_drag))
            .when(!watching, |root| {
                root.child(self.header(sidebar.max(menu), width, window, cx))
            })
            .child(content.children(self.panel.and_then(|panel| {
                self.dialog(panel, f32::from(viewport.height) - titlebar::HEIGHT, cx)
            })))
            .when_some(
                self.toast
                    .as_ref()
                    .filter(|_| self.deletion.is_none() && self.rename.is_none()),
                |r, toast| r.child(self.notice(toast, sidebar.max(menu), cx)),
            )
            .when_some(self.drag.as_ref(), |r, drag| {
                r.child(
                    div()
                        .id("drag")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .cursor(drag.cursor())
                        .on_mouse_move(cx.listener(|app, e: &MouseMoveEvent, _, cx| {
                            if e.dragging() {
                                app.drag_to(e.position, cx);
                            } else {
                                app.release(cx);
                            }
                        })),
                )
            })
    }
}
