//! Loopback through exclusive streams or through the shared engine's selected 24-in-32 device format.
use llcable_wasapi::convert::{SampleFormat, from_mono};
use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::WaitForMultipleObjects;

use super::*;

const FRAMES: usize = 24_000;
const SILENCE_FRAMES: usize = 4_800;

struct Clip {
    encoded: Vec<u8>,
    expected: Vec<[u8; 8]>,
}

impl Clip {
    fn new(format: Format) -> Result<Self, String> {
        let mut input = Vec::with_capacity(2 * FRAMES);
        let mut expected = Vec::with_capacity(FRAMES);
        for i in 0..FRAMES {
            // Each lane carries a different 24-bit integer sequence. Include exact clip limits, overrange and fractional LSBs.
            let lane = |code: i32| (code as f32 / 8_388_608., code);
            let phase = i as i32;
            let frame = match i {
                0 => [(1.25, 8_388_607), (-1.25, -8_388_608)],
                1 => [(-1., -8_388_608), (1., 8_388_607)],
                2 => [(0.1, 838_861), (-0.1, -838_861)],
                3 => [lane(-1), lane(1)],
                _ => [lane(((phase * 49999 + 19) & 0xff_ffff) - 0x80_0000), lane(((phase * 7237 + 71) & 0xff_ffff) - 0x80_0000)],
            };
            input.extend(frame.map(|(sample, _)| sample));
            let words = frame.map(|(sample, code)| match format {
                Format::Float => sample.to_le_bytes(),
                Format::Pcm24 => (code << 8).to_le_bytes(),
            });
            expected.push(words.as_flattened().try_into().unwrap());
        }
        let sample_format = match format {
            Format::Float => SampleFormat::F32,
            Format::Pcm24 => SampleFormat::I24In32,
        };
        // Feed the production encoder the interleaved sample sequence with unit stride to preserve distinct channel values.
        let mut encoded = vec![0; FRAMES * 8];
        let written = from_mono(sample_format, 1, &input, &mut encoded);
        if written != input.len() || encoded != expected.as_flattened() {
            return Err(format!("the app encoder produced different words from the {} reference", format.name()));
        }
        Ok(Self { encoded, expected })
    }

    fn shared_pcm24() -> Self {
        // Stay below the shared engine's limiter. Both stereo lanes exercise the low valid bits and convert to float32 exactly.
        let expected: Vec<[u8; 8]> = (0..FRAMES as i32)
            .map(|i| {
                let sample = |x: i32| (((x & 0x3f_ffff) - 0x20_0000) as f32 / 8_388_608.).to_le_bytes();
                let words = [sample(i * 49_999 + 19), sample(i * 7_237 + 71)];
                words.as_flattened().try_into().unwrap()
            })
            .collect();
        Self { encoded: expected.as_flattened().to_vec(), expected }
    }
}

struct Comparison<'a> {
    expected: &'a [[u8; 8]],
    leading: usize,
    compared: usize,
    trailing: usize,
    first_error: Option<(usize, [u8; 8])>,
    bad_padding: usize,
    pcm: bool,
}

impl<'a> Comparison<'a> {
    fn new(expected: &'a [[u8; 8]], pcm: bool) -> Self {
        Self { expected, leading: 0, compared: 0, trailing: 0, first_error: None, bad_padding: 0, pcm }
    }

    fn observe(&mut self, frame: [u8; 8]) {
        if self.pcm {
            self.bad_padding += usize::from(frame[0] != 0) + usize::from(frame[4] != 0);
        }
        if self.compared == 0 && frame == [0; 8] {
            self.leading += 1;
        } else if let Some(expected) = self.expected.get(self.compared) {
            if *expected != frame {
                self.first_error.get_or_insert((self.compared, frame));
            }
            self.compared += 1;
        } else {
            if frame != [0; 8] {
                self.first_error.get_or_insert((self.compared + self.trailing, frame));
            }
            self.trailing += 1;
        }
    }

    fn passed(&self) -> bool {
        self.compared == self.expected.len()
            && self.first_error.is_none()
            && self.bad_padding == 0
            && self.leading != 0
            && self.trailing != 0
    }
}

pub(super) fn run(args: &[String]) -> Result<Verdict, String> {
    let opts = Opts::parse(args, &["--path", "--mic"], &["--tap", "--shared-pcm24"])?;
    if opts.flag("--shared-pcm24") && opts.flag("--tap") {
        return Err("--tap applies to the exclusive format tests; use --shared-pcm24 on its own".into());
    }
    let target = Target::of(&opts)?;
    let _com = Com::mta()?;
    let listed = sessions::cable_endpoints().map_err(|e| e.to_string())?;
    let speakers = cable_endpoint(&listed, &target, EndpointKind::Speakers)?;
    let mic = cable_endpoint(&listed, &target, mic_kind(&opts)?)?;
    let driver = target.open()?;
    let stats = read_stats(&driver)?;
    if stats.flags & STATS_ATTACHED != 0 {
        return Err("A feed is attached. Stop the feed before testing the cable's playback-to-recording path.".into());
    }
    let render = find_endpoint(&speakers)?;
    let capture = find_endpoint(&mic)?;
    if opts.flag("--shared-pcm24") {
        println!("{} -> {} (shared, DEFAULT mode)", speakers.name, mic.name);
        return shared_pcm24(&render, &capture);
    }
    println!("{} -> {} (48 kHz stereo exclusive)", speakers.name, mic.name);
    let mut passed = 0;
    for format in [Format::Float, Format::Pcm24] {
        let clip = Clip::new(format)?;
        for first in [Direction::Capture, Direction::Render] {
            println!("\n{}, {first:?} first", format.name());
            match case(&render, &capture, &driver, format, first, &clip, opts.flag("--tap").then_some(target.id)) {
                Ok(()) => passed += 1,
                Err(e) => eprintln!("FAIL: {e}"),
            }
        }
    }
    println!("\n{passed}/4 format and open-order cases passed");
    Ok(if passed == 4 { Verdict::Pass } else { Verdict::Fail })
}

fn is_device_pcm24(format: &WaveFormat) -> bool {
    matches!(format.get_subformat(), Ok(SampleType::Int))
        && format.get_bitspersample() == 32
        && format.get_validbitspersample() == 24
        && format.get_samplespersec() == 48_000
        && format.get_nchannels() == 2
        && format.get_blockalign() == 8
}

fn shared_pcm24(render: &wasapi::Device, capture: &wasapi::Device) -> Result<Verdict, String> {
    // Windows normally reports float32 from GetMixFormat even when the engine runs the device at PCM24.
    let selected = || -> Result<bool, String> {
        let mut both_pcm = true;
        for (role, device) in [("Playback", render), ("Recording", capture)] {
            let format = device.get_device_format().map_err(|e| format!("{role} PKEY_AudioEngine_DeviceFormat: {e}"))?;
            println!("{role} device format: {}", describe_format(&format));
            both_pcm &= is_device_pcm24(&format);
        }
        Ok(both_pcm)
    };
    if !selected()? {
        println!("INCONCLUSIVE: select 48 kHz stereo 24-in-32 PCM on both endpoints in Sound before running this check");
        return Ok(Verdict::Inconclusive);
    }
    let spec = StreamSpec { mode: Mode::Default, ..StreamSpec::SHARED_FLOAT };
    let open = |device, dir| open_client(device, dir, &spec).map_err(|e| e.to_string());
    let mut recorder = Capture::new(open(capture, Direction::Capture)?, None).map_err(|e| e.to_string())?;
    let mut player = Render::new(open(render, Direction::Render)?, None).map_err(|e| e.to_string())?;
    let clip = Clip::shared_pcm24();
    player.fill().map_err(|e| e.to_string())?;
    recorder.start()?;
    player.opened.client.start_stream().map_err(werr)?;
    let result = stream(&mut player, &mut recorder, &clip, Format::Float, None);
    if !selected()? {
        println!("INCONCLUSIVE: the selected device format changed during the check");
        return Ok(Verdict::Inconclusive);
    }
    match result {
        Ok(report) => {
            println!("PASS: {report}");
            Ok(Verdict::Pass)
        }
        Err(e) => {
            eprintln!("FAIL: {e}");
            Ok(Verdict::Fail)
        }
    }
}

fn probe(device: &wasapi::Device, dir: Direction, format: Format) -> Result<Result<Opened, Refusal>, String> {
    let support = is_format_supported(device, &format.wave(), true)?.0;
    let spec = StreamSpec { exclusive: true, format, period_frames: None, mode: Mode::Default };
    let result = open_client(device, dir, &spec);
    print!("{dir:?} {}, IsFormatSupported {}, ", describe_format(&format.wave()), hresult::name(support));
    match &result {
        Ok(opened) => println!("Initialize S_OK, {} frames", opened.period_frames()),
        Err(e) => println!("{e}"),
    }
    Ok(result)
}

fn case(
    render: &wasapi::Device, capture: &wasapi::Device, driver: &Device, format: Format, first: Direction, clip: &Clip, tap: Option<CableId>,
) -> Result<(), String> {
    let second = if first == Direction::Capture { Direction::Render } else { Direction::Capture };
    let device = |dir| if dir == Direction::Render { render } else { capture };
    let mismatch = if format == Format::Float { Format::Pcm24 } else { Format::Float };
    let start_render = |opened| -> Result<Render, String> {
        let mut r = Render::new(opened, None).map_err(|e| e.to_string())?;
        r.fill().map_err(|e| e.to_string())?;
        r.opened.client.start_stream().map_err(werr)?;
        Ok(r)
    };
    let start_capture = |opened| -> Result<Capture, String> {
        let c = Capture::new(opened, None).map_err(|e| e.to_string())?;
        c.start()?;
        Ok(c)
    };
    // Keep the first client's COM objects and running stream across both attempts on the opposite endpoint.
    let first_open = probe(device(first), first, format)?.map_err(|e| e.to_string())?;
    let retry = || -> Result<Opened, String> {
        let before = read_stats(driver)?.loopback.refused_opens;
        let refusal = match probe(device(second), second, mismatch)? {
            Ok(_) => return Err("the incompatible second stream opened".into()),
            Err(e) => e,
        };
        let after = read_stats(driver)?.loopback.refused_opens;
        println!("loopback refused opens {before} -> {after}");
        if refusal.hr != AUDCLNT_E_UNSUPPORTED_FORMAT || refusal.call != "Initialize" || after <= before {
            return Err(format!("the expected loopback refusal was not confirmed ({refusal})"));
        }
        probe(device(second), second, format)?.map_err(|e| format!("matching retry failed: {e}"))
    };
    let (mut player, mut recorder) = if first == Direction::Capture {
        let recorder = start_capture(first_open)?;
        (start_render(retry()?)?, recorder)
    } else {
        let player = start_render(first_open)?;
        (player, start_capture(retry()?)?)
    };
    let report = stream(&mut player, &mut recorder, clip, format, tap)?;
    println!("PASS {report}");
    Ok(())
}

fn stream(player: &mut Render, recorder: &mut Capture, clip: &Clip, format: Format, tap: Option<CableId>) -> Result<String, String> {
    let mut check = Comparison::new(&clip.expected, format == Format::Pcm24);
    let mut tap = tap.map(nf_vmic::tap::RenderTap::open).transpose().map_err(|e| format!("render tap: {e}"))?;
    let mut tap_check = Comparison::new(&clip.expected, false);
    let mut tap_buffer = [[0.; 2]; 512];
    let mut sent = 0usize;
    let handles = [llcable_wasapi::event_handle(&recorder.event), llcable_wasapi::event_handle(&player.event)];
    let deadline = Instant::now() + Duration::from_secs(3);
    let _audio = ProAudio::join();
    // Send leading and trailing silence so a clipped first/last packet is also detected.
    while Instant::now() < deadline && sent < FRAMES + 3 * SILENCE_FRAMES {
        // SAFETY: both event handles belong to live streams on this thread for this entire wait.
        let wake = unsafe { WaitForMultipleObjects(&handles, false, 500) };
        if wake == WAIT_OBJECT_0 {
            recorder.drain_packets(|packet| {
                if packet.silent {
                    for _ in 0..packet.frames {
                        check.observe([0; 8]);
                    }
                } else {
                    for &frame in packet.bytes.as_chunks::<8>().0 {
                        check.observe(frame);
                    }
                }
            })?;
        } else if wake.0 == WAIT_OBJECT_0.0 + 1 {
            player
                .fill_with(Some(|bytes: &mut [u8]| {
                    bytes.fill(0);
                    let end = sent + bytes.len() / 8;
                    let lo = sent.max(SILENCE_FRAMES);
                    let hi = end.min(SILENCE_FRAMES + FRAMES);
                    if lo < hi {
                        bytes[(lo - sent) * 8..(hi - sent) * 8]
                            .copy_from_slice(&clip.encoded[(lo - SILENCE_FRAMES) * 8..(hi - SILENCE_FRAMES) * 8]);
                    }
                    sent = end;
                }))
                .map_err(|e| e.to_string())?;
        } else if wake != WAIT_TIMEOUT {
            return Err(format!("waiting for capture/render events failed: {wake:?}"));
        }
        if let Some(tap) = &mut tap {
            while let Some(packet) = tap.read(&mut tap_buffer).map_err(|e| e.to_string())? {
                if packet.lost_frames != 0 {
                    return Err(format!("{} render tap frames lost", packet.lost_frames));
                }
                for frame in &tap_buffer[..packet.frames] {
                    let words = frame.map(|x| match format {
                        Format::Float => x.to_le_bytes(),
                        Format::Pcm24 => (((x * 8_388_608.) as i32) << 8).to_le_bytes(),
                    });
                    tap_check.observe(words.as_flattened().try_into().unwrap());
                }
            }
        }
    }
    player.opened.client.stop_stream().map_err(werr)?;
    recorder.stop();
    if !check.passed() || sent < FRAMES + 3 * SILENCE_FRAMES {
        return Err(format!(
            "submitted {sent} frames including silence; compared {}/{FRAMES}; leading/trailing silence {}/{}; first mismatch \
                            {:?}; {} nonzero PCM padding bytes",
            check.compared, check.leading, check.trailing, check.first_error, check.bad_padding
        ));
    }
    if tap.is_some() {
        if !tap_check.passed() {
            return Err(format!("render tap compared {}/{FRAMES} frames, first error {:?}", tap_check.compared, tap_check.first_error));
        }
        println!("PASS {FRAMES} consecutive stereo frames and both silent edges through the render tap");
    }
    Ok(format!(
        "{FRAMES} bit-exact consecutive stereo frames; {} leading and {} trailing silent frames{}",
        check.leading,
        check.trailing,
        if format == Format::Pcm24 { "; zero bad padding bytes, both clip limits verified" } else { "" }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_clips_match_independent_wire_words_and_have_no_silent_frames() {
        for format in [Format::Float, Format::Pcm24] {
            let clip = Clip::new(format).unwrap();
            assert_eq!(clip.expected.len(), FRAMES);
            assert!(clip.expected.iter().all(|frame| *frame != [0; 8]));
        }
    }

    #[test]
    fn shared_check_requires_both_pcm_widths_and_exercises_the_low_valid_bit() {
        assert!(is_device_pcm24(&Format::Pcm24.wave()));
        assert!(!is_device_pcm24(&Format::Float.wave()));
        assert!(!is_device_pcm24(&WaveFormat::new(32, 32, SampleType::Int, 48_000, 2, None)));
        let clip = Clip::shared_pcm24();
        let mut odd = [0; 2];
        for &frame in &clip.expected {
            for (i, &bytes) in frame.as_chunks::<4>().0.iter().enumerate() {
                let sample = f32::from_le_bytes(bytes);
                let code = sample * 8_388_608.;
                assert_eq!(code.fract(), 0.);
                assert!(sample.abs() <= 0.25);
                odd[i] += code as i32 & 1;
            }
        }
        assert_eq!(odd, [FRAMES as i32 / 2; 2]);
    }

    #[test]
    fn comparison_demands_both_edges_an_exact_sequence_and_zero_pcm_padding() {
        let clip = Clip::new(Format::Pcm24).unwrap();
        let expected = &clip.expected[..5];
        let judges = |frames: &[[u8; 8]]| {
            let mut check = Comparison::new(expected, true);
            for &frame in frames {
                check.observe(frame);
            }
            (check.passed(), check.bad_padding)
        };
        let mut frames = [[0; 8]; 7];
        frames[1..6].copy_from_slice(expected);
        assert_eq!(judges(&frames), (true, 0));
        assert!(!judges(&frames[1..]).0);
        assert!(!judges(&frames[..6]).0);
        frames[3][4] = 1;
        assert_eq!(judges(&frames), (false, 1));
        frames[3] = frames[2];
        assert_eq!(judges(&frames), (false, 0));
        frames[3] = expected[2];
        frames[6] = expected[4];
        assert!(!judges(&frames).0);
    }
}
