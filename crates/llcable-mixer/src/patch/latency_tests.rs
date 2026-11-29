//! Measure the running mixer's audio independently of any latency the effects or adapters declare.
use llcable_control::routing::Router;
use nf_core::latency::analysis::gcc_phat;
use nf_stages::synth::{Voice, speech_like};

use super::{CableId, Destination, Inventory, Kind, Plan, Settings, Source, Stage, plan, plan_reusing};

#[test]
fn adding_rnnoise_after_running_aec_matches_cold_patch_latency_and_keeps_a_continuous() {
    const RATE: usize = 48_000;
    let [a, b] = [CableId(1), CableId(2)];
    let inventory = Inventory {
        cables: Vec::new(),
        outputs: [a, b].map(|id| Destination { id: id.to_string(), name: id.to_string(), cable: Some(id) }).into(),
        sources: ["mic", "ref"].map(|s| Source { id: s.into(), label: s.into(), owner: None, channels: 2 }).into(),
    };
    let mut original = Settings::default();
    original.toggle(&a.to_string(), "mic");
    original.mixes.get_mut(&a.to_string()).unwrap().sends[0].boundary = Some(1);
    original.source_effects.insert("mic".into(), vec![Stage { key: Some("ref".into()), ..Stage::new(Kind::Aec) }]);
    let mut extended = original.clone();
    extended.source_effects.get_mut("mic").unwrap().push(Stage::new(Kind::Rnnoise));
    extended.toggle(&b.to_string(), "mic");

    // The mixer warms the audio thread once at session start so a later RNNoise edit never initializes an FFT in a callback.
    llcable_effects::prepare_voice_thread();
    let compile = |p: Plan| {
        assert_eq!(p.config.inputs, ["mic", "ref"]);
        let mut router = Router::new(RATE as u32, 191, 2, p.config.buses).unwrap();
        router.prepare_thread();
        (router, p.config.output_buses, p.channels)
    };
    let (mut running, mut live_buses, channels) = compile(plan(&original, &inventory).unwrap());
    let (mut cold, cold_buses, _) = compile(plan(&extended, &inventory).unwrap());
    let speech = speech_like(2 * RATE, Voice::LOW, 4102).samples;
    let mic: Vec<_> = speech.iter().map(|&s| [s, s]).collect();
    let silence = [[0.0; 2]; 191];
    let mut cold_b = Vec::new();
    let mut live_b = Vec::new();
    let (mut pos, mut packet) = (0, 0);
    let mut start_of_measurement = 0;
    let mut edited = false;
    while pos < mic.len() {
        if !edited && pos >= RATE / 4 {
            assert_ne!(pos % 480, 0, "edit inside the voice adapter's partial input block");
            let next = plan_reusing(&extended, &inventory, &channels).unwrap();
            assert_eq!(next.config.cables, [a, b]);
            let mut replacement = Router::new(RATE as u32, 191, 2, next.config.buses).unwrap();
            running.activate_edit(&mut replacement, &next.retained).unwrap();
            live_buses = next.config.output_buses;
            edited = true;
            // Let the live denoiser settle, then compare the same speech samples on both outputs.
            start_of_measurement = pos + RATE / 2;
        }
        let frames = [128, 83, 191, 79][packet % 4].min(mic.len() - pos);
        let input = [&mic[pos..pos + frames], &silence[..frames]];
        running.process_stereo(&input).unwrap();
        cold.process_stereo(&input).unwrap();
        let live_a = running.output(live_buses[0]).unwrap();
        let cold_a = cold.output(cold_buses[0]).unwrap();
        assert_eq!(live_a.len(), frames);
        assert_eq!(cold_a.len(), frames);
        assert!(live_a.iter().zip(cold_a).all(|(&l, &r)| l.map(f32::to_bits) == r.map(f32::to_bits)), "AEC output changed at frame {pos}");
        if edited && pos + frames > start_of_measurement {
            let offset = start_of_measurement.saturating_sub(pos);
            cold_b.extend(cold.output(cold_buses[1]).unwrap()[offset..].iter().map(|sample| sample[0]));
            live_b.extend(running.output(live_buses[1]).unwrap()[offset..].iter().map(|sample| sample[0]));
        }
        pos += frames;
        packet += 1;
    }
    let dry = &speech[start_of_measurement..];
    assert_eq!(dry.len(), live_b.len());
    let measure = |audio: &[f32]| {
        let (frames, confidence) = gcc_phat(dry, audio, 3_000, 0.75).expect("speech must correlate through AEC3 and RNNoise");
        assert!(confidence > 25.0, "ambiguous measured lag {frames:.2} frames at {confidence:.1} dB confidence");
        frames
    };
    let cold_lag = measure(&cold_b);
    let live_lag = measure(&live_b);
    eprintln!("Speech to AEC3 + RNNoise: cold {cold_lag:.2} frames, live edit {live_lag:.2} frames. A continuous for {pos} frames.");
    assert!((live_lag - cold_lag).abs() < 0.5, "live edit changed the branch latency by {:.2} frames", live_lag - cold_lag);
}
