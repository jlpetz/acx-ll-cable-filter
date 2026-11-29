use llcable_routing::{Bus, Tap};
use llcable_sdk::driver::{CableInstance, Resolved, Snapshot};
use llcable_sdk::{CableId, EndpointKind};

/// A direct feed and a tap address opposite ends of the same cable. A WASAPI playback sink can also reach
/// the recording side through the driver's passive loopback when the direct feed is absent or paused.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Signal {
    CableIn(CableId),
    CableOut(CableId),
    Windows(String),
}

impl Signal {
    fn hears(&self, sink: &Signal) -> bool {
        self == sink || matches!((self, sink), (Self::CableOut(out), Self::CableIn(input)) if out == input)
    }
}

impl std::fmt::Display for Signal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CableIn(c) => write!(f, "{c} In"),
            Self::CableOut(c) => write!(f, "{c} Out"),
            Self::Windows(id) => f.write_str(id),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Device {
    Wasapi(String),
    RenderTap(CableId),
}

impl Device {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Wasapi(a), Self::Wasapi(b)) => a.eq_ignore_ascii_case(b),
            _ => self == other,
        }
    }
}

pub(super) fn resolve(selectors: &[String], playback: bool) -> Result<(Vec<Device>, Vec<Option<Signal>>), String> {
    let inventory = Snapshot::read().map_err(|e| e.to_string())?;
    resolve_with(&inventory, selectors, playback)
}

fn resolve_with(inventory: &Snapshot, selectors: &[String], playback: bool) -> Result<(Vec<Device>, Vec<Option<Signal>>), String> {
    let mut devices: Vec<Device> = Vec::new();
    let mut origins = Vec::new();
    for selector in selectors {
        let wasapi_only = selector.strip_prefix("wasapi-loopback:");
        let loopback = wasapi_only.or_else(|| selector.strip_prefix("loopback:"));
        if playback && loopback.is_some() {
            return Err("A playback destination cannot be a loopback recording selection.".into());
        }
        let render = playback || loopback.is_some();
        let selector = loopback.unwrap_or(selector);
        let (id, cable) = if let Some(port) = selector.strip_prefix("acx-ll-cable:") {
            let (id, role) = port.split_once('/').ok_or("Invalid cable endpoint selection.")?;
            let id = id.parse().map_err(|_| "Invalid cable identity.")?;
            let role = EndpointKind::from_arg(role)
                .filter(|role| role.is_render() == render)
                .ok_or("Select a recording endpoint or playback monitor.")?;
            match inventory.resolve(id, role) {
                Resolved::Endpoint(p) if p.state.arg() == "active" => (p.id, Some(id)),
                Resolved::Endpoint(p) => return Err(format!("{} is {}.", p.name, p.state.arg())),
                Resolved::None(e) => return Err(e.to_string()),
            }
        } else if let Some(p) = inventory.endpoints.iter().find(|p| p.id.eq_ignore_ascii_case(selector)) {
            if p.kind.is_render() != render || p.state.arg() != "active" {
                return Err("Select an active endpoint with the requested direction.".into());
            }
            (p.id.clone(), CableInstance::parse(&p.instance_id).map(|c| c.id))
        } else {
            (selector.to_owned(), None)
        };
        let origin = match cable {
            Some(id) if render => Some(Signal::CableIn(id)),
            Some(id) => Some(Signal::CableOut(id)),
            None if render => Some(Signal::Windows(id.to_ascii_lowercase())),
            None => None,
        };
        let device = match (loopback, cable, wasapi_only) {
            (Some(_), Some(c), None) => Device::RenderTap(c),
            (Some(_), _, _) => Device::Wasapi(format!("loopback:{id}")),
            _ => Device::Wasapi(id),
        };
        if devices.iter().any(|s| s.same(&device)) {
            return Err("An endpoint is selected twice. Use one source or destination with multiple sends.".into());
        }
        devices.push(device);
        origins.push(origin);
    }
    Ok((devices, origins))
}

/// Include indirect sends and sidechain keys. Reading cable A and feeding another one is fine until a path closes the loop.
pub(super) fn check_loops(inputs: &[Option<Signal>], targets: &[Signal], outputs: &[usize], buses: &[Bus]) -> Result<(), String> {
    let mut origins: Vec<(Vec<Signal>, Vec<Vec<Signal>>)> = Vec::new();
    for bus in buses {
        let mut upstream = Vec::new();
        let append = |upstream: &mut Vec<Signal>, tap| -> Result<(), String> {
            match tap {
                Tap::Input(i) => upstream.extend(inputs.get(i).ok_or("A send references a missing source.")?.iter().cloned()),
                Tap::Bus(i) => upstream.extend(origins.get(i).ok_or("A send references a later or missing bus.")?.0.iter().cloned()),
                Tap::Stage(i, stage) => {
                    let prefix = origins.get(i).and_then(|(_, stages)| stages.get(stage)).ok_or("A send references a missing stage.")?;
                    upstream.extend(prefix.iter().cloned());
                }
            }
            upstream.sort_unstable();
            upstream.dedup();
            Ok(())
        };
        for send in &bus.sends {
            append(&mut upstream, send.from)?;
        }
        let mut stages = Vec::new();
        for stage in bus.active_effects() {
            if let Some(key) = stage.key() {
                append(&mut upstream, key)?;
            }
            stages.push(upstream.clone());
        }
        origins.push((upstream, stages));
    }
    let mut reachable = vec![vec![false; targets.len()]; targets.len()];
    for (i, &bus) in outputs.iter().enumerate() {
        let (upstream, _) = origins.get(bus).ok_or("A cable references a missing bus.")?;
        for (j, cable) in targets.iter().enumerate() {
            reachable[i][j] = upstream.iter().any(|s| s.hears(cable));
        }
    }
    for k in 0..targets.len() {
        for i in 0..targets.len() {
            for j in 0..targets.len() {
                reachable[i][j] |= reachable[i][k] && reachable[k][j];
            }
        }
    }
    if let Some(i) = (0..targets.len()).find(|&i| reachable[i][i]) {
        return Err(format!(
            "Feedback loop: destination {} feeds its own output through this patch. Change a source or destination.",
            targets[i]
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use llcable_routing::{Effect, Send};
    use nf_vmic::identity::Label;
    use nf_vmic::setup::endpoints::{Endpoint, State};

    use super::*;

    #[test]
    fn cable_render_monitors_use_the_tap_but_external_and_forced_windows_monitors_use_wasapi() {
        let c = CableInstance { id: CableId(1), label: Label::a(), n: 1 };
        let mut snapshot = Snapshot::default();
        snapshot.endpoints.push(Endpoint {
            id: "render".into(),
            instance_id: c.instance_id(),
            name: "A In".into(),
            state: State::Active,
            kind: EndpointKind::Speakers,
        });
        let sources = ["loopback:render", "wasapi-loopback:render", "loopback:headphones"].map(String::from);
        let (devices, origins) = resolve_with(&snapshot, &sources, false).unwrap();
        assert_eq!(devices, [
            Device::RenderTap(c.id),
            Device::Wasapi("loopback:render".into()),
            Device::Wasapi("loopback:headphones".into())
        ]);
        assert_eq!(origins, [Some(Signal::CableIn(c.id)), Some(Signal::CableIn(c.id)), Some(Signal::Windows("headphones".into()))]);
        snapshot.endpoints[0].state = State::Disabled;
        assert!(resolve_with(&snapshot, &sources, false).is_err());
    }

    #[test]
    fn tapping_in_for_the_same_direct_out_is_safe_but_a_return_to_playback_is_a_cycle() {
        let id = CableId(1);
        let (tap, mic) = (Signal::CableIn(id), Signal::CableOut(id));
        let buses = [0, 1].map(|i| Bus { sends: vec![Send::unity(Tap::Input(i))], ..Default::default() });
        assert!(check_loops(&[Some(tap.clone())], std::slice::from_ref(&mic), &[0], &buses[..1]).is_ok());
        assert!(check_loops(&[Some(tap.clone()), Some(mic.clone())], &[mic, tap], &[0, 1], &buses).is_err());
    }

    #[test]
    fn cross_cable_routes_may_chain_but_must_not_feed_back() {
        let a = Signal::CableOut(CableId(1));
        let b = Signal::CableOut(CableId(2));
        let buses: Vec<_> = [0, 1].map(|i| Bus { sends: vec![Send::unity(Tap::Input(i))], ..Bus::default() }).into();
        assert!(check_loops(&[Some(a.clone()), None], &[b.clone(), a.clone()], &[0, 1], &buses).is_ok());
        assert!(check_loops(&[Some(a.clone()), Some(b.clone())], &[b, a.clone()], &[0, 1], &buses).is_err());
        assert!(check_loops(&[Some(a.clone()), None], &[a], &[0], &buses).is_err());
    }

    #[test]
    fn a_stage_tap_only_inherits_the_sidechain_of_effects_already_applied() {
        let a = Signal::CableOut(CableId(1));
        let b = Signal::CableOut(CableId(2));
        let bus = Bus {
            sends: vec![Send::unity(Tap::Input(0))],
            effects: vec![Effect::Gain(0.5), Effect::Duck { key: Tap::Input(1), settings: Default::default() }],
        };
        let mut buses = [bus, Bus { sends: vec![Send::unity(Tap::Stage(0, 0))], effects: vec![] }];
        assert!(check_loops(&[None, Some(a.clone())], &[a.clone(), b.clone()], &[1, 0], &buses).is_ok());
        buses[1].sends[0].from = Tap::Stage(0, 1);
        assert!(check_loops(&[None, Some(a.clone())], &[a.clone(), b.clone()], &[1, 0], &buses).is_err());
    }
}
