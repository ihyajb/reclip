//! The exporter sends complete snapshots through a one-slot channel. Time
//! advances even if the selected encoder reports no intermediate percentages.
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{Context, Div, Role, Task, div, prelude::*, px, relative, rgb};
use reclip_media::{ExportControl, ExportProgress, Quality};

#[cfg(windows)]
use crate::clipboard;
use crate::{
    Gallery, report,
    theme::*,
    timeline,
    workers::{self, Export},
};

pub struct ActiveExport {
    name: String,
    quality: Quality,
    control: Arc<ExportControl>,
    progress: ExportProgress,
    started: Instant,
    last_change: Instant,
    copying_to_clipboard: bool,
    clock: Option<Task<()>>,
}

impl ActiveExport {
    fn label(&self) -> (&'static str, Option<u8>) {
        if self.control.cancelled() {
            return ("Cancelling export…", None);
        }
        if self.copying_to_clipboard {
            return ("Copying to clipboard…", None);
        }
        if self.control.publishing() {
            return ("Saving MP4…", None);
        }
        progress_label(self.quality, self.progress)
    }
}

fn progress_label(quality: Quality, progress: ExportProgress) -> (&'static str, Option<u8>) {
    match progress {
        ExportProgress::Preparing => ("Preparing export…", None),
        ExportProgress::Copying(pct) => ("Copying original", Some(pct)),
        ExportProgress::Encoding { percent, retry } => {
            let label = if retry {
                "Retrying at a lower bitrate"
            } else {
                match quality {
                    Quality::Hevc => "Encoding HEVC",
                    Quality::Av1 => "Encoding AV1",
                    _ => "Encoding H.264",
                }
            };
            (label, (percent > 0).then_some(percent))
        }
        ExportProgress::Checking => ("Checking video…", None),
        ExportProgress::Publishing | ExportProgress::Complete => ("Saving MP4…", None),
    }
}

impl Gallery {
    // Drop the timer when hidden and when the job ends. Instant still
    // includes the time spent minimized when the user returns.
    pub fn set_export_clock(&mut self, visible: bool, cx: &mut Context<Self>) {
        if let Some(task) = &mut self.exporting {
            task.clock = visible.then(|| {
                cx.spawn(async move |view, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        if view.update(cx, |_, cx| cx.notify()).is_err() {
                            break;
                        }
                    }
                })
            });
        }
    }

    pub fn export_progress(
        &self,
        task: &ActiveExport,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let (label, percent) = task.label();
        let elapsed = timeline::clock(task.started.elapsed().as_millis() as u64);
        let cancellable = !task.control.cancelled() && !task.control.publishing();
        let waiting = cancellable
            && matches!(task.progress, ExportProgress::Encoding { .. })
            && task.last_change.elapsed() >= Duration::from_secs(8);
        let description = if waiting {
            "Waiting for encoder update".to_owned()
        } else {
            task.name.clone()
        };
        let status = row()
            .gap(px(12.))
            .child(title(label).whitespace_nowrap().flex_shrink_0())
            .child(
                muted(description)
                    .text_size(px(12.))
                    .truncate()
                    .min_w(px(0.)),
            )
            .child(spacer())
            .when_some(percent, |r, p| r.child(figures(format!("{p}%"))))
            .child(figures(format!("{elapsed} elapsed")).text_color(rgb(MUTED)));
        let progress = column()
            .id("export-progress")
            .role(Role::ProgressIndicator)
            .aria_label(format!("{label} · {}", task.name))
            .flex_1()
            .min_w(px(0.))
            .gap(px(7.))
            .child(status)
            .when_some(percent, |c, p| {
                c.aria_min_numeric_value(0.)
                    .aria_max_numeric_value(100.)
                    .aria_numeric_value(f64::from(p))
                    .child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(rgb(BORDER))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(rgb(primary()))
                                    .w(relative(f32::from(p) / 100.)),
                            ),
                    )
            })
            .tooltip(hint(task.name.clone()));
        row()
            .h(px(if compact { 54. } else { 62. }))
            .bg(rgb(PANEL))
            .flex_shrink_0()
            .gap(px(18.))
            .child(progress)
            .when(cancellable, |r| {
                r.child(
                    action("cancel-export", "Cancel export", false)
                        .child("Cancel")
                        .tooltip(hint(format!("Cancel export of {}", task.name)))
                        .on_click(cx.listener(|app, _, _, cx| {
                            if let Some(task) = &app.exporting {
                                task.control.cancel();
                                cx.notify();
                            }
                        })),
                )
            })
    }

    pub fn export(&mut self, copy: bool, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return };
        if self.exporting.is_some()
            || self.deletion.is_some()
            || self.rename.is_some()
            || self.drag.is_some()
            || editor.trim.length() == 0
            || editor.error.is_some()
        {
            return;
        }
        let Some(info) = &editor.info else { return };
        if self
            .export_options
            .estimate(info, editor.trim.start, editor.trim.end)
            .is_none()
        {
            self.show(
                "Shorten the selection or choose a larger file size.",
                None,
                true,
                cx,
            );
            return;
        }
        #[cfg(windows)]
        let clipboard = copy.then(clipboard::sequence);
        #[cfg(not(windows))]
        let _ = copy;
        let control = Arc::new(ExportControl::default());
        let updates = match workers::export_clip(
            editor.clip.clone(),
            self.snapshot.settings.folder.clone(),
            editor.trim.start,
            editor.trim.end,
            self.export_options,
            control.clone(),
            self.clips.catalog.recording_time(&editor.clip).is_some(),
        ) {
            Ok(updates) => updates,
            Err(err) => {
                self.show(format!("Can't start the export. {err}"), None, true, cx);
                return;
            }
        };
        self.exporting = Some(ActiveExport {
            name: editor.clip.name.clone(),
            quality: self.export_options.quality,
            control,
            progress: ExportProgress::Preparing,
            started: Instant::now(),
            last_change: Instant::now(),
            copying_to_clipboard: false,
            clock: None,
        });
        self.set_export_clock(true, cx);
        self.pause_playback();
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = loop {
                match updates.recv().await {
                    Ok(Export::Progress(value)) => {
                        let _ = view.update(cx, |app, cx| {
                            if let Some(task) = &mut app.exporting {
                                task.progress = value;
                                task.last_change = Instant::now();
                                if task.clock.is_some() {
                                    cx.notify();
                                }
                            }
                        });
                    }
                    Ok(Export::Cancelled) => {
                        let _ = view.update(cx, |app, cx| {
                            app.exporting = None;
                            if app.close_when_idle && !app.saving_library {
                                cx.quit();
                            } else {
                                app.show("Export cancelled", None, false, cx);
                            }
                        });
                        return;
                    }
                    Ok(Export::Done(result)) => break result,
                    Err(_) => break Err("The export stopped unexpectedly.".to_string()),
                }
            };
            // Keep the gallery alive through an explicitly requested copy.
            // The worker only ever sees the newly published MP4.
            #[cfg(windows)]
            let copied = match (clipboard, &result) {
                (Some(sequence), Ok(workers::Output { path, .. })) => {
                    // Done may have replaced the final progress update in the
                    // queue. Hide Cancel while waiting for the shell.
                    let _ = view.update(cx, |app, cx| {
                        if let Some(task) = &mut app.exporting {
                            task.copying_to_clipboard = true;
                        }
                        cx.notify();
                    });
                    Some(clipboard::copy_paths(vec![path.clone()], sequence).await)
                }
                _ => None,
            };
            #[cfg(not(windows))]
            let copied: Option<Result<(), String>> = None;
            let copy_failed = matches!(copied, Some(Err(_)));
            let _ = view.update(cx, |app, cx| {
                app.exporting = None;
                if app.close_when_idle
                    && !app.saving_library
                    && ((result.is_ok() && !copy_failed) || !app.connected)
                {
                    if let Err(reason) = &result {
                        // The recorder has already quit. A toast would vanish
                        // before the user could see why the export failed.
                        report(&format!("Could not export the MP4.\n\n{reason}"));
                    } else if let Some(Err(reason)) = &copied {
                        report(&format!("MP4 exported.\n\n{reason}"));
                    }
                    cx.quit();
                    return;
                }
                if (result.is_err() || copy_failed) && app.connected {
                    app.close_when_idle = false;
                }
                match result {
                    Ok(workers::Output {
                        path,
                        bytes,
                        label_failed,
                    }) => {
                        let mut message = match copied {
                            Some(Ok(())) => "MP4 copied. Paste with Ctrl+V.".to_owned(),
                            Some(Err(reason)) => format!("MP4 exported. {reason}"),
                            None => "MP4 exported".to_owned(),
                        };
                        if let Some(size) = bytes {
                            message.push_str(&format!(" · {}", timeline::file_size(size)));
                        }
                        if label_failed {
                            message.push_str(" · Couldn’t save the game label or date.");
                        }
                        app.show(message, Some(path), copy_failed || label_failed, cx);
                        app.scan(cx);
                    }
                    Err(reason) => app.show(reason, None, true, cx),
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_first_report_retry_and_copy_are_distinct() {
        use ExportProgress::{Copying, Encoding};
        let start = Encoding {
            percent: 0,
            retry: false,
        };
        for (quality, label) in [
            (Quality::Av1, "Encoding AV1"),
            (Quality::Hevc, "Encoding HEVC"),
            (Quality::Compact, "Encoding H.264"),
        ] {
            assert_eq!(progress_label(quality, start), (label, None));
            assert_eq!(
                progress_label(
                    quality,
                    Encoding {
                        percent: 32,
                        retry: false
                    }
                ),
                (label, Some(32))
            );
        }
        assert_eq!(
            progress_label(Quality::Fit10, Copying(50)),
            ("Copying original", Some(50))
        );
        assert_eq!(
            progress_label(
                Quality::Fit10,
                Encoding {
                    percent: 2,
                    retry: true
                }
            ),
            ("Retrying at a lower bitrate", Some(2))
        );
    }
}
