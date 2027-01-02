//! Push to talk. The microphone stays open, but only what is said while the key
//! is held goes any further.
use crate::replay::Sound;
use reclip_core::{MIC_FRAME, SAMPLE_RATE, TalkKey};

const SECOND: u64 = 10_000_000;
/// People let go a little before they finish the word.
const TAIL: u64 = SECOND / 5;
/// Avoids a click where the sound starts and ends.
const FADE: usize = SAMPLE_RATE as usize / 200;

#[derive(Default)]
pub struct Gate {
    key: Option<TalkKey>,
    open: bool,
    until: u64,
}

impl Gate {
    /// Whether to record this sound. Its edges are faded where the gate moves.
    pub fn pass(&mut self, key: Option<TalkKey>, held: bool, sound: &mut Sound) -> bool {
        if self.key != key {
            *self = Self {
                key,
                ..Default::default()
            };
        }
        if key.is_none() {
            return true;
        }
        let samples = (sound.pcm.len() / MIC_FRAME) as u64;
        let end = sound.pts + samples * SECOND / u64::from(SAMPLE_RATE);
        if held {
            self.until = end + TAIL;
            if !std::mem::replace(&mut self.open, true) {
                fade(sound.pcm.as_chunks_mut().0.iter_mut());
            }
            return true;
        }
        if !self.open || sound.pts >= self.until {
            self.open = false;
            return false;
        }
        if end >= self.until {
            self.open = false;
            fade(sound.pcm.as_chunks_mut().0.iter_mut().rev());
        }
        true
    }
}

/// From silence at the first sample to full volume.
fn fade<'a>(samples: impl ExactSizeIterator<Item = &'a mut [u8; MIC_FRAME]>) {
    let length = samples.len().min(FADE);
    for (at, sample) in samples.take(length).enumerate() {
        let value = i32::from(i16::from_le_bytes(*sample)) * at as i32 / length as i32;
        *sample = (value as i16).to_le_bytes();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKET: u64 = SECOND / 100;

    fn packet(index: u64) -> Sound {
        Sound {
            pts: 7 * SECOND + index * PACKET,
            pcm: 1000_i16.to_le_bytes().repeat(480),
        }
    }

    fn level(sound: &Sound, at: usize) -> i16 {
        i16::from_le_bytes(sound.pcm.as_chunks().0[at])
    }

    #[test]
    fn only_what_is_said_while_the_key_is_held_gets_through() {
        let key = Some("V".parse().unwrap());
        let mut gate = Gate::default();
        let mut heard = Vec::new();
        for index in 0..100 {
            let mut sound = packet(index);
            if gate.pass(key, (30..50).contains(&index), &mut sound) {
                heard.push((index, sound));
            }
        }
        // 20 packets held, and 200 ms after letting go.
        let indices: Vec<_> = heard.iter().map(|(index, _)| *index).collect();
        assert_eq!(indices, (30..70).collect::<Vec<_>>());
        let (first, last) = (&heard[0].1, &heard[39].1);
        assert_eq!((level(first, 0), level(first, 479)), (0, 1000));
        assert!(level(first, 120) < 600);
        assert_eq!((level(last, 0), level(last, 479)), (1000, 0));
        assert!(heard[1..39].iter().all(|(_, s)| s.pcm == packet(0).pcm));
    }

    #[test]
    fn talking_again_during_the_tail_has_no_gap_or_dip() {
        let key = Some("Mouse 4".parse().unwrap());
        let mut gate = Gate::default();
        let held = |index| index < 5 || (15..20).contains(&index);
        for index in 0..20 {
            let mut sound = packet(index);
            assert!(gate.pass(key, held(index), &mut sound));
            assert!(index == 0 || sound.pcm == packet(0).pcm);
        }
    }

    #[test]
    fn a_new_key_starts_closed_and_no_key_leaves_the_mic_open() {
        let (first, second) = (Some("V".parse().unwrap()), Some("B".parse().unwrap()));
        let mut gate = Gate::default();
        let mut pass = |key, held| {
            let mut sound = packet(0);
            gate.pass(key, held, &mut sound)
                .then(|| sound.pcm == packet(0).pcm)
        };
        assert_eq!(pass(None, false), Some(true));
        // No tail from before the key was chosen.
        assert_eq!(pass(first, false), None);
        assert_eq!(pass(first, true), Some(false));
        assert_eq!(pass(first, false), Some(true));
        assert_eq!(pass(second, false), None);
        assert_eq!(pass(None, false), Some(true));
    }

    #[test]
    fn packets_of_any_length_are_safe() {
        let key = Some("V".parse().unwrap());
        for bytes in [0, 1, 2, 6] {
            let mut gate = Gate::default();
            for held in [true, false, true] {
                let mut sound = Sound {
                    pts: 1,
                    pcm: vec![1; bytes],
                };
                assert!(gate.pass(key, held, &mut sound));
            }
        }
    }
}
