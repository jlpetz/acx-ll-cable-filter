//! Delay compensation belongs to a send. Subscribers to the same tap with the same delay share its history and delayed packet.
use std::collections::{HashMap, HashSet};

use super::{ActiveBus, AlignmentMode, Bus, Group, Input, RoutingError, SendMix, Tap, mix};

#[derive(Clone, Copy, Default)]
pub(super) struct Need {
    final_tap: bool,
    stages: usize,
    merge: Option<AlignmentMode>,
}

impl Need {
    fn any(self) -> bool {
        self.final_tap || self.stages > 0
    }
}

/// Identify possible reconvergences first, so simple routes and mixes of independent inputs never query effect timing.
/// Then mark the upstream taps needed to evaluate them. The regular compiler verifies all bus and stage indices.
pub(super) fn required_taps(buses: &[Bus], modes: &[AlignmentMode]) -> Vec<Need> {
    if !modes.is_empty() && modes.iter().all(|&m| m == AlignmentMode::Off) {
        return Vec::new();
    }
    let mut needs = Vec::with_capacity(buses.len());
    let mut origins = Vec::with_capacity(buses.len());
    let mut seen = HashSet::new();
    for (bus, spec) in buses.iter().enumerate() {
        seen.clear();
        let mut shared = false;
        let mut count = 0;
        for send in spec.sends.iter().filter(|s| s.gain != 0.0) {
            let origin = match send.from {
                Tap::Bus(i) | Tap::Stage(i, _) if i < bus => origins[i],
                tap => tap,
            };
            shared |= !seen.insert(origin);
            count += 1;
        }
        let origin = if seen.len() == 1 { *seen.iter().next().expect("one origin") } else { Tap::Bus(bus) };
        origins.push(origin);
        let mode = modes.get(bus).copied().unwrap_or_default();
        let merge = match mode {
            AlignmentMode::Automatic if shared => Some(mode),
            AlignmentMode::On if count > 1 => Some(mode),
            _ => None,
        };
        needs.push(Need { merge, ..Need::default() });
    }
    for (bus, spec) in buses.iter().enumerate().rev() {
        if !needs[bus].any() && needs[bus].merge.is_none() {
            continue;
        }
        for send in spec.sends.iter().filter(|s| s.gain != 0.0) {
            match send.from {
                Tap::Bus(i) if i < bus => needs[i].final_tap = true,
                Tap::Stage(i, stage) if i < bus => needs[i].stages = needs[i].stages.max(stage.saturating_add(1)),
                _ => {}
            }
        }
    }
    needs
}

/// Frames since `origin` (the input, last mixed signal or opaque effect), and since graph input when that is known.
#[derive(Clone, Copy)]
pub(super) struct Arrival {
    origin: Tap,
    frames: usize,
    absolute: Option<usize>,
}

impl Arrival {
    fn origin(origin: Tap, absolute: Option<usize>) -> Self {
        Self { origin, frames: 0, absolute }
    }

    fn delayed(self, frames: usize, fallback: Tap) -> Self {
        let absolute = self.absolute.and_then(|n| n.checked_add(frames));
        match self.frames.checked_add(frames) {
            Some(frames) => Self { frames, absolute, ..self },
            None => Self::origin(fallback, absolute),
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct RackDelay {
    // When the rack has an opaque stage, subsequent fixed delays are still known relative to its output.
    from_stage: Option<usize>,
    frames: usize,
}

pub(super) struct Timing {
    input: Arrival,
    rack_delays: Vec<RackDelay>,
    final_tap: bool,
}

impl Timing {
    fn at(&self, bus: usize, stage: Option<usize>) -> Arrival {
        let rack = match stage {
            Some(i) => self.rack_delays[i],
            None => self.rack_delays.last().copied().unwrap_or_default(),
        };
        match rack.from_stage {
            Some(i) => Arrival { origin: Tap::Stage(bus, i), frames: rack.frames, absolute: None },
            None => self.input.delayed(rack.frames, stage.map_or(Tap::Bus(bus), |i| Tap::Stage(bus, i))),
        }
    }

    pub(super) fn build(input: Arrival, need: Need, groups: &[Group], count: usize) -> Self {
        let used = if need.final_tap { count } else { need.stages.min(count) };
        Self { input, rack_delays: rack_latency(groups, used).collect(), final_tap: need.final_tap }
    }

    /// Replacement placeholders sometimes differ from the retained processors. Refuse mismatched timing before touching either
    /// running state when it would invalidate a downstream delay. An ordinary all-off graph keeps its sparse-placeholder behavior.
    pub(super) fn matches_retained(&self, running: &[Group], keep: usize) -> bool {
        if self.final_tap && self.rack_delays.len() < keep {
            return false;
        }
        let n = self.rack_delays.len().min(keep);
        rack_latency(running, n).eq(self.rack_delays[..n].iter().copied())
    }
}

/// Visit each logical stage only once, charging its whole group's packet framing once.
fn rack_latency(groups: &[Group], count: usize) -> impl Iterator<Item = RackDelay> + '_ {
    let mut base = RackDelay::default();
    let mut prior = RackDelay::default();
    groups
        .iter()
        .take_while(move |g| g.first < count)
        .flat_map(move |group| (0..group.end.min(count) - group.first).map(move |i| (group, i)))
        .map(move |(group, stage)| {
            if stage == 0 {
                base = prior;
            }
            prior = match group.processor.latency_frames(stage).and_then(|n| base.frames.checked_add(n)) {
                Some(frames) => RackDelay { frames, ..base },
                None => RackDelay { from_stage: Some(group.first + stage), frames: 0 },
            };
            prior
        })
}

pub(super) fn prepare_sends(
    bus: usize, need: Need, sends: &mut [SendMix], earlier: &[ActiveBus], delays: &mut Vec<DelayLine>, max_frames: usize,
) -> Result<Arrival, RoutingError> {
    if !need.any() && need.merge.is_none() {
        return Ok(Arrival::origin(Tap::Bus(bus), None));
    }
    let arrival = |tap| match tap {
        Tap::Input(_) => Arrival::origin(tap, Some(0)),
        Tap::Bus(i) => earlier[i].timing.at(i, None),
        Tap::Stage(i, stage) => earlier[i].timing.at(i, Some(stage)),
    };
    let mut by_origin = HashMap::new();
    let mut longest = 0;
    for send in &*sends {
        let a = arrival(send.from);
        match need.merge {
            Some(AlignmentMode::Automatic) => {
                let entry = by_origin.entry(a.origin).or_insert(0);
                *entry = a.frames.max(*entry);
            }
            Some(AlignmentMode::On) => longest = longest.max(a.absolute.ok_or(RoutingError::UnknownPathDelay { bus, tap: send.from })?),
            _ => {}
        }
    }
    let mut mix: Option<Arrival> = None;
    for send in sends {
        let a = arrival(send.from);
        let frames = match need.merge {
            Some(AlignmentMode::Automatic) => by_origin[&a.origin] - a.frames,
            Some(AlignmentMode::On) => longest - a.absolute.expect("validated path delay"),
            _ => 0,
        };
        if frames > 0 {
            let id = match delays.iter().position(|line| line.from == send.from && line.frames() == frames) {
                Some(id) => id,
                None => {
                    let id = delays.len();
                    delays.push(DelayLine::new(send.from, frames, max_frames)?);
                    id
                }
            };
            send.delay = Some(id);
        }
        let a = a.delayed(frames, send.from);
        mix = Some(match mix {
            None => a,
            Some(prev) => {
                let absolute = prev.absolute.filter(|&v| Some(v) == a.absolute);
                if (prev.origin, prev.frames) == (a.origin, a.frames) {
                    Arrival { absolute, ..prev }
                } else {
                    Arrival::origin(Tap::Bus(bus), absolute)
                }
            }
        });
    }
    Ok(mix.unwrap_or(Arrival::origin(Tap::Bus(bus), Some(0))))
}

pub(super) struct DelayLine {
    pub(super) from: Tap,
    history: Vec<[f32; 2]>,
    cursor: usize,
    pub(super) packet: Vec<[f32; 2]>,
}

impl DelayLine {
    fn new(from: Tap, frames: usize, max_frames: usize) -> Result<Self, RoutingError> {
        let stereo = |len| {
            let mut frames = Vec::new();
            frames.try_reserve_exact(len).map_err(|_| RoutingError::InvalidCapacity)?;
            frames.resize(len, [0.; 2]);
            Ok(frames)
        };
        Ok(Self { from, history: stereo(frames)?, cursor: 0, packet: stereo(max_frames)? })
    }

    pub(super) fn frames(&self) -> usize {
        self.history.len()
    }

    pub(super) fn carry_history(&mut self, from: &mut Self) {
        std::mem::swap(&mut self.history, &mut from.history);
        std::mem::swap(&mut self.cursor, &mut from.cursor);
    }

    pub(super) fn process(&mut self, input: Input<'_>) {
        let frames = input.frames();
        let mut offset = 0;
        while offset < frames {
            let n = (frames - offset).min(self.history.len() - self.cursor);
            let ring = &mut self.history[self.cursor..self.cursor + n];
            let packet = offset..offset + n;
            self.packet[packet.clone()].copy_from_slice(ring);
            let span = match input {
                Input::Stereo(s) => Input::Stereo(&s[packet]),
                Input::Mono(s) => Input::Mono(&s[packet]),
                Input::Silence(_) => Input::Silence(n),
            };
            mix::<false>(ring, span, [1.; 2]);
            self.cursor += n;
            if self.cursor == self.history.len() {
                self.cursor = 0;
            }
            offset += n;
        }
    }
}
