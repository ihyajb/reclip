//! Windows favors the active window on a busy GPU. A game that uses all of it
//! can hold the recorder's small copy and scale jobs back for seconds. Only
//! realtime priority gets past that. NVIDIA's encoder has frozen in realtime
//! with nearly full video memory, so use it only when needed, with room and
//! for a limited time. If the encoder fails in realtime, stay out of it for
//! the rest of that game.

use std::{
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc::{self, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, ensure};
use windows::{
    Wdk::Graphics::Direct3D::*,
    Win32::{
        Foundation::LUID,
        Graphics::{Direct3D11::ID3D11Device, Dxgi::IDXGIDevice},
        System::Threading::GetCurrentProcess,
    },
    core::Interface,
};

use crate::{Event, GpuPriority};

const INTEL: u32 = 0x8086;
/// Several frames at any supported rate. An idle GPU needs under 10 ms.
const HELD_BACK: Duration = Duration::from_millis(100);
/// Opening an encoder takes about 100 ms on an idle GPU.
const SLOW_SETUP: Duration = Duration::from_millis(400);
/// Percent of video memory in use. Freezes were reported around 90. Realtime
/// starts up to the first and ends above the second.
const ENOUGH_ROOM: u64 = 80;
const NEARLY_FULL: u64 = 85;
/// Each return to high can cost a few frames if the game still uses the whole
/// GPU, so the time in realtime doubles from the first to the second.
const FIRST_STAY: Duration = Duration::from_secs(60);
const LONGEST_STAY: Duration = Duration::from_secs(16 * 60);

/// The game whose recording failed in realtime. A retry starts a new capture.
static FAILED_GAME: AtomicU32 = AtomicU32::new(0);

/// `over` means that realtime has lasted long enough. `used` is in percent.
fn next(
    level: GpuPriority,
    waited: Duration,
    over: bool,
    used: impl Fn() -> Option<u64>,
) -> GpuPriority {
    match level {
        GpuPriority::High
            if waited >= HELD_BACK && used().is_some_and(|used| used <= ENOUGH_ROOM) =>
        {
            GpuPriority::Realtime
        }
        GpuPriority::Realtime if over || used().is_none_or(|used| used > NEARLY_FULL) => {
            GpuPriority::High
        }
        level => level,
    }
}

/// Percent of video memory used by all programs. DXGI only knows our own.
fn used_memory(adapter: LUID, total: u64) -> Option<u64> {
    let query = |kind, segment| {
        let mut query = D3DKMT_QUERYSTATISTICS {
            Type: kind,
            AdapterLuid: adapter,
            ..Default::default()
        };
        query.Anonymous.QuerySegment.SegmentId = segment;
        // SAFETY: the kernel fills the result for this query in place.
        let status = unsafe { D3DKMTQueryStatistics(&raw mut query) };
        status.is_ok().then_some(query.QueryResult)
    };
    // SAFETY: each query type fills the union field read here.
    unsafe {
        let segments = query(D3DKMT_QUERYSTATISTICS_ADAPTER, 0)?
            .AdapterInformation
            .NbSegments;
        let mut used = 0;
        for segment in 0..segments {
            let info = query(D3DKMT_QUERYSTATISTICS_SEGMENT, segment)?.SegmentInformation;
            // Aperture segments are system memory.
            if info.Aperture == 0 {
                used += info.BytesResident;
            }
        }
        (used * 100).checked_div(total)
    }
}

fn set(level: GpuPriority) -> Result<()> {
    let class = match level {
        GpuPriority::Normal => D3DKMT_SCHEDULINGPRIORITYCLASS_NORMAL,
        GpuPriority::High => D3DKMT_SCHEDULINGPRIORITYCLASS_HIGH,
        GpuPriority::Realtime => D3DKMT_SCHEDULINGPRIORITYCLASS_REALTIME,
    };
    let status = unsafe { D3DKMTSetProcessSchedulingPriorityClass(GetCurrentProcess(), class) };
    ensure!(status.is_ok(), "Windows refused ({:#010x})", status.0);
    Ok(())
}

/// Whether an encoder has not failed in realtime during this game.
pub(super) fn trusted(pid: u32) -> bool {
    FAILED_GAME.load(Ordering::Relaxed) != pid
}

/// Applies to the whole recorder, which does no other GPU work.
pub(super) struct Priority {
    // The scheduling API changes the entire process. Tests provide a local setter.
    apply: fn(GpuPriority) -> Result<()>,
    level: GpuPriority,
    adapter: LUID,
    memory: u64,
    pid: u32,
    since: Instant,
    stay: Duration,
}

impl Priority {
    pub fn new(device: &ID3D11Device, pid: u32, emit: &mut impl FnMut(Event)) -> Result<Self> {
        let gpu = unsafe { device.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()? };
        let mut priority = Self {
            apply: set,
            level: GpuPriority::Normal,
            adapter: gpu.AdapterLuid,
            memory: gpu.DedicatedVideoMemory as u64,
            pid,
            since: Instant::now(),
            stay: FIRST_STAY,
        };
        // OBS leaves Intel alone too.
        let level = if gpu.VendorId == INTEL {
            GpuPriority::Normal
        } else {
            GpuPriority::High
        };
        emit(priority.change(level));
        Ok(priority)
    }

    /// Opens an encoder. That can wait behind the game too and blocks this
    /// thread, so another one raises the priority if it takes long.
    pub fn open<T, E: FnMut(Event)>(
        &mut self,
        emit: &mut E,
        work: impl FnOnce(&mut E) -> Result<T>,
    ) -> Result<T> {
        // No watchdog thread or channel when we cannot raise priority.
        if self.level == GpuPriority::Normal || !trusted(self.pid) {
            return work(emit);
        }
        let (done, waiting) = mpsc::channel::<()>();
        let this = &mut *self;
        let (result, raised) = thread::scope(|scope| {
            let watch = scope.spawn(move || match waiting.recv_timeout(SLOW_SETUP) {
                Err(RecvTimeoutError::Timeout) => this.step(HELD_BACK),
                _ => None,
            });
            let result = work(emit);
            drop(done);
            (result, watch.join().ok().flatten())
        });
        if let Some(event) = raised {
            emit(event);
        }
        result.inspect_err(|_| self.failed(emit))
    }

    /// `waited` is how long the encoder has needed for a frame.
    pub fn update(&mut self, waited: Duration, emit: &mut impl FnMut(Event)) {
        if let Some(event) = self.step(waited) {
            emit(event);
        }
    }

    /// The encoder returned an error. Don't risk realtime again in this game.
    pub fn failed(&mut self, emit: &mut impl FnMut(Event)) {
        if self.level == GpuPriority::Realtime {
            FAILED_GAME.store(self.pid, Ordering::Relaxed);
            emit(self.change(GpuPriority::High));
        }
    }

    fn step(&mut self, waited: Duration) -> Option<Event> {
        if !trusted(self.pid) {
            return None;
        }
        let over = self.level == GpuPriority::Realtime && self.since.elapsed() >= self.stay;
        let level = next(self.level, waited, over, || {
            used_memory(self.adapter, self.memory)
        });
        if level == self.level {
            return None;
        }
        if level == GpuPriority::High && over {
            self.stay = (self.stay * 2).min(LONGEST_STAY);
        }
        Some(self.change(level))
    }

    fn change(&mut self, level: GpuPriority) -> Event {
        // Don't ask again for each frame if Windows refuses.
        self.level = level;
        self.since = Instant::now();
        Event::Priority(
            (self.apply)(level)
                .map(|_| level)
                .map_err(|e| format!("{e:#}")),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realtime_needs_a_held_back_encoder_and_free_memory() {
        use GpuPriority::*;
        let ms = Duration::from_millis;
        for (level, waited, over, used, expected) in [
            (High, 16, false, Some(50), High),
            (High, 150, false, Some(50), Realtime),
            (High, 150, true, Some(50), Realtime),
            (High, 150, false, Some(83), High),
            (High, 150, false, None, High),
            // It keeps the priority that made the encoder fast again.
            (Realtime, 5, false, Some(50), Realtime),
            (Realtime, 5, false, Some(83), Realtime),
            (Realtime, 5, false, Some(86), High),
            (Realtime, 5, false, None, High),
            (Realtime, 5, true, Some(50), High),
            (Normal, 500, true, Some(50), Normal),
        ] {
            assert_eq!(next(level, ms(waited), over, || used), expected);
        }
    }

    #[test]
    fn a_failure_in_realtime_rules_it_out_for_that_game() {
        let mut priority = Priority {
            apply: |level| {
                assert_eq!(level, GpuPriority::High);
                Ok(())
            },
            level: GpuPriority::High,
            adapter: LUID::default(),
            memory: 0,
            pid: 7,
            since: Instant::now(),
            stay: FIRST_STAY,
        };
        priority.failed(&mut |_| {});
        assert!(trusted(7), "It failed at high priority");
        priority.level = GpuPriority::Realtime;
        let mut events = 0;
        let result: Result<()> =
            priority.open(&mut |_| events += 1, |_| Err(anyhow::anyhow!("Stuck")));
        assert!(result.is_err());
        assert_eq!((priority.level, events), (GpuPriority::High, 1));
        assert!(!trusted(7) && trusted(8));
    }
}
