//! Routing adapter for the same stereo EQ exported to CLAP hosts.
use llcable_routing::{Effect, Input, PacketEffect};
pub use llcable_voice_dsp::eq::EqSettings;
use llcable_voice_dsp::eq::StereoEq;
use nf_core::SAMPLE_RATE;

struct Equalizer(StereoEq);

impl PacketEffect for Equalizer {
    fn latency_frames(&self, stage: usize) -> Option<usize> {
        (stage == 0).then_some(0)
    }

    fn ready_on_thread(&self) -> bool {
        true
    }

    fn required_sample_rate(&self) -> Option<u32> {
        Some(SAMPLE_RATE)
    }
    fn process(&mut self, stereo: &mut [[f32; 2]], _: Option<Input<'_>>) {
        self.0.process_stereo(stereo);
    }
}

/// Native stereo EQ with independent channel histories and no lookahead or packet buffering. Its output retains floating-point headroom.
pub fn equalizer(settings: EqSettings) -> Result<Effect, String> {
    let mut eq = StereoEq::new(f64::from(SAMPLE_RATE));
    eq.set(settings)?;
    Ok(Effect::Custom(Box::new(Equalizer(eq))))
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use super::*;

    fn eq(settings: EqSettings) -> Box<dyn PacketEffect> {
        let Effect::Custom(eq) = equalizer(settings).unwrap() else { unreachable!() };
        eq
    }

    #[test]
    fn ranges_are_enforced_and_flat_bypasses_each_sample_bit_for_bit() {
        for bad in [f32::NAN, f32::INFINITY, -18.01, 18.01] {
            assert!(equalizer(EqSettings { low_db: bad, ..EqSettings::default() }).is_err());
        }
        let mut eq = eq(EqSettings::default());
        let mut packet = [[-0., 0.75], [1.5, -1.25], [f32::MIN_POSITIVE, f32::from_bits(7)]];
        let original = packet.map(|f| f.map(f32::to_bits));
        eq.process(&mut packet, None);
        assert_eq!(original, packet.map(|f| f.map(f32::to_bits)));
    }

    #[test]
    fn boost_and_cut_hit_the_prescribed_response() {
        fn measured(settings: EqSettings, hz: f64) -> f64 {
            let mut eq = eq(settings);
            let source: Vec<_> = (0..24_000).map(|t| [(0.1 * (TAU * hz * t as f64 / 48000.).sin()) as f32, 0.]).collect();
            let mut output = source.clone();
            for packet in output.chunks_mut(128) {
                eq.process(packet, None);
            }
            let power = |s: &[[f32; 2]]| s[12_000..].iter().map(|f| f64::from(f[0]).powi(2)).sum::<f64>();
            10. * (power(&output) / power(&source)).log10()
        }
        for gain in [-18., 12., 18.] {
            let low = EqSettings { low_db: gain, ..Default::default() };
            let mid = EqSettings { mid_db: gain, ..Default::default() };
            let high = EqSettings { high_db: gain, ..Default::default() };
            for (settings, hz, want) in [
                (low, 20., gain),
                (low, 180., gain / 2.),
                (mid, 1000., gain),
                (high, 5000., gain / 2.),
                (high, 20000., gain),
                (low, 10000., 0.),
                (high, 100., 0.),
            ] {
                let db = measured(settings, hz);
                assert!((db - f64::from(want)).abs() < 0.06, "{settings:?} at {hz} Hz: {db} dB, expected {want}");
            }
        }
    }

    #[test]
    fn independent_channels_are_stable_at_extremes_and_decay_to_zero() {
        for low_db in [-18., 18.] {
            for mid_db in [-18., 18.] {
                for high_db in [-18., 18.] {
                    let mut eq = eq(EqSettings { low_db, mid_db, high_db });
                    let mut samples = vec![[0.; 2]; 48_000];
                    samples[0][1] = 1.;
                    for packet in samples.chunks_mut(96) {
                        eq.process(packet, None);
                    }
                    assert!(samples[0][1].abs() > 0., "no added packet of delay");
                    assert!(samples.iter().all(|s| s[0] == 0. && s[1].abs() < 12.));
                    assert_eq!(samples.last(), Some(&[0., 0.]));
                }
            }
        }
    }
}
