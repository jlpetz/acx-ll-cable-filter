use llcable_control::CaptureEffects;

use super::windows_effects_result;
use crate::window::EffectsCheck;

#[path = "test_window.rs"]
mod test_window;
use test_window::Panel;

#[test]
fn starting_requires_a_send_but_an_unavailable_saved_device_can_still_report_its_error() {
    use crate::patch::{Destination, Inventory, Settings, Source};

    let mut settings = Settings::default();
    let mut inv = Inventory { cables: vec![], outputs: vec![], sources: vec![] };
    let stopped = super::stopped_route;
    assert_eq!(stopped(&settings, None), (false, "Audio stopped"));
    assert_eq!(stopped(&settings, Some(&inv)), (false, "No output devices found. Enable a cable or playback device, then refresh."));
    inv.outputs.push(Destination { id: "speaker".into(), name: "Speaker".into(), cable: None });
    assert_eq!(stopped(&settings, Some(&inv)), (false, "No sources found. Enable an input device, then refresh."));
    inv.sources.push(Source { id: "mic".into(), label: "Mic".into(), owner: None, channels: 1 });
    settings.toggle("offline speaker", "offline mic");
    assert_eq!(stopped(&settings, Some(&inv)), (true, "Audio stopped"));
    settings.toggle("offline speaker", "offline mic");
    assert_eq!(stopped(&settings, Some(&inv)), (false, "Select a destination, then connect a source."));
}

#[test]
fn windows_effects_show_each_endpoint_and_mode_even_if_one_query_fails() {
    let check = EffectsCheck::Complete(vec![
        (
            "LLCable-B Out".into(),
            Ok(CaptureEffects { ordinary: Ok(vec![]), communications: Ok(vec!["Noise suppression".into(), "Echo cancellation".into()]) }),
        ),
        (
            "LLCable-B Out-5ms".into(),
            Ok(CaptureEffects { ordinary: Ok(vec!["Equalizer".into()]), communications: Err(std::io::Error::other("Unsupported mode")) }),
        ),
    ]);
    use super::{caption, col, issue, title};
    let expected = col(vec![
        title("Windows capture effects · last check", 14.),
        title("LLCable-B Out", 13.),
        caption("Standard · No effects reported"),
        caption("Communications · Noise suppression, Echo cancellation"),
        title("LLCable-B Out-5ms", 13.),
        caption("Standard · Equalizer"),
        issue("Communications · Unavailable · Unsupported mode"),
    ]);
    assert_eq!(windows_effects_result(&check), expected);
}

#[test]
#[ignore = "checks the installed Windows cable endpoints through the mixer"]
fn check_windows_effects_from_cable_cards() {
    if !isolated_profile("desk::metric_tests::check_windows_effects_from_cable_cards") {
        return;
    }
    let cables = llcable_control::cables().unwrap();
    let panel = Panel::launch(false);
    let rows = |p: &Panel| {
        p.texts()
            .into_iter()
            .filter(|s| {
                let mode = s.strip_prefix("Error · ").unwrap_or(s);
                mode.starts_with("Standard · ")
                    || mode.starts_with("Communications · ")
                    || mode.starts_with("Windows effects unavailable · ")
            })
            .collect::<Vec<_>>()
    };
    let mut total = 0;
    for cable in &cables {
        let ports = crate::window::recording_ports(cable).count();
        if ports == 0 {
            continue;
        }
        assert_eq!(rows(&panel).len(), total);
        panel.click(&format!("Check Windows effects for LLCable-{}", cable.label));
        total += 2 * ports;
        let start = std::time::Instant::now();
        loop {
            let shown = rows(&panel);
            assert!(!shown.iter().any(|s| s.starts_with("Error · ")), "{shown:?}");
            if shown.len() == total {
                break;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(15), "missing endpoint/mode: {shown:?}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        for port in crate::window::recording_ports(cable) {
            panel.wait_text(&port.name);
        }
    }
    assert!(total > 0, "Install a cable with an active recording port to run this check");
}

#[path = "clap_preset_test.rs"]
mod clap_preset_test;

#[path = "merge_gain_test.rs"]
mod merge_gain_test;

fn isolated_profile(test: &str) -> bool {
    use std::{env, fs, process};
    const CHILD: &str = "LLCABLE_MIXER_TEST_PROFILE";
    if let Some(profile) = env::var_os(CHILD) {
        assert_eq!(Some(profile), env::var_os("APPDATA"));
        return true;
    }
    let dir = env::temp_dir().join(format!("llcable-mixer-test-{}", process::id()));
    fs::create_dir(&dir).unwrap();
    let result = process::Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", test, "--nocapture"])
        .env(CHILD, &dir)
        .env("APPDATA", &dir)
        .status();
    fs::remove_dir_all(&dir).unwrap();
    assert!(result.unwrap().success(), "isolated mixer run failed");
    false
}

#[test]
#[ignore = "drives the mixer against installed idle LLCables A and B using VB-CABLE A as its recording source"]
fn apply_wiring_edits_on_installed_cables() {
    use nf_vmic::Device;
    use nf_vmic::protocol::{STATS_ATTACHED, control_path};

    use crate::patch;

    if !isolated_profile("desk::metric_tests::apply_wiring_edits_on_installed_cables") {
        return;
    }
    assert!(!patch::path().unwrap().exists());
    let inventory = patch::Inventory::read().unwrap();
    let source = inventory
        .sources
        .iter()
        .find(|s| {
            let label = s.label.to_ascii_lowercase();
            s.owner.is_none() && !s.id.starts_with("loopback:") && label.starts_with("cable-a output") && label.contains("vb-audio")
        })
        .expect("Install VB-Audio Cable A with its default recording endpoint name");
    let cables = ["A", "B"].map(|label| {
        let cable = inventory.cables.iter().find(|c| c.label == label).expect("Install LLCables A and B");
        let output = inventory.outputs.iter().find(|out| out.cable == Some(cable.id)).unwrap();
        (output.name.as_str(), Device::open_path(&control_path(&cable.id)).unwrap())
    });
    let state = || {
        cables.each_ref().map(|(_, dev)| {
            let s = dev.stats().unwrap();
            (s.ring.attaches, s.ring.detaches, s.flags & STATS_ATTACHED != 0)
        })
    };
    let baseline = state();
    assert!(baseline.iter().all(|s| !s.2), "Both cables must be available before this smoke test");
    let panel = Panel::launch(true);
    let hint = "Select a destination, then connect a source.";
    panel.wait_text(hint);
    panel.wait_button_enabled("Start audio", false);
    panel.click("Wiring");
    for (action, output, apply, status, expected) in [
        ("Connect", 0, "Start audio", "Audio running", [(1, 0, true), (0, 0, false)]),
        ("Connect", 1, "Apply changes", "Audio running", [(1, 0, true), (1, 0, true)]),
        ("Disconnect", 1, "Apply changes", "Audio running", [(1, 0, true), (1, 1, false)]),
        ("", 0, "Stop audio", "Audio stopped", [(1, 1, false), (1, 1, false)]),
    ] {
        if !action.is_empty() {
            panel.click(&format!("{action} {} {}", source.label, cables[output].0));
        }
        if apply == "Start audio" {
            panel.wait_gone(hint);
            panel.wait_button_enabled("Start audio", true);
        }
        panel.click(apply);
        panel.wait_text(status);
        let change = |i: usize, live: (u64, u64, bool)| (live.0 - baseline[i].0, live.1 - baseline[i].1, live.2);
        let [a, b] = state();
        let actual = [change(0, a), change(1, b)];
        println!("{apply} · {status} · A/B (attaches, detaches, attached) = {actual:?}");
        assert_eq!(actual, expected);
    }
    // Replace the ordinary recording source with the cable's playback input. The mere presence of an output
    // writer can't distinguish an actual driver tap from the older silent WASAPI monitor.
    let a = inventory.cables.iter().find(|c| c.label == "A").unwrap().id;
    let tap = inventory.sources.iter().find(|s| s.owner == Some(a) && s.id.starts_with("loopback:")).unwrap();
    panel.click(&format!("Disconnect {} {}", source.label, cables[0].0));
    panel.click(&format!("Connect {} {}", tap.label, cables[1].0));
    panel.click("Start audio");
    panel.wait_text("Audio running");
    assert_eq!(state().map(|s| s.2), [false, true]);
    assert_eq!(
        nf_vmic::tap::RenderTap::open(a).err().and_then(|e| e.raw_os_error()),
        Some(windows::Win32::Foundation::ERROR_BUSY.0 as i32)
    );
    panel.click("Stop audio");
    panel.wait_text("Audio stopped");
    assert!(nf_vmic::tap::RenderTap::open(a).is_ok());
}
