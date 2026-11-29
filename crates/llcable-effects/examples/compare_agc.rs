//! `cargo run --release -p llcable-effects --example compare_agc` after `python tools/fetch_test_audio.py`.
//! Dry and AGC2 routes receive the same 48 kHz mono recording and 480-frame callbacks. No audio device is opened.

#[path = "../tests/support/alloc.rs"]
mod alloc;

use std::ops::Range;
use std::time::{Duration, Instant};

use llcable_effects::automatic_gain_control;
use llcable_routing::{Bus, Effect, Input, Router, Send, Tap};
use nf_core::{BLOCK, SAMPLE_RATE, db_to_lin};
use nf_stages::harness::audio::{FAN, audio_dir, read_wav};
use nf_stages::harness::peak_index;
use nf_stages::synth::{db, rms};

const SR: usize = SAMPLE_RATE as usize;
const MARKER: usize = 2 * BLOCK + 123;

fn take(name: &str, len: usize) -> Result<Vec<f32>, String> {
    let dir = audio_dir().ok_or("Missing 48 kHz test audio")?;
    let (mut samples, rate) = read_wav(&dir.join(format!("{name}.wav")))?;
    if rate != SAMPLE_RATE || samples.len() < len {
        return Err(format!("{name} needs at least {len} samples at {SAMPLE_RATE} Hz"));
    }
    samples.truncate(len);
    Ok(samples)
}

struct Run {
    output: Vec<f32>,
    lag: usize,
    times: Vec<Duration>,
    heap_calls: usize,
}

fn render(input: &[f32], effects: Vec<Effect>) -> Result<Run, Box<dyn std::error::Error>> {
    let mut router = Router::new(SAMPLE_RATE, BLOCK, 1, vec![Bus { sends: vec![Send::unity(Tap::Input(0))], effects }])?;
    router.prepare_thread();
    let mut output = Vec::with_capacity(input.len());
    let mut times = Vec::with_capacity(input.len().div_ceil(BLOCK));
    let before = alloc::calls();
    for packet in input.chunks(BLOCK) {
        let start = Instant::now();
        router.process(&[Input::Mono(packet)])?;
        times.push(start.elapsed());
        output.extend(router.output(0).unwrap().iter().map(|frame| frame[0]));
    }
    let heap_calls = alloc::calls() - before;
    let at = peak_index(&output[..SR]);
    if at < MARKER || output[at].abs() < 0.001 {
        return Err("Missing initial timing marker".into());
    }
    Ok(Run { output, lag: at - MARKER, times, heap_calls })
}

impl Run {
    fn report(&self, name: &str, range: Range<usize>) {
        let x = &self.output[range.start + self.lag..range.end + self.lag];
        let peak = x.iter().copied().map(f32::abs).fold(0., f32::max);
        let positive_rails = x.iter().filter(|&&s| s >= 32_767. / 32_768.).count();
        let negative_rails = x.iter().filter(|&&s| s <= -1.).count();
        let plateaus =
            x.windows(2).filter(|s| (s[0] >= 32_767. / 32_768. && s[1] >= 32_767. / 32_768.) || (s[0] <= -1. && s[1] <= -1.)).count();
        let mut times = self.times[range.start / BLOCK..range.end / BLOCK].to_vec();
        times.sort_unstable();
        let p99 = times[(99 * times.len()).div_ceil(100) - 1].as_secs_f64() * 1e6;
        println!(
            "  {name:14} RMS {:6.1} dBFS, peak {:6.1} dBFS, rail samples +{positive_rails}/-{negative_rails} ({plateaus} consecutive pairs), callback p99 {p99:.1} µs",
            db(rms(x)),
            db(peak)
        );
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut speech = take("speech_tsp_ma01", 8 * SR)?;
    let speech_peak = speech.iter().copied().map(f32::abs).fold(0., f32::max);
    let mut room = take(FAN, 20 * SR)?;
    let room_gain = db_to_lin(-60.) / rms(&room);
    if !(speech_peak > 0. && room_gain.is_finite()) {
        return Err("Invalid speech or fan fixture".into());
    }
    for s in &mut speech {
        *s *= 0.85 / speech_peak;
    }
    for s in &mut room {
        *s *= room_gain;
    }
    let mut input = vec![0.; 33 * SR + BLOCK];
    input[MARKER] = 0.01;
    input[SR..21 * SR].copy_from_slice(&room);
    let quiet = db_to_lin(-24.);
    for (i, s) in speech.into_iter().enumerate() {
        input[SR + i] += s * quiet;
        input[9 * SR + i] += s;
        // Simulate an overloaded microphone ADC. No downstream gain control can recover the original waveform's missing crests.
        input[25 * SR + i] = (s * 4.).clamp(-1., 1.);
    }
    input[17 * SR + BLOCK / 2] = 0.99;
    input[17 * SR + BLOCK / 2 + 1] = -0.99;

    for (label, effects) in [("Dry", vec![]), ("AGC2", vec![automatic_gain_control()?])] {
        let run = render(&input, effects)?;
        println!("{label}: delay {} frames, {} audio-thread heap calls", run.lag, run.heap_calls);
        run.report("quiet speech", SR..9 * SR);
        run.report("loud speech", 9 * SR..17 * SR);
        run.report("sudden peak", 17 * SR..17 * SR + BLOCK);
        run.report("room tone", 18 * SR..21 * SR);
        run.report("digital silence", 21 * SR..25 * SR);
        run.report("clipped input", 25 * SR..33 * SR);
        if run.heap_calls != 0 || run.output[21 * SR + run.lag..25 * SR + run.lag].iter().any(|&s| s != 0.) {
            return Err("Audio processing allocated/freed memory or produced nonzero samples during digital silence".into());
        }
    }
    Ok(())
}
