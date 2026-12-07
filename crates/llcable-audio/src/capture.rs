use std::os::windows::io::AsRawHandle;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use llcable_sdk::RenderTap;
use llcable_wasapi::{Capture, Packet};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CancelWaitableTimer, CreateWaitableTimerExW, SetWaitableTimer, TIMER_ALL_ACCESS,
};
use windows::core::{Owned, PCWSTR};

use super::inputs::Device;
use super::{Frame, Meter};

pub(super) const IDLE_FRAMES: usize = 128;
const IDLE_PERIOD: Duration = Duration::from_nanos(2_666_667); // 128 frames at 48 kHz
const TAP_BLOCK: usize = 480; // Drain larger or coalesced device packets in bounded 10 ms slices on the same wake.

pub(super) enum Input {
    Wasapi(Capture),
    Tap { stream: RenderTap, has_audio: bool },
}

impl Input {
    pub fn open(device: &Device) -> Result<Self, String> {
        match device {
            Device::Wasapi(id) => Capture::open(id).map(Self::Wasapi).map_err(|e| format!("Could not open recording endpoint {id}: {e}")),
            Device::RenderTap(id) => RenderTap::open(*id)
                .map(|stream| Self::Tap { stream, has_audio: false })
                .map_err(|e| format!("Could not open the render tap on cable {id}: {e}")),
        }
    }

    pub fn is_tap(&self) -> bool {
        matches!(self, Self::Tap { .. })
    }

    pub fn needs_silent_clock(&self) -> bool {
        matches!(self, Self::Tap { stream, has_audio } if !*has_audio || !stream.running())
    }

    pub fn period(&self) -> usize {
        match self {
            Self::Wasapi(c) => c.info().period,
            Self::Tap { stream, .. } if stream.running() => stream.period(),
            Self::Tap { .. } => IDLE_FRAMES,
        }
    }

    pub fn capacity(&self) -> usize {
        match self {
            Self::Wasapi(c) => c.capacity(),
            Self::Tap { .. } => TAP_BLOCK,
        }
    }

    pub fn exclusive(&self) -> bool {
        matches!(self, Self::Wasapi(c) if c.info().exclusive)
    }

    pub fn event(&self) -> HANDLE {
        match self {
            Self::Wasapi(c) => c.event(),
            Self::Tap { stream, .. } => HANDLE(stream.event().as_raw_handle()),
        }
    }

    pub fn start(&self) -> Result<(), String> {
        if let Self::Wasapi(c) = self {
            c.start().map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn stop(&self) {
        if let Self::Wasapi(c) = self {
            c.stop();
        }
    }

    pub fn read(&mut self, out: &mut [Frame], meter: &Meter) -> Result<Option<Packet>, String> {
        match self {
            Self::Wasapi(c) => c.read(out).map_err(|e| e.to_string()),
            Self::Tap { stream, has_audio } => {
                let running = stream.running();
                let period = if running { stream.period() } else { IDLE_FRAMES };
                meter.period.store(period as u32, Relaxed);
                // A final packet can be larger than the idle clock quantum. Retire it in the same wake even if
                // the driver's EOS/Stop notification and its final data publication have already coalesced.
                let limit = if running { out.len().min(period) } else { out.len() };
                let packet = stream.read(&mut out[..limit]).map_err(|e| e.to_string())?;
                *has_audio = running && (*has_audio || packet.is_some());
                Ok(packet.map(|p| {
                    meter.lost.fetch_add(p.lost_frames, Relaxed);
                    Packet { frames: p.frames, position: None, discontinuity: p.lost_frames != 0 }
                }))
            }
        }
    }
}

/// A render tap has no DMA clock when nobody is playing. Clock the graph's silence and its other inputs then, without
/// opening a silent WASAPI player that would preselect the device period or interfere with exclusive playback.
pub(super) struct IdleClock {
    timer: Owned<HANDLE>,
    schedule: Schedule,
    armed: Option<Instant>,
}

struct Schedule {
    next: Instant,
}

impl Schedule {
    fn new(now: Instant) -> Self {
        Self { next: now + IDLE_PERIOD }
    }

    fn packet(&mut self, now: Instant, frames: usize, first: bool, idle: bool) {
        // While playing, a new batch establishes its own phase. A final partial packet can arrive early at Stop.
        // Append it (and coalesced slices) to the remaining time of the frames already delivered to downstream.
        let start = if first && !idle { now } else { self.next };
        self.next = start + Duration::from_nanos((frames as u64 * 1_000_000_000).div_ceil(48_000));
    }

    fn take_due(&mut self, now: Instant, capacity: usize) -> Option<usize> {
        let late = now.checked_duration_since(self.next)?;
        let periods = 1 + late.as_nanos() / IDLE_PERIOD.as_nanos();
        // Keep the original sample clock phase through scheduler jitter. Bound catch-up after a suspended process.
        self.next = now + IDLE_PERIOD - Duration::from_nanos((late.as_nanos() % IDLE_PERIOD.as_nanos()) as u64);
        Some((periods as usize).min(capacity / IDLE_FRAMES) * IDLE_FRAMES)
    }
}

impl IdleClock {
    pub fn new() -> Result<Self, String> {
        // SAFETY: an unnamed, auto-reset high-resolution timer with default security.
        let timer = unsafe { CreateWaitableTimerExW(None, PCWSTR::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0) }
            .map_err(|e| format!("Could not create the render tap's idle clock: {e}"))?;
        // SAFETY: CreateWaitableTimerExW transferred ownership of the handle.
        Ok(Self { timer: unsafe { Owned::new(timer) }, schedule: Schedule::new(Instant::now()), armed: None })
    }

    pub fn packet(&mut self, now: Instant, frames: usize, first: bool, idle: bool) {
        self.schedule.packet(now, frames, first, idle);
    }

    pub fn wait_handle(&mut self, idle: bool) -> Result<Option<HANDLE>, String> {
        if !idle {
            if self.armed.take().is_some() {
                // SAFETY: this worker is the timer's only owner.
                unsafe { CancelWaitableTimer(*self.timer) }.map_err(|e| e.to_string())?;
            }
            return Ok(None);
        }
        let next = self.schedule.next;
        if self.armed != Some(next) {
            let now = Instant::now();
            let due = -(next.saturating_duration_since(now).as_nanos().div_ceil(100).max(1) as i64);
            // SAFETY: a relative due time in 100 ns units, with no callback or periodic dispatch.
            unsafe { SetWaitableTimer(*self.timer, &due, 0, None, None, false) }.map_err(|e| e.to_string())?;
            self.armed = Some(next);
        }
        Ok(Some(*self.timer))
    }

    pub fn take_due(&mut self, capacity: usize) -> Option<usize> {
        self.schedule.take_due(Instant::now(), capacity)
    }

    pub fn timer_fired(&mut self) {
        self.armed = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_continues_the_delivered_sample_clock_through_a_partial_final_packet() {
        let now = Instant::now();
        let mut clock = Schedule::new(now);
        clock.packet(now, 480, true, false);
        clock.packet(now + Duration::from_millis(3), 144, true, true);
        assert_eq!(clock.take_due(now + Duration::from_millis(12), 480), None);
        assert_eq!(clock.take_due(now + Duration::from_millis(13), 480), Some(128));
        assert_eq!(clock.take_due(now + Duration::from_millis(14), 480), None);
    }

    #[test]
    fn late_idle_notification_catches_up_from_delivery_and_new_active_packets_reset_the_phase() {
        let now = Instant::now();
        let mut clock = Schedule::new(now);
        clock.packet(now, 128, true, false);
        // A late Stop can also carry a final partial packet. Its samples follow the earlier packet on the same timeline.
        clock.packet(now + Duration::from_millis(12), 48, true, true);
        assert_eq!(clock.take_due(now + Duration::from_millis(12), 480), Some(384));
        let resumed = now + Duration::from_secs(1);
        clock.packet(resumed, 480, true, false);
        clock.packet(resumed, 480, false, false);
        assert_eq!(clock.take_due(resumed + Duration::from_millis(19), 480), None);
        assert_eq!(clock.take_due(resumed + Duration::from_millis(20), 480), Some(128));
    }
}
