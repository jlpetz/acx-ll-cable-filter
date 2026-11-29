//! The processing thread is different from the graph builder, just as in a GUI host. Build FFT scratch there before audio starts.

#[path = "support/alloc.rs"]
mod alloc;

use llcable_effects::{
    EqSettings, automatic_gain_control, echo_cancellation, equalizer, gate, noise_reduction, retained_voice, sonora_noise_reduction,
};
use llcable_routing::{Bus, Effect, Router, Send, Tap};

#[test]
fn voice_processing_makes_no_audio_thread_allocations_or_frees_including_the_first_packet() {
    for (name, effects) in [
        ("RNNoise", vec![noise_reduction()]),
        ("Sonora", vec![sonora_noise_reduction().unwrap()]),
        ("Sonora AGC2", vec![automatic_gain_control().unwrap()]),
        ("gate", vec![gate(-40.0).unwrap()]),
        ("stereo EQ", vec![equalizer(EqSettings { low_db: 6., mid_db: -3., high_db: 4. }).unwrap()]),
        ("AEC3", vec![echo_cancellation(Tap::Input(0)).unwrap()]),
        ("AEC3 and RNNoise", vec![echo_cancellation(Tap::Input(0)).unwrap(), noise_reduction()]),
    ] {
        let (effects, meters): (Vec<_>, Vec<_>) = effects.into_iter().map(|fx| fx.observe()).unzip();
        let mut buses = vec![Bus { sends: vec![Send::unity(Tap::Input(0))], effects }];
        if meters.len() > 1 {
            buses.push(Bus { sends: vec![Send::unity(Tap::Stage(0, 0))], effects: vec![] });
        }
        let mut router = Router::new(48_000, 128, 1, buses).unwrap();
        let count = std::thread::spawn(move || {
            router.prepare_thread();
            let inputs = std::array::from_fn::<_, 128, _>(|i| [(i as f32 * 0.25).sin() * 0.3, (i as f32 * 0.125).cos() * 0.4]);
            let silence = [[0.0; 2]; 128];
            let start = alloc::calls();
            for i in 0..720 {
                let x = if (120..=500).contains(&i) { &inputs } else { &silence };
                router.process_stereo(&[x]).unwrap();
                std::hint::black_box(router.output(0).unwrap());
                for meter in &meters {
                    std::hint::black_box(meter.read());
                }
            }
            alloc::calls() - start
        })
        .join()
        .unwrap();
        assert_eq!(count, 0, "{name} allocated or freed during processing");
    }
}

#[test]
fn growing_trimming_and_regrowing_a_live_aec_rack_preserves_its_partial_hop_without_allocating() {
    let build = |effects, tapped, reversed| {
        let mut buses: Vec<_> =
            (0..2).map(|i| Bus { sends: vec![Send::unity(Tap::Input(if reversed { 1 - i } else { i }))], effects: vec![] }).collect();
        buses.push(Bus { sends: vec![Send::unity(Tap::Input(0))], effects });
        if tapped {
            buses.push(Bus { sends: vec![Send::unity(Tap::Stage(2, 0))], effects: vec![] });
        }
        Router::new(48_000, 128, 2, buses).unwrap()
    };
    let key = Tap::Bus(1);
    let aec = || echo_cancellation(key).unwrap();
    let grow = || build(vec![retained_voice(Some(Tap::Bus(0))), noise_reduction(), Effect::ExtendPrefix(1)], true, true);
    let mut running = build(vec![aec()], false, false);
    let mut reference = build(vec![aec()], false, false);
    let mut longer = grow();
    let mut trimmed = build(vec![retained_voice(Some(key)), Effect::Gain(1.), Effect::ActivePrefix(1)], false, false);
    let mut regrown = grow();
    let calls = std::thread::spawn(move || {
        llcable_effects::prepare_voice_thread();
        running.prepare_thread();
        reference.prepare_thread();
        let mut different = false;
        let mut total_frames = 0;
        let before = alloc::calls();
        for i in 0..172 {
            if let Some(edit) = match i {
                47 => Some(&mut longer),
                96 => Some(&mut trimmed),
                115 => Some(&mut regrown),
                _ => None,
            } {
                assert_ne!(total_frames % 480, 0);
                running.activate_edit(edit, &[(0, 1), (1, 0), (2, 2)]).unwrap();
            }
            let n = [128, 37, 97][i % 3];
            let mic = std::array::from_fn::<_, 128, _>(|s| [((s + total_frames) as f32 * 0.024).sin() * 0.31; 2]);
            let reference_audio = std::array::from_fn::<_, 128, _>(|s| [((s + total_frames) as f32 * 0.115).cos() * 0.14; 2]);
            let input = [&mic[..n], &reference_audio[..n]];
            running.process_stereo(&input).unwrap();
            reference.process_stereo(&input).unwrap();
            let grown = (47..96).contains(&i) || i >= 115;
            assert!(running.output(2 + usize::from(grown)) == reference.output(2), "AEC prefix changed at packet {i}");
            different |= grown && running.output(2) != reference.output(2);
            total_frames += n;
        }
        assert!(different);
        alloc::calls() - before
    })
    .join()
    .unwrap();
    assert_eq!(calls, 0, "audio thread allocated or freed while editing or processing");
}
