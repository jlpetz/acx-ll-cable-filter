use super::RATE;

/// First-frame positions for the two pieces WASAPI sometimes returns from the tail of a shared capture buffer after a discontinuity.
#[derive(Default)]
pub struct CapturePosition {
    head: Option<Fragment>,
}

struct Fragment {
    raw: u64,
    qpc_hns: u64,
    frames: u32,
}

impl CapturePosition {
    /// Supply `(engine period, buffer capacity)` in frames for shared 48 kHz capture. Use `None` for other streams.
    /// A discontinuous short packet and its unflagged continuation can report the same raw position. The lengths must exactly
    /// fill the buffer's partial period, and their first-frame timestamps must place the second packet directly after the first.
    pub fn resolve(
        &mut self, raw: u64, frames: u32, qpc_hns: Option<u64>, discontinuity: bool, shared_geometry: Option<(u32, u32)>,
    ) -> u64 {
        let previous = self.head.take();
        let (Some(qpc_hns), Some((period, capacity))) = (qpc_hns, shared_geometry) else { return raw };
        if frames == 0 || frames >= period || capacity < period {
            return raw;
        }
        let tail = capacity % period;
        if frames >= tail {
            return raw;
        }
        if discontinuity {
            self.head = Some(Fragment { raw, qpc_hns, frames });
            return raw;
        }
        let Some(head) = previous else { return raw };
        if raw != head.raw || head.frames != tail - frames {
            return raw;
        }
        let Some(elapsed) = qpc_hns.checked_sub(head.qpc_hns) else { return raw };
        // Each absolute timestamp is quantized to 100 ns. Their difference can round either way.
        let duration = u64::from(head.frames) * 10_000_000;
        if (duration / RATE as u64..=duration.div_ceil(RATE as u64)).contains(&elapsed) {
            return raw.checked_add(u64::from(head.frames)).unwrap_or(raw);
        }
        raw
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARED: Option<(u32, u32)> = Some((128, 280));

    #[test]
    fn two_fragments_leave_104_missing_frames_in_both_orders() {
        let pos = 26_112;
        let stamp = 453_334;
        for (head, tail, elapsed) in [(16, 8, 3333), (16, 8, 3334), (8, 16, 1666), (8, 16, 1667)] {
            let mut track = CapturePosition::default();
            assert_eq!(track.resolve(pos, head, Some(stamp), true, SHARED), pos);
            let second = track.resolve(pos, tail, Some(stamp + elapsed), false, SHARED);
            assert_eq!(second, pos + u64::from(head));
            let next = track.resolve(pos + 128, 128, Some(stamp + 26_666), false, SHARED);
            assert_eq!(next - (second + u64::from(tail)), 104);
        }
    }

    #[test]
    fn genuine_position_or_clock_jumps_and_unconfirmed_repeats_stay_visible() {
        let pos = 25_472;
        let stamp = 320_000;
        for (raw, n, elapsed, flagged, geometry) in [
            (pos + 256, 8, Some(53_334), true, SHARED), // Nonconsecutive fragments in the same live trace.
            (pos + 16, 8, Some(3333), false, SHARED),   // A normally positioned continuation.
            (0, 8, Some(3333), false, SHARED),          // A real position reset.
            (pos, 8, Some(0), false, SHARED),
            (pos, 8, Some(3541), false, SHARED), // One frame later than expected.
            (pos, 8, Some(3333), true, SHARED),
            (pos, 8, None, false, SHARED),
            (pos, 7, Some(3333), false, SHARED),
            (pos, 8, Some(3333), false, Some((128, 256))),
            (pos, 8, Some(3333), false, None),
        ] {
            let mut track = CapturePosition::default();
            track.resolve(pos, 16, Some(stamp), true, SHARED);
            assert_eq!(track.resolve(raw, n, elapsed.map(|e| stamp + e), flagged, geometry), raw);
        }

        for (stamp, flagged) in [(None, true), (Some(stamp), false)] {
            let mut track = CapturePosition::default();
            track.resolve(pos, 16, stamp, flagged, SHARED);
            assert_eq!(track.resolve(pos, 8, Some(323_333), false, SHARED), pos);
        }
    }
}
