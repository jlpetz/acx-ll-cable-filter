//! Shared-mode recorder of the app ring with Windows' stereo-float to mono-PCM conversion enabled.
use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::WaitForMultipleObjects;

use super::*;

const LEAD: usize = 48_000;
const ACTIVE: usize = 96_000;
const TAIL: usize = 24_000;

// Use independent, exactly representable, even PCM16 codes, so the stereo average has no fractional LSB.
// The prefix checks left-only, right-only, cancellation and common-mode signals before the varying payload.
fn codes(i: usize) -> [i16; 2] {
    if i < 4 {
        return [[16_000, 0], [0, -24_000], [8_000, -8_000], [10_000, 10_000]][i];
    }
    let mix = |mut x: u32| {
        x ^= x >> 16;
        x = x.wrapping_mul(0x21f0_aaad);
        x ^= x >> 15;
        ((x & 0x3fff) as i16 - 8192) * 2
    };
    [mix(i as u32 + 127), mix(i as u32 + 1_000_007)]
}

fn expected(i: usize) -> i32 {
    let [l, r] = codes(i);
    (i32::from(l) + i32::from(r)) / 2
}

#[derive(Clone, Copy)]
struct Received {
    mono: i16,
    at: u64,
}

struct Recording {
    samples: Vec<Received>,
    packets: Vec<(u32, Option<u64>, u64)>,
    lost: u64,
    discontinuities: u64,
}

fn record(endpoint: &Endpoint, order: &str, stop: &AtomicBool) -> Result<Recording, String> {
    let _com = Com::mta()?;
    let device = find_endpoint(endpoint)?;
    let cap = || -> Result<Capture, String> {
        let spec = StreamSpec { mode: Mode::Communications, ..StreamSpec::SHARED_FLOAT };
        let mono = WaveFormat::new(16, 16, SampleType::Int, protocol::SAMPLE_RATE as usize, 1, Some(4));
        let client = init_format(&device, Direction::Capture, &spec, false, &mono, true).map_err(|e| e.to_string())?;
        let mix = client.client.get_mixformat().map_err(werr)?;
        println!(
            "Communications client {} with conversion, engine mix {}, {}",
            describe_format(&mono),
            describe_format(&mix),
            client.describe()
        );
        let cap = Capture::new(client, None).map_err(|e| e.to_string())?;
        cap.start()?;
        cap.event.wait_for_event(2000).map_err(werr)?;
        Ok(cap)
    };
    let helper = || -> Result<Capture, String> {
        let c = new_client(&device, true, false).map_err(|e| e.to_string())?;
        let format = Format::Float.wave();
        let period = c.get_shared_mode_engine_period(&format).map_err(werr)?.min;
        let spec = StreamSpec { mode: Mode::Raw, period_frames: Some(period), ..StreamSpec::SHARED_FLOAT };
        let helper = Capture::open(endpoint, spec)?;
        helper.start()?;
        helper.event.wait_for_event(2000).map_err(werr)?;
        println!("RAW helper: {}", helper.opened.describe());
        Ok(helper)
    };
    let (mut capture, mut helper) = match order {
        "before" => {
            let helper = helper()?;
            (cap()?, Some(helper))
        }
        "after" => (cap()?, Some(helper()?)),
        _ => (cap()?, None),
    };
    println!(
        "Communications engine period with all requested clients running: {:?} frames",
        capture.opened.client.get_current_shared_mode_engine_period().ok().map(|(_, frames)| frames)
    );
    let mut samples = Vec::with_capacity(2 * (LEAD + ACTIVE + TAIL));
    let mut packets = Vec::with_capacity(8_192);
    let mut clipped = false;
    let mut handles = vec![llcable_wasapi::event_handle(&capture.event)];
    if let Some(h) = &helper {
        handles.push(llcable_wasapi::event_handle(&h.event));
    }
    let start = Instant::now();
    let _audio = ProAudio::join();
    while !stop.load(Acquire) && start.elapsed() < Duration::from_secs(10) {
        // SAFETY: both clients keep their event handles live while this array is in use.
        let wake = unsafe { WaitForMultipleObjects(&handles, false, 100) };
        if wake == WAIT_OBJECT_0 {
            capture.drain_packets(|p| {
                if packets.len() == packets.capacity() || samples.len() + p.frames as usize > samples.capacity() {
                    clipped = true;
                    return;
                }
                packets.push((p.frames, p.qpc_hns, p.host_qpc));
                if p.silent {
                    samples.resize(samples.len() + p.frames as usize, Received { mono: 0, at: p.host_qpc });
                } else {
                    samples.extend(p.bytes.as_chunks::<2>().0.iter().map(|&b| Received { mono: i16::from_le_bytes(b), at: p.host_qpc }));
                }
            })?;
        } else if wake.0 == WAIT_OBJECT_0.0 + 1 {
            helper.as_mut().expect("second handle is the helper").drain_packets(|_| {})?;
        } else if wake != WAIT_TIMEOUT {
            return Err(format!("unexpected capture wait: {wake:?}"));
        }
    }
    capture.stop();
    if let Some(mut h) = helper {
        h.stop()
    }
    if clipped {
        return Err("capture log overflow".into());
    }
    Ok(Recording { samples, packets, lost: capture.lost_frames, discontinuities: capture.discontinuities })
}

pub(super) fn run(args: &[String]) -> Result<Verdict, String> {
    let opts = Opts::parse(args, &["--path", "--mic", "--helper"], &[])?;
    let order = opts.value("--helper", "none".to_string())?;
    if !matches!(order.as_str(), "none" | "before" | "after") {
        return Err("--helper expects none, before or after".into());
    }
    let _com = Com::mta()?;
    let target = Target::of(&opts)?;
    let endpoint = cable_capture(&opts, &target)?;
    let device = target.open()?;
    if read_stats(&device)?.flags & STATS_ATTACHED != 0 {
        return Err("stop the current feed before running this probe".into());
    }
    let d = find_endpoint(&endpoint)?;
    // Use one ordinary endpoint period of headroom for every helper configuration on that endpoint.
    let period = d.get_iaudioclient().map_err(werr)?.get_device_period().map_err(werr)?.0;
    let target = ((period as u64 * u64::from(protocol::SAMPLE_RATE) + 5_000_000) / 10_000_000).max(1);
    println!("{}: RAW helper {order}, ring fill {target} frames", endpoint.name);
    let ring = RingMemory::new(8192).map_err(|e| e.to_string())?;
    Writer::new(&ring).produce(target, |_| [0.; 2]);
    let attached = device.attach(ring).map_err(|e| e.error.to_string())?;
    let mut stamps = vec![0u64; ACTIVE];
    let stop = AtomicBool::new(false);
    let mut reader = 0;
    let frequency = qpc_frequency();
    let (recording, underruns) = thread::scope(|s| -> Result<_, String> {
        let task = s.spawn(|| record(&endpoint, &order, &stop));
        let mut writer = Writer::new(attached.ring());
        let hdr = attached.ring().header();
        let tick = Tick::new();
        let _audio = ProAudio::join();
        let begin = Instant::now();
        let mut initial_underruns = None;
        while writer.write_frame() < (LEAD + ACTIVE + TAIL) as u64 && begin.elapsed() < Duration::from_secs(10) && !task.is_finished() {
            let start = writer.write_frame();
            let n = top_up(target, writer.fill(), writer.free());
            if n != 0 {
                let written = writer.produce(n, |pos| {
                    let index = (pos as usize).wrapping_sub(LEAD);
                    if index < ACTIVE { codes(index).map(|s| f32::from(s) / 32768.) } else { [0.; 2] }
                });
                let at = qpc_now();
                let lo = (start as usize).saturating_sub(LEAD).min(ACTIVE);
                let hi = ((start + written) as usize).saturating_sub(LEAD).min(ACTIVE);
                stamps[lo..hi].fill(at);
                if lo < hi {
                    initial_underruns.get_or_insert_with(|| hdr.underrun_frames.load(Relaxed));
                    reader = hdr.packet_frames.load(Acquire);
                }
            }
            tick.wait();
        }
        let underruns = hdr.underrun_frames.load(Relaxed).saturating_sub(initial_underruns.unwrap_or(0));
        stop.store(true, Release);
        Ok((task.join().map_err(|_| "recorder panicked")?, underruns))
    })?;
    let _ = attached.detach().map_err(|e| e.to_string())?;
    let r = recording?;
    let signature: Vec<_> = (0..12).map(expected).collect();
    let first = r.samples.windows(signature.len()).position(|w| w.iter().zip(&signature).all(|(s, &v)| (i32::from(s.mono) - v).abs() <= 1));
    let Some(first) = first else {
        let first_loud = r.samples.iter().position(|p| p.mono.unsigned_abs() > 100).unwrap_or(0);
        let seen: Vec<_> = r.samples.iter().skip(first_loud).take(12).map(|p| p.mono).collect();
        return Err(format!("no complete mono signature: first observed {seen:?}, expected {signature:?}"));
    };
    let last = first + ACTIVE;
    if first < 240 || r.samples.len() < last + 240 || stamps.contains(&0) {
        return Err("missing one or both clip edges or publication times".into());
    }
    let delta = |(i, s): (usize, &Received)| (expected(i) - i32::from(s.mono)).abs();
    let active = &r.samples[first..last];
    let max_error = active.iter().enumerate().map(delta).max().unwrap();
    let edges = r.samples[first - 240..first].iter().chain(&r.samples[last..last + 240]).map(|s| s.mono.unsigned_abs()).max().unwrap();
    let samples = |v| Weighted { value: v, weight: 1 };
    let mut receipt: Vec<_> =
        active.iter().zip(stamps).map(|(s, t)| samples(latency::ticks_to_hns(s.at as i64 - t as i64, frequency))).collect();
    let packet_window: Vec<_> = r.packets.iter().filter(|(_, _, host)| (active[0].at..=active[ACTIVE - 1].at).contains(host)).collect();
    let mut wake: Vec<_> =
        packet_window.iter().filter_map(|&&(_, ts, host)| Some(samples(latency::qpc_to_hns(host, frequency) - ts? as i64))).collect();
    let frames: BTreeSet<_> = packet_window.iter().map(|p| p.0).collect();
    println!(
        "Driver reader {reader} frames; Communications capture packets {frames:?}. Compared {ACTIVE} frames, maximum error {max_error} PCM16 LSB, silence max {edges} LSB, lost {} frames, {} discontinuities, {} ring underrun frames after warm-up.",
        r.lost, r.discontinuities, underruns
    );
    let timing = latency::summarize(&mut receipt).unwrap();
    println!("Ring publication to Communications GetBuffer: {}", latency_text(&timing));
    let Some(stamps) = latency::summarize(&mut wake).filter(|s| s.count == packet_window.len() as u64) else {
        return Err("the test clip has a capture packet without a valid device timestamp".into());
    };
    println!(
        "First-frame device stamp to GetBuffer: p50 {:.3} ms, p99 {:.3} ms over {} packets",
        stamps.p50 as f64 / 10_000.,
        stamps.p99 as f64 / 10_000.,
        stamps.count
    );
    Ok(if max_error <= 1 && edges <= 1 && r.lost == 0 && r.discontinuities == 0 && underruns == 0 && timing.min >= 0 {
        Verdict::Pass
    } else {
        Verdict::Fail
    })
}
