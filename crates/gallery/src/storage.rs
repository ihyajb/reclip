//! Per-folder, opt-in replay budget. Review uses the same eligibility rules
//! and oldest-first plan as the tray. It never sees a filtered list.
use crate::{
    Gallery, Panel,
    sliders::Scrollbar,
    text_input::{InputEvent, TextInput},
    theme::*,
    timeline::file_size,
};
use gpui::{
    Context, Div, Entity, UniformListScrollHandle, Window, div, prelude::*, px, relative, rgb,
    uniform_list,
};
use reclip_core::library::catalog::{GB, MAX_GB};

const DEFAULT_GB: u32 = 25;
const BIN: &str = if cfg!(windows) {
    "Recycle Bin"
} else {
    "Trash"
};

pub(super) struct Storage {
    pub input: Entity<TextInput>,
    review: Option<Review>,
    updating_cache: bool,
}

impl Storage {
    pub(super) fn clear_review(&mut self) {
        self.review = None;
    }
}

struct Review {
    gb: u32,
    candidates: Vec<usize>,
    scroll: UniformListScrollHandle,
    bytes: u64,
    remaining: u64,
}

fn parse_gb(value: &str) -> Option<u32> {
    let value = value.trim();
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok().filter(|v| (1..=MAX_GB).contains(v))
}

impl Gallery {
    pub(super) fn storage_field(window: &mut Window, cx: &mut Context<Self>) -> Storage {
        let input = cx.new(|cx| TextInput::new("GB", cx));
        cx.subscribe_in(&input, window, |app, _, event, w, cx| {
            if app.panel != Some(Panel::Storage) || app.saving_library {
                return;
            }
            match event {
                InputEvent::Changed => {
                    app.storage.review = None;
                    cx.notify();
                }
                InputEvent::Cancel => app.change_panel(None, w, cx),
                InputEvent::Submit => app.review_limit(w, cx),
            }
        })
        .detach();
        Storage {
            input,
            review: None,
            updating_cache: false,
        }
    }

    pub(super) fn reset_storage(&mut self, cx: &mut Context<Self>) {
        self.storage.review = None;
        let limit = self
            .clips
            .catalog
            .configured_limit_gb()
            .unwrap_or(DEFAULT_GB);
        self.storage
            .input
            .update(cx, |input, cx| input.set_text(limit.to_string(), cx));
    }

    pub(super) fn plan_storage(&mut self, cx: &mut Context<Self>) {
        if self.library_error.is_some()
            || self.clips.warning.is_some()
            || !self.clips.catalog.cleanup_available()
        {
            self.storage.clear_review();
        } else if let Some(review) = &self.storage.review {
            self.prepare_review(review.gb, cx);
        }
    }

    fn prepare_review(&mut self, gb: u32, cx: &mut Context<Self>) {
        let files = &self.clips.files;
        let plan = self.clips.catalog.plan(files, gb);
        // The plan is in reverse scan order. Keep only indices while
        // reviewing, even for a large collection. A rescan rebuilds them.
        let mut oldest = files.iter().enumerate().rev();
        let candidates = plan
            .clips
            .into_iter()
            .filter_map(|clip| oldest.find(|(_, c)| std::ptr::eq(*c, clip)).map(|(i, _)| i))
            .collect();
        self.storage.review = Some(Review {
            gb,
            bytes: plan.bytes,
            remaining: plan.remaining,
            candidates,
            scroll: UniformListScrollHandle::new(),
        });
        cx.notify();
    }

    fn review_limit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving_library
            || !self.clips.catalog.cleanup_available()
            || self.scanning
            || self.library_error.is_some()
            || self.clips.warning.is_some()
        {
            return;
        }
        let Some(gb) = parse_gb(self.storage.input.read(cx).text()) else {
            return;
        };
        self.prepare_review(gb, cx);
        window.focus(&self.panel_focus, cx);
    }

    fn save_limit(&mut self, limit: Option<u32>, cx: &mut Context<Self>) {
        if self.saving_library || self.clips.warning.is_some() {
            return;
        }
        if limit.is_some()
            && (self.scanning
                || self.library_error.is_some()
                || self.storage.review.as_ref().map(|r| r.gb) != limit)
        {
            return;
        }
        self.edit_catalog(move |store| store.set_limit(limit), cx);
    }

    pub(super) fn storage_panel(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        if let Some(review) = &self.storage.review {
            return self.review_panel(review, compact, cx);
        }
        let usage = self.clips.usage;
        let total = self.clips.files.len();
        let kept = total.saturating_sub(usage.replays);
        let protected = usage.total.saturating_sub(usage.replay_bytes);
        let current = self.clips.catalog.configured_limit_gb();
        let supported = self.clips.catalog.cleanup_available() && self.library_error.is_none();
        let value = parse_gb(self.storage.input.read(cx).text());
        let available = self.clips.warning.is_none() && !self.saving_library;
        let ready = available && supported && !self.scanning && value.is_some();
        let share = usage.replay_bytes as f32 / usage.total.max(1) as f32;
        let legend = |label: String, bytes, color| {
            row()
                .gap(px(9.))
                .flex_shrink_0()
                .child(dot(color))
                .child(muted(label))
                .child(spacer())
                .child(figures(file_size(bytes)))
        };
        let summary = if total == 1 {
            "1 clip".to_owned()
        } else {
            format!("{total} clips")
        };
        let stars = if usage.favorites == 1 {
            "1 favorite".to_owned()
        } else {
            format!("{} favorites", usage.favorites)
        };
        let budget = match current {
            Some(gb) if !supported => format!("{gb} GB · Paused"),
            Some(gb) => format!("{gb} GB"),
            None => "Off".into(),
        };
        let usage_bar = row()
            .h(px(6.))
            .rounded(px(3.))
            .overflow_hidden()
            .bg(rgb(if total == 0 { BORDER } else { GUIDES }))
            .child(div().bg(rgb(primary())).h_full().w(relative(share)));
        let heading = row()
            .gap(px(11.))
            .child(title(format!("{} on disk", file_size(usage.total))))
            .child(muted(format!("{summary}   ·   {stars}")))
            .child(spacer())
            .child(
                small("rescan-usage", "Refresh usage", Icon::Refresh)
                    .on_click(cx.listener(|app, _, _, cx| app.refresh_clips(cx))),
            );
        let usage_block = column()
            .flex_shrink_0()
            .gap(px(if compact { 6. } else { 10. }))
            .child(heading)
            .child(usage_bar)
            .child(legend(
                format!("Unstarred replays ({})", usage.replays),
                usage.replay_bytes,
                primary(),
            ))
            .child(legend(
                format!("Excluded from cleanup ({kept})"),
                protected,
                GUIDES,
            ));
        let limit = row()
            .gap(px(10.))
            .child(title("Replay storage limit"))
            .child(muted(budget))
            .child(spacer())
            .when(current.is_some(), |r| {
                r.child(
                    control("disable-limit", "Disable automatic cleanup")
                        .child("Turn off")
                        .px(px(9.))
                        .h(px(27.))
                        .hover(|s| s.bg(rgb(HOVER)))
                        .when(!available, |b| b.opacity(0.48).tab_stop(false))
                        .when(available, |b| {
                            b.on_click(cx.listener(|app, _, _, cx| app.save_limit(None, cx)))
                        }),
                )
            });
        let input = row()
            .id("storage-gb")
            .w(px(109.))
            .h(px(34.))
            .px(px(10.))
            .gap(px(8.))
            .rounded(px(5.))
            .border_1()
            .border_color(rgb(if value.is_some() { BORDER } else { ALERT }))
            .bg(rgb(WELL))
            .child(self.storage.input.clone())
            .child(muted("GB"));
        let controls = row()
            .gap(px(10.))
            .child(input)
            .child(
                action("review-limit", "Review limit", true)
                    .child("Review limit")
                    .when(!ready, |r| r.opacity(0.48).tab_stop(false).cursor_default())
                    .when(ready, |r| {
                        r.on_click(cx.listener(|app, _, w, cx| app.review_limit(w, cx)))
                    }),
            )
            .when(value.is_none(), |r| {
                r.child(muted("Enter a whole number from 1 to 9999.").text_color(rgb(ALERT)))
            });
        let explanation = format!(
            "With a limit on, Reclip moves older replays to the {BIN} when the gallery is closed. The newest replay stays."
        );
        let exceptions = "Only unstarred replays recorded by Reclip count. Renamed clips, imports and exports stay in your folder.";
        let over = supported && current.is_some_and(|gb| usage.replay_bytes > u64::from(gb) * GB);
        let limit_block = column()
            .flex_shrink_0()
            .gap(px(if compact { 8. } else { 12. }))
            .child(limit)
            .when(supported, |c|c.child(muted(explanation)).child(controls))
            .when(!supported && self.library_error.is_none(),|c|c.child(
                muted(if self.clips.catalog.folder_replaced() {
                    "This limit was set for an earlier folder in the same place. Turn it off, then choose a limit again."
                } else {
                    "For automatic cleanup, use a local folder on NTFS without links or junctions."
                }).text_color(rgb(ALERT))))
            .child(muted(exceptions).text_size(px(12.)))
            .when_some(
                self.clips.warning.as_ref().or(self.library_error.as_ref()),
                |c, e| c.child(muted(e.clone()).text_color(rgb(ALERT))),
            )
            .when(over, |c| {
                c.child(
                    muted("Over the limit. Review the cleanup plan before closing the gallery.")
                        .text_color(rgb(ALERT)),
                )
            });
        let gap = px(if compact { 10. } else { 21. });
        column()
            .id("storage-settings")
            .overflow_y_scroll()
            .flex_1()
            .min_h(px(0.))
            .gap(gap)
            .px(px(24.))
            .py(gap)
            .child(self.storage(cx))
            .child(self.screenshot_storage(cx))
            .child(rule())
            .child(usage_block)
            .child(rule())
            .child(limit_block)
            .child(rule())
            .child(self.cache_controls(cx))
    }

    fn cache_controls(&self, cx: &mut Context<Self>) -> Div {
        let limit = self.previews.disk.limit();
        let busy = self.saving_library || self.deleting();
        let choices = row()
            .w_full()
            .p(px(3.))
            .gap(px(2.))
            .rounded(px(6.))
            .bg(rgb(WELL))
            .children(crate::preview_cache::LIMITS.map(|mb| {
                let label = if mb == 0 {
                    "Off".to_owned()
                } else {
                    format!("{mb} MB")
                };
                segment(("preview-cache", mb), label.clone(), limit == mb)
                    .child(label)
                    .when(busy, |b| b.opacity(0.6).cursor_default())
                    .when(!busy && limit != mb, |b| {
                        b.on_click(cx.listener(move |app, _, _, cx| {
                            app.change_cache(Some(mb), cx);
                        }))
                    })
            }));
        column()
            .flex_shrink_0()
            .gap(px(8.))
            .child(
                row()
                    .gap(px(9.))
                    .child(title("Preview cache"))
                    .when_some(self.previews.disk.bytes(), |header, bytes| {
                        header.child(
                            figures(format!("{} used", file_size(bytes)))
                                .text_color(rgb(MUTED))
                                .text_size(px(12.)),
                        )
                    })
                    .child(spacer())
                    .child(
                        control("clear-previews", "Clear preview cache")
                            .h(px(27.))
                            .px(px(9.))
                            .hover(|b| b.bg(rgb(HOVER)))
                            .child(if self.storage.updating_cache {
                                "Working…"
                            } else {
                                "Clear cache"
                            })
                            .when(!busy, |b| {
                                b.on_click(cx.listener(|app, _, _, cx| {
                                    app.change_cache(None, cx);
                                }))
                            }),
                    ),
            )
            .child(muted(
                "Keep thumbnails, timeline frames and waveforms on this PC.",
            ))
            .child(choices)
            .child(
                muted(
                    "Clear or turn off to remove previews for all folders. Your clips stay intact.",
                )
                .text_size(px(12.)),
            )
    }

    fn change_cache(&mut self, limit: Option<u32>, cx: &mut Context<Self>) {
        if self.saving_library || self.deleting() {
            return;
        }
        self.begin_library_edit();
        if limit.is_none_or(|mb| mb == 0) {
            self.previews.cancel_cache_writes();
        }
        self.storage.updating_cache = true;
        let cache = self.previews.disk.clone();
        let task = cx
            .background_executor()
            .spawn(async move { cache.configure(limit) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |app, cx| {
                app.storage.updating_cache = false;
                let ok = result.is_ok();
                match result {
                    Err(e) => app.show(
                        format!("Couldn’t update the preview cache. {e}"),
                        None,
                        true,
                        cx,
                    ),
                    Ok(()) if limit.is_none() => app.show("Preview cache cleared", None, false, cx),
                    _ => {}
                }
                app.end_library_edit(ok, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn candidates(&self, review: &Review, cx: &mut Context<Self>) -> Div {
        let list = uniform_list(
            "storage-candidates",
            review.candidates.len(),
            cx.processor(|app, range: std::ops::Range<usize>, _, _| {
                range
                    .filter_map(|i| {
                        let index = app.storage.review.as_ref()?.candidates.get(i)?;
                        let clip = app.clips.files.get(*index)?;
                        let name = clip.path.file_name()?.to_string_lossy().into_owned();
                        let label = div()
                            .id(("moving", i))
                            .min_w(px(0.))
                            .flex_1()
                            .truncate()
                            .child(name.clone())
                            .tooltip(hint(name));
                        Some(
                            row()
                                .w_full()
                                .h(px(31.))
                                .px(px(11.))
                                .gap(px(9.))
                                .child(label)
                                .child(
                                    figures(file_size(clip.bytes))
                                        .mr(px(6.))
                                        .text_color(rgb(MUTED)),
                                ),
                        )
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&review.scroll)
        .with_decoration(Scrollbar::new(&review.scroll, cx))
        .flex_1()
        .w_full();
        column()
            .flex_1()
            .min_h(px(28.))
            .rounded(px(6.))
            .bg(rgb(WELL))
            .overflow_hidden()
            .py(px(4.))
            .child(list)
    }

    fn review_panel(&self, review: &Review, compact: bool, cx: &mut Context<Self>) -> Button {
        let gb = review.gb;
        let n = review.candidates.len();
        let current = self.clips.catalog.limit_gb() == Some(gb);
        let ready = !self.saving_library
            && !self.scanning
            && self.clips.warning.is_none()
            && self.library_error.is_none();
        let label = if self.saving_library {
            "Saving…"
        } else if self.clips.catalog.limit_gb().is_some() {
            "Change limit"
        } else {
            "Enable limit"
        };
        let title_text = if current {
            format!("Current limit of {gb} GB")
        } else {
            format!("Limit replays to {gb} GB?")
        };
        let message = match n {
            0 => "No clips would move right now.".into(),
            1 => format!(
                "1 replay ({}) will move to the {BIN} when you close the gallery.",
                file_size(review.bytes)
            ),
            _ => format!(
                "{n} replays ({}) will move to the {BIN} when you close the gallery.",
                file_size(review.bytes)
            ),
        };
        let back =
            action("back-to-limit", "Back", false)
                .child("Back")
                .when(!self.saving_library, |b| {
                    b.on_click(cx.listener(|app, _, _, cx| {
                        app.storage.review = None;
                        cx.notify();
                    }))
                });
        let save = action("apply-limit", label, true)
            .child(label)
            .when(!ready, |b| b.opacity(0.48).tab_stop(false).cursor_default())
            .when(ready, |b| {
                b.on_click(cx.listener(move |app, _, _, cx| app.save_limit(Some(gb), cx)))
            });
        let controls = row()
            .justify_end()
            .gap(px(9.))
            .flex_shrink_0()
            .child(back)
            .when(!current, |r| r.child(save));
        let explanation = format!(
            "Future saves can move older replays automatically. Star any you want to keep. Empty the {BIN} yourself to free disk space."
        );
        let oversized = review.remaining > u64::from(gb) * GB;
        column()
            .id("storage-review")
            .flex_1()
            .min_h(px(0.))
            .px(px(24.))
            .py(px(if compact { 12. } else { 22. }))
            .gap(px(if compact { 9. } else { 15. }))
            .child(title(title_text).text_size(px(17.)).flex_shrink_0())
            .child(
                muted(message)
                    .flex_shrink_0()
                    .when(n > 0, |r| r.text_color(rgb(ALERT))),
            )
            .when(n > 0, |r| r.child(self.candidates(review, cx)))
            .when(oversized, |r| {
                r.child(
                    muted("The newest replay exceeds this limit and will stay in your folder.")
                        .text_color(rgb(ALERT))
                        .flex_shrink_0(),
                )
            })
            .child(muted(explanation).flex_shrink_0())
            .when(n == 0, |r| r.child(rule()))
            .child(controls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_a_positive_whole_gb_limit() {
        for input in [
            "",
            "0",
            "-1",
            "1GB",
            ".1",
            "2.5",
            "10000",
            "4294967295",
            "99999999999",
            "+4",
        ] {
            assert_eq!(parse_gb(input), None);
        }
        assert_eq!(parse_gb(" 1 "), Some(1));
        assert_eq!(parse_gb("9999"), Some(9999));
    }
}
