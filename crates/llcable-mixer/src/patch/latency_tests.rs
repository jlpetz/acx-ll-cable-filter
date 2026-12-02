//! Measure the running mixer's audio independently of any latency the effects or adapters declare.
use llcable_control::routing::{AlignmentMode, Router};
use nf_core::latency::analysis::gcc_phat;
use nf_stages::synth::{Voice, speech_like};

use super::{CableId, Destination, Inventory, Kind, Plan, Settings, Source, Stage, plan, plan_reusing};

#[test]
fn native_voice_edits_keep_stereo_history_and_compensation_on_the_dry_send() {
    use llcable_control::routing::Effect;
    use llcable_effects::{CREATIVE_VOICE_DELAY_FRAMES, CreativeVoice, creative_voice_controlled};

    let inv = super::tests::inventory();
    let [wet, mix] = [1, 2].map(|n| CableId(n).to_string());
    const PACKET: usize = 137;
    for (kind, mode) in [(Kind::VoiceColour, CreativeVoice::Colour), (Kind::Scream, CreativeVoice::Scream)] {
        let mut settings = Settings::default();
        settings.toggle(&wet, "mic");
        settings.toggle(&mix, "out1");
        settings.toggle(&mix, "mic");
        settings.mixes.get_mut(&mix).unwrap().sends[1].after_effects = false;
        let stage = Stage::new(kind);
        let [x, y] = stage.creative_axes();
        let (Effect::Custom(mut reference), handle) = creative_voice_controlled(mode, x, y).unwrap() else { unreachable!() };
        settings.mixes.get_mut(&wet).unwrap().effects = vec![stage];
        let initial = plan(&settings, &inv).unwrap();
        let [a, b] = initial.config.output_buses[..] else { panic!("two outputs") };
        let mut graph = Router::new_with_alignment_modes(48_000, PACKET, 1, initial.config.buses, &initial.config.align_inputs).unwrap();
        graph.prepare_thread();
        let signal: Vec<_> = (0..8500).map(|i| [((i * 13 % 113) as f32) / 512.0, ((i * 17 % 173) as f32) / 512.0]).collect();
        for (p, input) in signal.chunks(PACKET).enumerate() {
            if p == 19 {
                settings.mixes.get_mut(&wet).unwrap().effects[0].axes = Some([0.4, 0.8]);
                let edit = plan_reusing(&settings, &inv, &initial.channels).unwrap();
                assert_eq!(edit.parameters.len(), 1);
                let mut replacement =
                    Router::new_with_alignment_modes(48_000, PACKET, 1, edit.config.buses, &edit.config.align_inputs).unwrap();
                graph.activate_edit(&mut replacement, &edit.retained).unwrap();
                for change in edit.parameters {
                    change.apply();
                }
                handle.set(0.4, 0.8);
            }
            graph.process_stereo(&[input]).unwrap();
            let mut expected = input.to_vec();
            reference.process(&mut expected, None);
            assert_eq!(graph.output(a).unwrap(), expected);
            let sum = graph.output(b).unwrap();
            for (offset, &frame) in sum.iter().enumerate() {
                let dry_frame = (p * PACKET + offset).checked_sub(CREATIVE_VOICE_DELAY_FRAMES).map_or([0.; 2], |i| signal[i]);
                assert_eq!(frame, [expected[offset][0] + dry_frame[0], expected[offset][1] + dry_frame[1]]);
            }
        }
    }
}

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

#[test]
fn aligned_destination_delays_its_dry_stereo_send_through_cold_start_and_live_reconfiguration() {
    let inv = super::tests::inventory();
    let [wet, sum, dry] = [1, 2, 3].map(|n| CableId(n).to_string());
    let mut settings = Settings::default();
    settings.toggle(&wet, "mic");
    settings.source_effects.insert("mic".into(), vec![Stage::new(Kind::Rnnoise), Stage::new(Kind::Sonora)]);
    settings.toggle(&sum, "out1");
    settings.toggle(&sum, "mic");
    settings.mixes.get_mut(&sum).unwrap().sends[1].after_effects = false;
    settings.toggle(&dry, "mic");
    settings.mixes.get_mut(&dry).unwrap().sends[0].after_effects = false;

    // Check the actual mixed samples, including the startup transient. The independent cable gets the original stereo.
    const PACKET: usize = 71;
    let delay = nf_core::BLOCK + nf_stages::RNNOISE_LATENCY as usize + llcable_effects::SONORA_NS_DELAY;
    let signal: Vec<_> = (0..8192).map(|i| [((i * 17 % 223) as f32 - 111.) / 512., ((i * 53 % 211) as f32 - 105.) / 512.]).collect();
    for live in [false, true] {
        settings.mixes.get_mut(&sum).unwrap().align_inputs = if live { AlignmentMode::Off } else { AlignmentMode::Automatic };
        let initial = plan(&settings, &inv).unwrap();
        let [a, b, c] = initial.config.output_buses[..] else { panic!("three cable outputs") };
        let mut graph = Router::new_with_alignment_modes(48_000, PACKET, 1, initial.config.buses, &initial.config.align_inputs).unwrap();
        graph.prepare_thread();
        let switch = if live { 20 * PACKET } else { 0 };
        for (p, input) in signal.chunks(PACKET).enumerate() {
            let start = p * PACKET;
            if live && start == switch {
                settings.mixes.get_mut(&sum).unwrap().align_inputs = AlignmentMode::Automatic;
                let edited = plan_reusing(&settings, &inv, &initial.channels).unwrap();
                assert_eq!(edited.config.output_buses, [a, b, c]);
                let mut next =
                    Router::new_with_alignment_modes(48_000, PACKET, 1, edited.config.buses, &edited.config.align_inputs).unwrap();
                graph.activate_edit(&mut next, &edited.retained).unwrap();
            }
            graph.process_stereo(&[input]).unwrap();
            assert_eq!(graph.output(c).unwrap(), input);
            for (i, (mixed, wet)) in graph.output(b).unwrap().iter().zip(graph.output(a).unwrap()).enumerate() {
                let n = start + i;
                let expected_dry = if n < switch {
                    signal[n]
                } else if n < switch + delay {
                    [0.; 2]
                } else {
                    signal[n - delay]
                };
                assert_eq!(*mixed, [wet[0] + expected_dry[0], wet[1] + expected_dry[1]], "live={live}, frame {n}");
            }
        }
    }
}
