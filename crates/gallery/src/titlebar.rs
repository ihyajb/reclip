//! A single caption and toolbar. GPUI maps separate Windows hit targets to
//! HTCAPTION, HTMINBUTTON, HTMAXBUTTON and HTCLOSE. Let Windows own pointer
//! gestures, Snap Layouts, system menus and the normal WM_CLOSE path.
use gpui::{
    AccessibleAction, Context, CursorStyle, Div, FontWeight, Role, Window, WindowControlArea, div,
    prelude::*, px, rgb, rgba,
};
use reclip_core::{Audio, Command, MicStatus, State};

use crate::{
    Gallery, Panel,
    collection::caption,
    theme::*,
    timeline::{clock, file_size},
};

pub const HEIGHT: f32 = 42.;
pub const CUSTOM: bool = cfg!(windows);

#[cfg(windows)]
fn native_handle(window: &Window) -> Option<std::num::NonZeroIsize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window).ok()?.as_raw() {
        return Some(handle.hwnd);
    }
    None
}

fn toggle_maximize(window: &Window) {
    #[cfg(windows)]
    if window.is_maximized()
        && let Some(handle) = native_handle(window)
    {
        use windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{SW_RESTORE, ShowWindowAsync},
        };
        // GPUI 0.3's zoom_window only maximizes on Windows. The accessible
        // Restore action must match clicking the native HTMAXBUTTON.
        unsafe {
            let _ = ShowWindowAsync(HWND(handle.get() as _), SW_RESTORE);
        }
        return;
    }
    window.zoom_window();
}

fn caption_button(
    area: WindowControlArea,
    label: &'static str,
    glyph: Icon,
    cx: &Context<Gallery>,
) -> Button {
    let view = cx.weak_entity();
    let close = area == WindowControlArea::Close;
    row()
        .id(label)
        .role(Role::Button)
        .aria_label(label)
        .window_control_area(area)
        .occlude()
        .justify_center()
        .flex_shrink_0()
        .w(px(38.))
        .h_full()
        .hover(move |s| s.bg(rgb(if close { 0xff6467 } else { 0x393939 })))
        .active(move |s| s.bg(rgb(if close { 0xd15557 } else { 0x3f3f3f })))
        .child(icon(glyph, 16.))
        .on_a11y_action(AccessibleAction::Click, move |_, window, cx| match area {
            WindowControlArea::Min => window.minimize_window(),
            WindowControlArea::Max => toggle_maximize(window),
            WindowControlArea::Close if view.update(cx, Gallery::may_close).unwrap_or(false) => {
                window.remove_window()
            }
            _ => {}
        })
}

impl Gallery {
    pub fn header(
        &self,
        sidebar: f32,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Button {
        let dimmed = self
            .panel
            .is_some_and(|p| !p.is_settings() && p != Panel::Export);
        let maximized = window.is_maximized();
        let (max_label, max_icon) = if maximized {
            ("Restore", Icon::Restore)
        } else {
            ("Maximize", Icon::Maximize)
        };
        row()
            .id("title-bar")
            .role(Role::TitleBar)
            .aria_label("Reclip")
            .relative()
            .h(px(HEIGHT))
            .flex_shrink_0()
            .bg(rgb(0x202020))
            .border_b_1()
            .border_color(rgb(if dimmed { WELL } else { BORDER }))
            .child(self.toolbar(sidebar, width, cx).relative().when(
                self.panel.is_some() && !self.in_settings(),
                |r| {
                    r.child(
                        div()
                            .absolute()
                            .inset_0()
                            .occlude()
                            .when(CUSTOM, |d| d.window_control_area(WindowControlArea::Drag)),
                    )
                },
            ))
            .when(CUSTOM, |r| {
                r.child(divider().mr(px(4.)))
                    .child(caption_button(
                        WindowControlArea::Min,
                        "Minimize",
                        Icon::Minimize,
                        cx,
                    ))
                    .child(caption_button(
                        WindowControlArea::Max,
                        max_label,
                        max_icon,
                        cx,
                    ))
                    .child(caption_button(
                        WindowControlArea::Close,
                        "Close",
                        Icon::Close,
                        cx,
                    ))
            })
            // Dim the whole bar behind a dialog. This takes no clicks, so the
            // window can still be moved, minimized or closed.
            .when(dimmed, |r| {
                r.child(div().absolute().inset_0().bg(rgba(SCRIM)))
            })
    }

    fn mic_button(&self, tight: bool, cx: &mut Context<Self>) -> Button {
        let settings = &self.snapshot.settings;
        let enabled = settings.mic_enabled();
        let (label, color) = match &self.snapshot.microphone {
            _ if !enabled => ("Mic off", MUTED),
            MicStatus::Inactive => ("Mic on", TEXT),
            MicStatus::Starting => ("Mic…", MUTED),
            MicStatus::Live if settings.talk_key.is_some() => {
                (if tight { "PTT" } else { "Push to talk" }, TEXT)
            }
            MicStatus::Live => ("Mic live", TEXT),
            MicStatus::Unavailable(_) => ("Mic error", ALERT),
        };
        let description = self.mic_hint();
        control("mic", label)
            .h(px(32.))
            .px(px(8.))
            .mr(px(6.))
            .gap(px(5.))
            .text_color(rgb(color))
            .hover(|s| s.bg(rgb(HOVER)))
            .child(icon(if enabled { Icon::Mic } else { Icon::MicOff }, 16.).text_color(rgb(color)))
            .child(label)
            .aria_description(description.clone())
            .tooltip(hint(description))
            .when(settings.audio == Audio::Off, |b| {
                b.on_click(cx.listener(|app, _, w, cx| app.change_panel(Some(Panel::Audio), w, cx)))
            })
            .when(settings.audio != Audio::Off, |b| {
                b.role(Role::CheckBox)
                    .aria_toggled(if enabled {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.send(Command::SetMicrophone(!enabled), cx)
                    }))
            })
    }

    /// Starts a full recording, or shows its length and stops it.
    fn record_button(&self, wide: bool, cx: &mut Context<Self>) -> Button {
        let snapshot = &self.snapshot;
        let recording = snapshot.recording.as_ref().filter(|_| self.connected);
        let ready = recording.is_some() || (self.connected && snapshot.can_record());
        let key = snapshot
            .record_key()
            .map(|key| format!(" ({key})"))
            .unwrap_or_default();
        let (label, tip) = match recording {
            Some(now) => (
                "Stop recording",
                format!(
                    "Stop and save the recording{key}. {} so far, {}.",
                    file_size(now.bytes),
                    match now.bookmarks {
                        0 => "no bookmarks".into(),
                        1 => "1 bookmark".into(),
                        n => format!("{n} bookmarks"),
                    }
                ),
            ),
            None if ready => (
                "Start recording",
                format!("Record everything until you stop{key}. The replay pauses meanwhile."),
            ),
            None => ("Start recording", "Open a game to record it.".into()),
        };
        let glyph = if recording.is_some() {
            Icon::Stop
        } else {
            Icon::Record
        };
        action("record", label, false)
            .gap(px(7.))
            .h(px(29.))
            .px(px(9.))
            .mr(px(7.))
            .child(icon(glyph, 14.).text_color(rgb(RECORDING)))
            .when_some(recording, |b, now| {
                b.child(figures(clock(u64::from(now.seconds) * 1000)))
            })
            .when(recording.is_none() && wide, |b| b.child("Record"))
            .tooltip(hint(tip))
            .when(!ready, |b| {
                b.opacity(0.54).tab_stop(false).cursor(CursorStyle::Arrow)
            })
            .when(ready, |b| {
                b.on_click(cx.listener(|app, event: &gpui::ClickEvent, _, cx| {
                    // A double click must not start and stop at once.
                    if event.click_count() == 1 {
                        app.send(Command::ToggleRecording, cx);
                    }
                }))
            })
    }

    fn toolbar(&self, sidebar: f32, width: f32, cx: &mut Context<Self>) -> Div {
        let (color, status) = self.status();
        let wide = width >= 948.;
        let settings = self.in_settings();
        // The settings page covers the open clip.
        let editor = self.editor.as_ref().filter(|_| !settings);
        let clip = editor.map(|e| &e.clip);
        let video = editor.and_then(|e| e.info.as_ref());
        let recording = self.connected && self.snapshot.recording.is_some();
        let ready = recording || self.can_save();
        let (save_label, save_hint) = if recording {
            (
                "Bookmark",
                "Mark this moment to find it later in the editor.".to_owned(),
            )
        } else if self.snapshot.save_queued {
            (
                "Saving 2…",
                "Both replays are saving. Wait for one to finish.".to_owned(),
            )
        } else if self.snapshot.saving && ready {
            (
                if wide { "Save again" } else { "Queue" },
                "Save the current replay while the previous one finishes writing.".to_owned(),
            )
        } else if self.snapshot.saving {
            ("Saving…", "Writing the previous replay to disk.".to_owned())
        } else if ready && self.snapshot.held {
            (
                if wide { "Save replay" } else { "Save" },
                "Save the last footage from before capture stopped.".to_owned(),
            )
        } else {
            (
                if wide { "Save replay" } else { "Save" },
                format!(
                    "Save the last {} seconds or what's available. The replay keeps rolling after a save.",
                    self.snapshot.settings.buffer_seconds
                ),
            )
        };
        row()
            .h_full()
            .flex_1()
            .min_w(px(0.))
            .pr(px(9.))
            .child(
                row()
                    .gap(px(9.))
                    .pl(px(12.))
                    .pr(px(12.))
                    .h_full()
                    .when(sidebar > 0., |b| {
                        b.w(px(sidebar))
                            .flex_shrink_0()
                            .border_r_1()
                            .border_color(rgb(BORDER))
                    })
                    .child(
                        row()
                            .h_full()
                            .gap(px(7.))
                            .whitespace_nowrap()
                            .when(sidebar > 0., |b| b.flex_1())
                            .when(CUSTOM, |b| b.window_control_area(WindowControlArea::Drag))
                            .child(icon(Icon::Logo, 22.))
                            .child(
                                title("Reclip")
                                    .text_size(px(16.))
                                    .font_weight(FontWeight::BOLD),
                            )
                            .child(
                                muted(concat!("v", env!("CARGO_PKG_VERSION")))
                                    .text_size(px(11.))
                                    .mt(px(2.)),
                            ),
                    )
                    .when(settings, |r| {
                        r.child(
                            control("leave-settings", "Close settings (Esc)")
                                .h(px(32.))
                                .px(px(8.))
                                .hover(|s| s.bg(rgb(HOVER)))
                                .child(icon(Icon::Back, 17.))
                                .when(sidebar >= 230., |b| b.child("Back"))
                                .tooltip(hint("Close settings (Esc)"))
                                .on_click(
                                    cx.listener(|app, _, w, cx| app.change_panel(None, w, cx)),
                                ),
                        )
                    })
                    .when(clip.is_some(), |r| {
                        r.child(
                            control("library", "Back to clips (Ctrl+L)")
                                .h(px(32.))
                                .px(px(8.))
                                .hover(|s| s.bg(rgb(HOVER)))
                                .child(icon(Icon::Back, 17.))
                                .when(width >= 810., |b| b.child("Clips"))
                                .tooltip(hint("Back to clips (Ctrl+L)"))
                                .on_click(cx.listener(|app, _, _, cx| app.show_library(cx))),
                        )
                    }),
            )
            .child(
                row()
                    .min_w(px(0.))
                    .h_full()
                    .when(CUSTOM, |b| b.window_control_area(WindowControlArea::Drag))
                    .flex_1()
                    .pl(px(if wide { 18. } else { 8. }))
                    .pr(px(10.))
                    .gap(px(12.))
                    .when_some(clip, |r, clip| {
                        r.child(
                            title(caption(&self.clips.catalog, clip).0.into_owned())
                                .min_w(px(0.))
                                .truncate()
                                .id("clip-name")
                                .tooltip(hint(clip.name.clone())),
                        )
                        // Buttons would otherwise drag the window.
                        .child(
                            row()
                                .occlude()
                                .flex_shrink_0()
                                .ml(px(-4.))
                                .child(self.favorite_button(clip, false, cx))
                                .child(self.rename_button(clip, false, cx)),
                        )
                    })
                    .when(
                        wide && width - sidebar >= if recording { 960. } else { 880. },
                        |r| {
                            r.when_some(video, |r, v| {
                                r.child(
                                    muted(format!(
                                        "{} × {}   ·   {:.0} fps{}",
                                        v.width,
                                        v.height,
                                        v.fps,
                                        if v.has_audio() { "" } else { "   ·   Silent" }
                                    ))
                                    .text_size(px(12.))
                                    .flex_shrink_0()
                                    .whitespace_nowrap(),
                                )
                            })
                        },
                    ),
            )
            // The stop button says enough beside a clip in a small window.
            .when(clip.is_none() || width >= 904. || !recording, |r| {
                r.child(
                    control("status", status.clone())
                        .h(px(32.))
                        .px(px(9.))
                        .mr(px(2.))
                        .max_w(px(if width - sidebar >= 920. { 200. } else { 154. }))
                        .text_color(rgb(MUTED))
                        .font_features(even_digits())
                        .hover(|s| s.bg(rgb(HOVER)))
                        .tooltip(hint(format!("{status} · Recording settings")))
                        .child(dot(color))
                        .when(clip.is_none() || width >= 904., |b| {
                            b.child(div().min_w(px(0.)).truncate().child(status))
                        })
                        .on_click(cx.listener(|app, _, w, cx| {
                            let panel = if matches!(app.snapshot.state, State::Idle)
                                && !app.detecting_games()
                            {
                                Panel::Windows
                            } else {
                                Panel::Recorder
                            };
                            app.change_panel(Some(panel), w, cx)
                        })),
                )
            })
            .child(self.mic_button(width - sidebar < 660., cx))
            .child(self.record_button(width - sidebar >= 920., cx))
            .child(
                action("save", save_label, ready && editor.is_none())
                    .gap(px(8.))
                    .h(px(29.))
                    .px(px(9.))
                    .when(!ready, |b| {
                        b.opacity(0.54).tab_stop(false).cursor(CursorStyle::Arrow)
                    })
                    .when(ready, |b| {
                        b.on_click(cx.listener(|app, event: &gpui::ClickEvent, _, cx| {
                            if event.click_count() != 1 {
                                return;
                            }
                            // The button says Bookmark only while recording.
                            if app.snapshot.recording.is_some() {
                                app.send(Command::Bookmark, cx);
                            } else if app.can_save() {
                                app.send(Command::Save(None), cx);
                            }
                        }))
                    })
                    .tooltip(hint(save_hint))
                    .child(save_label)
                    .when_some(self.snapshot.visible_key(), |b, key| {
                        b.child(
                            figures(key)
                                .text_size(px(11.))
                                .line_height(px(17.))
                                .px(px(4.))
                                .rounded(px(3.))
                                .border_1()
                                .border_color(rgb(0x666666)),
                        )
                    }),
            )
            .child(
                small("settings", "Settings (Ctrl+,)", Icon::Settings)
                    .ml(px(9.))
                    .when(settings, |b| b.bg(rgb(TINT)))
                    .on_click(cx.listener(|app, _, w, cx| app.toggle_settings(w, cx))),
            )
    }
}
