//! Opt-in mixer acceptance using the unmodified DISTRHO 3BandEQ v1.7 CLAP. No effect binary is shipped with the app.
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use std::{env, process, thread};

use llcable_control::EndpointKind;
use llcable_control::voice::{PlayRecordRequest, PlayTrack, TrackRole, cable_endpoint_selection, play_record};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{CREATE_NO_WINDOW, OpenProcess, PROCESS_TERMINATE, TerminateProcess};

use super::*;
use crate::patch::{self, Kind, Plugin, Settings, Stage};

// Keep the same independent recorder running across an actual edit or worker exit. A 2 ms window contains two tone cycles.
fn check_transition(input: &str, output: &str, before: f32, after: f32, change: impl FnOnce()) {
    // WinUI's out-of-process Invoke can take two seconds on a remote desktop. Leave tone on both sides of the acknowledged edit.
    let wave: Vec<_> = (0..8 * 48_000).map(|i| 0.25 * (std::f32::consts::TAU * (i % 48) as f32 / 48.).sin()).collect();
    let request = PlayRecordRequest {
        play: vec![PlayTrack { device: input.into(), role: TrackRole::Probe, samples: &wave, late: None }],
        capture_device: output.into(),
        lead_s: 0.3,
        tail_s: 0.3,
        cancel: None,
    };
    let take = thread::scope(|s| {
        let recording = s.spawn(|| play_record(&request));
        thread::sleep(Duration::from_millis(1550));
        let start = Instant::now();
        change();
        println!("Recorded action took {:?}", start.elapsed());
        let ended_early = recording.is_finished();
        let take = recording.join().unwrap().expect("Independent playback and recording must succeed");
        assert!(!ended_early, "The recording ended before the action completed ({} frames captured)", take.recording.len());
        take
    });
    assert_eq!((take.capture_gaps, take.playback_underruns), (0, 0));
    let first = take.recording.iter().position(|s| s.abs() > 0.01).expect("no recorded tone");
    let reference_power = 0.25f32.powi(2) / 2.;
    let tone = &take.recording[first + 4_800..first + wave.len() - 4_800];
    let gain = |w: &[f32]| 10. * (w.iter().map(|s| s * s).sum::<f32>() / (w.len() as f32 * reference_power)).log10();
    let levels: Vec<_> = tone.as_chunks::<96>().0.iter().map(|w| gain(w)).collect();
    let (initial, final_level) = (gain(&tone[..12_000]), gain(&tone[tone.len() - 12_000..]));
    let lowest = levels.iter().copied().fold(f32::INFINITY, f32::min);
    println!("Gain {initial:.3} to {final_level:.3} dB, minimum {lowest:.3} dB over {} two-ms windows.", levels.len());
    assert!((before - initial).abs() < 0.15 && (after - final_level).abs() < 0.15, "expected {before} to {after} dB");
    assert!(levels.iter().all(|&db| db.is_finite() && db >= before.min(after) - 1.), "tone dropped during the transition");
}

fn worker_pid(mixer_pid: u32) -> u32 {
    // Only identify the isolated test's sole worker. Do this outside the recorded interval.
    let script = format!(
        "$w = @(Get-CimInstance Win32_Process -Filter \"ParentProcessId = {} AND Name = 'nf-fx-host.exe'\"); \
         if ($w.Count -ne 1) {{ exit 2 }}; $w[0].ProcessId",
        mixer_pid
    );
    let child = process::Command::new("powershell.exe")
        .creation_flags(CREATE_NO_WINDOW.0)
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .unwrap();
    assert!(child.status.success(), "expected this test process to own one effect worker");
    String::from_utf8(child.stdout).unwrap().trim().parse().unwrap()
}

#[test]
#[ignore = "requires idle LLCables A and B, the sibling nf-fx-host.exe and LLCABLE_TEST_DPF_EQ pointing at DISTRHO 3BandEQ.clap"]
fn independent_eq_survives_a_live_edit_and_preset_reload() {
    if !isolated_profile("desk::metric_tests::clap_preset_test::independent_eq_survives_a_live_edit_and_preset_reload") {
        return;
    }
    let path = PathBuf::from(env::var_os("LLCABLE_TEST_DPF_EQ").expect("LLCABLE_TEST_DPF_EQ"));
    let info = llcable_effects::inspect_clap(&path, None).unwrap();
    let master = info.params.iter().find(|p| p.name == "Master" && p.min <= -12. && p.max >= 0.).expect("3BandEQ master gain").id;
    println!("Testing {} ({}) with {} editable parameters", info.name, info.id, info.params.len());
    let inventory = patch::Inventory::read().unwrap();
    let [a, b] = ["A", "B"].map(|label| inventory.cables.iter().find(|c| c.label == label).unwrap());
    assert!([a, b].iter().all(|c| !llcable_control::diagnostics(c.id).unwrap().attached), "both test cables must be idle");
    let playback = a.ports.iter().find(|p| p.role == EndpointKind::Speakers && p.active).unwrap();
    let recorder = b.ports.iter().find(|p| p.role == EndpointKind::Microphone && p.active).unwrap();
    let dest = b.id.to_string();
    let mut settings = Settings { focused: Some(dest.clone()), ..Default::default() };
    settings.toggle(&dest, &cable_endpoint_selection(a.id, EndpointKind::Microphone));
    settings
        .mixes
        .get_mut(&dest)
        .unwrap()
        .effects
        .push(Stage { clap: Some(Plugin { path, info, params: Default::default() }), ..Stage::new(Kind::Clap) });
    let file = patch::path().unwrap();
    patch::save(&file, &settings).unwrap();
    let master_name = format!("{} · Master", settings.mixes[&dest].effects[0].clap.as_ref().unwrap().info.name);
    {
        let p = Panel::launch(true);
        p.click("Start audio");
        p.wait_text("Audio running");
        let pid = worker_pid(p.pid());
        check_transition(&playback.id, &recorder.id, 0., 0., || {
            p.minimise(true);
            thread::sleep(Duration::from_millis(350));
            p.minimise(false);
        });
        assert_eq!(worker_pid(p.pid()), pid, "minimise and restore must retain the effect worker");
        p.click("Output effects");
        // Editing a parameter persists the draft. Apply commits it to the live processor. Measure that transition with
        // both the edit and the WinUI tree search complete so the recorder spans the actual button press.
        let edit = Instant::now();
        p.set(&master_name, "-12");
        p.wait_text("Audio running · Unapplied changes");
        let draft = patch::load(&file).unwrap();
        assert_eq!(draft.mixes[&dest].effects[0].clap.as_ref().unwrap().params.get(&master), Some(&-12.));
        let apply = p.button_action("Apply changes");
        println!("Preparing the live edit and resolving Apply took {:?}", edit.elapsed());
        check_transition(&playback.id, &recorder.id, 0., -12., || {
            apply();
            p.wait_text("Audio running");
        });
        assert_eq!(worker_pid(p.pid()), pid, "a parameter edit must retain the running effect");
        p.click("Presets");
        p.set("Preset name", "EQ test");
        p.click("Save");
        // Leave a different patch on disk so simply reopening it cannot pass the preset recall check.
        p.set(&master_name, "-3");
        p.click("Stop audio");
        p.wait_text("Audio stopped");
    }
    let saved = patch::load(&file).unwrap();
    let gain = |s: &patch::Mix| s.effects[0].clap.as_ref().unwrap().params[&master];
    assert_eq!(gain(&saved.mixes[&dest]), -3.);
    assert_eq!(gain(&saved.presets["EQ test"].mixes[&dest]), -12.);
    let p = Panel::launch(true);
    p.click("Presets");
    p.set("Preset name", "EQ test");
    p.click("Load");
    p.click("Start audio");
    p.wait_text("Audio running");
    // Hold a handle to the observed child so a PID can never be recycled under the fault injection.
    // SAFETY: the queried PID belongs to this test. OwnedHandle takes sole ownership of the successful OpenProcess handle.
    let worker = unsafe { OwnedHandle::from_raw_handle(OpenProcess(PROCESS_TERMINATE, false, worker_pid(p.pid())).unwrap().0) };
    check_transition(&playback.id, &recorder.id, -12., 0., || {
        // SAFETY: this owned handle remains live throughout the call and has PROCESS_TERMINATE access.
        unsafe { TerminateProcess(HANDLE(worker.as_raw_handle()), 17) }.unwrap()
    });
    p.click("Stop audio");
    p.wait_text("Audio stopped");
}
