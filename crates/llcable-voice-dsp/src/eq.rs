//! A packet-size independent stereo three-band EQ. Coefficients follow the [Audio EQ Cookbook](https://www.w3.org/TR/audio-eq-cookbook/).
use std::f64::consts::{SQRT_2, TAU};

/// Band gains in dB, inclusive range -18 to +18. The default is flat. Each band at 0 dB is bypassed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EqSettings {
    /// 180 Hz low shelf, shelf slope 1.
    pub low_db: f32,
    /// 1 kHz peaking band, Q = 1.
    pub mid_db: f32,
    /// 5 kHz high shelf, shelf slope 1.
    pub high_db: f32,
}

enum Shape {
    LowShelf,
    Peak,
    HighShelf,
}

struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z1: [f64; 2],
    z2: [f64; 2],
}

impl Biquad {
    fn new(shape: Shape, hz: f64, db: f32, sample_rate: f64) -> Self {
        let gain = 10_f64.powf(f64::from(db) / 40.);
        let (sin, cos) = (TAU * hz.min(0.45 * sample_rate) / sample_rate).sin_cos();
        let sum = gain + 1.;
        let diff = gain - 1.;
        let shelf_width = SQRT_2 * gain.sqrt() * sin;
        let (num, den) = match shape {
            Shape::Peak => {
                let alpha = sin / 2.;
                ([1. + alpha * gain, -2. * cos, 1. - alpha * gain], [1. + alpha / gain, -2. * cos, 1. - alpha / gain])
            }
            Shape::LowShelf => {
                ([gain * (sum - diff * cos + shelf_width), 2. * gain * (diff - sum * cos), gain * (sum - diff * cos - shelf_width)], [
                    sum + diff * cos + shelf_width,
                    -2. * (diff + sum * cos),
                    sum + diff * cos - shelf_width,
                ])
            }
            Shape::HighShelf => {
                ([gain * (sum + diff * cos + shelf_width), -2. * gain * (diff + sum * cos), gain * (sum + diff * cos - shelf_width)], [
                    sum - diff * cos + shelf_width,
                    2. * (diff - sum * cos),
                    sum - diff * cos - shelf_width,
                ])
            }
        };
        Self { b: num.map(|v| v / den[0]), a: [den[1] / den[0], den[2] / den[0]], z1: [0.; 2], z2: [0.; 2] }
    }

    fn sample(&mut self, channel: usize, sample: &mut f32) {
        let [b0, b1, b2] = self.b;
        let [a1, a2] = self.a;
        // Converting an f32 subnormal to f64 can itself enter a slow hardware path. A bypassed band never touches the samples.
        let x = match sample.to_bits() & 0x7f80_0000 {
            0 | 0x7f80_0000 => 0., // A non-finite input must not contaminate the feedback state.
            _ => f64::from(*sample),
        };
        let y = b0 * x + self.z1[channel];
        self.z1[channel] = b1 * x - a1 * y + self.z2[channel];
        self.z2[channel] = b2 * x - a2 * y;
        *sample = if y.abs() < f64::from(f32::MIN_POSITIVE) { 0. } else { y as f32 };
    }

    fn clear_tail(&mut self, channel: usize) {
        if self.z1[channel].abs().max(self.z2[channel].abs()) < 1e-30 {
            self.z1[channel] = 0.;
            self.z2[channel] = 0.;
        }
    }
}

const HZ: [f64; 3] = [180., 1000., 5000.];
const INVALID_GAIN: [&str; 3] = [
    "The 180 Hz EQ gain must be between -18 and +18 dB.",
    "The 1000 Hz EQ gain must be between -18 and +18 dB.",
    "The 5000 Hz EQ gain must be between -18 and +18 dB.",
];

/// Three independent bands with per-channel history. A flat band is bypassed bit-for-bit.
pub struct StereoEq {
    bands: [Option<Biquad>; 3],
    gains: [f32; 3],
    rate: f64,
}

impl StereoEq {
    /// The host must supply a rate within [`crate::SAMPLE_RATES`]. Frequencies above 45% of that rate are clamped.
    pub fn new(rate: f64) -> Self {
        assert!(crate::SAMPLE_RATES.contains(&rate), "unsupported EQ sample rate");
        Self { bands: [None, None, None], gains: [0.; 3], rate }
    }

    /// Updates only changed coefficients and preserves filter memory across gain automation.
    pub fn set(&mut self, settings: EqSettings) -> Result<(), &'static str> {
        let gains = [settings.low_db, settings.mid_db, settings.high_db];
        if let Some(index) = gains.iter().position(|v| !(-18.0..=18.0).contains(v)) {
            return Err(INVALID_GAIN[index]);
        }
        for (i, shape) in [Shape::LowShelf, Shape::Peak, Shape::HighShelf].into_iter().enumerate() {
            if gains[i] == self.gains[i] {
                continue;
            }
            self.gains[i] = gains[i];
            let previous = self.bands[i].take();
            if gains[i] != 0. {
                let mut next = Biquad::new(shape, HZ[i], gains[i], self.rate);
                if let Some(previous) = previous {
                    next.z1 = previous.z1;
                    next.z2 = previous.z2;
                }
                self.bands[i] = Some(next);
            }
        }
        Ok(())
    }

    pub fn reset(&mut self) {
        for band in self.bands.iter_mut().flatten() {
            band.z1 = [0.; 2];
            band.z2 = [0.; 2];
        }
    }

    pub fn process_channel(&mut self, channel: usize, samples: &mut [f32]) {
        for band in self.bands.iter_mut().flatten() {
            for x in &mut *samples {
                band.sample(channel, x);
            }
            band.clear_tail(channel);
        }
    }

    pub fn process_stereo(&mut self, frames: &mut [[f32; 2]]) {
        for band in self.bands.iter_mut().flatten() {
            for frame in &mut *frames {
                for (channel, x) in frame.iter_mut().enumerate() {
                    band.sample(channel, x);
                }
            }
            band.clear_tail(0);
            band.clear_tail(1);
        }
    }
}
