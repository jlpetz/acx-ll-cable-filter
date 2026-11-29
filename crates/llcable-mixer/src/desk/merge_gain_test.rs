//! Exercise the shipping rack and alignment pickers, with an independent WASAPI recorder reading each cable.
use llcable_control::EndpointKind;
use llcable_control::routing::AlignmentMode;
use llcable_control::voice::{PlayRecordRequest, PlayTrack, TrackRole, cable_endpoint_selection, play_record};
use windows_reactor::test::SlotId;

use super::*;
use crate::patch::{self, Kind, Settings};
use crate::window::{Mixer, Page};

const IMPULSES: usize = 19;
const AMPLITUDE: f32 = 0.03125;

fn peaks(player: &str, recorder: &str) -> Vec<(usize, f32)> {
    let mut signal = vec![0.; 72_000];
    for n in 0..IMPULSES {
        signal[3_000 * (n + 1) + 7 * n % 41] = AMPLITUDE;
    }
    let take = play_record(&PlayRecordRequest {
        play: vec![PlayTrack { device: player.into(), role: TrackRole::Probe, samples: &signal, late: None }],
        capture_device: recorder.into(),
        lead_s: 0.5,
        tail_s: 0.4,
        cancel: None,
    })
    .unwrap();
    assert_eq!((take.capture_gaps, take.playback_underruns), (0, 0));
    take.recording.into_iter().enumerate().filter(|(_, s)| s.abs() > 0.001).collect()
}

#[test]
#[ignore = "drives the mixer and independently records idle LLCables A and B"]
fn align_an_agc_send_without_delaying_the_dry_cable() {
    if !isolated_profile("desk::metric_tests::merge_gain_test::align_an_agc_send_without_delaying_the_dry_cable") {
        return;
    }
    let inv = patch::Inventory::read().unwrap();
    let [a, b] = ["A", "B"].map(|label| inv.cables.iter().find(|c| c.label == label).unwrap());
    assert!([a, b].iter().all(|c| !llcable_control::diagnostics(c.id).unwrap().attached));
    let port = |c: &llcable_control::CableInfo, role| c.ports.iter().find(|p| p.active && p.role == role).unwrap().id.clone();
    let player = port(a, EndpointKind::Speakers);
    let tap = format!("loopback:{}", cable_endpoint_selection(a.id, EndpointKind::Speakers));
    let raw = cable_endpoint_selection(a.id, EndpointKind::Microphone);
    let [out_a, out_b] = [a, b].map(|c| port(c, EndpointKind::Microphone));
    let b_id = b.id.to_string();
    let b_name = &inv.outputs.iter().find(|o| o.id == b_id).unwrap().name;
    let mut settings = Settings { focused: Some(b_id.clone()), ..Settings::default() };
    settings.toggle(&a.id.to_string(), &tap);
    settings.toggle(&b_id, &tap);
    settings.toggle(&b_id, &raw);
    settings.mixes.get_mut(&b_id).unwrap().sends[0].gain_db = -6;
    let file = patch::path().unwrap();
    patch::save(&file, &settings).unwrap();

    let mut panel = mount(View::component::<Mixer>(Page::Mixer));
    click(&mut panel, "-6 dB · After FX");
    click(&mut panel, "Send effects");
    let picker = nodes(&panel)
        .find(|&n| {
            panel
                .runtime()
                .node(n)
                .unwrap()
                .slot(SlotId::ComboBoxHeader)
                .is_some_and(|header| text_property(&panel, header, PropertyId::TextBlockText) == Some("Add effect"))
        })
        .expect("Send rack's Add effect picker");
    let agc = Kind::ALL.iter().position(|k| *k == Kind::AutoGain).unwrap();
    dispatch(&mut panel, picker, EventId::ComboBoxSelectionChanged, EventPayload::SelectionIndex(Some(agc)));

    let name = format!("Align effect delays for {b_name}");
    let picker = |p: &Panel| nodes(p).find(|&n| text_property(p, n, PropertyId::AutomationName) == Some(name.as_str())).unwrap();
    let choose = |p: &mut Panel, i| {
        let node = picker(p);
        p.runtime_mut()
            .record_property_observation(node, PropertyId::ComboBoxSelectedIndex, PropertyValue::SelectionIndex(Some(i)))
            .unwrap();
        dispatch(p, node, EventId::ComboBoxSelectionChanged, EventPayload::SelectionIndex(Some(i)));
        click(p, "Apply changes");
    };
    assert_eq!(
        panel.runtime().node(picker(&panel)).unwrap().property(PropertyId::ComboBoxSelectedIndex),
        Some(&PropertyValue::SelectionIndex(Some(0)))
    );
    let running = |p: &Panel| nodes(p).any(|n| text_property(p, n, PropertyId::TextBlockText) == Some("Audio running"));
    let has_delay =
        |p: &Panel| nodes(p).any(|n| text_property(p, n, PropertyId::TextBlockText) == Some("Applied alignment · 480 frames (10.00 ms)"));
    click(&mut panel, "Start audio");
    wait(&mut panel, "automatic alignment", &|p| running(p) && has_delay(p));
    let automatic = peaks(&player, &out_b);
    let dry = peaks(&player, &out_a);

    choose(&mut panel, 1);
    wait(&mut panel, "applied alignment off", &|p| running(p) && !has_delay(p));
    let unaligned = peaks(&player, &out_b);
    assert_eq!(unaligned.len(), 2 * IMPULSES, "expected separate dry and processed impulses: {unaligned:?}");
    for pair in unaligned.as_chunks::<2>().0 {
        assert_eq!(pair[1].0 - pair[0].0, 480);
        assert!((pair[0].1 - AMPLITUDE).abs() < 0.0001 && pair[1].1 > 0.004);
    }

    choose(&mut panel, 2);
    wait(&mut panel, "alignment on", &|p| running(p) && has_delay(p));
    let forced = peaks(&player, &out_b);
    for sums in [&automatic, &forced] {
        assert_eq!((sums.len(), dry.len()), (IMPULSES, IMPULSES), "aligned {sums:?}, dry {dry:?}");
        for (i, (sum, original)) in sums.iter().zip(&dry).enumerate() {
            assert!(sum.1 > AMPLITUDE + 0.004, "missing branch at impulse {i}: {sum:?}");
            assert!((original.1 - AMPLITUDE).abs() < 0.0001);
            let spacing = i * 3_000 + 7 * i % 41;
            assert_eq!(original.0 - dry[0].0, spacing);
            assert_eq!(sum.0 - sums[0].0, spacing);
        }
    }
    click(&mut panel, "Stop audio");
    wait(&mut panel, "stop", &|p| nodes(p).any(|n| text_property(p, n, PropertyId::TextBlockText) == Some("Audio stopped")));
    let saved = patch::load(&file).unwrap();
    assert_eq!(saved.mixes[&b_id].align_inputs, AlignmentMode::On);
    assert_eq!(saved.mixes[&b_id].sends[0].effects[0].kind, Kind::AutoGain);
    println!(
        "{IMPULSES} summed impulses in Automatic and On, {IMPULSES} pairs 480 frames apart in Off, \
         {IMPULSES} dry impulses on the independent output."
    );
}
