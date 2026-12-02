//! Native, streaming mono voice effects. Use a separate instance per channel so delay and filter histories remain independent.
//! Allocate on activation. Processing, parameter changes and reset use only preallocated storage. No external samples or models are needed.

pub mod eq;
mod pitch;

use std::f32::consts::TAU;

use pitch::PitchShift;

/// Inclusive sample-rate range accepted by the voice DSP constructors.
pub const SAMPLE_RATES: std::ops::RangeInclusive<f64> = 1_000.0..=768_000.0;

/// Nominal signal center. Used by the mixer for a retained stage before its live state is transferred.
pub const NOMINAL_DELAY_MS: usize = 12;

/// Flush the mathematically insignificant tail before wet-path arithmetic (including the energy detector). Dry stays exact.
#[inline]
fn wet_sample(sample: f32) -> f32 {
    if sample.to_bits() & 0x7fff_ffff < 1e-17f32.to_bits() { 0. } else { sample.clamp(-32., 32.) }
}

fn control(value: f32, min: f32, max: f32, default: f32) -> f32 {
    if value.is_finite() { value.clamp(min, max) } else { default }
}

/// Linear control ramp. Sample accurate across packet boundaries, with an exact endpoint including zero.
struct Ramp {
    current: f32,
    target: f32,
    step: f32,
    left: u32,
}

impl Ramp {
    fn new(value: f32) -> Self {
        Self { current: value, target: value, step: 0., left: 0 }
    }

    fn set(&mut self, value: f32, frames: u32) {
        if self.target == value {
            return;
        }
        self.target = value;
        self.left = frames;
        if frames == 0 {
            self.current = value;
        } else {
            self.step = (value - self.current) / frames as f32;
        }
    }

    fn reset(&mut self) {
        self.current = self.target;
        self.left = 0;
    }

    fn next(&mut self) -> f32 {
        if self.left > 0 {
            self.left -= 1;
            self.current = if self.left == 0 { self.target } else { self.current + self.step };
        }
        self.current
    }
}

struct Lowpass {
    alpha: f32,
    state: f32,
}

impl Lowpass {
    fn new(rate: f64, hz: f32) -> Self {
        Self { alpha: -(-TAU * hz / rate as f32).exp_m1(), state: 0. }
    }

    fn next(&mut self, x: f32) -> f32 {
        self.state += self.alpha * (x - self.state);
        if self.state.abs() < 1e-25 {
            self.state = 0.;
        }
        self.state
    }
}

/// X shifts the voice from -6 to +6 semitones. Y tilts the spectrum around 1 kHz, from darker to brighter.
/// Both controls range from -1 to +1. `(0, 0)` passes finite samples bit-for-bit at the declared latency.
pub struct VoiceColour {
    pitch: PitchShift,
    low: Lowpass,
    tilt: Ramp,
}

impl VoiceColour {
    /// The host must supply a rate within [`SAMPLE_RATES`].
    pub fn new(sample_rate: f64) -> Self {
        Self { pitch: PitchShift::new(sample_rate), low: Lowpass::new(sample_rate, 1000.), tilt: Ramp::new(0.) }
    }

    pub fn set(&mut self, pitch: f32, tone: f32) {
        self.pitch.set_semitones(6. * control(pitch, -1., 1., 0.));
        self.tilt.set(control(tone, -1., 1., 0.), self.pitch.ramp_frames());
    }

    /// Fixed nominal center of the pitch window. An edited voice draws from samples around that time.
    pub fn latency_frames(&self) -> u32 {
        self.pitch.latency_frames()
    }

    pub fn reset(&mut self) {
        self.pitch.reset();
        self.low.state = 0.;
        self.tilt.reset();
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        for x in samples {
            *x = self.process_sample(*x);
        }
    }

    #[inline]
    pub fn process_sample(&mut self, sample: f32) -> f32 {
        let (_, voice) = self.pitch.next(sample);
        let bounded = wet_sample(voice);
        let low = self.low.next(bounded);
        let tilt = self.tilt.next();
        // Complementary low/high bands with symmetric gain. At the center retain the original bits (including signed zero).
        if tilt == 0. { voice } else { bounded + 0.72 * tilt * (bounded - 2. * low) }
    }
}

/// An original horror-radio voice. Depth lowers pitch up to eight semitones; rasp sets saturation and rough amplitude modulation.
/// A high-frequency feed from the original voice retains consonants. Controls range from 0 to 1.
pub struct Scream {
    pitch: PitchShift,
    rumble: Lowpass,
    wet_low: Lowpass,
    dry_low: Lowpass,
    rasp: Ramp,
    phase: f32,
    phase_step: f32,
}

impl Scream {
    pub const DEFAULT_DEPTH: f32 = 0.6;
    pub const DEFAULT_RASP: f32 = 0.35;

    /// The host must supply a rate within [`SAMPLE_RATES`].
    pub fn new(sample_rate: f64) -> Self {
        let mut pitch = PitchShift::new(sample_rate);
        pitch.set_semitones(-8. * Self::DEFAULT_DEPTH);
        Self {
            pitch,
            rumble: Lowpass::new(sample_rate, 72.),
            wet_low: Lowpass::new(sample_rate, 1800.),
            dry_low: Lowpass::new(sample_rate, 2300.),
            rasp: Ramp::new(Self::DEFAULT_RASP),
            phase: 0.,
            phase_step: 34. / sample_rate as f32,
        }
    }

    pub fn set(&mut self, depth: f32, rasp: f32) {
        self.pitch.set_semitones(-8. * control(depth, 0., 1., Self::DEFAULT_DEPTH));
        self.rasp.set(control(rasp, 0., 1., Self::DEFAULT_RASP), self.pitch.ramp_frames());
    }

    pub fn latency_frames(&self) -> u32 {
        self.pitch.latency_frames()
    }

    pub fn reset(&mut self) {
        self.pitch.reset();
        self.rumble.state = 0.;
        self.wet_low.state = 0.;
        self.dry_low.state = 0.;
        self.rasp.reset();
        self.phase = 0.;
    }

    pub fn process(&mut self, samples: &mut [f32]) {
        for x in samples {
            *x = self.process_sample(*x);
        }
    }

    #[inline]
    pub fn process_sample(&mut self, sample: f32) -> f32 {
        let (dry, wet) = self.pitch.next(sample);
        let (dry, wet) = (wet_sample(dry), wet_sample(wet));
        let voiced = wet - self.rumble.next(wet);
        let low = self.wet_low.next(voiced);
        let consonants = dry - self.dry_low.next(dry);
        let rasp = self.rasp.next();
        let drive = 1.85 * rasp;
        let shaped = low * (1. + 0.5 * drive) / (1. + drive * low.abs());
        let triangle = 1. - 4. * (self.phase - 0.5).abs();
        self.phase += self.phase_step;
        if self.phase >= 1. {
            self.phase -= 1.;
        }
        shaped * (1. + 0.28 * rasp * triangle) + 0.43 * (voiced - low) + 0.52 * consonants
    }
}
