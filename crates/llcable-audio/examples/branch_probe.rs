//! Live acceptance on virtual endpoints only. `branch_probe dry|rnnoise <source capture ID> <source playback ID> A B <seconds>`
//! sends a finite clip through the production Session and records its direct A and B outputs independently.
//! `switch` compares six alternating dry and RNNoise windows with both recording clients open. `continuity` takes the path of
//! `acx-ll-cable.exe` after the duration and temporarily disables and re-enables the designated B cable's devnode.
//! `destinations` starts with A alone, adds B ahead of A in the output list, then removes B while recording both cables.
//! Append a separate virtual playback endpoint ID and its paired recording ID to include WASAPI destination churn.
//! `monitor A B <seconds> default|min` plays to A In, captures its WASAPI monitor in the mixer and records B Out.
//! `cable-out` runs the same measurement with standalone A's recording endpoint as the mixer's source.
//! `tap` routes A In's driver tap to B while A Out carries an independent feed. `tap-mix` also checks two simultaneous
//! shared players, separate stops/restarts, and a route opened while the playback device is idle.
//! `tap-colour` inserts neutral native Voice Colour after the input witness and checks the complete delayed stereo sequence.
//! All times are host packet receipts. The input witness is a separate monitoring bus. A and B each subscribe directly to the source.
#[path = "branch_probe/continuity.rs"]
mod continuity;
#[path = "branch_probe/signal.rs"]
mod signal;
#[path = "branch_probe/streams.rs"]
mod streams;
#[path = "branch_probe/switch.rs"]
mod switch;
#[path = "branch_probe/tap_pair.rs"]
mod tap_pair;

use llcable_audio::{RouteConfig, Session};
use llcable_routing::{Bus, Effect, Send, Tap};
use llcable_sdk::{CableId, EndpointKind};
use llcable_wasapi::Playback;
use signal::{MAX_SECONDS, Marks, RATE, decode, marker_count};
use streams::{Recording, play, record};

struct Patch {
    input: String,
    ids: [CableId; 2],
    readers: [String; 2],
    marks: Marks,
}

impl Patch {
    fn new(input: &str, a: &str, b: &str) -> Result<Self, String> {
        let cables = llcable_sdk::cables().map_err(|e| e.to_string())?;
        let find = |name: &str| {
            let c = cables.iter().find(|c| c.label.eq_ignore_ascii_case(name)).ok_or_else(|| format!("Unknown cable {name}."))?;
            let port = c.ports.iter().find(|p| p.active && p.role == EndpointKind::Microphone).ok_or("Cable has no active Out.")?;
            Ok::<_, String>((c.id, port.id.clone()))
        };
        let ((a, reader_a), (b, reader_b)) = (find(a)?, find(b)?);
        Ok(Self { input: input.to_owned(), ids: [a, b], readers: [reader_a, reader_b], marks: Marks::new() })
    }

    fn config(&self, b_gain: f32, effects: Vec<Effect>) -> RouteConfig {
        let bus = |gain, effects| Bus { sends: vec![Send { from: Tap::Input(0), gain, pan: 0. }], effects };
        RouteConfig {
            align_inputs: vec![],
            inputs: vec![self.input.clone()],
            cables: self.ids.to_vec(),
            output_buses: vec![1, 2],
            playback: vec![],
            buses: vec![bus(1., vec![self.marks.witness()]), bus(1., vec![]), bus(b_gain, effects)],
        }
    }
}

fn times(name: &str, latencies: &mut [f64]) {
    if latencies.is_empty() {
        return;
    }
    latencies.sort_by(f64::total_cmp);
    let p = |pct| latencies[(latencies.len() * pct as usize).div_ceil(100).saturating_sub(1)];
    println!("{name} ({} markers, ms): median {:.3}, p95 {:.3}, p99 {:.3}, max {:.3}", latencies.len(), p(50), p(95), p(99), p(100));
}

fn check_dry(name: &str, rec: &Recording, gain: f32, sent: usize, whole_clip: bool, marks: &Marks) -> Result<(), String> {
    let mut first = None;
    let mut last: Option<usize> = None;
    let (mut exact, mut invalid, mut gaps, mut repeats, mut silence, mut pending_silence) = (0, 0, 0, 0, 0, 0);
    let (mut leading_other, mut trailing_other) = (0, 0);
    let (mut total, mut route) = (Vec::new(), Vec::new());
    let mut start = 0;
    for &(end, received) in &rec.packets {
        for &[l, r] in &rec.frames[start..end] {
            if l == 0. && r == 0. {
                if last.is_some() {
                    pending_silence += 1;
                }
                continue;
            }
            let Some(code) = decode([l / gain, r / gain]).filter(|&n| n < sent) else {
                if last.is_some() {
                    trailing_other += 1;
                } else {
                    leading_other += 1;
                }
                continue;
            };
            invalid += trailing_other;
            trailing_other = 0;
            silence += pending_silence;
            pending_silence = 0;
            exact += 1;
            first.get_or_insert(code);
            if let Some(previous) = last {
                gaps += code.saturating_sub(previous + 1);
                repeats += (previous + 1).saturating_sub(code);
            }
            last = Some(code);
            if let Some((t, r)) = marks.latency(code, received) {
                total.push(t);
                route.push(r);
            }
        }
        start = end;
    }
    println!(
        "{name} gain {gain}: {exact} exact stereo frames, first {first:?}, last {last:?}, {invalid} invalid and {silence} silent inside clip, {gaps} skipped, {repeats} repeated, other frames before/after {leading_other}/{trailing_other}, period {}.",
        rec.period
    );
    let mut ingress: Vec<_> = total.iter().zip(&route).map(|(end_to_end, from_router)| end_to_end - from_router).collect();
    times(&format!("{name} source submission to router input"), &mut ingress);
    times(&format!("{name} source submission to receipt"), &mut total);
    times(&format!("{name} router input to receipt"), &mut route);
    let enough = if whole_clip { exact == sent && first == Some(0) && last == sent.checked_sub(1) } else { exact >= RATE / 2 };
    let expected_markers = first.zip(last).map_or(0, |(f, l)| marker_count(f, l));
    if !enough || invalid + silence + gaps + repeats != 0 || route.len() != expected_markers {
        return Err(format!("{name} stereo continuity or marker coverage failed."));
    }
    Ok(())
}

fn check_rnnoise(rec: &Recording, expected_frames: usize) -> Result<(), String> {
    let mono = rec.frames.iter().all(|f| f[0].is_finite() && f[0] == f[1]);
    let active = rec.frames.iter().filter(|f| f[0].abs() > 1e-7).count();
    println!("B with RNNoise: {} frames above -140 dBFS, identical finite channels {mono}, period {}.", active, rec.period);
    if rec.frames.len() < RATE / 2 || !mono || active < expected_frames / 10 {
        return Err("B's RNNoise recording was short, silent, nonfinite or stereo.".into());
    }
    Ok(())
}

/// Match a driver deadline to the input thread's wakes and the coded part of this recording. Read the log after capture.
fn underrun_events(control: &nf_vmic::Device, previous: u64, marks: &Marks, recording: &Recording) -> Result<(), String> {
    let stats = control.stats().map_err(|e| e.to_string())?;
    let mut qpc = 0;
    let before = marks.now();
    // SAFETY: valid writable counter on Windows. Bracketing this call bounds the alignment error.
    unsafe { windows::Win32::System::Performance::QueryPerformanceCounter(&mut qpc) }.map_err(|e| e.to_string())?;
    let now = u64::midpoint(before, marks.now());
    let true_ns = |ticks: u64| i128::from(now) + (i128::from(ticks) - i128::from(qpc)) * 1_000_000_000 / i128::from(stats.qpc_frequency);
    let arrivals = marks.arrivals();
    let interval = marks.routed_interval();
    let receipt = recording.packets.first().map(|&(_, t)| t);
    let ms = |ns: i128| ns as f64 / 1e6;
    for e in stats.underrun_events().entries {
        if e.sequence <= previous || e.attach != stats.ring.attaches as u32 || e.kind != nf_vmic::protocol::EVENT_READER_UNDERRUN {
            continue;
        }
        let ns = true_ns(e.qpc);
        let i = arrivals.partition_point(|&t| i128::from(t) < ns);
        let prev = i.checked_sub(1).map(|n| ms(ns - i128::from(arrivals[n])));
        let next = arrivals.get(i).map(|&t| ms(i128::from(t) - ns));
        let clip = interval.map(|(first, last)| (ms(ns - i128::from(first)), ms(ns - i128::from(last))));
        let first_read = receipt.map(|r| ms(ns - i128::from(r)));
        println!(
            "Driver underrun {} frames at ring {:?}, input wake {i}, between router arrivals {prev:?}/{next:?} ms, \
             relative to first recorder receipt {first_read:?} ms and first/last routed markers {clip:?} ms.",
            e.frames,
            e.ring()
        );
    }
    Ok(())
}

fn cable_route(source: &str, destination: &str, seconds: usize, period: &str, mode: &str) -> Result<(), String> {
    let open = match period {
        "default" => Playback::open_default_period,
        "min" => Playback::open,
        _ => return Err("Choose default or min for the source playback period.".into()),
    };
    let cables = llcable_sdk::cables().map_err(|e| e.to_string())?;
    let find = |label: &str, role| {
        let cable = cables.iter().find(|c| c.label.eq_ignore_ascii_case(label)).ok_or_else(|| format!("Unknown cable {label}."))?;
        let port = cable.ports.iter().find(|p| p.active && p.role == role).ok_or_else(|| format!("{label} has no active {role:?}."))?;
        Ok::<_, String>((cable.id, port.id.clone()))
    };
    let (input, player) = find(source, EndpointKind::Speakers)?;
    let (output, reader) = find(destination, EndpointKind::Microphone)?;
    if input == output || llcable_sdk::diagnostics(input).map_err(|e| e.to_string())?.attached {
        return Err("Use two different cables with no feed attached to the playback source.".into());
    }
    let (selector, source_description) = match mode {
        "monitor" => (format!("wasapi-loopback:acx-ll-cable:{input}/speakers"), "In playback monitor"),
        "tap" | "tap-mix" | "tap-colour" => (format!("loopback:acx-ll-cable:{input}/speakers"), "In render tap"),
        _ => (format!("acx-ll-cable:{input}/microphone"), "Out"),
    };
    let tap = matches!(mode, "tap" | "tap-mix" | "tap-colour");
    let engineering = nf_vmic::Device::open_path(&nf_vmic::protocol::control_path(&output))
        .ok()
        .and_then(|dev| dev.stats().ok().map(|s| (dev, s.underrun_events_logged)));
    let mut marks = Marks::new();
    if engineering.is_some() {
        marks.trace_packets(seconds);
    }
    let mut effects = vec![marks.witness()];
    if mode == "tap-colour" {
        effects.push(llcable_effects::creative_voice_controlled(llcable_effects::CreativeVoice::Colour, 0., 0.)?.0);
    }
    let config = RouteConfig {
        align_inputs: vec![],
        inputs: vec![selector],
        buses: vec![Bus { sends: vec![Send::unity(Tap::Input(0))], effects }],
        cables: vec![output],
        output_buses: vec![0],
        playback: vec![],
    };
    // Start the source before the monitor's silent keepalive, so the driver's playback-to-recording loopback carries it.
    // The player's one second of initial silence gives the mixer and its verification readers time to join.
    // In monitor mode A Out can independently witness the submitted samples, even if the Windows monitor misses them.
    // When the mixer itself opens A Out exclusively, it already owns this endpoint.
    let feed = tap.then(|| streams::independent_feed(input)).transpose()?;
    let upstream = if mode != "cable-out" {
        let (_, input_mic) = find(source, EndpointKind::Microphone)?;
        Some(record(input_mic, marks.clone(), seconds.max(5))?)
    } else {
        None
    };
    if mode == "tap-mix" {
        return tap_mix(config, player, reader, marks, upstream.unwrap(), feed.unwrap(), open);
    }
    let player = streams::play_with(player, marks.clone(), seconds, open)?;
    let session = Session::start(config)?;
    let rec = record(reader, marks.clone(), seconds)?;
    let joined = marks.now();
    // The player remains active for >= 2 s. Measure the actual source period before its stop switches an idle tap to 128 frames.
    std::thread::sleep(std::time::Duration::from_millis(200));
    let active_period = session.snapshot().inputs[0].period_frames;
    let sent = player.finish(false)?;
    // Keep the recorder pulling while the graph changes from playback packets to clocked silence.
    std::thread::sleep(std::time::Duration::from_millis(150));
    let end = marks.now();
    let status = session.snapshot();
    let rec = rec.finish(true)?;
    if let Some(upstream) = upstream {
        let witness = upstream.finish(true)?;
        if tap {
            verify_independent(&witness, joined, end)?;
        } else {
            let signal_start = witness.frames.iter().position(|&f| f != [0.; 2]).unwrap_or(witness.frames.len());
            let signal_end = witness.frames.iter().rposition(|&f| f != [0.; 2]).map_or(signal_start, |i| i + 1);
            let source_signal = &witness.frames[signal_start..signal_end];
            let source_exact = source_signal.len() == sent.frames && source_signal.iter().enumerate().all(|(i, &f)| decode(f) == Some(i));
            println!(
                "Independent LLCable-{source} Out witness received the complete {}-frame stereo sequence: {source_exact}.",
                sent.frames
            );
            if !source_exact {
                return Err("Source playback failed the independent stereo witness.".into());
            }
        }
    }
    if let Some(feed) = feed {
        feed.finish(true)?;
    }
    let src = status.inputs[0];
    let dst = status.outputs[0];
    println!(
        "LLCable-{source} {source_description} -> direct LLCable-{destination} Out: {} sent, source playback period {} / target fill {}, \
         reported input period {}, recorder period {}, input position gaps {}, ring drops {}, ring underruns {}, startup silence {} frames.",
        sent.frames,
        sent.period,
        sent.fill,
        active_period,
        rec.period,
        src.dropped_frames,
        dst.dropped_frames,
        dst.underrun_frames,
        dst.startup_silent_frames
    );
    println!("Observed source packet frames at markers (frames: count): {:?}", marks.packet_sizes());
    println!("Router processed {} source frames, {} output frames.", src.frames, dst.frames);
    if let Some((control, since)) = engineering {
        underrun_events(&control, since, &marks, &rec)?;
    }
    let fidelity = check_dry(source_description, &rec, 1., sent.frames, true, &marks);
    // This probe plays exactly one coded clip surrounded by silence. A second voice, or a corrupted sample outside
    // the clip, must fail this check even if every expected marker was also received.
    if rec.frames.iter().any(|&f| f != [0.; 2] && decode(f).is_none_or(|n| n >= sent.frames)) {
        return Err("The destination received unexpected audio outside the submitted stereo codes.".into());
    }
    if !status.running || status.outputs_offline[0] || src.dropped_frames != 0 || dst.dropped_frames != 0 || dst.underrun_frames != 0 {
        return Err(status.error.unwrap_or("The cable route stopped, lost frames, or reported a run underrun.".into()));
    }
    fidelity
}

fn verify_independent(rec: &Recording, joined: u64, end: u64) -> Result<(), String> {
    let active = rec.during(joined + 100_000_000, end);
    if active.frames.len() < RATE / 2 || active.frames.iter().any(|&f| f != streams::APP_FEED) {
        return Err("A Out lost its independent feed or contained samples from A In.".into());
    }
    println!("Independent A Out received {} consecutive stereo frames of its own feed while the tap ran.", active.frames.len());
    Ok(())
}

fn tap_mix(
    config: RouteConfig, player: String, reader: String, marks: Marks, upstream: streams::Worker<Recording>, feed: streams::Worker<()>,
    open: fn(&str) -> Result<Playback, String>,
) -> Result<(), String> {
    // Each epoch has a long stable middle, away from Windows' start/stop ramp and any pending device packets.
    let mut epochs = Vec::new();
    let mut observe = |name, wanted| {
        std::thread::sleep(std::time::Duration::from_millis(150));
        let start = marks.now();
        std::thread::sleep(std::time::Duration::from_millis(250));
        epochs.push((name, wanted, start, marks.now()));
    };
    let session = Session::start(config)?;
    let b = record(reader, marks.clone(), 5)?;
    let joined = marks.now();
    const FIRST: [f32; 2] = [0.125, -0.0625];
    const SECOND: [f32; 2] = [-0.03125, 0.25];
    let sum = [FIRST[0] + SECOND[0], FIRST[1] + SECOND[1]];
    observe("idle", [0.; 2]);
    let first = streams::constant_player(player.clone(), FIRST, open)?;
    observe("first player", FIRST);
    let second = streams::constant_player(player.clone(), SECOND, open)?;
    observe("both players", sum);
    first.finish(true)?;
    observe("second player", SECOND);
    second.finish(true)?;
    observe("stopped", [0.; 2]);
    let restarted = streams::constant_player(player, FIRST, open)?;
    observe("restarted", FIRST);
    restarted.finish(true)?;
    observe("last player stopped", [0.; 2]);
    let status = session.snapshot();
    let end = marks.now();
    let rec = b.finish(true)?;
    let witness = upstream.finish(true)?;
    feed.finish(true)?;
    verify_independent(&witness, joined, end)?;
    for (name, expected, from, until) in epochs {
        let audio = rec.during(from, until);
        let matches = audio.frames.iter().filter(|&&f| f == expected).count();
        println!("{name}: {matches}/{} frames matched the expected stereo mix.", audio.frames.len());
        if audio.frames.len() < RATE / 8 || matches != audio.frames.len() {
            return Err(format!("Unexpected tap mix during {name}."));
        }
    }
    if !status.running || status.outputs_offline[0] || status.inputs[0].dropped_frames != 0 || status.outputs[0].dropped_frames != 0 {
        return Err(status.error.unwrap_or("Route stopped or lost frames while switching active players.".into()));
    }
    println!("Tap mix route reported {} active underrun frames.", status.outputs[0].underrun_frames);
    if status.outputs[0].underrun_frames != 0 {
        return Err("The mixer reported active underruns across player transitions.".into());
    }
    Ok(())
}

fn duration(text: &str) -> Result<usize, String> {
    let seconds = text.parse().map_err(|_| "Invalid duration.")?;
    if !(2..=MAX_SECONDS).contains(&seconds) {
        return Err(format!("Use 2 to {MAX_SECONDS} seconds."));
    }
    Ok(seconds)
}

fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [mode, source, destination, seconds, period] = args.as_slice()
        && matches!(mode.as_str(), "tap-pair" | "tap-pair-coded")
    {
        let probe = if mode == "tap-pair" { tap_pair::run } else { tap_pair::coded };
        return probe(source, destination, duration(seconds)?, period);
    }
    if let [mode, source, destination, seconds, period] = args.as_slice()
        && matches!(mode.as_str(), "monitor" | "cable-out" | "tap" | "tap-mix" | "tap-colour")
    {
        return cable_route(source, destination, duration(seconds)?, period, mode);
    }
    let [mode, capture, player, a, b, seconds, extra @ ..] = args.as_slice() else {
        return Err(concat!(
            "Usage: branch_probe monitor|cable-out|tap|tap-mix|tap-colour|tap-pair|tap-pair-coded <source> <destination> <seconds> default|min\n",
            "or branch_probe dry|rnnoise|switch|continuity|destinations <source capture ID> <source playback ID> <A label> ",
            "<B label> <seconds> [continuity: setup executable | destinations: external playback ID and paired capture ID]",
        )
        .into());
    };
    let seconds = duration(seconds)?;
    let patch = Patch::new(capture, a, b)?;
    if mode == "continuity" {
        let [exe] = extra else { return Err("Continuity needs the path to acx-ll-cable.exe to cycle B's device.".into()) };
        return continuity::run(patch, player, b, exe, seconds);
    }
    if mode == "destinations" {
        let output = match extra {
            [] => None,
            [render, record] => Some((render.as_str(), record.as_str())),
            _ => return Err("Destinations optionally takes a separate virtual playback ID and its paired capture ID.".into()),
        };
        return continuity::destinations(patch, player, seconds, output);
    }
    if !extra.is_empty() {
        return Err("Unexpected argument after duration.".into());
    }
    let wet = match mode.as_str() {
        "dry" => false,
        "rnnoise" => true,
        "switch" => return switch::run(patch, player, seconds),
        _ => return Err("Choose dry, rnnoise, switch, continuity or destinations.".into()),
    };
    let effects = if wet { vec![llcable_effects::noise_reduction()] } else { vec![] };
    let session = Session::start(patch.config(1., effects))?;
    let read_a = record(patch.readers[0].clone(), patch.marks.clone(), seconds)?;
    let read_b = record(patch.readers[1].clone(), patch.marks.clone(), seconds)?;
    let sent = play(player.clone(), patch.marks.clone(), seconds)?.finish(false)?;
    let status = session.snapshot();
    let (a, b) = (read_a.finish(true)?, read_b.finish(true)?);
    println!(
        "B {mode}: {} sent, source playback period {} / target fill {}, source capture period {}, A/B router drops {:?}, underrun {:?}, startup {:?}.",
        sent.frames,
        sent.period,
        sent.fill,
        status.inputs[0].period_frames,
        status.outputs.iter().map(|o| o.dropped_frames).collect::<Vec<_>>(),
        status.outputs.iter().map(|o| o.underrun_frames).collect::<Vec<_>>(),
        status.outputs.iter().map(|o| o.startup_silent_frames).collect::<Vec<_>>(),
    );
    if !status.running || status.outputs_offline.contains(&true) {
        return Err(status.error.unwrap_or("A destination went offline.".into()));
    }
    let output_a = check_dry("A", &a, 1., sent.frames, true, &patch.marks);
    let output_b = if wet { check_rnnoise(&b, sent.frames) } else { check_dry("B", &b, 1., sent.frames, true, &patch.marks) };
    output_a.and(output_b)
}
