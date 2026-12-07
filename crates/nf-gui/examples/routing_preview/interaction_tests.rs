use super::*;

#[test]
fn two_cables_mix_into_a_third_and_only_the_selected_split_gets_an_equalizer() {
    let mut app = Preview::new(Concept::Matrix);
    for (s, d) in [(0, 0), (2, 0), (1, 1)] {
        app.receive(Msg::Send(s, d));
    }
    assert!(!app.scene.connected(0, 0));
    assert!(app.scene.connected(1, 0) && app.scene.connected(2, 0) && app.scene.connected(1, 1));
    app.receive(Msg::Select(Scope::Send(1, 1)));
    app.receive(Msg::Catalog);
    app.receive(Msg::Add(Kind::Equalizer));
    assert!(!app.catalog && app.selected_stage.is_some());
    assert_eq!(app.scene.stages()[0].kind, Kind::Equalizer);
    app.receive(Msg::Select(Scope::Send(1, 0)));
    assert!(app.scene.stages().is_empty());
}

#[test]
fn a_new_send_and_its_pan_stage_follow_the_user_between_layouts() {
    let mut app = Preview::new(Concept::Matrix);
    app.receive(Msg::Send(0, 2));
    app.receive(Msg::Select(Scope::Send(0, 2)));
    app.receive(Msg::Add(Kind::Pan));
    for concept in [Concept::Paths, Concept::Mixer, Concept::Matrix] {
        app.receive(Msg::Concept(concept));
        assert!(app.concept == concept);
        assert!(app.scene.connected(0, 2));
        assert_eq!(app.scene.scope, Scope::Send(0, 2));
        assert_eq!(app.scene.stages()[0].kind, Kind::Pan);
    }
    app.receive(Msg::Send(0, 2));
    assert!(!app.scene.connected(0, 2));
    assert_eq!(app.scene.scope, Scope::Output(2));
}

#[test]
fn a_voice_effect_can_be_reordered_tuned_bypassed_and_removed_from_one_branch() {
    let mut app = Preview::new(Concept::Matrix);
    let selected = app.scene.scope;
    app.receive(Msg::Add(Kind::Voice));
    let id = app.selected_stage.unwrap();
    app.receive(Msg::Move(id, -1));
    assert_eq!(app.scene.stages().iter().map(|s| s.kind).collect::<Vec<_>>(), [Kind::Echo, Kind::Voice, Kind::Noise]);
    app.receive(Msg::Bypass(id));
    app.receive(Msg::SetValue(id, -7));
    app.receive(Msg::Select(Scope::Send(0, 0)));
    assert!(app.scene.stages().is_empty());
    app.receive(Msg::Select(selected));
    app.receive(Msg::StageDetails(id));
    let stage = app.scene.stages()[1];
    assert_eq!(Some(stage.id), app.selected_stage);
    assert!(!stage.enabled);
    assert_eq!(stage.value, -7);
    app.receive(Msg::Remove(id));
    assert_eq!(app.scene.stages().iter().map(|s| s.kind).collect::<Vec<_>>(), [Kind::Echo, Kind::Noise]);
}
