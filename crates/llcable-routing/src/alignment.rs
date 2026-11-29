//! Delay compensation belongs to a send. Subscribers to the same tap with the same delay share its history and delayed packet.
use super::{ActiveBus, Bus, Group, Input, RoutingError, SendMix, Tap, mix};

#[derive(Clone, Copy, Default)]
pub(super) struct Need {
    final_tap: bool,
    stages: usize,
}

impl Need {
    fn any(self) -> bool {
        self.final_tap || self.stages > 0
    }
}

/// Only query the stages needed for an aligned outgoing send. In particular an unknown effect on a sibling output or after a
/// subscribed intermediate stage never interferes with the mix. Bus and stage indices are validated by the ordinary compiler.
pub(super) fn required_taps(buses: &[Bus], align: &[bool]) -> Vec<Need> {
    if !align.contains(&true) {
        return Vec::new();
    }
    let mut needs = vec![Need::default(); buses.len()];
    for (bus, spec) in buses.iter().enumerate().rev() {
        let audible = spec.sends.iter().filter(|s| s.gain != 0.0);
        if !needs[bus].any() && !(align[bus] && audible.clone().take(2).count() == 2) {
            continue;
        }
        for send in audible {
            match send.from {
                Tap::Bus(i) if i < bus => needs[i].final_tap = true,
                Tap::Stage(i, stage) if i < bus => needs[i].stages = needs[i].stages.max(stage.saturating_add(1)),
                _ => {}
            }
        }
    }
    needs
}

#[derive(Default)]
pub(super) struct Timing {
    input_delay: Option<usize>,
    rack_delays: Vec<Option<usize>>,
    final_tap: bool,
}

impl Timing {
    fn at(&self, stage: Option<usize>) -> Option<usize> {
        let rack = match stage {
            Some(i) => self.rack_delays[i],
            None => self.rack_delays.last().copied().unwrap_or(Some(0)),
        };
        self.input_delay?.checked_add(rack?)
    }

    pub(super) fn build(input_delay: Option<usize>, need: Need, groups: &[Group], count: usize) -> Self {
        let used = if need.final_tap { count } else { need.stages.min(count) };
        Self { input_delay, rack_delays: rack_latency(groups, used).collect(), final_tap: need.final_tap }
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
fn rack_latency(groups: &[Group], count: usize) -> impl Iterator<Item = Option<usize>> + '_ {
    let mut base = Some(0usize);
    let mut prior = Some(0usize);
    groups
        .iter()
        .take_while(move |g| g.first < count)
        .flat_map(move |group| (0..group.end.min(count) - group.first).map(move |i| (group, i)))
        .map(move |(group, stage)| {
            if stage == 0 {
                base = prior;
            }
            prior = base.and_then(|frames| frames.checked_add(group.processor.latency_frames(stage)?));
            prior
        })
}

pub(super) fn prepare_sends(
    bus: usize, align: bool, need: Need, sends: &mut [SendMix], earlier: &[ActiveBus], delays: &mut Vec<DelayLine>, max_frames: usize,
) -> Result<Option<usize>, RoutingError> {
    if !need.any() && !(align && sends.len() > 1) {
        return Ok(None);
    }
    let tap_delay = |tap| match tap {
        Tap::Input(_) => Some(0),
        Tap::Bus(i) => earlier[i].timing.at(None),
        Tap::Stage(i, stage) => earlier[i].timing.at(Some(stage)),
    };
    let input_delay = if align && sends.len() > 1 {
        let mut longest = 0;
        for send in &*sends {
            let delay = tap_delay(send.from).ok_or(RoutingError::UnknownPathDelay { bus, tap: send.from })?;
            longest = longest.max(delay);
        }
        for send in sends {
            let frames = longest - tap_delay(send.from).expect("validated path delay");
            if frames > 0 {
                let id = match delays.iter().position(|line| line.from == send.from && line.history.len() == frames) {
                    Some(id) => id,
                    None => {
                        let id = delays.len();
                        delays.push(DelayLine::new(send.from, frames, max_frames)?);
                        id
                    }
                };
                send.delay = Some(id);
            }
        }
        Some(longest)
    } else {
        let mut arrivals = sends.iter().map(|s| tap_delay(s.from));
        let first = arrivals.next().unwrap_or(Some(0));
        // An uncompensated mix of differently timed signals has no single frame position downstream.
        if arrivals.all(|next| next == first) { first } else { None }
    };
    Ok(input_delay)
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
