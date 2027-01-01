use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, Context, CursorStyle, MouseButton, MouseDownEvent, Pixels, Point,
    Role, ScrollEvent, ScrollHandle, UniformListDecoration, UniformListScrollHandle, WeakEntity,
    Window, canvas, div, point, prelude::*, px, relative, rgb,
};
use reclip_core::{Command, CustomQuality, MAX_SECONDS, MIN_SECONDS};

use crate::{
    Gallery,
    theme::*,
    timeline::{Marker, Timeline, View, buffer_seconds},
};

pub const RULER_HEIGHT: f32 = 28.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Track {
    Trim,
    Seek,
    Volume,
    Buffer,
    Bitrate,
    Audio(crate::audio::Knob),
    Color(crate::appearance::Channel),
}

pub enum Drag {
    Slider {
        track: Track,
        marker: Marker,
        before: Option<Timeline>,
        resume: bool,
        origin: f32,
        width: f32,
    },
    Scroll {
        handle: ScrollHandle,
        origin: f32,
        travel: f32,
        extent: f32,
    },
}

fn bitrate(fraction: f32) -> u32 {
    let (min, max) = (CustomQuality::MIN_MBPS, CustomQuality::MAX_MBPS);
    min + ((max - min) as f32 * fraction.clamp(0., 1.)).round() as u32
}

/// Start at the displayed level. Pressing Down on a muted preview must
/// leave the remembered volume intact for the next explicit unmute.
fn nudge_volume(volume: f32, muted: bool, step: i32) -> Option<f32> {
    let shown = if muted { 0. } else { volume };
    let next = (shown + 0.05 * step as f32).clamp(0., 1.);
    (shown != next).then_some(next)
}

impl Drag {
    pub fn cursor(&self) -> CursorStyle {
        match self {
            Self::Slider { .. } => CursorStyle::ResizeLeftRight,
            Self::Scroll { .. } => CursorStyle::Arrow,
        }
    }
}

/// GPUI's uniform lists handle the wheel and virtualize their rows. Draw the
/// scrollbar in the same layout pass so it follows scrolling without a timer.
pub struct Scrollbar {
    view: WeakEntity<Gallery>,
    handle: ScrollHandle,
}

impl Scrollbar {
    pub fn new(list: &UniformListScrollHandle, cx: &Context<Gallery>) -> Self {
        Self {
            view: cx.weak_entity(),
            handle: list.0.borrow().base_handle.clone(),
        }
    }
}

impl UniformListDecoration for Scrollbar {
    fn compute(
        &self,
        _: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        offset: Point<Pixels>,
        item_height: Pixels,
        count: usize,
        _: &mut Window,
        _: &mut App,
    ) -> AnyElement {
        // Decorations start at the scrolled origin of the content.
        let viewport = Bounds::new(bounds.origin - point(px(0.), offset.y), bounds.size);
        scrollbar(
            self.view.clone(),
            self.handle.clone(),
            viewport,
            -offset.y,
            f32::from(-offset.y),
            f32::from(item_height) * count as f32,
        )
    }
}

/// Draw over the right edge of `viewport`. `inset` is how far below the
/// element's own origin the viewport starts.
pub fn scrollbar(
    view: WeakEntity<Gallery>,
    handle: ScrollHandle,
    viewport: Bounds<Pixels>,
    inset: Pixels,
    scrolled: f32,
    content: f32,
) -> AnyElement {
    let height = f32::from(viewport.size.height);
    let extent = content - height;
    if extent <= 0. || height <= 24. {
        return div().into_any_element();
    }
    let thumb = (height * height / content).max(24.);
    let travel = height - thumb;
    let top = f32::from(viewport.origin.y);
    let position = scrolled.clamp(0., extent);
    let start = position / extent * travel;
    div()
        .relative()
        .w(viewport.size.width)
        .h(viewport.size.height)
        .child(
            div()
                .id("scrollbar")
                .absolute()
                .top(inset)
                .right_0()
                .w(px(10.))
                .h(viewport.size.height)
                .occlude()
                .role(Role::ScrollBar)
                .aria_label("Scroll list")
                .aria_min_numeric_value(0.)
                .aria_max_numeric_value(f64::from(extent))
                .aria_numeric_value(f64::from(position))
                .child(
                    div()
                        .absolute()
                        .top(px(start))
                        .left(px(3.))
                        .w(px(4.))
                        .h(px(thumb))
                        .rounded(px(2.))
                        .bg(rgb(0x656565)),
                )
                .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                    let within = f32::from(event.position.y) - top - start;
                    let grab = if (0. ..=thumb).contains(&within) {
                        within
                    } else {
                        thumb * 0.5
                    };
                    let _ = view.update(cx, |app, cx| {
                        app.drag = Some(Drag::Scroll {
                            handle: handle.clone(),
                            origin: top + grab,
                            travel,
                            extent,
                        });
                        app.drag_to(event.position, cx);
                    });
                    cx.stop_propagation();
                }),
        )
        .into_any_element()
}

impl Gallery {
    pub fn track(&self, track: Track, cx: &mut Context<Self>) -> Button {
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let record = bounds.clone();
        let area = bounds.clone();
        let (id, label) = match track {
            Track::Trim => (
                "timeline",
                "Drag to seek, drag the handles to trim. I sets the start and O sets the end.",
            ),
            Track::Seek => ("seek", "Playback position in seconds"),
            Track::Volume => ("volume", "Preview volume"),
            Track::Buffer => ("buffer", "Replay length in seconds"),
            Track::Bitrate => ("bitrate", "Video bitrate in megabits per second"),
            Track::Audio(knob) => knob.label(),
            Track::Color(channel) => channel.label(),
        };
        div()
            .id(id)
            .relative()
            .flex()
            .items_center()
            .cursor_pointer()
            .tab_index(0)
            .role(Role::Slider)
            .aria_label(label)
            .focus_visible(|s| s.rounded(px(3.)).border_1().border_color(rgb(primary())))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                    let area = bounds.get();
                    let mut origin = f32::from(area.origin.x) + 10.;
                    let width = (f32::from(area.size.width) - 20.).max(1.);
                    let x = f32::from(event.position.x);
                    let mut marker = Marker::Head;
                    let mut before = None;
                    let resume =
                        track == Track::Seek && app.editor.as_ref().is_some_and(|e| e.playing);
                    if matches!(track, Track::Trim | Track::Seek) {
                        app.pause_playback();
                        let Some(e) = &app.editor else { return };
                        // The ruler is always seekable, including directly above
                        // the handles of very short selections.
                        if track == Track::Trim
                            && event.position.y >= area.origin.y + px(RULER_HEIGHT - 2.)
                        {
                            marker = e.trim.hit(e.view, x - origin, width);
                        }
                        // Preserve the grab offset on either handle. A simple click
                        // on a handle must not edit the clip.
                        if marker != Marker::Head {
                            before = Some(e.trim);
                            let ms = if marker == Marker::In {
                                e.trim.start
                            } else {
                                e.trim.end
                            };
                            origin = x - width * e.view.offset(ms);
                        } else if track == Track::Trim
                            && let Some(ms) = e.bookmark_near(x - origin, width)
                        {
                            origin = x - width * e.view.offset(ms);
                        }
                    }
                    app.drag = Some(Drag::Slider {
                        track,
                        origin,
                        width,
                        marker,
                        before,
                        resume,
                    });
                    app.drag_to(event.position, cx);
                    // Allow GPUI to focus the pressed slider so the next
                    // arrow key adjusts it instead of moving the playhead.
                }),
            )
            .when(track == Track::Trim, |b| {
                b.on_scroll(cx.listener(move |app, event: &ScrollEvent, _, cx| {
                    let area = area.get();
                    let width = (f32::from(area.size.width) - 20.).max(1.);
                    let x = f32::from(event.position.x - area.origin.x) - 10.;
                    let delta = event.delta.pixel_delta(px(40.));
                    let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
                    if event.modifiers.shift || dx.abs() > dy.abs() {
                        let moved = if dx == 0. { dy } else { dx };
                        app.pan_timeline(-moved / width, cx);
                    } else if dy != 0. {
                        app.zoom_timeline(1.25_f64.powf(f64::from(dy) / 120.), Some(x / width), cx);
                    }
                    cx.stop_propagation();
                }))
            })
            .child(
                canvas(move |bounds, _, _| record.set(bounds), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
    }

    pub fn slider(&self, track: Track, value: f32, cx: &mut Context<Self>) -> Button {
        let large = track == Track::Buffer;
        let radius = if large { 6. } else { 5. };
        let bar = if large { 4. } else { 3. };
        let (min, max) = match track {
            Track::Buffer => (MIN_SECONDS as f64, MAX_SECONDS as f64),
            Track::Bitrate => (
                CustomQuality::MIN_MBPS.into(),
                CustomQuality::MAX_MBPS.into(),
            ),
            Track::Audio(knob) => knob.bounds(),
            _ => (0., 100.),
        };
        self.track(track, cx)
            .h(px(26.))
            .px(px(10.))
            .aria_min_numeric_value(min)
            .aria_max_numeric_value(max)
            .aria_numeric_value(min + value as f64 * (max - min))
            .on_key_down(
                cx.listener(move |app, event: &gpui::KeyDownEvent, window, cx| {
                    let step: i32 = match event.keystroke.key.as_str() {
                        "left" | "down" => -1,
                        "right" | "up" => 1,
                        _ => return,
                    };
                    if let Track::Audio(knob) = track {
                        app.nudge_audio(knob, step, cx);
                    } else if track == Track::Bitrate {
                        let quality = app.snapshot.settings.custom_quality;
                        let mbps = quality.mbps.saturating_add_signed(step);
                        app.set_bitrate(mbps, cx);
                    } else if large {
                        let value = (app.snapshot.settings.buffer_seconds as i32 + step)
                            .clamp(MIN_SECONDS as i32, MAX_SECONDS as i32);
                        app.send(Command::SetBuffer(value as u32), cx);
                    } else if let Some(next) = nudge_volume(app.volume, app.muted, step) {
                        app.set_volume(next);
                    }
                    cx.notify();
                    window.prevent_default();
                    cx.stop_propagation();
                }),
            )
            .child(
                div()
                    .relative()
                    .h(px(bar))
                    .w_full()
                    .rounded_full()
                    .bg(rgb(BORDER))
                    .child(
                        div()
                            .rounded_full()
                            .h_full()
                            .w(relative(value))
                            .bg(rgb(primary())),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(relative(value))
                            .ml(px(-radius))
                            .top(px(bar / 2. - radius))
                            .size(px(radius * 2.))
                            .rounded_full()
                            .bg(rgb(TEXT))
                            .shadow_sm(),
                    ),
            )
    }

    pub fn drag_to(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        match &self.drag {
            Some(Drag::Scroll {
                handle,
                origin,
                travel,
                extent,
            }) => {
                let fraction = ((f32::from(pos.y) - origin) / travel).clamp(0., 1.);
                handle.set_offset(point(px(0.), px(-fraction * extent)));
            }
            Some(Drag::Slider {
                track,
                marker,
                origin,
                width,
                ..
            }) => {
                let fraction = ((f32::from(pos.x) - origin) / width).clamp(0., 1.);
                match track {
                    Track::Trim | Track::Seek => {
                        if let Some(editor) = &mut self.editor {
                            let view = if *track == Track::Trim {
                                editor.view
                            } else {
                                View::whole(editor.trim.duration)
                            };
                            editor.move_marker(*marker, view.time_at(fraction));
                        }
                    }
                    Track::Volume => self.set_volume(fraction),
                    Track::Audio(knob) => self.drag_audio(*knob, fraction),
                    Track::Color(channel) => self.drag_color(*channel, fraction),
                    Track::Buffer => self.buffer_preview = Some(buffer_seconds(fraction)),
                    Track::Bitrate => self.bitrate_preview = Some(bitrate(fraction)),
                }
            }
            None => return,
        }
        cx.notify();
    }

    pub fn release(&mut self, cx: &mut Context<Self>) {
        match self.drag.take() {
            Some(Drag::Slider {
                before: Some(before),
                ..
            }) => {
                if let Some(editor) = &mut self.editor {
                    editor.history.record(before, editor.trim);
                }
            }
            Some(Drag::Slider {
                track: Track::Color(_),
                ..
            }) => self.commit_color(cx),
            _ => {}
        }
        self.commit_audio(cx);
        if let Some(value) = self.buffer_preview.take()
            && value != self.snapshot.settings.buffer_seconds
        {
            self.send(Command::SetBuffer(value), cx);
        }
        if let Some(value) = self.bitrate_preview.take() {
            self.set_bitrate(value, cx);
        }
        cx.notify();
    }

    // Every change restarts capture, so send only a different final value.
    fn set_bitrate(&mut self, mbps: u32, cx: &mut Context<Self>) {
        let current = self.snapshot.settings.custom_quality;
        let next = CustomQuality { mbps, ..current }.clamped();
        if next != current {
            self.send(Command::SetCustomQuality(next), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_keys_start_at_the_displayed_level() {
        assert_eq!(nudge_volume(1., true, -1), None);
        assert_eq!(nudge_volume(1., true, 1), Some(0.05));
        assert_eq!(nudge_volume(1., false, -1), Some(0.95));
        assert_eq!(nudge_volume(1., false, 1), None);
        assert_eq!(nudge_volume(0.02, false, -1), Some(0.));
    }

    #[test]
    fn the_bitrate_slider_reaches_every_value() {
        let span = (CustomQuality::MAX_MBPS - CustomQuality::MIN_MBPS) as f32;
        for mbps in CustomQuality::MIN_MBPS..=CustomQuality::MAX_MBPS {
            let fraction = (mbps - CustomQuality::MIN_MBPS) as f32 / span;
            assert_eq!(bitrate(fraction), mbps);
        }
        assert_eq!((bitrate(-1.), bitrate(2.)), (1, 50));
    }
}
