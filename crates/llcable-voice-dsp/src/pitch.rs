//! A variable-rate delay head reads one fractional sample per output frame. To keep it near the 12 ms center, switch heads
//! at a matching part of the waveform. A short raised-cosine crossfade joins the two reads. There is no analysis-block wait.
use super::{NOMINAL_DELAY_MS, Ramp, SAMPLE_RATES, wet_sample};

const MATCH_SAMPLES: usize = 32;

pub(super) struct PitchShift {
    ring: Vec<f32>,
    dry: Vec<f32>,
    mask: usize,
    write: usize,
    center: usize,
    delay: f64,
    fading_from: f64,
    fade_index: usize,
    fade: Vec<f32>,
    // Compare ~2.6 ms of waveform at ~12 kHz even when the host is running at 192 or 384 kHz.
    stride: usize,
    near_jump: usize,
    min_jump: usize,
    max_jump: usize,
    smoothing: u32,
    ratio: Ramp,
    mix: Ramp,
    started: bool,
    semitones: f32,
}

impl PitchShift {
    pub(super) fn new(rate: f64) -> Self {
        assert!(SAMPLE_RATES.contains(&rate), "unsupported voice effect sample rate");
        let frames = |ms: f64| (ms * rate / 1000.).round() as usize;
        let center = frames(NOMINAL_DELAY_MS as f64);
        let stride = (rate / 12_000.).round().max(1.) as usize;
        let size = (frames(24.) + stride * MATCH_SAMPLES + 3).next_power_of_two();
        let fade_len = frames(2.5);
        let fade: Vec<_> =
            (0..fade_len).map(|i| (0.5 - 0.5 * (std::f64::consts::PI * i as f64 / (fade_len - 1) as f64).cos()) as f32).collect();
        Self {
            ring: vec![0.; size],
            dry: vec![0.; size],
            mask: size - 1,
            write: 0,
            center,
            delay: center as f64,
            fading_from: 0.,
            fade_index: fade_len,
            fade,
            stride,
            near_jump: frames(6.),
            min_jump: frames(5.),
            max_jump: frames(16.),
            smoothing: frames(5.) as u32,
            ratio: Ramp::new(1.),
            mix: Ramp::new(0.),
            started: false,
            semitones: 0.,
        }
    }

    pub(super) fn reset(&mut self) {
        self.ring.fill(0.);
        self.dry.fill(0.);
        self.write = 0;
        self.delay = self.center as f64;
        self.fade_index = self.fade.len();
        self.ratio.reset();
        self.mix.reset();
        self.started = false;
    }

    pub(super) fn latency_frames(&self) -> u32 {
        self.center as u32
    }

    pub(super) fn ramp_frames(&self) -> u32 {
        if self.started { self.smoothing } else { 0 }
    }

    pub(super) fn set_semitones(&mut self, semitones: f32) {
        if self.semitones != semitones {
            self.semitones = semitones;
            self.ratio.set(2_f32.powf(semitones / 12.), self.ramp_frames());
            self.mix.set(if semitones == 0. { 0. } else { 1. }, self.ramp_frames());
        }
    }

    #[inline]
    fn at(&self, delay: usize) -> f32 {
        self.ring[self.write.wrapping_sub(delay) & self.mask]
    }

    #[inline]
    fn read(&self, delay: f64) -> f32 {
        let n = delay as usize;
        let frac = (delay - n as f64) as f32;
        let a = self.at(n);
        let b = self.at(n + 1);
        a + frac * (b - a)
    }

    fn match_delay(&self, old: usize, toward_present: bool) -> usize {
        let (first, last) =
            if toward_present { (old - self.max_jump, old - self.min_jump) } else { (old + self.min_jump, old + self.max_jump) };
        let middle = usize::midpoint(first, last);
        let mut reference = [0.; MATCH_SAMPLES];
        let mut power = 0.;
        for (i, r) in reference.iter_mut().enumerate() {
            *r = self.at(old + i * self.stride);
            power += *r * *r;
        }
        if power < 1e-16 {
            return middle;
        }
        // Minimize normalized squared error. Normalization keeps a quiet candidate from winning just because its level is lower.
        let distance = |candidate| {
            let mut error = 0.;
            let mut candidate_power = 0.;
            for (i, &r) in reference.iter().enumerate() {
                let s = self.at(candidate + i * self.stride);
                error += (s - r) * (s - r);
                candidate_power += s * s;
            }
            error / (power + candidate_power)
        };
        let mut best = middle;
        let mut least = distance(middle);
        for candidate in (first..=last).step_by(self.stride) {
            let value = distance(candidate);
            if value < least {
                best = candidate;
                least = value;
            }
        }
        // Refine to one native sample after the coarse pass. Preserve the fractional head position across the jump.
        if self.stride > 1 {
            for candidate in best.saturating_sub(self.stride - 1).max(first)..=(best + self.stride - 1).min(last) {
                let value = distance(candidate);
                if value < least {
                    best = candidate;
                    least = value;
                }
            }
        }
        best
    }

    pub(super) fn next(&mut self, input: f32) -> (f32, f32) {
        self.started = true;
        let input = if input.is_finite() { input } else { 0. };
        self.dry[self.write] = input;
        self.ring[self.write] = wet_sample(input);
        let dry = self.dry[self.write.wrapping_sub(self.center) & self.mask];
        let mix = self.mix.next();
        let step = 1. - f64::from(self.ratio.next());
        let output = if mix == 0. {
            self.delay = self.center as f64;
            self.fade_index = self.fade.len();
            dry
        } else {
            if self.fade_index == self.fade.len() {
                let old = self.delay as usize;
                let high = self.center + self.near_jump;
                let low = self.center - self.near_jump;
                if old >= high && step > 0. || old <= low && step < 0. {
                    let target = self.match_delay(old, step > 0.);
                    self.fading_from = self.delay;
                    self.delay = target as f64 + self.delay.fract();
                    self.fade_index = 0;
                }
            }
            let mut wet = self.read(self.delay);
            if self.fade_index < self.fade.len() {
                let prev = self.read(self.fading_from);
                wet = prev + self.fade[self.fade_index] * (wet - prev);
                self.fading_from += step;
                self.fade_index += 1;
            }
            self.delay += step;
            if mix == 1. { wet } else { self.at(self.center) * (1. - mix) + mix * wet }
        };
        self.write = (self.write + 1) & self.mask;
        (dry, output)
    }
}
