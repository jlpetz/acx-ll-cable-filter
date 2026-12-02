//! Signal checks use deterministic synthetic inputs and no devices.
use std::f32::consts::TAU;

use llcable_voice_dsp::{Scream, VoiceColour};

#[path = "../../llcable-effects/tests/support/alloc.rs"]
mod alloc;

#[test]
fn first_packet_automation_history_search_and_reset_are_heap_free() {
    let mut colour = VoiceColour::new(48_000.);
    let mut horror = Scream::new(48_000.);
    let inputs = std::array::from_fn::<_, 128, _>(|i| (TAU * i as f32 / 82.).sin() * 0.15);
    let calls = std::thread::spawn(move || {
        let before = alloc::calls();
        for i in 0..800 {
            let mut samples = inputs;
            if i % 37 == 0 {
                colour.set(if i % 2 == 0 { -1. } else { 1. }, 0.8);
                horror.set(0.7, if i % 2 == 0 { 1. } else { 0.3 });
            }
            if i % 185 == 0 {
                colour.reset();
                horror.reset();
            }
            colour.process(&mut samples);
            horror.process(&mut samples);
            std::hint::black_box(samples);
        }
        alloc::calls() - before
    })
    .join()
    .unwrap();
    assert_eq!(calls, 0);
}

fn tone(rate: f64, hz: f32) -> Vec<f32> {
    (0..rate as usize / 2).map(|i| 0.2 * (TAU * hz * (i as f32 / rate as f32)).sin()).collect()
}

fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
}

fn pitch_hz(signal: &[f32], rate: f64) -> f32 {
    let crossings: Vec<_> = signal.windows(2).enumerate().filter(|(_, pair)| pair[0] <= 0. && pair[1] > 0.).map(|(i, _)| i).collect();
    let periods = crossings.last().unwrap() - crossings[0];
    rate as f32 * (crossings.len() - 1) as f32 / periods as f32
}

#[test]
fn center_is_sample_exact_at_declared_latency_at_every_host_rate() {
    for rate in [1000., 1234.5678, 8000., 32_000., 44_100., 48_000., 96_000., 192_000., 384_000., 768_000.] {
        let mut fx = VoiceColour::new(rate);
        let mut input = tone(rate, 115.);
        input[..5].copy_from_slice(&[-0., 0.125, -0.75, f32::from_bits(7), 1.1]);
        let mut output = input.clone();
        for block in output.chunks_mut(47) {
            fx.process(block);
        }
        let delay = fx.latency_frames() as usize;
        assert_eq!(delay, (rate * 0.012).round() as usize);
        assert!(output[..delay].iter().all(|&x| x == 0.));
        assert!(output[delay..].iter().zip(&input).all(|(out, sample)| out.to_bits() == sample.to_bits()));
    }
}

#[test]
fn oldest_waveform_read_is_valid_at_unusual_host_rates_and_wet_math_flushes_denormals() {
    for rate in [1000., 1234.5678, 1580., 4096., 768_000.] {
        let mut colour = VoiceColour::new(rate);
        let mut scream = Scream::new(rate);
        for pitch in [-1., 1.] {
            colour.set(pitch, -1.);
            scream.set(1., 1.);
            let mut samples = tone(rate, 90.);
            colour.process(&mut samples);
            scream.process(&mut samples);
            assert!(samples.iter().all(|v| v.is_finite() && v.abs() < 1.));
            assert!(rms(&samples) > 0.01);
        }
        colour.reset();
        scream.reset();
        let mut tiny = vec![f32::from_bits(0x7fffff); rate as usize / 6];
        colour.process(&mut tiny);
        assert!(tiny.iter().all(|&v| v == 0.));
        tiny.fill(-f32::from_bits(0x7fffff));
        scream.process(&mut tiny);
        assert!(tiny.iter().all(|&v| v == 0.));
    }
}

#[test]
fn both_pitch_directions_and_horror_depth_reach_the_requested_frequency() {
    for rate in [8000., 44_100., 48_000., 96_000.] {
        for hz in [105., 173., 285.] {
            for x in [-1., -0.35, 0.6, 1.] {
                let mut fx = VoiceColour::new(rate);
                let mut data = tone(rate, hz);
                fx.set(x, 0.);
                for block in data.chunks_mut(73) {
                    fx.process(block);
                }
                let settled = &data[rate as usize / 12..];
                let got = pitch_hz(settled, rate);
                let target = hz * 2f32.powf(x / 2.);
                assert!((got / target - 1.).abs() < 0.03, "{rate} Hz, x={x}, {hz} Hz input: measured {got}, expected {target}");
                assert!(rms(settled) > 0.11, "voice lost amplitude at {hz} Hz");
            }
            for depth in [0., Scream::DEFAULT_DEPTH, 1.] {
                let mut fx = Scream::new(rate);
                fx.set(depth, 0.);
                let mut data = tone(rate, hz);
                fx.process(&mut data);
                let got = pitch_hz(&data[rate as usize / 12..], rate);
                let target = hz * 2f32.powf(-8. * depth / 12.);
                assert!((got / target - 1.).abs() < 0.03, "Scream at {rate} Hz: measured {got}, expected {target}");
            }
        }
    }
}

#[test]
fn tone_axes_are_independent_and_change_both_ends_of_the_spectrum() {
    let rate = 48_000.;
    for (hz, high) in [(80., false), (6000., true)] {
        let signal = tone(rate, hz);
        let mut levels = [0.; 3];
        for (i, y) in [-1., 0., 1.].into_iter().enumerate() {
            let mut fx = VoiceColour::new(rate);
            fx.set(0., y);
            let mut data = signal.clone();
            fx.process(&mut data);
            let settled = &data[8000..];
            levels[i] = rms(settled);
            assert!((pitch_hz(settled, rate) / hz - 1.).abs() < 0.003);
        }
        if high {
            levels.reverse();
        }
        assert!(levels[0] > 1.3 * levels[1] && levels[1] > 1.3 * levels[2], "{hz} Hz: {levels:?}");
    }
}

#[test]
fn horror_rasp_changes_harmonics_and_sidebands_without_injecting_a_carrier_in_silence() {
    let rate = 48_000.;
    let input_hz = 200.;
    // Take an integer number of cycles at the carrier and its first modulation sideband.
    let sideband = |x: &[f32]| {
        let (mut re, mut im) = (0., 0.);
        for (i, sample) in x.iter().enumerate() {
            let (sin, cos) = (TAU * (input_hz + 34.) * i as f32 / rate as f32).sin_cos();
            re += sample * cos;
            im += sample * sin;
        }
        (re * re + im * im).sqrt() * (2. / x.len() as f32)
    };
    let mut levels = [0.; 2];
    for (i, rasp) in [0., 1.].into_iter().enumerate() {
        let mut fx = Scream::new(rate);
        fx.set(0., rasp);
        let mut silence = [0.; 4096];
        fx.process(&mut silence);
        assert!(silence.iter().all(|&v| v == 0.));
        let mut data = tone(rate, input_hz).repeat(2);
        fx.process(&mut data);
        levels[i] = sideband(&data[24_000..]);
        assert!(rms(&data) > 0.08);
    }
    assert!(levels[0] < 1e-5 && levels[1] > 0.01, "sideband levels {levels:?}");
}

#[test]
fn changing_controls_in_flight_is_smooth_and_independent_of_packet_lengths() {
    let rate = 48_000.;
    let mut a = VoiceColour::new(rate);
    let mut b = VoiceColour::new(rate);
    let input = tone(rate, 185.);
    let mut a_out = input.clone();
    let mut b_out = input;
    let mut offset = 0;
    for (len, x, y) in [(1791, 0., 0.), (7010, -0.93, 0.8), (23, 0., 0.), (4160, 0.78, -0.8), (6000, 0., 0.), (2000, 0., -1.)] {
        a.set(x, y);
        b.set(x, y);
        a.process(&mut a_out[offset..offset + len]);
        for packet in b_out[offset..offset + len].chunks_mut(17) {
            b.process(packet);
        }
        offset += len;
    }
    assert_eq!(a_out, b_out);
    let max_step = a_out[..offset].windows(2).map(|p| (p[1] - p[0]).abs()).fold(0., f32::max);
    assert!(max_step < 0.06, "audible discontinuity on a tone: {max_step}");
}

#[test]
fn reset_clears_history_preserves_settings_and_bad_inputs_recover() {
    let rate = 48_000.;
    let mut used = Scream::new(rate);
    used.set(0.9, 0.8);
    let mut data = tone(rate, 190.);
    used.process(&mut data);
    used.reset();
    let mut fresh = Scream::new(rate);
    fresh.set(0.9, 0.8);
    let mut a = tone(rate, 190.);
    let mut b = a.clone();
    used.process(&mut a);
    fresh.process(&mut b);
    assert_eq!(a, b);
    let mut colour = VoiceColour::new(rate);
    colour.set(1., 1.);
    let mut bad = vec![0.; 12_000];
    bad[..6].copy_from_slice(&[f32::NAN, f32::MAX, f32::INFINITY, -f32::INFINITY, -f32::MAX, 0.2]);
    let mut bad_colour = bad.clone();
    used.process(&mut bad);
    colour.process(&mut bad_colour);
    for output in [&bad, &bad_colour] {
        assert!(output.iter().all(|v| v.is_finite() && v.abs() <= 128.));
        assert!(output[10_000..].iter().all(|&v| v == 0.));
    }
}
