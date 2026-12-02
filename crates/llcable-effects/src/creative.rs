//! Native stereo routing for the voice changes also exported as CLAP. Only the pitch window adds latency.
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use llcable_routing::{Effect, Input, PacketEffect};
use llcable_voice_dsp::{NOMINAL_DELAY_MS, Scream, VoiceColour};
use nf_core::SAMPLE_RATE;

pub const CREATIVE_VOICE_DELAY_FRAMES: usize = SAMPLE_RATE as usize * NOMINAL_DELAY_MS / 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreativeVoice {
    Colour,
    Scream,
}

impl CreativeVoice {
    fn min(self) -> f32 {
        match self {
            Self::Colour => -1.,
            Self::Scream => 0.,
        }
    }
}

fn encode(x: f32, y: f32) -> u64 {
    u64::from(x.to_bits()) | (u64::from(y.to_bits()) << 32)
}

/// Coherent X/Y updates from the user interface. The audio thread picks up both axes together at the next packet boundary.
#[derive(Clone, Debug)]
pub struct CreativeControl {
    kind: CreativeVoice,
    axes: Arc<AtomicU64>,
}

impl CreativeControl {
    pub fn set(&self, x: f32, y: f32) {
        if x.is_finite() && y.is_finite() {
            self.axes.store(encode(x.clamp(self.kind.min(), 1.), y.clamp(self.kind.min(), 1.)), Ordering::Relaxed);
        }
    }
}

enum Stereo {
    Colour([VoiceColour; 2]),
    Scream([Scream; 2]),
}

struct Creative {
    stereo: Stereo,
    control: CreativeControl,
    applied: u64,
}

impl PacketEffect for Creative {
    fn latency_frames(&self, stage: usize) -> Option<usize> {
        (stage == 0).then_some(CREATIVE_VOICE_DELAY_FRAMES)
    }

    fn required_sample_rate(&self) -> Option<u32> {
        Some(SAMPLE_RATE)
    }

    fn ready_on_thread(&self) -> bool {
        true
    }

    fn process(&mut self, frames: &mut [[f32; 2]], _: Option<Input<'_>>) {
        let axes = self.control.axes.load(Ordering::Relaxed);
        if axes != self.applied {
            let (x, y) = (f32::from_bits(axes as u32), f32::from_bits((axes >> 32) as u32));
            match &mut self.stereo {
                Stereo::Colour(channels) => channels.iter_mut().for_each(|channel| channel.set(x, y)),
                Stereo::Scream(channels) => channels.iter_mut().for_each(|channel| channel.set(x, y)),
            }
            self.applied = axes;
        }
        match &mut self.stereo {
            Stereo::Colour([l, r]) => frames.iter_mut().for_each(|f| *f = [l.process_sample(f[0]), r.process_sample(f[1])]),
            Stereo::Scream([l, r]) => frames.iter_mut().for_each(|f| *f = [l.process_sample(f[0]), r.process_sample(f[1])]),
        }
    }
}

/// Create the stage off the audio thread. Colour takes signed pitch/tone (−1..1), Scream takes depth/rasp (0..1).
/// The declared delay is the pitch window’s center. Pitch-shifted transients may arrive either side of it.
pub fn creative_voice_controlled(kind: CreativeVoice, x: f32, y: f32) -> Result<(Effect, CreativeControl), String> {
    let range = kind.min()..=1.;
    if !(range.contains(&x) && range.contains(&y)) {
        return Err(format!("{kind:?} controls must both be in {}..=1", kind.min()));
    }
    let rate = f64::from(SAMPLE_RATE);
    let stereo = match kind {
        CreativeVoice::Colour => Stereo::Colour(std::array::from_fn(|_| VoiceColour::new(rate))),
        CreativeVoice::Scream => Stereo::Scream(std::array::from_fn(|_| Scream::new(rate))),
    };
    let control = CreativeControl { kind, axes: Arc::new(AtomicU64::new(encode(x, y))) };
    // The sentinel contains invalid float bits. The first packet applies both initial values before it processes a sample.
    Ok((Effect::Custom(Box::new(Creative { stereo, control: control.clone(), applied: u64::MAX })), control))
}

#[cfg(test)]
#[path = "../tests/support/alloc.rs"]
mod alloc;

#[cfg(test)]
mod tests {
    use llcable_routing::{AlignmentMode, Bus, Router, Send, Tap};

    use super::*;

    #[test]
    fn automatic_alignment_delays_only_the_dry_copy_at_a_voice_colour_merge() {
        let (colour, _) = creative_voice_controlled(CreativeVoice::Colour, 0., 0.).unwrap();
        let bus = |taps: &[Tap], effects| Bus { sends: taps.iter().copied().map(Send::unity).collect(), effects };
        let buses = vec![bus(&[Tap::Input(0)], vec![]), bus(&[Tap::Input(0)], vec![colour]), bus(&[Tap::Bus(0), Tap::Bus(1)], vec![])];
        let mut router = Router::new_with_alignment_modes(SAMPLE_RATE, 193, 1, buses, &[AlignmentMode::Automatic; 3]).unwrap();
        let delay = 576;
        assert_eq!(router.send_delay_frames(2, 0), Some(delay));
        assert_eq!(router.send_delay_frames(2, 1), Some(0));
        let input: Vec<_> = (0..4 * delay).map(|i| [((i % 63 + 1) as f32) / 256., -((i % 37 + 1) as f32) / 256.]).collect();
        let mut frame = 0usize;
        for packet in input.chunks(193) {
            router.process_stereo(&[packet]).unwrap();
            assert_eq!(router.output(0).unwrap(), packet, "the dry-only sibling was delayed");
            for (&wet, &mixed) in router.output(1).unwrap().iter().zip(router.output(2).unwrap()) {
                let want = frame.checked_sub(delay).map_or([0.; 2], |i| input[i]);
                assert_eq!(wet, want);
                assert_eq!(mixed, want.map(|x| 2. * x));
                frame += 1;
            }
        }
    }

    #[test]
    fn native_packets_match_each_mono_channel_including_live_edits_and_latency() {
        let rate = f64::from(SAMPLE_RATE);
        for kind in [CreativeVoice::Colour, CreativeVoice::Scream] {
            assert!(creative_voice_controlled(kind, f32::NAN, 1.).is_err());
            assert!(creative_voice_controlled(kind, kind.min() - 0.1, 1.).is_err());
            let (Effect::Custom(mut effect), control) = creative_voice_controlled(kind, 0., 0.).unwrap() else { unreachable!() };
            let control = control.clone();
            assert_eq!(effect.latency_frames(0), Some(VoiceColour::new(rate).latency_frames() as usize));
            assert_eq!(effect.latency_frames(1), None);
            assert!(effect.ready_on_thread());
            let mut colour: [_; 2] = std::array::from_fn(|_| VoiceColour::new(rate));
            let mut scream: [_; 2] = std::array::from_fn(|_| Scream::new(rate));
            let mut t = 0;
            for (index, size) in [1, 1679, 128, 471, 2048, 0, 3, 81, 1801, 96].into_iter().enumerate() {
                let x = if index % 2 == 0 { kind.min() } else { 0.72 };
                let y = if index % 3 == 0 { 1. } else { 0. };
                control.set(x, y);
                control.set(f32::NAN, 0.); // An invalid control edit must not replace the valid pair.
                let mut packet: Vec<_> = (0..size)
                    .map(|i| [((t + i) % 87) as f32 * 0.002, if index < 2 { 0. } else { ((t + i) % 211) as f32 * -0.001 }])
                    .collect();
                let original = packet.clone();
                let before = alloc::calls();
                effect.process(&mut packet, None);
                assert_eq!(alloc::calls() - before, 0);
                for channel in 0..2 {
                    let mut expected: Vec<_> = original.iter().map(|frame| frame[channel]).collect();
                    match kind {
                        CreativeVoice::Colour => {
                            colour[channel].set(x, y);
                            colour[channel].process(&mut expected);
                        }
                        CreativeVoice::Scream => {
                            scream[channel].set(x, y);
                            scream[channel].process(&mut expected);
                        }
                    }
                    for (frame, want) in packet.iter().zip(expected) {
                        assert_eq!(frame[channel].to_bits(), want.to_bits());
                    }
                }
                t += size;
            }
        }
    }
}
