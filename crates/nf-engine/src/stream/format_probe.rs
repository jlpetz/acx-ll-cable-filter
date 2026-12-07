//! Live counterpart to the exclusive format selection tests. The peer pins the loopback to PCM before the app opens its stream.
use std::time::{Duration, Instant};

use nf_vmic::cables::EndpointKind;
use nf_vmic::identity::Label;
use nf_vmic::roles::Snapshot;
use wasapi::DeviceEnumerator;
use windows::Win32::Foundation::WAIT_OBJECT_0;
use windows::Win32::System::Threading::WaitForMultipleObjects;

use super::*;
use crate::sched::{Com, Mmcss, MmcssPriority};

// Windows can still report a previous exclusive owner just after it closes. Only retry while acquiring the test peer.
fn open_peer(device: &Device, pcm: &WaveFormat, direction: Direction) -> (AudioClient, usize) {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match init_exclusive(device, pcm, direction, 100_000) {
            Err(hr::AUDCLNT_E_DEVICE_IN_USE) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            other => return other.unwrap_or_else(|hr| panic!("hold PCM {direction:?}: HRESULT 0x{hr:08X}")),
        }
    }
}

#[test]
#[ignore = "uses the playback and both recording endpoints of installed virtual cable A"]
fn app_negotiates_pcm_with_an_exclusive_peer() {
    let _com = Com::mta().unwrap();
    let devices = DeviceEnumerator::new().unwrap();
    let snapshot = Snapshot::read().unwrap();
    let cable = snapshot.cable_labelled(&Label::a()).unwrap().expect("installed cable A");
    let endpoint = |role| {
        let resolved = snapshot.resolve(cable, role);
        devices.get_device(&resolved.endpoint().expect("cable A endpoint").id).unwrap()
    };
    let mic = endpoint(EndpointKind::Microphone);
    let speakers = endpoint(EndpointKind::Speakers);
    let other_mic = endpoint(EndpointKind::CallMicrophone);
    let pcm = WaveFormat::new(32, 24, SampleType::Int, SAMPLE_RATE as usize, 2, Some(3));
    let kind = ExclusiveFormat::I24In32;
    {
        let (held, frames) = open_peer(&mic, &pcm, Direction::Capture);
        let mut capture = CaptureStream::finish(held, &pcm, true, exclusive_info("held recorder", &pcm, frames, kind)).unwrap();
        capture.start().unwrap();
        let (mut output, warning) = Output::open(&speakers, true, 100_000, frames).expect("app opens the playback end");
        assert!(warning.is_none(), "{warning:?}");
        assert_eq!(output.info().exclusive, Some(kind));

        // A distinct sequence of exactly representable 24-bit samples. Queue it between silence so device startup and
        // the relative phase of the two clocks cannot affect the comparison. Collect into a fixed buffer during playback.
        let signal: Vec<_> = (0..1440).map(|i| ((i * 4091 + 17) % 65_521 - 32_760) as f32 / 32768.).collect();
        output.write_silence(output.period_frames() * 3).unwrap();
        output.write(&signal).unwrap();
        let mut packet = vec![0.; capture.max_packet_frames()];
        let mut collected = vec![0.; SAMPLE_RATE as usize / 2];
        let mut len = 0;
        let deadline = Instant::now() + Duration::from_secs(3);
        let priority = Mmcss::enter(MmcssPriority::Critical);
        output.start().unwrap();
        while len + packet.len() <= collected.len() && Instant::now() < deadline {
            output.service(false).unwrap();
            if capture.wait(1)
                && let Some(p) = capture.read_packet(&mut packet).unwrap()
            {
                collected[len..len + p.frames].copy_from_slice(&packet[..p.frames]);
                len += p.frames;
            }
        }
        output.stop();
        capture.stop();
        drop(priority);
        assert!(collected[..len].windows(signal.len()).any(|w| w == signal), "missing or altered app output in {len} recorded frames");
        eprintln!("PCM recorder held first: app selected exclusive 24-in-32, {} consecutive signal frames matched.", signal.len());
    }
    let (held_render, frames) = open_peer(&speakers, &pcm, Direction::Render);
    let event = held_render.set_get_eventhandle().unwrap();
    let player = held_render.get_audiorenderclient().unwrap();
    let codes = [2_097_153i32, -4_194_305];
    let pattern = codes.map(|s| (s << 8).to_le_bytes()).as_flattened().repeat(frames);
    let expected = codes.map(|s| s as f32 / 8_388_608.);
    player.write_to_device(&pattern, None).unwrap();
    held_render.start_stream().unwrap();
    let opts = MicOptions { low_latency: true, raw: false, exclusive: true, exclusive_floor: 480 };
    let (capture, warning) = CaptureStream::open_mic(&mic, opts).expect("app opens the recording end");
    assert!(warning.is_none(), "{warning:?}");
    assert_eq!(capture.info.exclusive, Some(kind));
    eprintln!("PCM playback held first: app selected exclusive 24-in-32 capture.");

    // V2 uses the SDK stereo reader. Check a different signed value with a nonzero 24th bit in each channel.
    let mut stereo = llcable_wasapi::Capture::open(&other_mic.get_id().unwrap()).expect("v2 opens the other recording output");
    assert!(stereo.info().exclusive);
    let mut packet = vec![[0.; 2]; stereo.capacity()];
    let events = [llcable_wasapi::event_handle(&event), stereo.event()];
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut exact = 0;
    let priority = Mmcss::enter(MmcssPriority::Critical);
    stereo.start().unwrap();
    while exact < 1440 && Instant::now() < deadline {
        // SAFETY: both streams and their event handles stay alive throughout the wait.
        let wake = unsafe { WaitForMultipleObjects(&events, false, 100) };
        if wake == WAIT_OBJECT_0 {
            player.write_to_device(&pattern, None).unwrap();
        } else if wake.0 == WAIT_OBJECT_0.0 + 1
            && let Some(p) = stereo.read(&mut packet).unwrap()
        {
            for &frame in &packet[..p.frames] {
                if frame == expected {
                    exact += 1;
                } else {
                    exact = 0;
                }
            }
        }
    }
    stereo.stop();
    held_render.stop_stream().unwrap();
    drop(priority);
    assert!(exact >= 1440, "v2 did not decode both 24-bit channels exactly");
    eprintln!("V2 selected exclusive capture and decoded {exact} consecutive frames with both channels exact.");
}
