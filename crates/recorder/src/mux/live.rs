//! Sound for a recording that is still running. Packets wait here until nothing
//! can change them any more, then go through the same mix as a replay. Times
//! count from the start of the file, in 100 ns, so a pause leaves no gap.
use std::{sync::Arc, time::Duration};

use anyhow::Result;
use reclip_core::{AppSound, RecordingMix};

use super::{AppPcm, AudioWriter, BLOCK, CursorPcm, Pcm, Samples};
use crate::{
    mic_filter::MicFilter,
    replay::{AppId, MIC_FRAME, PCM_FRAME, SAMPLE_RATE, SECOND, Sound},
};

/// Far beyond any recording, with room left for sums.
const OPEN_END: u64 = u64::MAX >> 2;

pub struct LiveAudio {
    writer: AudioWriter,
    mix: RecordingMix,
    apps: Vec<AppSound>,
}

fn frames(ticks: u64) -> u64 {
    (u128::from(ticks) * u128::from(SAMPLE_RATE)).div_ceil(u128::from(SECOND)) as u64
}

/// The part of a packet between two times, moved to an earlier position.
fn part<const FRAME: usize>(
    sound: &Arc<Sound>,
    from: u64,
    to: u64,
    earlier: u64,
) -> Option<Arc<Sound>> {
    let count = (sound.pcm.len() / FRAME) as u64;
    let first = frames(from.saturating_sub(sound.pts)).min(count);
    let last = frames(to.saturating_sub(sound.pts)).min(count);
    if first >= last {
        return None;
    }
    if first == 0 && last == count && earlier == 0 {
        return Some(sound.clone());
    }
    Some(Arc::new(Sound {
        pts: (sound.pts + first * SECOND / u64::from(SAMPLE_RATE)).saturating_sub(earlier),
        pcm: sound.pcm[first as usize * FRAME..last as usize * FRAME].to_vec(),
    }))
}

impl<const FRAME: usize> CursorPcm<FRAME> {
    /// Take a stretch out and close the gap.
    fn splice(&mut self, from: u64, to: u64) {
        let old = std::mem::take(&mut self.packets);
        for sound in &old {
            let before = part::<FRAME>(sound, 0, from, 0);
            let after = part::<FRAME>(sound, to, u64::MAX, to - from);
            self.packets.extend(before.into_iter().chain(after));
        }
    }

    fn push(&mut self, sound: Sound) {
        let ordered = self.packets.back().is_none_or(|last| last.pts < sound.pts);
        if ordered && !sound.pcm.is_empty() && sound.pcm.len().is_multiple_of(FRAME) {
            self.packets.push_back(Arc::new(sound));
        }
    }

    /// Something was recorded before this sample.
    fn waiting(&self, end: u64) -> bool {
        self.packets
            .front()
            .is_some_and(|sound| super::samples(sound.pts) < end)
    }
}

fn app_gain(apps: &[AppSound], exe: &str) -> f32 {
    let level = apps
        .iter()
        .find(|app| app.enabled && app.exe.eq_ignore_ascii_case(exe))
        .map_or(0, |app| app.level.min(RecordingMix::MAX_LEVEL));
    f32::from(level) / 100.
}

impl LiveAudio {
    /// Declare every track the settings can need. A microphone or an app may
    /// only join later. Tracks that stay unused are left out at the end.
    pub fn open(
        out: &mut impl Samples,
        mix: RecordingMix,
        apps: &[AppSound],
        separate: bool,
    ) -> Result<Self> {
        let pcm = Pcm {
            playback: CursorPcm::<PCM_FRAME>::new(&[], 0),
            mic: CursorPcm::<MIC_FRAME>::new(&[], 0),
            apps: Vec::new(),
            filter: MicFilter::new(mix.suppression, mix.gate_db),
            game_gain: f32::from(mix.game_level) / 100.,
            mic_gain: f32::from(mix.mic_level) / 100.,
        };
        Ok(Self {
            writer: AudioWriter::open(out, pcm, OPEN_END, 2, separate, true, true)?,
            mix,
            apps: apps.to_vec(),
        })
    }

    /// Continue in a new file with the sound from this time on.
    pub fn take_over(&mut self, old: &Self, from: u64) {
        let (new, old) = (&mut self.writer.pcm, &old.writer.pcm);
        new.playback.packets.clone_from(&old.playback.packets);
        new.mic.packets.clone_from(&old.mic.packets);
        for app in &old.apps {
            let mut cursor = CursorPcm::new(&[], 0);
            cursor.packets.clone_from(&app.cursor.packets);
            new.apps.push(AppPcm {
                id: app.id.clone(),
                cursor,
                gain: app.gain,
            });
        }
        self.splice(0, from);
    }

    pub fn set_levels(&mut self, mix: RecordingMix, apps: &[AppSound]) {
        let pcm = &mut self.writer.pcm;
        if (mix.suppression, mix.gate_db) != (self.mix.suppression, self.mix.gate_db) {
            pcm.filter = MicFilter::new(mix.suppression, mix.gate_db);
        }
        pcm.game_gain = f32::from(mix.game_level) / 100.;
        pcm.mic_gain = f32::from(mix.mic_level) / 100.;
        for app in &mut pcm.apps {
            app.gain = app.id.as_ref().map_or(0., |id| app_gain(apps, &id.exe));
        }
        self.mix = mix;
        self.apps = apps.to_vec();
    }

    pub fn push_game(&mut self, sound: Sound) {
        self.writer.pcm.playback.push(sound);
    }

    pub fn push_mic(&mut self, sound: Sound) {
        self.writer.pcm.mic.push(sound);
    }

    pub fn push_app(&mut self, id: AppId, sound: Sound) {
        let apps = &mut self.writer.pcm.apps;
        let index = apps.iter().position(|app| app.id.as_ref() == Some(&id));
        let index = index.unwrap_or_else(|| {
            apps.push(AppPcm {
                gain: app_gain(&self.apps, &id.exe),
                id: Some(id),
                cursor: CursorPcm::new(&[], 0),
            });
            apps.len() - 1
        });
        apps[index].cursor.push(sound);
    }

    pub fn clear_game(&mut self) {
        self.writer.pcm.playback.packets.clear();
    }

    pub fn clear_apps(&mut self) {
        self.writer.pcm.apps.clear();
    }

    pub fn clear_mic(&mut self) {
        self.writer.pcm.mic.packets.clear();
    }

    /// Forget an app, alone or inside another app's capture.
    pub fn clear_app(&mut self, exe: &str, shared: &[u32]) {
        self.writer.pcm.apps.retain(|app| {
            !app.id
                .as_ref()
                .is_some_and(|id| id.exe.eq_ignore_ascii_case(exe) || shared.contains(&id.pid))
        });
    }

    pub fn trim_app(&mut self, id: &AppId, recent: Duration) {
        let recent = (recent.as_nanos() / 100) as u64;
        for app in &mut self.writer.pcm.apps {
            if app.id.as_ref() == Some(id) {
                let packets = &mut app.cursor.packets;
                let newest = packets.back().map_or(0, |s| s.pts);
                while packets.back().is_some_and(|s| s.pts + recent >= newest) {
                    packets.pop_back();
                }
            }
        }
    }

    pub fn splice(&mut self, from: u64, to: u64) {
        let pcm = &mut self.writer.pcm;
        pcm.playback.splice(from, to);
        pcm.mic.splice(from, to);
        for app in &mut pcm.apps {
            app.cursor.splice(from, to);
        }
    }

    /// Encode everything before this sample. Returns which of game, microphone
    /// and apps contributed.
    pub fn advance(&mut self, out: &mut impl Samples, until: u64) -> Result<[bool; 3]> {
        let mut heard = [false; 3];
        while self.writer.main.encoder.samples_in() + BLOCK as u64 <= until {
            self.block(out, &mut heard)?;
        }
        let apps = &mut self.writer.pcm.apps;
        apps.retain(|app| !app.cursor.packets.is_empty());
        Ok(heard)
    }

    pub fn finish(&mut self, out: &mut impl Samples, end: u64) -> Result<[bool; 3]> {
        let mut heard = [false; 3];
        self.writer.end = end;
        while self.writer.main.encoder.samples_in() < end {
            self.block(out, &mut heard)?;
        }
        self.writer.write_until(out, end)?;
        Ok(heard)
    }

    fn block(&mut self, out: &mut impl Samples, heard: &mut [bool; 3]) -> Result<()> {
        let offset = self.writer.main.encoder.samples_in();
        let end = (offset + BLOCK as u64).min(self.writer.end);
        let pcm = &self.writer.pcm;
        heard[0] |= pcm.game_gain != 0. && pcm.playback.waiting(end);
        heard[1] |= pcm.mic_gain != 0. && pcm.mic.waiting(end);
        heard[2] |= pcm
            .apps
            .iter()
            .any(|app| app.gain != 0. && app.cursor.waiting(end));
        self.writer.write_block(out)?;
        // A source at zero volume is skipped by the mix. Its packets still
        // have to go.
        let pcm = &mut self.writer.pcm;
        let (offset, end) = (offset as i64, end as i64);
        if pcm.game_gain == 0. {
            pcm.playback.read(offset, end, |_, _| {});
        }
        if pcm.mic_gain == 0. {
            pcm.mic.read(offset, end, |_, _| {});
        }
        Ok(())
    }
}
