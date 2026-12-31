use std::time::Duration;

use gpui::{Context, Div, ObjectFit, Task, canvas, div, img, prelude::*, px, relative, rgb, rgba};
use reclip_core::library::Clip;
use reclip_media::{Info, Player};

use crate::{
    Gallery,
    presets::{size_hint, size_label},
    sliders::{RULER_HEIGHT, Track},
    theme::*,
    timeline::{History, Marker, Timeline, View, next_bookmark, precise, tick_label, tick_step},
    workers::{CELLS, Picture, picture},
};

const PREVIEW_MAX: u32 = 1280;

// Use device pixels so a HiDPI window keeps the same detail. Bound the width
// by the actual image area (excluding letterboxing), rounded up in 128px
// increments to avoid replacing textures for small layout changes.
fn preview_width(
    width: f32,
    height: f32,
    scale: f32,
    aspect: f32,
    fullscreen: bool,
) -> Option<u32> {
    let displayed = width.min(height * aspect) * scale;
    if displayed.is_finite() && displayed > 0. {
        Some(
            (displayed.ceil() as u32)
                .clamp(256, if fullscreen { 1920 } else { PREVIEW_MAX })
                .next_multiple_of(128),
        )
    } else {
        None
    }
}

/// Retain only the edits. Returning to the library releases the decoder,
/// file handles, preview frames and tasks associated with the player.
#[derive(Clone)]
pub(super) struct Draft {
    trim: Timeline,
    history: History,
    mix: reclip_media::TrackMix,
    looping: bool,
}

impl Draft {
    fn has_edits(&self) -> bool {
        self.looping
            || !self.mix.unity()
            || self.trim.start != 0
            || self.trim.end != self.trim.duration
            || !self.history.is_empty()
    }
}

// Only GPUI decides which clicks form a double-click. Remember the state
// before the first one so the player can respond immediately to either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BeforeVideoClick {
    Playing,
    Paused(u64),
}

pub struct Editor {
    pub clip: Clip,
    pub frame: Option<Picture>,
    pub info: Option<Info>,
    pub error: Option<String>,
    pub trim: Timeline,
    /// What the timeline shows, and the part its pictures were asked for.
    pub view: View,
    pub pictured: View,
    /// Marked during a full recording, in milliseconds and in order.
    pub bookmarks: Vec<u64>,
    pub history: History,
    pub playing: bool,
    pub mix: reclip_media::TrackMix,
    looping: bool,
    pending_draft: Option<Draft>,
    play_on_load: bool,
    pending_seek: Option<u64>,
    player: Player,
    preview_width: u32,
    pub(super) before_video_click: Option<BeforeVideoClick>,
    resize: Option<Task<()>>,
    settle: Option<Task<()>>,
    _watch: Task<()>,
    _bookmarks: Task<()>,
}

impl Editor {
    pub fn open(
        clip: Clip,
        volume: f32,
        muted: bool,
        draft: Option<Draft>,
        cx: &mut Context<Gallery>,
    ) -> Self {
        let mix = draft.as_ref().map(|d| d.mix).unwrap_or_default();
        let custom = (!mix.unity()).then_some(mix);
        let player = Player::open_with_mix(clip.path.clone(), PREVIEW_MAX, custom);
        player.set_volume(volume);
        player.set_muted(muted);
        let updates = player.notifications();
        let watch = cx.spawn(async move |view, cx| {
            while updates.recv().await.is_ok() {
                if view.update(cx, |app, cx| app.read_player(cx)).is_err() {
                    return;
                }
            }
            // Also surface an error if the backend couldn't start its worker.
            let _ = view.update(cx, |app, cx| app.read_player(cx));
        });
        let path = clip.path.clone();
        let marks = cx
            .background_executor()
            .spawn(async move { reclip_media::bookmarks(&path).unwrap_or_default() });
        let marks = cx.spawn(async move |view, cx| {
            let list = marks.await;
            if list.is_empty() {
                return;
            }
            // This task ends with its editor, so the list is for this clip.
            let _ = view.update(cx, |app, cx| {
                if let Some(editor) = &mut app.editor {
                    editor.bookmarks = list;
                    cx.notify();
                }
            });
        });
        Self {
            clip,
            frame: None,
            info: None,
            error: None,
            trim: Timeline::default(),
            view: View::default(),
            pictured: View::default(),
            bookmarks: vec![],
            history: History::default(),
            playing: false,
            mix,
            looping: false,
            pending_draft: draft,
            play_on_load: false,
            pending_seek: None,
            player,
            preview_width: PREVIEW_MAX,
            before_video_click: None,
            resize: None,
            settle: None,
            _watch: watch,
            _bookmarks: marks,
        }
    }

    fn snapshot(&self) -> Option<Draft> {
        // A user can return to the library before the probe finishes.
        if self.info.is_none() {
            return self.pending_draft.clone();
        }
        Some(Draft {
            trim: self.trim,
            history: self.history.clone(),
            mix: self.mix,
            looping: self.looping,
        })
    }

    pub(super) fn draft(&self) -> Option<Draft> {
        self.snapshot().filter(Draft::has_edits)
    }

    pub fn stop_preview(&mut self) -> async_channel::Receiver<()> {
        self.resize = None;
        self.player.stop()
    }

    // A failed deletion should not cost the user a careful trim or undo history.
    pub fn reopen(&mut self, volume: f32, muted: bool, cx: &mut Context<Gallery>) {
        let mut next = Self::open(self.clip.clone(), volume, muted, self.snapshot(), cx);
        next.frame = self.frame.take();
        next.view = self.view;
        next.pictured = self.pictured;
        next.bookmarks = std::mem::take(&mut self.bookmarks);
        *self = next;
    }

    pub(super) fn apply_mix(
        &mut self,
        mix: reclip_media::TrackMix,
        volume: f32,
        muted: bool,
        cx: &mut Context<Gallery>,
    ) {
        if self.mix != mix {
            self.mix = mix;
            self.reopen(volume, muted, cx);
            self.play_on_load = true;
        } else {
            self.set_playing(true);
        }
    }

    pub fn measure_preview(
        &self,
        info: &Info,
        fullscreen: bool,
        cx: &Context<Gallery>,
    ) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let aspect = info.width as f32 / info.height as f32;
        let previous = self.preview_width;
        canvas(
            move |bounds, window, cx| {
                let Some(width) = preview_width(
                    bounds.size.width.into(),
                    bounds.size.height.into(),
                    window.scale_factor(),
                    aspect,
                    fullscreen,
                ) else {
                    return;
                };
                if previous == width || !window.is_visible() {
                    return;
                }

                cx.defer(move |cx| {
                    let _ = view.update(cx, |gallery, cx| {
                        let Some(editor) = &mut gallery.editor else {
                            return;
                        };
                        if editor.preview_width == width {
                            return;
                        }
                        editor.preview_width = width;
                        // Replacing the task cancels the prior timer during a resize.
                        let quiet = cx.background_executor().timer(Duration::from_millis(180));
                        editor.resize = Some(cx.spawn(async move |view, cx| {
                            quiet.await;
                            let _ = view.update(cx, |app, _| {
                                if let Some(editor) = &app.editor
                                    && editor.preview_width == width
                                {
                                    editor.player.set_preview_width(width);
                                }
                            });
                        }));
                    });
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    // A deliberate click on a fresh clip should play it. Automatic rescans,
    // failed deletes and restored edits should never start sound.
    pub(super) fn play_on_open(&mut self) {
        self.play_on_load = self.info.is_none() && self.pending_draft.is_none();
    }

    fn set_playing(&mut self, playing: bool) {
        if playing {
            self.pending_seek = None;
            // Play after editing the end should preview the whole selection.
            if self.trim.restart_on_play() {
                self.trim.position = self.trim.start;
                self.player.seek(self.trim.start);
            }
        }
        self.playing = playing;
        self.player.set_playing(playing);
    }

    pub(super) fn restore_video_click(&mut self) {
        match self.before_video_click.take() {
            Some(BeforeVideoClick::Playing) => self.set_playing(true),
            Some(BeforeVideoClick::Paused(position)) => {
                // The first click could have advanced a few frames or
                // restarted a finished selection. Restore the exact still.
                self.set_playing(false);
                self.trim.position = position;
                self.seek();
            }
            None => {}
        }
    }

    fn sync_range(&self) {
        self.player
            .set_range(self.trim.start, self.trim.end, self.looping);
    }

    pub fn move_marker(&mut self, marker: Marker, ms: u64) {
        self.trim.apply(marker, ms);
        if marker != Marker::Head {
            self.sync_range();
        }
        self.seek();
    }

    /// A press this close to a bookmark means the bookmark.
    pub fn bookmark_near(&self, x: f32, width: f32) -> Option<u64> {
        let away = |ms: u64| (self.view.offset(ms) * width - x).abs();
        let near = self
            .bookmarks
            .iter()
            .copied()
            .filter(|&ms| ms <= self.trim.duration && self.view.contains(ms) && away(ms) <= 6.);
        near.min_by(|&a, &b| away(a).total_cmp(&away(b)))
    }

    fn zoomed(&self) -> bool {
        self.view.span() < self.trim.duration
    }

    fn seek(&mut self) {
        self.pending_seek = Some(self.trim.position);
        self.player.seek(self.trim.position);
    }
}

#[derive(Clone, Copy)]
pub enum Edit {
    Play,
    VideoClick,
    Step { forward: bool, coarse: bool },
    Mark(Marker),
    Start,
    End,
    Bookmark { forward: bool },
    Loop,
    Reset,
    Undo,
    Redo,
    Mute,
}

fn selection_length(trim: Timeline) -> Button {
    muted(trim.duration_label())
        .whitespace_nowrap()
        .text_size(px(12.))
        .id("duration")
        .tooltip(move |w, cx| {
            hint(format!(
                "{} ms selected. Drag either end to trim.",
                trim.length()
            ))(w, cx)
        })
}

impl Gallery {
    fn read_player(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        let update = editor.player.poll();
        let loaded = update.info.is_some() && editor.info.is_none();
        if let Some(info) = update.info
            && loaded
        {
            if let Some(draft) = editor.pending_draft.take()
                && draft.trim.duration == info.duration_ms
            {
                editor.trim = draft.trim;
                editor.history = draft.history;
                editor.looping = draft.looping;
                editor.sync_range();
                editor.seek();
            } else {
                editor.trim = Timeline::new(info.duration_ms, info.fps);
            }
            if editor.view.span() == 0 || editor.view.to > info.duration_ms {
                editor.view = View::whole(info.duration_ms);
                editor.pictured = editor.view;
            }
            if editor.mix.unity() {
                editor.mix = info.recorded_mix();
            }
            self.export_options.mix = info.split_audio.then_some(editor.mix);
            editor.info = Some(info);
        }
        editor.error = update.error;
        // Keep the requested position while stale frames arrive mid-scrub.
        if editor.pending_seek == Some(update.position_ms) || editor.error.is_some() {
            editor.pending_seek = None;
        }
        let scrubbing = matches!(
            &self.drag,
            Some(crate::sliders::Drag::Slider {
                track: Track::Trim | Track::Seek,
                ..
            })
        );
        // The decoder may send frame zero before applying a restored seek.
        // Keep intermediate frames visible only during an active scrub.
        if (editor.pending_seek.is_none() || scrubbing)
            && let Some(image) = update.frame.and_then(picture)
            && let Some(old) = editor.frame.replace(image)
        {
            cx.drop_image(old, None);
        }
        // A frame decoded before the last toggle must not reverse the next one.
        if !update.playback_pending && editor.pending_seek.is_none() && !scrubbing {
            editor.playing = update.playing;
            let before = editor.trim.position;
            editor.trim.position = update.position_ms.min(editor.trim.duration);
            // Follow the picture, unless the user is looking elsewhere.
            if editor.view.contains(before) && !editor.view.contains(editor.trim.position) {
                editor
                    .view
                    .reveal(editor.trim.position, editor.trim.duration);
                self.settle_timeline(cx);
            }
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        if loaded {
            if std::mem::take(&mut editor.play_on_load) && editor.error.is_none() {
                editor.set_playing(true);
            }
            self.request_previews(cx);
        }
        cx.notify();
    }

    pub fn pause_playback(&mut self) {
        if let Some(editor) = &mut self.editor {
            editor.before_video_click = None;
            editor.play_on_load = false;
            if editor.playing {
                editor.set_playing(false);
            }
        }
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0., 1.);
        self.muted = self.volume == 0.;
        if let Some(editor) = &self.editor {
            editor.player.set_volume(self.volume);
            editor.player.set_muted(self.muted);
        }
    }

    pub fn edit(&mut self, action: Edit, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        editor.before_video_click = None;
        if editor.info.is_none() || editor.error.is_some() || self.drag.is_some() {
            return;
        }
        let before = editor.trim.position;
        match action {
            Edit::Play | Edit::VideoClick => {
                if matches!(action, Edit::VideoClick) {
                    editor.before_video_click = Some(if editor.playing {
                        BeforeVideoClick::Playing
                    } else {
                        BeforeVideoClick::Paused(editor.trim.position)
                    });
                }
                editor.set_playing(!editor.playing);
            }
            Edit::Loop => {
                editor.looping = !editor.looping;
                editor.sync_range();
            }
            Edit::Mute => {
                if self.volume == 0. {
                    self.set_volume(1.);
                } else {
                    self.muted = !self.muted;
                    editor.player.set_muted(self.muted);
                }
            }
            Edit::Step { forward, coarse } => {
                editor.set_playing(false);
                editor.trim.step(forward, coarse);
                editor.seek();
            }
            Edit::Mark(marker) => {
                editor.set_playing(false);
                let before = editor.trim;
                editor.move_marker(marker, before.position);
                editor.history.record(before, editor.trim);
            }
            Edit::Start | Edit::End => {
                editor.set_playing(false);
                let ms = if matches!(action, Edit::Start) {
                    editor.trim.start
                } else {
                    editor.trim.end
                };
                editor.move_marker(Marker::Head, ms);
            }
            Edit::Bookmark { forward } => {
                let trim = editor.trim;
                let Some(ms) =
                    next_bookmark(&editor.bookmarks, trim.position, forward, editor.playing)
                else {
                    return;
                };
                let playing = editor.playing;
                editor.set_playing(false);
                editor.move_marker(Marker::Head, ms);
                // Playing from outside the selection would jump to its start.
                if playing && !editor.trim.restart_on_play() {
                    editor.player.set_playing(true);
                    editor.playing = true;
                }
            }
            Edit::Reset => {
                editor.set_playing(false);
                let before = editor.trim;
                editor.trim.reset();
                editor.history.record(before, editor.trim);
                editor.sync_range();
                editor.seek();
            }
            Edit::Undo | Edit::Redo => {
                let restored = if matches!(action, Edit::Undo) {
                    editor.history.undo(editor.trim)
                } else {
                    editor.history.redo(editor.trim)
                };
                let Some(trim) = restored else { return };
                editor.set_playing(false);
                editor.trim = trim;
                editor.sync_range();
                editor.seek();
            }
        }
        if let Some(editor) = &mut self.editor
            && editor.trim.position != before
        {
            editor
                .view
                .reveal(editor.trim.position, editor.trim.duration);
            self.settle_timeline(cx);
        }
        cx.notify();
    }

    /// Ask for pictures once the timeline stops moving.
    fn settle_timeline(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        if editor.view == editor.pictured {
            editor.settle = None;
            return;
        }
        let quiet = cx.background_executor().timer(Duration::from_millis(180));
        editor.settle = Some(cx.spawn(async move |view, cx| {
            quiet.await;
            let _ = view.update(cx, |app, cx| {
                if let Some(editor) = &mut app.editor {
                    editor.pictured = editor.view;
                    app.request_previews(cx);
                    cx.notify();
                }
            });
        }));
    }

    fn move_timeline(&mut self, change: impl FnOnce(&mut Editor), cx: &mut Context<Self>) {
        if let Some(editor) = &mut self.editor
            && editor.info.is_some()
            && self.drag.is_none()
        {
            change(editor);
            self.settle_timeline(cx);
            cx.notify();
        }
    }

    /// Zoom around a place on the timeline, or around the playhead.
    pub fn zoom_timeline(&mut self, factor: f64, at: Option<f32>, cx: &mut Context<Self>) {
        self.move_timeline(
            |editor| {
                let around = match at {
                    Some(fraction) => editor.view.time_at(fraction),
                    None if editor.view.contains(editor.trim.position) => editor.trim.position,
                    None => editor.view.time_at(0.5),
                };
                editor.view.zoom(factor, around, editor.trim.duration);
            },
            cx,
        );
    }

    pub fn pan_timeline(&mut self, part: f32, cx: &mut Context<Self>) {
        self.move_timeline(
            |editor| editor.view.pan(f64::from(part), editor.trim.duration),
            cx,
        );
    }

    pub fn whole_timeline(&mut self, cx: &mut Context<Self>) {
        self.move_timeline(|editor| editor.view = View::whole(editor.trim.duration), cx);
    }

    fn zoom_button(&self, editor: &Editor, cx: &mut Context<Self>) -> Button {
        let times = trim_ratio(editor.trim.duration, editor.view.span());
        control("whole-timeline", "Show the whole clip (0)")
            .h(px(26.))
            .px(px(6.))
            .gap(px(4.))
            .text_size(px(12.))
            .text_color(rgb(MUTED))
            .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
            .tooltip(hint(
                "Zoomed in. Click to show the whole clip (0). Shift+scroll moves sideways.",
            ))
            .child(icon(Icon::Search, 13.).text_color(rgb(MUTED)))
            .child(figures(times))
            .on_click(cx.listener(|app, _, _, cx| app.whole_timeline(cx)))
    }

    fn bookmark_button(&self, count: usize, cx: &mut Context<Self>) -> Button {
        control("next-bookmark", "Next bookmark (B)")
            .h(px(26.))
            .px(px(6.))
            .gap(px(4.))
            .text_size(px(12.))
            .text_color(rgb(MUTED))
            .hover(|s| s.bg(rgb(HOVER)).text_color(rgb(TEXT)))
            .tooltip(hint(
                "Next bookmark (B). Shift+B or Shift+click goes back to the previous one.",
            ))
            .child(icon(Icon::Bookmark, 13.).text_color(rgb(GOOD)))
            .child(figures(count.to_string()))
            .on_click(cx.listener(|app, event: &gpui::ClickEvent, _, cx| {
                let forward = !event.modifiers().shift;
                app.edit(Edit::Bookmark { forward }, cx)
            }))
    }

    pub(super) fn play_button(&self, playing: bool, cx: &mut Context<Self>) -> Button {
        control("play", if playing { "Pause" } else { "Play selection" })
            .size(px(34.))
            .hover(|s| s.bg(rgb(TINT)))
            .tooltip(hint("Play or pause (Space)"))
            .child(icon(if playing { Icon::Pause } else { Icon::Play }, 20.))
            .on_click(cx.listener(|app, _, _, cx| app.edit(Edit::Play, cx)))
    }

    pub(super) fn mute_button(&self, cx: &mut Context<Self>) -> Button {
        small(
            "mute",
            if self.muted {
                "Unmute preview (M). This only affects playback."
            } else {
                "Mute preview (M). To share without sound, select Remove audio in the export menu."
            },
            if self.muted { Icon::Mute } else { Icon::Volume },
        )
        .on_click(cx.listener(|app, _, _, cx| app.edit(Edit::Mute, cx)))
    }

    pub(super) fn loop_button(&self, editor: &Editor, cx: &mut Context<Self>) -> Button {
        small("loop", "Loop selection (L)", Icon::Loop)
            .when(editor.looping, |b| b.bg(rgb(TINT)))
            .on_click(cx.listener(|app, _, _, cx| app.edit(Edit::Loop, cx)))
    }

    pub fn trimmer(&self, editor: &Editor, compact: bool, cx: &mut Context<Self>) -> Div {
        let path = editor.clip.path.clone();
        let reveal = small("reveal", "Show clip in folder", Icon::Reveal)
            .on_click(cx.listener(move |app, _, _, cx| app.open_folder(Some(path.clone()), cx)));
        let delete = self.delete_button(&editor.clip, false, cx);
        if editor.error.is_some() {
            return row()
                .justify_center()
                .h(px(66.))
                .flex_shrink_0()
                .bg(rgb(PANEL))
                .gap(px(10.))
                .child(reveal)
                .child(delete)
                .when(!editor.mix.unity(), |row| {
                    row.child(
                        action("restore-recorded", "Use recorded mix", false)
                            .child("Use recorded mix")
                            .on_click(cx.listener(|app, _, _, cx| {
                                if let Some(editor) = app.editor.as_mut() {
                                    // The player can fail either side of its first
                                    // metadata event. Keep any pending trim intact.
                                    editor.mix = reclip_media::TrackMix::default();
                                    if let Some(draft) = &mut editor.pending_draft {
                                        draft.mix = editor.mix;
                                    }
                                    app.export_options.mix = Some(editor.mix);
                                    editor.reopen(app.volume, app.muted, cx);
                                    cx.notify();
                                }
                            })),
                    )
                })
                .child(
                    action("retry-preview", "Retry preview", false)
                        .child(icon(Icon::Refresh, 15.))
                        .child("Try again")
                        .on_click(cx.listener(|app, _, _, cx| app.refresh_clips(cx))),
                )
                .child(
                    action("choose-another", "Choose another clip", true)
                        .child("Choose another clip")
                        .on_click(cx.listener(|app, _, _, cx| app.show_library(cx))),
                );
        }
        let Some(info) = &editor.info else {
            return row()
                .justify_center()
                .h(px(66.))
                .flex_shrink_0()
                .bg(rgb(PANEL))
                .gap(px(8.))
                .child(muted("Reading video…"))
                .child(reveal)
                .child(delete);
        };
        let trim = editor.trim;
        let step = |forward: bool, cx: &mut Context<Self>| {
            let (id, label, glyph) = if forward {
                ("next", "Next frame (→)", Icon::Next)
            } else {
                ("previous", "Previous frame (←)", Icon::Previous)
            };
            small(id, label, glyph).on_click(cx.listener(move |app, _, _, cx| {
                app.edit(
                    Edit::Step {
                        forward,
                        coarse: false,
                    },
                    cx,
                )
            }))
        };
        let controls = row()
            .h(px(if compact { 42. } else { 50. }))
            .px(px(6.))
            .gap(px(8.))
            .child(
                row()
                    .flex_1()
                    .gap(px(8.))
                    .child(figures(precise(trim.position)).text_size(px(13.)))
                    .child(figures("/").text_color(rgb(GUIDES)))
                    .child(
                        figures(precise(trim.duration))
                            .text_color(rgb(MUTED))
                            .text_size(px(13.)),
                    )
                    .when(compact && !editor.zoomed(), |r| {
                        r.child(divider()).child(selection_length(trim))
                    })
                    .when(editor.zoomed(), |r| r.child(self.zoom_button(editor, cx)))
                    .when(!editor.bookmarks.is_empty(), |r| {
                        r.child(self.bookmark_button(editor.bookmarks.len(), cx))
                    }),
            )
            .child(step(false, cx))
            .child(self.play_button(editor.playing, cx))
            .child(step(true, cx))
            .child(
                row()
                    .flex_1()
                    .justify_end()
                    .gap(px(5.))
                    .when(info.has_audio(), |r| {
                        r.child(self.mute_button(cx)).child(
                            self.slider(
                                Track::Volume,
                                if self.muted { 0. } else { self.volume },
                                cx,
                            )
                            .w(px(if compact { 70. } else { 92. }))
                            .ml(px(-6.))
                            .mr(px(4.)),
                        )
                    })
                    .child(self.loop_button(editor, cx))
                    .child(divider().mx(px(3.)))
                    .child(reveal)
                    .child(delete)
                    .child(self.fullscreen_button(cx)),
            );
        column()
            .bg(rgb(PANEL))
            .border_t_1()
            .border_color(rgb(BORDER))
            .px(px(if compact { 12. } else { 16. }))
            .flex_shrink_0()
            .when(info.split_audio, |p| p.child(self.mix_bar(editor.mix, cx)))
            .when(info.audio_tracks == 1, |p| {
                p.children(self.one_track_note(cx))
            })
            .when(!info.split_audio && info.audio_tracks > 1, |panel| {
                let plan = self.export_options.estimate(info, trim.start, trim.end);
                panel.child(self.track_notice(info.audio_tracks, plan, cx))
            })
            .child(controls)
            .child(self.filmstrip(editor, compact, info.has_audio(), cx))
            .child(match &self.exporting {
                Some(task) => self.export_progress(task, compact, cx),
                None => self.trim_options(trim, compact, info, cx),
            })
    }

    fn trim_options(
        &self,
        trim: Timeline,
        compact: bool,
        info: &Info,
        cx: &mut Context<Self>,
    ) -> Div {
        let marker = |point: Marker, cx: &mut Context<Self>| {
            let (id, help, glyph, pos) = match point {
                Marker::In => ("In", "Set start at playhead (I)", Icon::InPoint, trim.start),
                _ => ("Out", "Set end at playhead (O)", Icon::OutPoint, trim.end),
            };
            control(id, help)
                .h(px(31.))
                .px(px(6.))
                .gap(px(5.))
                .tooltip(hint(help))
                .hover(|s| s.bg(rgb(HOVER)))
                .child(icon(glyph, 16.).text_color(rgb(MUTED)))
                .when(!compact, |b| b.child(muted(id).text_size(px(12.))))
                .child(figures(precise(pos)))
                .on_click(cx.listener(move |app, _, _, cx| app.edit(Edit::Mark(point), cx)))
        };
        let output = self.export_options.estimate(info, trim.start, trim.end);
        let ready = output.is_some();
        let export_text = if compact { "Export" } else { "Export MP4" };
        row()
            .h(px(if compact { 54. } else { 62. }))
            .gap(px(if compact { 3. } else { 7. }))
            .child(marker(Marker::In, cx))
            .child(marker(Marker::Out, cx))
            .child(
                small(
                    "reset",
                    "Restore full clip (R) • Undo trim (Ctrl+Z)",
                    Icon::Reset,
                )
                .on_click(cx.listener(|app, _, _, cx| app.edit(Edit::Reset, cx))),
            )
            .when(!compact, |r| {
                r.child(divider().mx(px(3.))).child(selection_length(trim))
            })
            .child(spacer())
            .child(
                column()
                    .id("export-estimate")
                    .min_w(px(if compact { 73. } else { 88. }))
                    .items_center()
                    .line_height(px(16.))
                    .whitespace_nowrap()
                    .when_some(output, |c, estimate| {
                        let reclip_media::Estimate {height, fps, ..} = estimate;
                        let source = info.clone();
                        let options = self.export_options;
                        c.tooltip(move |w, cx| hint(size_hint(options, &source, estimate))(w, cx))
                        .child(div().text_size(px(12.)).child(size_label(estimate)))
                        .child(muted(format!("{height}p · {fps:.0} fps")).text_size(px(11.)))
                    })
                    .when(output.is_none(), |c| {
                        c.text_size(px(12.))
                            .text_color(rgb(ALERT))
                            .child("Trim shorter")
                            .tooltip(hint("Shorten the selection or choose a larger file size."))
                    }),
            )
            .child(self.preset_button(compact, cx))
            .child(
                action("export", "Export MP4", true)
                    .h(px(34.))
                    .px(px(if compact { 10. } else { 14. }))
                    .child(icon(Icon::Download, 16.).text_color(rgb(on_primary())))
                    .child(export_text)
                    .tooltip(hint(if cfg!(windows) {
                        "Export selection (Ctrl+E). Shift+click or Ctrl+Shift+E also copies the finished file."
                    } else {
                        "Export the selection as a separate MP4 (Ctrl+E)"
                    }))
                    .when(!ready, |b| {
                        b.opacity(0.65)
                            .cursor(gpui::CursorStyle::Arrow)
                            .tab_stop(false)
                    })
                    .when(ready, |b| {
                        b.on_click(cx.listener(|app, event: &gpui::ClickEvent, _, cx| app.export(event.modifiers().shift, cx)))
                    }),
            )
    }

    fn filmstrip(
        &self,
        editor: &Editor,
        compact: bool,
        audio: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let (trim, view) = (editor.trim, editor.view);
        let start = view.fraction(trim.start);
        let end = view.fraction(trim.end);
        let head = view.fraction(trim.position);
        // The picture, sound and trim handles share one time axis.
        let (film, lane) = match (compact, audio) {
            (true, false) => (48., 0.),
            (false, false) => (64., 0.),
            (true, true) => (42., 20.),
            (false, true) => (56., 28.),
        };
        let height = film + lane;
        let images = self.previews.strip();
        // The pictures keep their own times. They stay in place while the
        // timeline is zoomed or moved, until new ones arrive.
        let pictured = self.previews.strip_view().unwrap_or(view);
        let layers = self
            .previews
            .previous_strip()
            .into_iter()
            .chain([(pictured, images)]);
        let strip = div()
            .relative()
            .w_full()
            .h(px(film))
            .rounded(px(3.))
            .overflow_hidden()
            .bg(rgb(HOVER))
            .children(layers.flat_map(|(pictured, images)| {
                let edge = move |i: u64| view.offset(pictured.from + pictured.span() * i / CELLS);
                (0..CELLS).filter_map(move |i| {
                    let (left, right) = (edge(i), edge(i + 1));
                    if right <= 0. || left >= 1. {
                        return None;
                    }
                    let image = images.get(i as usize)?.as_ref()?;
                    Some(
                        div()
                            .absolute()
                            .top_0()
                            .h_full()
                            .left(relative(left))
                            .w(relative(right - left))
                            .when(i + 1 != CELLS, |cell| cell.pr(px(1.)))
                            .child(div().size_full().bg(rgb(HOVER)).overflow_hidden().child(
                                img(image.clone()).size_full().object_fit(ObjectFit::Cover),
                            )),
                    )
                })
            }));
        let handle = |x| {
            row()
                .absolute()
                .left(relative(x))
                .ml(px(-7.))
                .top(px(-2.))
                .bottom(px(-2.))
                .w(px(14.))
                .rounded(px(3.))
                .justify_center()
                .bg(rgb(primary()))
                .cursor(gpui::CursorStyle::ResizeLeftRight)
                .child(
                    div()
                        .rounded_full()
                        .h(px(17.))
                        .w(px(2.))
                        .bg(rgb(on_primary()))
                        .opacity(0.75),
                )
        };
        self.track(Track::Trim, cx)
            .flex_col()
            .h(px(height + RULER_HEIGHT + 4.))
            .px(px(10.))
            .child(
                ruler(view, compact).children(
                    editor
                        .bookmarks
                        .iter()
                        .filter(|&&ms| ms <= trim.duration && view.contains(ms))
                        .map(|&ms| {
                            icon(Icon::Bookmark, 11.)
                                .absolute()
                                .bottom(px(1.))
                                .left(relative(view.fraction(ms)))
                                .ml(px(-5.5))
                                .text_color(rgb(GOOD))
                        }),
                ),
            )
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(height))
                    .child(strip)
                    .when(audio, |area| {
                        area.child(self.waveforms.lane(lane, view, trim.duration))
                    })
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .right(relative(1. - start))
                            .bg(rgba(0x000000a6)),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .left(relative(end))
                            .bg(rgba(0x000000a6)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(relative(start))
                            .right(relative(1. - end))
                            .top(px(-2.))
                            .bottom(px(-2.))
                            .border_t_2()
                            .border_b_2()
                            .border_color(rgb(primary())),
                    )
                    .when(view.contains(trim.start), |area| area.child(handle(start)))
                    .when(view.contains(trim.end), |area| area.child(handle(end)))
                    .when(view.contains(trim.position), |area| {
                        area.child(
                            div()
                                .absolute()
                                .left(relative(head))
                                .ml(px(-1.))
                                .w(px(2.))
                                .top(px(-6.))
                                .bottom(px(-6.))
                                .bg(rgb(PLAYHEAD))
                                .child(
                                    icon(Icon::Playhead, 14.)
                                        .absolute()
                                        .left(px(-6.))
                                        .top(px(-8.))
                                        .text_color(rgb(PLAYHEAD)),
                                ),
                        )
                    }),
            )
            // Where this part belongs in the whole clip.
            .when(editor.zoomed(), |track| {
                let whole = View::whole(trim.duration);
                track.child(
                    div()
                        .relative()
                        .mt(px(3.))
                        .w_full()
                        .h(px(2.))
                        .rounded_full()
                        .bg(rgb(BORDER))
                        .child(
                            div()
                                .absolute()
                                .h_full()
                                .min_w(px(4.))
                                .left(relative(whole.fraction(view.from)))
                                .right(relative(1. - whole.fraction(view.to)))
                                .rounded_full()
                                .bg(rgb(GUIDES)),
                        ),
                )
            })
    }
}

/// How much closer the timeline is, such as 12×.
fn trim_ratio(duration: u64, span: u64) -> String {
    let times = duration as f64 / span.max(1) as f64;
    if times < 10. {
        format!("{times:.1}×")
    } else {
        format!("{times:.0}×")
    }
}

fn ruler(view: View, compact: bool) -> Div {
    let step = tick_step(view.span(), compact);
    let span = view.span().max(1) as f64;
    let first = view.from / step;
    let last = view.to / step;
    let ticks = (first * 5..=(last + 1) * 5).filter_map(|i| {
        let x = (i as f64 * step as f64 / 5. - view.from as f64) / span;
        if !(0. ..=1.).contains(&x) {
            return None;
        }
        let major = i % 5 == 0;
        Some(
            div()
                .absolute()
                .bottom(px(6.))
                .left(relative(x as f32))
                .w(px(1.))
                .h(px(if major { 6. } else { 3. }))
                .bg(rgb(if major { GUIDES } else { 0x525252 })),
        )
    });
    let labels = (first..=last).filter(|i| view.contains(i * step)).map(|i| {
        let ms = i * step;
        let x = view.fraction(ms);
        figures(tick_label(ms, step))
            .text_size(px(11.))
            .line_height(px(14.))
            .text_color(rgb(MUTED))
            .absolute()
            .top_0()
            .left(relative(x))
            .w(px(68.))
            .when((0.04..0.95).contains(&x), |t| t.text_center().ml(px(-34.)))
            .when(x >= 0.95, |t| t.text_right().ml(px(-68.)))
    });
    div()
        .relative()
        .h(px(RULER_HEIGHT))
        .w_full()
        .flex_shrink_0()
        .children(ticks)
        .children(labels)
}

#[cfg(test)]
mod tests {
    use super::{Draft, History, Marker, Timeline, preview_width};

    #[test]
    fn playback_alone_needs_no_draft_but_a_redo_does() {
        let mut draft = Draft {
            trim: Timeline::new(20_000, 60.),
            history: History::default(),
            mix: Default::default(),
            looping: false,
        };
        draft.trim.apply(Marker::Head, 5100);
        assert!(!draft.has_edits());
        draft.mix.mic = 0;
        assert!(draft.has_edits());
        draft.mix = Default::default();
        let before = draft.trim;
        draft.trim.apply(Marker::In, before.position);
        draft.history.record(before, draft.trim);
        assert!(draft.has_edits());
        draft.trim = draft.history.undo(draft.trim).unwrap();
        assert!(draft.has_edits());
        let mut restored = draft.clone();
        assert_eq!(restored.trim.position, 5100);
        assert_eq!(restored.history.redo(restored.trim).unwrap().start, 5100);
    }

    #[test]
    fn preview_limits_respect_letterboxing_scale_and_the_fullscreen_cap() {
        let wide = 16. / 9.;
        assert_eq!(preview_width(887., 499., 1., wide, false), Some(896));
        assert_eq!(preview_width(683., 280., 1., wide, false), Some(512));
        assert_eq!(preview_width(683., 280., 2., wide, false), Some(1024));
        assert_eq!(preview_width(887., 499., 1.5, wide, false), Some(1280));
        assert_eq!(preview_width(3800., 1960., 1., wide, false), Some(1280));
        assert_eq!(preview_width(887., 499., 1., 9. / 16., false), Some(384));
        assert_eq!(preview_width(3840., 2160., 1., wide, true), Some(1920));
        assert_eq!(preview_width(0., 0., 1., wide, false), None);
    }
}
