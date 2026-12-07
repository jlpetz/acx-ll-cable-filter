use super::*;
use crate::{Appearance, Kind, Page};

fn patchbay() -> Mixer {
    let mut app = Mixer::new(Appearance::default());
    app.apply(Msg::Page(Page::Wiring));
    app
}

#[test]
fn unity_gain_ring_fits_inside_the_native_buttons_hit_area_and_padding() {
    let inside = (SEND_RING_TARGET, SECONDARY_TARGET_HEIGHT);
    let outside = (SEND_RING_BUTTON, SEND_BUTTON_HEIGHT);
    assert!(inside.0 >= SEND_RING && inside.1 >= SEND_RING);
    assert!(outside.0 - inside.0 >= 32.0 && outside.1 - inside.1 >= 12.0);
}

#[test]
fn a_quick_captured_drop_connects_once_in_either_release_order() {
    let mut app = patchbay();
    let s = 1;
    let g = app.wire_gesture.clone();
    let layout = Layout::new(&app.scene, 926.0);
    for lost_before_release in [true, false] {
        assert!(g.press(s, Some(true), true));
        assert!(!g.finish(2));
        assert!(g.moving(s, true));
        if lost_before_release {
            assert!(g.lose_capture(s));
        }
        assert!(g.finish(s));
        let d = output_at(&layout.outputs, layout.output_y, layout.outputs[2], layout.output_y + NODE_HEIGHT / 2.0).unwrap();
        app.apply(Msg::ConnectSend(s, d));
        assert!(!g.lose_capture(s) && !g.finish(s));
        assert!(app.scene.connected(0, 0) && app.scene.connected(0, 1) && app.scene.connected(s, d));
        assert!(!app.scene.connected(2, d));
    }
}

#[test]
fn lead_moves_between_paints_and_capture_loss_keeps_only_the_release_armed() {
    let mut app = patchbay();
    let g = app.wire_gesture.clone();
    assert!(g.press(1, Some(true), true));
    assert!(g.moving(1, true));
    app.apply(Msg::WireDrag(Some((1, 47.0, 59.0))));
    assert_eq!(app.wire_drag, Some((1, 47.0, 59.0)));
    assert!(g.lose_capture(1));
    assert!(!g.moving(1, true));
    app.apply(Msg::WireDrag(None));
    assert_eq!(app.wire_drag, None);
    assert!(g.finish(1));
}

#[test]
fn no_capture_cancel_navigation_and_drops_outside_leave_the_patch_intact() {
    let mut app = patchbay();
    let g = app.wire_gesture.clone();
    for capture in [None, Some(false)] {
        assert!(!g.press(1, capture, true) && !g.finish(1));
    }
    assert!(!g.press(1, Some(true), false));
    assert!(g.press(1, Some(true), true));
    assert!(g.finish(1)); // PointerCanceled disarms the following release.
    assert!(!g.finish(1));
    assert!(g.press(1, Some(true), true));
    app.apply(Msg::Page(Page::Mixer));
    assert!(!g.finish(1));
    let layout = Layout::new(&app.scene, 926.0);
    assert_eq!(output_at(&layout.outputs, layout.output_y, layout.outputs[2], -100.0), None);
    assert!(!app.scene.connected(1, 2));
}

#[test]
fn selecting_the_split_menu_key_removes_only_that_branch() {
    let mut app = patchbay();
    let routes = [(0, 0), (0, 1)];
    let entries = disconnect_choices(&routes);
    let key = Key::from("Disconnect Hardware mic → LLCable-A Out");
    let route = entries.iter().find(|(label, _)| Some(label.as_str()) == key.as_str()).unwrap().1;
    app.apply(Msg::DisconnectSend(route.0, route.1));
    assert!(!app.scene.connected(0, 0) && app.scene.connected(0, 1));
    assert_eq!(app.scene.at(Scope::Source(0))[0].kind, Kind::Noise);
}

#[test]
fn clicking_near_a_drawn_wire_away_from_its_handle_selects_only_that_send() {
    let mut app = patchbay();
    let layout = Layout::new(&app.scene, 926.0);
    let (mut leads, mut segments) = (Vec::new(), Vec::new());
    output_wires(&app, &layout, &mut leads, &mut segments);
    let segment = segments.iter().find(|s| s.send == (0, 0)).unwrap();
    let (x, y) = ((segment.from.0 + segment.to.0) / 2.0 + 3.0, (segment.from.1 + segment.to.1) / 2.0);
    let hit = wire_at(&segments, x, y);
    assert_eq!(hit, Some((0, 0)));
    assert_eq!(wire_at(&segments, -100.0, -100.0), None);
    app.apply(Msg::SelectWire(hit));
    assert_eq!(app.selected_wire, hit);
    app.apply(Msg::DisconnectSend(0, 0));
    assert!(!app.scene.connected(0, 0) && app.scene.connected(0, 1));
}

#[test]
fn branch_stage_actions_address_one_stage_and_send_only() {
    let mut app = patchbay();
    let send = Scope::Send(0, 0);
    app.apply(Msg::Edit(send));
    app.apply(Msg::Add(Kind::Gain));
    let gain = app.selected_stage.unwrap();
    app.apply(Msg::Add(Kind::Gate));
    let gate = app.selected_stage.unwrap();
    app.apply(Msg::Bypass(gate));
    app.apply(Msg::Page(Page::Wiring));
    assert_eq!(app.scene.at(send).iter().map(step_name).collect::<Vec<_>>(), ["Gain", "Noise gate (off)"]);
    app.apply(Msg::DeleteStage(send, gain));
    app.apply(Msg::EditStage(send, gate));
    assert_eq!(app.selected_stage, Some(gate));
    assert_eq!(app.scene.stages().len(), 1);
    assert!(!app.scene.stages()[0].enabled);
    assert_eq!(app.scene.at(Scope::Source(0))[0].kind, Kind::Noise);
}
