use std::thread;
use std::time::Duration;

use llcable_sdk::{CableInfo, Diagnostics};

use super::*;

type Open = fn(&str) -> Result<Playback, String>;
type Epoch = (&'static str, [f32; 2], u64, u64);

pub(super) fn run(source: &str, destination: &str, seconds: usize, period: &str) -> Result<(), String> {
    probe(source, destination, seconds, period, false)
}

pub(super) fn coded(source: &str, destination: &str, seconds: usize, period: &str) -> Result<(), String> {
    probe(source, destination, seconds, period, true)
}

fn probe(source: &str, destination: &str, seconds: usize, period: &str, coded: bool) -> Result<(), String> {
    let open = match period {
        "min" => Playback::open,
        "default" => Playback::open_default_period,
        _ => return Err("Select min or default for the two players.".into()),
    };
    let cables = llcable_sdk::cables().map_err(|e| e.to_string())?;
    let cable = |label: &str| cables.iter().find(|c| c.label.eq_ignore_ascii_case(label)).ok_or_else(|| format!("Unknown cable {label}."));
    let (a, b) = (cable(source)?, cable(destination)?);
    if a.id == b.id {
        return Err("The probe needs two distinct virtual cables.".into());
    }
    let port = |c: &CableInfo, role| {
        c.ports
            .iter()
            .find(|p| p.active && p.role == role)
            .map(|p| p.id.clone())
            .ok_or_else(|| format!("{} has no active {role:?}", c.label))
    };
    let players = [port(a, EndpointKind::Speakers)?, port(b, EndpointKind::Speakers)?];
    let recorder = port(b, EndpointKind::Microphone)?;
    let stats = || -> Result<[Diagnostics; 2], String> {
        let read = |id| llcable_sdk::diagnostics(id).map_err(|e| e.to_string());
        Ok([read(a.id)?, read(b.id)?])
    };
    if stats()?.iter().any(|s| s.attached || s.capture_streams != 0) {
        return Err("Close feeds and recording clients on both probe cables.".into());
    }
    let marks = Marks::new();
    let buses = if coded {
        vec![Bus { sends: vec![Send::unity(Tap::Input(1))], effects: vec![marks.witness()] }, Bus {
            sends: vec![Send { from: Tap::Input(0), gain: 0., pan: 0. }, Send::unity(Tap::Bus(0))],
            effects: vec![],
        }]
    } else {
        vec![Bus { sends: vec![Send::unity(Tap::Input(0)), Send::unity(Tap::Input(1))], effects: vec![] }]
    };
    let session = Session::start(RouteConfig {
        align_inputs: vec![],
        inputs: [a, b].iter().map(|c| format!("loopback:acx-ll-cable:{}/speakers", c.id)).collect(),
        cables: vec![b.id],
        output_buses: vec![buses.len() - 1],
        playback: vec![],
        buses,
    })?;
    let rec = record(recorder, marks.clone(), seconds)?;
    thread::sleep(Duration::from_millis(180)); // Let the first B recording client acquire its direct feed.
    let baseline = stats()?;
    let [player_a, player_b] = players;
    let mut epochs = Vec::new();
    let mut sent = None;
    if coded {
        let playing_b = streams::play_with(player_b, marks.clone(), seconds, open)?;
        // The player submits one second of silence. Place A's entire run within the middle third of B's coded signal.
        let third = Duration::from_secs_f64(seconds as f64 / 3.);
        thread::sleep(Duration::from_secs(1) + third);
        let start_a = marks.now();
        let playing_a = streams::constant_player(player_a, [0.125, -0.25], open)?;
        thread::sleep(third);
        let peak = session.snapshot().inputs[0].peak;
        playing_a.finish(true)?;
        let stop_a = marks.now();
        sent = Some(playing_b.finish(false)?.frames);
        thread::sleep(Duration::from_millis(150));
        let interval = marks.routed_interval().ok_or("No coded markers reached the routing graph.")?;
        if peak != [0.125, 0.25] || start_a <= interval.0 || stop_a >= interval.1 {
            return Err(format!("A’s playback start/stop did not occur inside B's coded audio, input A peak {peak:?}."));
        }
    } else {
        epochs = play_levels(player_a, player_b, seconds, open, &marks)?;
    }
    let end = stats()?;
    let route = session.snapshot();
    let recording = rec.finish(true)?;
    let signal = if let Some(sent) = sent {
        check_dry("B coded through A start/stop", &recording, 1., sent, true, &marks).and_then(|()| {
            if recording.frames.iter().any(|&f| f != [0.; 2] && decode(f).is_none_or(|n| n >= sent)) {
                Err("Unexpected nonzero audio outside B's coded frames.".into())
            } else {
                Ok(())
            }
        })
    } else {
        check_levels(&recording, &epochs, seconds)
    };
    let dropped = route.inputs.iter().map(|level| level.dropped_frames).collect::<Vec<_>>();
    let output = route.outputs[0];
    println!(
        "Graph input drops {dropped:?}, output drops {}, active underruns {}, startup silence {}.",
        output.dropped_frames, output.underrun_frames, output.startup_silent_frames
    );
    let mut clean = true;
    for ((cable, before), after) in [a, b].into_iter().zip(baseline).zip(end) {
        let missing_packets = before.render_lost_packets.zip(after.render_lost_packets).and_then(|(old, new)| new.checked_sub(old));
        let underruns = after.underrun_frames.checked_sub(before.underrun_frames);
        println!("Driver {}, raw playback packet losses {missing_packets:?}, active recording underrun frames {underruns:?}.", cable.label);
        clean &= missing_packets == Some(0) && underruns == Some(0);
    }
    if !clean
        || !route.running
        || route.outputs_offline[0]
        || dropped != [0, 0]
        || output.dropped_frames != 0
        || output.underrun_frames != 0
    {
        return Err(route.error.unwrap_or("The dual render-tap route failed its loss checks.".into()));
    }
    signal
}

fn play_levels(player_a: String, player_b: String, seconds: usize, open: Open, marks: &Marks) -> Result<Vec<Epoch>, String> {
    // Test each independent input on its own channel so an interruption of B while A starts or stops remains observable.
    const A: [f32; 2] = [0.125, 0.];
    const B: [f32; 2] = [0., -0.25];
    let mut epochs = Vec::new();
    let mut observe = |name, expected| {
        thread::sleep(Duration::from_millis(150)); // Outside Windows' player ramp, graph prime, and recording delivery.
        let start = marks.now();
        thread::sleep(Duration::from_millis(seconds as u64 * 200));
        epochs.push((name, expected, start, marks.now()));
    };
    observe("both stopped", [0.; 2]);
    let playing_b = streams::constant_player(player_b, B, open)?;
    observe("B only, idle master A", B);
    let playing_a = streams::constant_player(player_a, A, open)?;
    observe("A and B", [A[0], B[1]]);
    playing_a.finish(true)?;
    observe("B continues after master A stops", B);
    playing_b.finish(true)?;
    observe("tail drained", [0.; 2]);
    Ok(epochs)
}

fn check_levels(recording: &Recording, epochs: &[Epoch], seconds: usize) -> Result<(), String> {
    let mut correct = true;
    for &(name, expected, start, end) in epochs {
        let captured = recording.during(start, end);
        let exact = captured.frames.iter().filter(|&&f| f == expected).count();
        println!("{name}: {exact}/{} frames matched {expected:?}.", captured.frames.len());
        correct &= exact == captured.frames.len() && exact >= seconds * RATE * 9 / 50;
    }
    let continuous_b = recording.during(epochs[1].2, epochs[3].3);
    let interrupted = continuous_b.frames.iter().filter(|f| f[1] != epochs[1].1[1]).count();
    println!("{interrupted} interrupted B frames across A start/stop.");
    if correct && interrupted == 0 { Ok(()) } else { Err("Unexpected stereo mix in the two-cable recording.".into()) }
}
