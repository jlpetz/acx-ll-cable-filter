//! An opt-in, sample-level check from the app's input to a separate recording client on its direct output.
use llcable_wasapi::Capture;
use nf_core::dsp::slip::SlipResampler;
use nf_stages::synth::{Voice, speech_like};
use nf_vmic::cables::EndpointKind;
use nf_vmic::roles::Snapshot;
use windows::Win32::Foundation::WAIT_OBJECT_0;
use windows::Win32::System::Threading::WaitForSingleObject;

use super::*;
use crate::api::{ChainRecording, DeviceSelection, Engine, EngineConfig, IoConfig, OutputBackend, ProcessingConfig};

const RATE: usize = SAMPLE_RATE as usize;
const MARK: usize = 64;

/// Use different, exactly representable sequences on either side of the gap. A cut or fade at the return changes the marker.
fn clip() -> (Vec<f32>, [usize; 2]) {
    let speech = speech_like(RATE, Voice::LOW, 17);
    let voice = &speech.samples[speech.syllables[0].clone()];
    let mut audio = voice.to_vec();
    let end = audio.len();
    audio.extend((0..MARK).map(|i| (129 + 11 * i) as f32 / 8192.));
    audio.resize(audio.len() + RATE, 0.);
    let start = audio.len();
    audio.extend((0..MARK).map(|i| -((193 + 7 * i) as f32) / 8192.));
    audio.extend_from_slice(voice);
    (audio, [end, start])
}

fn find(samples: &[f32], marker: &[f32]) -> usize {
    let mut found = samples.windows(marker.len()).enumerate().filter(|(_, window)| *window == marker);
    let offset = found.next().expect("complete marker missing or altered").0;
    assert!(found.next().is_none(), "marker ambiguous");
    offset
}

fn zero_gap(label: &str, samples: &[f32], audio: &[f32], [end, start]: [usize; 2]) -> (usize, usize) {
    let last = find(samples, &audio[end..end + MARK]) + MARK;
    let first = find(samples, &audio[start..start + MARK]);
    let gap = &samples[last..first];
    let noisy = gap.iter().filter(|v| v.to_bits() != 0).count();
    let peak = gap.iter().copied().map(f32::abs).fold(0., f32::max);
    eprintln!("{label}: {} silent frames, {noisy} nonzero float words, peak {peak:e}, all {MARK} returning samples exact", gap.len());
    assert_eq!(noisy, 0);
    (gap.len(), first)
}

/// Between separately clocked streams the output drift controller can intentionally slip one frame. Reconstruct the
/// expected cable waveform from the authored samples and the logged slip decisions, including both edges of the gap.
fn check_cable(recorded: &[f32], chain: &ChainRecording, audio: &[f32], marker: usize, chain_onset: usize) -> usize {
    let offset = chain_onset - marker;
    let begin = chain_onset - RATE - MARK;
    let end = chain_onset + MARK;
    let initial = begin / BLOCK;
    let final_block = end.div_ceil(BLOCK);
    let mut rs = SlipResampler::new();
    let mut expected = Vec::new();
    let mut slipped_frames = 0;
    for (block, facts) in chain.blocks[initial - 1..final_block].iter().enumerate() {
        let index = initial - 1 + block;
        let from = index * BLOCK - offset;
        let sink = &facts.output;
        let frames = (BLOCK as isize + isize::from(sink.slip)) as usize;
        let mut corrected = [0.; BLOCK + 1];
        rs.resample(&audio[from..from + BLOCK], &mut corrected[..frames]);
        if block > 0 {
            assert!(
                !sink.skipped && !sink.underrun && sink.dropped + sink.zeros + sink.silence == 0,
                "interrupted output at block {index}"
            );
            expected.extend_from_slice(&corrected[..frames]);
            slipped_frames += usize::from(sink.slip.unsigned_abs());
        }
    }
    // Use part of the end marker as an anchor. The silence and the returning marker are independently checked after alignment.
    let anchor = begin % BLOCK + 8;
    let anchor_at = find(recorded, &expected[anchor..anchor + 16]);
    let got = &recorded[anchor_at - anchor..][..expected.len()];
    assert!(got.iter().zip(&expected).all(|(g, e)| g.to_bits() == e.to_bits()), "altered samples between the two markers");
    let longest_zero_run = got.split(|s| s.to_bits() != 0).map(<[f32]>::len).max().unwrap();
    // Fractional interpolation uses two neighbouring frames at either edge of silence in a slipped block.
    assert!(longest_zero_run.abs_diff(RATE) <= slipped_frames + 4, "unexpected residual in silence");
    longest_zero_run
}

#[test]
#[ignore = "uses virtual cables B (signal) and A (app direct output, independent recorder, and far-end reference)"]
fn bypass_and_latency_passthrough_preserve_digital_silence_on_cables() {
    let _com = Com::mta().unwrap();
    let snapshot = Snapshot::read().unwrap();
    let cable = |s: &str| snapshot.cable_labelled(&s.parse().unwrap()).unwrap().expect("install both LLCables A and B");
    let (a, b) = (cable("A"), cable("B"));
    let endpoint = |id, role| snapshot.resolve(id, role).endpoint().expect("missing installed cable endpoint").id.clone();
    let (source, feed) = (endpoint(b, EndpointKind::Microphone), endpoint(b, EndpointKind::Speakers));
    let (dest, reference) = (endpoint(a, EndpointKind::Microphone), endpoint(a, EndpointKind::Speakers));
    let devices = DeviceEnumerator::new().unwrap();
    let feed = devices.get_device(&feed).unwrap();
    let far = devices.get_device(&reference).unwrap();
    let (audio, markers) = clip();
    let far_signal: Vec<_> = (0..3 * RATE).map(|i| 0.12 * (i as f32 * (std::f32::consts::TAU * 431. / RATE as f32)).sin()).collect();
    for passthrough in [false, true] {
        let name = if passthrough { "AEC3 + RNNoise in latency passthrough" } else { "app bypass" };
        let config = EngineConfig {
            devices: DeviceSelection { mic: Some(source.clone()), reference: Some(reference.clone()), ..Default::default() },
            processing: ProcessingConfig { aec_enabled: passthrough, noise_enabled: passthrough, ..Default::default() },
            io: IoConfig { output_backend: OutputBackend::DriverRing, direct_cable: Some(a.to_string()), ..Default::default() },
            ..Default::default()
        };
        let engine = Engine::new();
        engine.start(&config).unwrap();
        let status = engine.status();
        assert_eq!(status.state, EngineState::Running);
        assert_eq!(status.reference.is_some(), passthrough, "missing AEC reference");
        assert!(status.mic.unwrap().exclusive.is_some(), "expected exclusive mic");
        // Engage the real latency test's delay-preserving switch while supplying an exactly identifiable stimulus in place of its sweeps.
        let guard = Restore::engage(&engine.inner, passthrough);
        let chain = engine.record_chain(8.).unwrap();
        let mut player = RenderStream::open(&feed, 1_000_000).unwrap();
        let mut far_end = RenderStream::open(&far, 1_000_000).unwrap();
        let mut recorder = Capture::open(&dest).unwrap();
        assert!(recorder.info().exclusive && recorder.info().channels == 2);
        let mut signal = Player::new(&audio, RATE / 2);
        let mut reference_signal = Player::new(&far_signal, 0);
        let fill = 2_400;
        signal.top_up(&mut player, fill).unwrap();
        reference_signal.top_up(&mut far_end, fill).unwrap();
        let stop_after = RATE / 2 + audio.len() + RATE / 2;
        let mut captured = Vec::with_capacity(stop_after + 2 * recorder.capacity());
        let mut packet = vec![[0.; 2]; recorder.capacity()];
        let mut next_position = None;
        let mut gaps = 0;
        let priority = Mmcss::enter(MmcssPriority::Critical);
        recorder.start().unwrap();
        far_end.start().unwrap();
        player.start().unwrap();
        let deadline = Instant::now() + Duration::from_secs(6);
        while captured.len() < stop_after {
            assert!(Instant::now() < deadline, "capture failed to deliver the complete programme");
            // SAFETY: recorder owns this handle on the calling thread through the entire wait.
            assert_eq!(unsafe { WaitForSingleObject(recorder.event(), 500) }, WAIT_OBJECT_0, "reader stopped");
            if let Some(p) = recorder.read(&mut packet).unwrap() {
                if let Some(pos) = p.position {
                    gaps += usize::from(next_position.is_some_and(|expected| expected != pos));
                    next_position = Some(pos + p.frames as u64);
                }
                captured.extend_from_slice(&packet[..p.frames]);
            }
            assert!(signal.top_up(&mut player, fill).unwrap() > 0, "source playback starved");
            assert!(reference_signal.top_up(&mut far_end, fill).unwrap() > 0, "far-end playback starved");
        }
        player.stop();
        far_end.stop();
        recorder.stop();
        drop(priority);
        let chain = chain.stop();
        drop(guard);
        engine.stop();
        assert_eq!((gaps, chain.lost_blocks), (0, 0), "missing recording packets");
        assert!(chain.blocks.iter().all(|b| {
            b.settings.aec_enabled == passthrough && b.settings.noise_enabled == passthrough && b.settings.passthrough == passthrough
        }));
        if passthrough {
            assert!(chain.reference.iter().any(|x| x.abs() > 0.05), "missing far-end sound");
        }
        let mut output: Vec<f32> = Vec::with_capacity(captured.len());
        for frame in captured {
            assert_eq!(frame[0].to_bits(), frame[1].to_bits(), "cable recording channels differed");
            output.push(frame[0]);
        }
        let (mic_gap, mic_onset) = zero_gap("chain input", &chain.mic, &audio, markers);
        let (chain_gap, chain_onset) = zero_gap("chain output", &chain.output, &audio, markers);
        assert_eq!((mic_gap, chain_gap), (RATE, RATE));
        let chain_delay = chain_onset - mic_onset;
        assert_eq!(chain_delay, (status.chain_latency_ms * (RATE as f32 / 1000.)).round() as usize);
        let cable_gap = check_cable(&output, &chain, &audio, markers[1], chain_onset);
        eprintln!(
            "{name}: chain delay {chain_delay} frames, {cable_gap} consecutive stereo frames of exact silence and \
             returning marker exact after clock correction"
        );
    }
}
