//! One cancellable audio reader for the gallery. Cache only the small peak
//! arrays, never a media reader or decoded PCM. A scrub needs no new work.
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use async_channel::{Receiver, bounded};
use gpui::{Bounds, Context, Div, canvas, div, fill, point, prelude::*, px, rgb, size};
use reclip_core::library::Clip;
use reclip_media::{Info, TrackMix, waveform};

use crate::{
    Gallery,
    editor::Editor,
    preview_cache::{self, Cache},
    theme::*,
    timeline::View,
};

// Up to 4 KiB of peaks for a replay and 64 KiB for a long recording.
const LIMIT: usize = 24;
type Peaks = Arc<[u8]>;

#[derive(Clone, PartialEq, Eq)]
struct Key {
    clip: Clip,
    mix: TrackMix,
}

struct Running {
    key: Key,
    cancel: Arc<AtomicBool>,
    closed: Receiver<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(super) struct Waveforms {
    pub hidden: bool,
    cache: Cache,
    wanted: Option<(Key, Info)>,
    active: Option<Running>,
    // A failed read is retried only on explicit refresh.
    recent: VecDeque<(Key, Option<Peaks>)>,
}

impl Waveforms {
    pub fn new(cache: Cache) -> Self {
        Self {
            cache,
            ..Self::default()
        }
    }

    pub fn retain_clips(&mut self, files: &[Clip]) {
        self.recent.retain(|(key, _)| files.contains(&key.clip));
    }

    pub fn retry_failed(&mut self) {
        self.recent.retain(|(_, data)| data.is_some());
    }

    pub fn closing(&self, clip: &Clip) -> Option<Receiver<()>> {
        self.active
            .as_ref()
            .filter(|job| &job.key.clip == clip)
            .map(|job| job.closed.clone())
    }

    pub fn request(&mut self, editor: Option<&Editor>, cx: &mut Context<Gallery>) {
        self.wanted = editor.filter(|_| !self.hidden).and_then(|e| {
            let info = e.info.as_ref()?;
            (info.has_audio() && e.error.is_none()).then(|| {
                (
                    Key {
                        clip: e.clip.clone(),
                        mix: e.mix,
                    },
                    info.clone(),
                )
            })
        });
        self.schedule(cx);
    }

    fn remember(&mut self, key: Key, data: Option<Peaks>) {
        self.recent.push_front((key, data));
        self.recent.truncate(LIMIT);
    }

    fn next_job(&mut self) -> Option<(Key, Info)> {
        if let Some(job) = &self.active {
            if self.wanted.as_ref().is_none_or(|(k, _)| k != &job.key) {
                job.cancel.store(true, Ordering::Relaxed);
            }
            // The current reader will start the latest request after closing.
            return None;
        }
        let (key, info) = self.wanted.as_ref()?;
        if let Some(index) = self.recent.iter().position(|(k, _)| k == key) {
            if index != 0 {
                let item = self.recent.remove(index).unwrap();
                self.recent.push_front(item);
            }
            return None;
        }
        Some((key.clone(), info.clone()))
    }

    fn accept(&mut self, data: Option<Peaks>) {
        if let Some(job) = self.active.take()
            && !job.cancel.load(Ordering::Relaxed)
            && self.wanted.as_ref().is_some_and(|(k, _)| k == &job.key)
        {
            self.remember(job.key.clone(), data);
        }
    }

    fn schedule(&mut self, cx: &mut Context<Gallery>) {
        let Some((key, info)) = self.next_job() else {
            return;
        };
        let cache = self.cache.clone();
        let clip = key.clip.clone();
        let mix = key.mix;
        let cancel = Arc::new(AtomicBool::new(false));
        let stopped = cancel.clone();
        let (guard, closed) = bounded(1);
        let (tx, rx) = bounded(1);
        // A short-lived worker owns the platform apartment. At most one
        // analysis is running even when rapidly switching clips or mixes.
        let result = thread::Builder::new()
            .name("clip-waveform".into())
            .spawn(move || {
                preview_cache::lower_priority();
                let entry = cache.entry(&clip);
                let cancelled = || stopped.load(Ordering::Relaxed);
                let data = entry
                    .peaks(info.duration_ms, mix)
                    .or_else(|| {
                        let peaks = waveform(&clip.path, &info, mix, cancelled).ok()??;
                        if !cancelled() {
                            entry.save_peaks(info.duration_ms, mix, &peaks);
                        }
                        Some(peaks)
                    })
                    .map(Peaks::from);
                drop(guard);
                let _ = tx.try_send(data);
            });
        if result.is_err() {
            self.remember(key, None);
            return;
        }
        self.active = Some(Running {
            key,
            cancel,
            closed,
        });
        cx.spawn(async move |view, cx| {
            let data = rx.recv().await.ok().flatten();
            let _ = view.update(cx, |app, cx| {
                app.waveforms.accept(data);
                app.waveforms.schedule(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn lane(&self, height: f32, view: View, duration: u64) -> Div {
        let current = self
            .wanted
            .as_ref()
            .and_then(|(key, _)| self.recent.iter().find(|(k, _)| k == key));
        let lane = div().h(px(height)).w_full().flex_shrink_0().bg(rgb(WELL));
        let Some((_, data)) = current else {
            return lane.flex().items_center().child(rule());
        };
        let Some(peaks) = data.clone() else {
            return lane
                .flex()
                .items_center()
                .justify_center()
                .child(muted("Waveform unavailable").text_size(px(11.)));
        };
        lane.child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let width = f32::from(bounds.size.width);
                    let height = f32::from(bounds.size.height);
                    let peaks = shown(&peaks, view, duration);
                    let bars = ((width / 3.).floor() as usize).clamp(1, peaks.len().max(1));
                    let pitch = width / bars as f32;
                    let center = (height * 0.5).floor();
                    let color = rgb(0xb8b8b8);
                    window.paint_quad(fill(
                        Bounds::new(
                            bounds.origin + point(px(0.), px(center)),
                            size(bounds.size.width, px(1.)),
                        ),
                        rgb(0x777777),
                    ));
                    for i in 0..bars {
                        let peak = column_peak(peaks, i, bars);
                        if peak == 0 {
                            continue;
                        }
                        let h = ((peak as f32 / 255.).sqrt() * (center - 2.))
                            .round()
                            .max(1.);
                        let x = (i as f32 * pitch).round();
                        let end = ((i + 1) as f32 * pitch).round();
                        window.paint_quad(fill(
                            Bounds::new(
                                bounds.origin + point(px(x), px(center - h)),
                                size(px((end - x - 1.).max(1.)), px(2. * h + 1.)),
                            ),
                            color,
                        ));
                    }
                },
            )
            .size_full(),
        )
    }
}

/// The peaks inside the visible part of the timeline.
fn shown(peaks: &[u8], view: View, duration: u64) -> &[u8] {
    let index = |ms: u64| (ms as u128 * peaks.len() as u128 / u128::from(duration.max(1))) as usize;
    let end = index(view.to).clamp(1.min(peaks.len()), peaks.len());
    &peaks[index(view.from).min(end.saturating_sub(1))..end]
}

// Preserve short transients even when the entire replay fits in a narrow
// editor. Integer boundaries cover every bin exactly once at any scale.
fn column_peak(peaks: &[u8], index: usize, columns: usize) -> u8 {
    let start = index * peaks.len() / columns;
    let end = (index + 1) * peaks.len() / columns;
    peaks[start..end].iter().copied().max().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(index: usize) -> (Key, Info) {
        let name = format!("Clip {index}");
        let clip = Clip {
            path: name.clone().into(),
            name,
            modified: std::time::SystemTime::UNIX_EPOCH,
            bytes: 500,
            identity: None,
        };
        let info = Info {
            duration_ms: 30000,
            width: 1280,
            height: 720,
            fps: 60.,
            bytes: 500,
            audio_tracks: 3,
            split_audio: true,
        };
        (
            Key {
                clip,
                mix: TrackMix::default(),
            },
            info,
        )
    }

    #[test]
    fn switching_mix_cancels_the_old_reader_and_ignores_a_late_result() {
        let (first, info) = target(1);
        let mut game = first.clone();
        game.mix.mic = 0;
        let (guard, closed) = bounded(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let mut waves = Waveforms {
            active: Some(Running {
                key: first.clone(),
                cancel: cancel.clone(),
                closed,
            }),
            wanted: Some((game.clone(), info.clone())),
            ..Default::default()
        };
        assert!(waves.next_job().is_none());
        assert!(cancel.load(Ordering::Relaxed));
        let wait = waves.closing(&first.clip).unwrap();
        assert!(!wait.is_closed());
        drop(guard);
        assert!(wait.is_closed());
        waves.accept(Some(Arc::from([255])));
        assert!(waves.recent.is_empty());
        let (next, _) = waves.next_job().unwrap();
        assert!(next == game);
        waves.remember(next, Some(Arc::from([0])));
        assert!(waves.next_job().is_none());
        waves.wanted = Some((first, info));
        assert!(waves.next_job().is_some());
    }

    #[test]
    fn cached_peaks_are_bounded_and_invalidated_by_a_replaced_clip() {
        let mut waves = Waveforms::default();
        for i in 0..LIMIT {
            waves.remember(target(i).0, Some(Arc::from([23])));
        }
        waves.wanted = Some(target(0));
        assert!(waves.next_job().is_none());
        waves.remember(target(LIMIT).0, None);
        assert_eq!(waves.recent.len(), LIMIT);
        assert!(waves.next_job().is_none());
        waves.wanted = Some(target(1));
        assert!(waves.next_job().is_some());
        waves.wanted = Some(target(LIMIT));
        assert!(waves.next_job().is_none());
        waves.retry_failed();
        assert!(waves.next_job().is_some());
        let mut replaced = target(0).0.clip;
        replaced.bytes += 1;
        waves.retain_clips(&[replaced]);
        assert!(waves.recent.is_empty());
    }

    #[test]
    fn a_closer_view_reads_only_its_own_peaks() {
        let peaks: Vec<u8> = (0..100).collect();
        let view = |from, to| View { from, to };
        assert_eq!(shown(&peaks, view(0, 1000), 1000), peaks);
        assert_eq!(shown(&peaks, view(200, 400), 1000), &peaks[20..40]);
        assert_eq!(shown(&peaks, view(995, 1000), 1000), [99]);
        assert_eq!(shown(&peaks, view(501, 502), 1000), [49]);
        assert_eq!(shown(&peaks, view(0, 0), 0), [0]);
        assert!(shown(&[], view(0, 1000), 1000).is_empty());
    }

    #[test]
    fn downsampling_keeps_short_peaks_at_both_edges_and_in_the_middle() {
        let mut bins = vec![0; reclip_media::WAVEFORM_BINS];
        bins[0] = 212;
        bins[2048] = 155;
        *bins.last_mut().unwrap() = 95;
        for n in [41, 213, 589, 1280] {
            let peaks: Vec<_> = (0..n)
                .map(|i| column_peak(&bins, i, n))
                .filter(|n| *n > 0)
                .collect();
            assert_eq!(peaks, [212, 155, 95]);
        }
        assert_eq!(column_peak(&[], 0, 1), 0);
    }
}
