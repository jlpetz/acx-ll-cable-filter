//! The control thread prepares the destination list. At a packet boundary the audio thread moves retained
//! writers into the prepared slots and returns retired workers for the control thread to release.
use std::sync::Arc;

use llcable_routing::{AlignmentMode, Router};

use super::edits::StreamFormat;
use super::inputs::{Device, Signal};
use super::playback::External;
use super::{CableId, Meter, RouteConfig, inputs, sinks};

#[derive(Clone)]
enum Endpoint {
    Cable(Arc<sinks::Control>),
    Playback { selector: String, id: String, origin: Signal },
}

#[derive(Clone)]
pub(super) struct Destination {
    endpoint: Endpoint,
    pub meter: Arc<Meter>,
    pub send_delays: Vec<usize>,
}

impl Destination {
    pub fn cable(&self, id: CableId) -> Option<&sinks::Control> {
        match &self.endpoint {
            Endpoint::Cable(c) if c.id == id => Some(c),
            _ => None,
        }
    }

    fn playback(&self, selector: &str) -> bool {
        matches!(&self.endpoint, Endpoint::Playback { selector: known, .. } if known.eq_ignore_ascii_case(selector))
    }

    fn identity(&self) -> Signal {
        match &self.endpoint {
            Endpoint::Cable(control) => Signal::CableOut(control.id),
            Endpoint::Playback { origin, .. } => origin.clone(),
        }
    }
}

pub(super) struct Plan {
    pub destinations: Vec<Destination>,
    buses: Vec<usize>,
    retained: Vec<(usize, usize)>,
}

impl Plan {
    pub fn prepare(config: &RouteConfig, current: &[Destination], origins: &[Option<Signal>], paused: &[CableId]) -> Result<Self, String> {
        if config.cables.len() != config.output_buses.len() || config.cables.is_empty() && config.playback.is_empty() {
            return Err("Select at least one destination. Each direct cable needs one output bus.".into());
        }
        let mut destinations = Vec::with_capacity(config.cables.len() + config.playback.len());
        let mut retained = Vec::new();
        for &id in &config.cables {
            if let Some((old, c)) = current.iter().enumerate().find(|(_, c)| c.cable(id).is_some()) {
                retained.push((old, destinations.len()));
                destinations.push(c.clone());
            } else {
                let control = Arc::new(sinks::Control::new(id, !paused.contains(&id)));
                destinations.push(Destination { endpoint: Endpoint::Cable(control), meter: Arc::default(), send_delays: Vec::new() });
            }
        }
        // Use the identity of a running device even if it has disappeared since startup. Resolve only new selectors.
        let current_playback = |selector: &str| current.iter().position(|d| d.playback(selector));
        let new_selectors: Vec<_> = config.playback.iter().filter(|(s, _)| current_playback(s).is_none()).map(|(s, _)| s.clone()).collect();
        let (ids, identities) = if new_selectors.is_empty() { (vec![], vec![]) } else { inputs::resolve(&new_selectors, true)? };
        let mut resolved = ids.into_iter().zip(identities);
        for (selector, _) in &config.playback {
            if let Some(old) = current_playback(selector) {
                retained.push((old, destinations.len()));
                destinations.push(current[old].clone());
            } else {
                let (device, origin) = resolved.next().expect("each new playback selector was resolved");
                let Device::Wasapi(id) = device else { return Err("A render tap is an input.".into()) };
                // A different spelling or selector for an already-open Windows endpoint must reuse that worker.
                let found = current.iter().enumerate().find_map(|(index, d)| match &d.endpoint {
                    Endpoint::Playback { id: previous, origin, .. } if previous.eq_ignore_ascii_case(&id) => Some((index, d, origin)),
                    _ => None,
                });
                let (meter, origin) = if let Some((old, d, known_origin)) = found {
                    retained.push((old, destinations.len()));
                    (d.meter.clone(), known_origin.clone())
                } else {
                    (Arc::default(), origin.expect("every playback endpoint has a loop identity"))
                };
                destinations.push(Destination {
                    endpoint: Endpoint::Playback { selector: selector.clone(), id, origin },
                    meter,
                    send_delays: Vec::new(),
                });
            }
        }
        let targets: Vec<_> = destinations.iter().map(Destination::identity).collect();
        if targets.iter().enumerate().any(|(i, id)| targets[..i].contains(id)) {
            return Err("An endpoint is already selected as a destination. Combine its sends into one output.".into());
        }
        let buses: Vec<_> = config.output_buses.iter().copied().chain(config.playback.iter().map(|(_, bus)| *bus)).collect();
        inputs::check_loops(origins, &targets, &buses, &config.buses)?;
        Ok(Self { destinations, buses, retained })
    }

    pub fn record_alignment(&mut self, router: &Router, align_inputs: &[AlignmentMode]) {
        for (destination, &bus) in self.destinations.iter_mut().zip(&self.buses) {
            destination.send_delays.clear();
            if align_inputs.get(bus) != Some(&AlignmentMode::Off) {
                destination.send_delays.extend((0..).map_while(|send| router.send_delay_frames(bus, send)));
            }
        }
    }

    pub fn open(&self, format: &StreamFormat) -> Result<Vec<Output>, String> {
        self.destinations
            .iter()
            .zip(&self.buses)
            .enumerate()
            .map(|(i, (d, &bus))| {
                let writer = if self.retained.iter().any(|&(_, new)| new == i) {
                    None
                } else {
                    Some(match &d.endpoint {
                        Endpoint::Cable(c) => Writer::Cable(sinks::Sink::open(c, &d.meter)?),
                        Endpoint::Playback { id, .. } => {
                            Writer::Playback(External::open(id.clone(), d.meter.clone(), format.max_frames, format.period)?)
                        }
                    })
                };
                Ok(Output { bus, meter: d.meter.clone(), writer })
            })
            .collect()
    }

    pub fn commit(&self, outputs: &mut Vec<Output>, prepared: &mut Vec<Output>) {
        // Startup and edits are serialized. Targets are unique and Plan::open reserved a vacant slot for each retained writer.
        for &(old, new) in &self.retained {
            std::mem::swap(&mut outputs[old].writer, &mut prepared[new].writer);
        }
        std::mem::swap(outputs, prepared);
    }
}

enum Writer {
    Cable(sinks::Sink),
    Playback(External),
}

pub(super) struct Output {
    pub bus: usize,
    meter: Arc<Meter>,
    writer: Option<Writer>,
}

impl Output {
    pub fn write(&mut self, router: &Router) {
        let packet = router.output(self.bus).expect("output buses were validated");
        match self.writer.as_mut().expect("all active output slots have a writer") {
            Writer::Cable(c) => c.write(packet, &self.meter),
            Writer::Playback(p) => p.write(packet, &self.meter),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering::Relaxed;

    use llcable_routing::{Bus, Send, Tap};

    use super::*;

    fn route(cables: &[CableId]) -> RouteConfig {
        RouteConfig {
            align_inputs: vec![],
            inputs: vec!["mic".into()],
            cables: cables.into(),
            buses: vec![Bus { sends: vec![Send::unity(Tap::Input(0))], ..Bus::default() }],
            output_buses: vec![0; cables.len()],
            playback: Vec::new(),
        }
    }

    #[test]
    fn inserting_and_removing_direct_outputs_keeps_the_surviving_worker_and_meter() {
        let (a, b) = (CableId(1), CableId(2));
        let format = StreamFormat { max_frames: 128, period: 128, origins: vec![None] };
        // Paused attachment workers exercise the actual swap and retirement paths without accessing a driver.
        let first = Plan::prepare(&route(&[a]), &[], &format.origins, &[a]).unwrap();
        let mut live = first.open(&format).unwrap();
        let meter = first.destinations[0].meter.clone();
        meter.frames.store(8192, Relaxed);
        let both = Plan::prepare(&route(&[b, a]), &first.destinations, &format.origins, &[b]).unwrap();
        let mut prepared = both.open(&format).unwrap();
        assert!(prepared[0].writer.is_some() && prepared[1].writer.is_none());
        both.commit(&mut live, &mut prepared);
        assert!(prepared[0].writer.is_none());
        assert!(live.iter().all(|o| o.writer.is_some()));
        assert!(Arc::ptr_eq(&meter, &live[1].meter));
        assert_eq!(live[1].meter.frames.load(Relaxed), 8192);

        let last = Plan::prepare(&route(&[a]), &both.destinations, &format.origins, &[]).unwrap();
        let mut prepared = last.open(&format).unwrap();
        last.commit(&mut live, &mut prepared);
        assert!(prepared[0].writer.is_some() && prepared[1].writer.is_none());
        assert!(live[0].writer.is_some() && Arc::ptr_eq(&meter, &live[0].meter));
        assert!(!last.destinations[0].cable(a).unwrap().enabled());
    }

    #[test]
    fn live_validation_rejects_a_new_feedback_loop_and_duplicate_destination_before_opening() {
        let (a, b) = (CableId(1), CableId(2));
        let origins = [Some(Signal::CableOut(b))];
        let current = Plan::prepare(&route(&[a]), &[], &origins, &[]).unwrap().destinations;
        assert!(matches!(Plan::prepare(&route(&[a, b]), &current, &origins, &[]), Err(e) if e.contains("Feedback loop")));
        assert!(matches!(Plan::prepare(&route(&[a, a]), &current, &origins, &[]), Err(e) if e.contains("already selected")));
        assert_eq!(current.len(), 1);
        assert!(current[0].cable(a).unwrap().enabled());
    }

    #[test]
    fn published_send_delays_follow_destination_and_send_order_and_clear_on_disable() {
        use llcable_routing::{Effect, Input, PacketEffect};
        struct Delayed;
        impl PacketEffect for Delayed {
            fn latency_frames(&self, _: usize) -> Option<usize> {
                Some(24)
            }
            fn process(&mut self, _: &mut [[f32; 2]], _: Option<Input<'_>>) {}
        }

        let config = |modes| {
            let mut config = route(&[CableId(1), CableId(2)]);
            config.buses[0].effects.push(Effect::Custom(Box::new(Delayed)));
            config.buses.push(Bus { sends: vec![Send::unity(Tap::Input(0)), Send::unity(Tap::Bus(0))], effects: vec![] });
            config.output_buses = vec![1, 0];
            config.align_inputs = modes;
            config
        };
        let auto = config(vec![]);
        let mut plan = Plan::prepare(&auto, &[], &[None], &[]).unwrap();
        let router = Router::new_with_alignment_modes(48_000, 128, 1, auto.buses, &auto.align_inputs).unwrap();
        plan.record_alignment(&router, &auto.align_inputs);
        assert_eq!(plan.destinations[0].send_delays, [24, 0]);
        assert_eq!(plan.destinations[1].send_delays, [0]);

        let config = config(vec![AlignmentMode::On, AlignmentMode::Off]);
        let mut plan = Plan::prepare(&config, &plan.destinations, &[None], &[]).unwrap();
        let router = Router::new_with_alignment_modes(48_000, 128, 1, config.buses, &config.align_inputs).unwrap();
        plan.record_alignment(&router, &config.align_inputs);
        assert!(plan.destinations[0].send_delays.is_empty());
        assert_eq!(plan.destinations[1].send_delays, [0]);
    }

    #[test]
    fn moving_external_playback_keeps_its_independent_clock_and_meter_slots() {
        let speaker = |s: &str| Destination {
            endpoint: Endpoint::Playback { selector: s.into(), id: s.into(), origin: Signal::Windows(s.into()) },
            meter: Arc::default(),
            send_delays: vec![],
        };
        let current = vec![speaker("headphones"), speaker("monitor")];
        let mut config = route(&[CableId(3)]);
        config.playback = vec![("MONITOR".into(), 0), ("headphones".into(), 0)];
        let edit = Plan::prepare(&config, &current, &[None], &[]).unwrap();
        assert_eq!(edit.retained, [(1, 1), (0, 2)]);
        for &(old, new) in &edit.retained {
            assert!(Arc::ptr_eq(&current[old].meter, &edit.destinations[new].meter));
        }
    }
}
