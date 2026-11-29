use llcable_routing::{AlignmentMode, Bus, Effect, Input, PacketEffect, Router, RoutingError, Send, Tap};

struct FixedDelay<const N: usize> {
    history: [[f32; 2]; N],
    cursor: usize,
}

impl<const N: usize> PacketEffect for FixedDelay<N> {
    fn latency_frames(&self, stage: usize) -> Option<usize> {
        (stage == 0).then_some(N)
    }

    fn ready_on_thread(&self) -> bool {
        true
    }

    fn process(&mut self, frames: &mut [[f32; 2]], _: Option<Input<'_>>) {
        for frame in frames {
            std::mem::swap(frame, &mut self.history[self.cursor]);
            self.cursor = (self.cursor + 1) % N;
        }
    }
}

fn delay<const N: usize>() -> Effect {
    Effect::Custom(Box::new(FixedDelay { history: [[0.; 2]; N], cursor: 0 }))
}

fn bus(sources: &[Tap], effects: Vec<Effect>) -> Bus {
    Bus { sends: sources.iter().copied().map(Send::unity).collect(), effects }
}

#[test]
fn nested_merges_align_exact_samples_without_delaying_dry_siblings_or_charging_later_stages() {
    let graph = || {
        vec![
            bus(&[Tap::Input(0)], vec![delay::<5>(), delay::<3>()]),
            bus(&[Tap::Input(0)], vec![]),
            bus(&[Tap::Bus(1), Tap::Stage(0, 0)], vec![]),
            bus(&[Tap::Bus(0), Tap::Bus(2)], vec![]),
            bus(&[Tap::Bus(1), Tap::Stage(0, 0)], vec![]),
        ]
    };
    let mut aligned = Router::new_with_alignment(48_000, 13, 1, graph(), &[false, false, true, true, true]).unwrap();
    let mut free = Router::new_with_alignment(48_000, 13, 1, graph(), &[]).unwrap();
    assert_eq!(aligned.send_delay_frames(2, 0), Some(5));
    assert_eq!(aligned.send_delay_frames(3, 1), Some(3));
    assert_eq!(free.send_delay_frames(3, 1), Some(0));
    let input: Vec<_> = (0..24).map(|i| [(3 * i + 1) as f32 / 256., -(2 * i + 1) as f32 / 256.]).collect();
    let source = |i: usize, delay: usize| i.checked_sub(delay).map_or([0.; 2], |j| input[j]);
    let mut offset = 0;
    for size in [1, 0, 4, 13, 6] {
        let packet = &input[offset..offset + size];
        aligned.process_stereo(&[packet]).unwrap();
        free.process_stereo(&[packet]).unwrap();
        assert_eq!(aligned.output(1).unwrap(), packet);
        assert_eq!(aligned.output(4), aligned.output(2), "both subscribers receive the same delayed packet");
        for n in 0..size {
            let i = offset + n;
            assert_eq!(aligned.output(2).unwrap()[n], source(i, 5).map(|s| 2. * s));
            assert_eq!(aligned.output(3).unwrap()[n], source(i, 8).map(|s| 3. * s));
            let early = source(i, 0);
            let late = source(i, 5);
            assert_eq!(free.output(2).unwrap()[n], [early[0] + late[0], early[1] + late[1]]);
        }
        offset += size;
    }
}

struct External;

impl PacketEffect for External {
    fn process(&mut self, _: &mut [[f32; 2]], _: Option<Input<'_>>) {}
}

#[test]
fn unknown_or_already_mixed_timing_refuses_only_merges_that_depend_on_it() {
    let graph = || {
        vec![
            bus(&[Tap::Input(0)], vec![delay::<1>(), Effect::Custom(Box::new(External))]),
            bus(&[Tap::Stage(0, 0), Tap::Input(0)], vec![]),
            bus(&[Tap::Bus(1), Tap::Input(0)], vec![]),
            bus(&[Tap::Bus(0), Tap::Input(0)], vec![]),
        ]
    };
    assert_eq!(
        Router::new_with_alignment(48_000, 4, 1, graph(), &[false, false, true, false]).err(),
        Some(RoutingError::UnknownPathDelay { bus: 2, tap: Tap::Bus(1) })
    );
    assert_eq!(
        Router::new_with_alignment(48_000, 4, 1, graph(), &[false, true, true, true]).err(),
        Some(RoutingError::UnknownPathDelay { bus: 3, tap: Tap::Bus(0) })
    );
    assert_eq!(Router::new_with_alignment(48_000, 4, 1, graph(), &[true]).err(), Some(RoutingError::AlignmentBusCount));
    let mut muted = graph();
    muted[3].sends[0].gain = 0.;
    let ok = Router::new_with_alignment(48_000, 4, 1, muted, &[false, true, true, true]).unwrap();
    assert_eq!(ok.send_delay_frames(3, 0), Some(0));
    assert_eq!(ok.send_delay_frames(3, 1), Some(0));
    assert_eq!(ok.send_delay_frames(3, 2), None);
    let _ = Router::new(48_000, 4, 1, graph()).unwrap();
}

#[test]
fn changing_the_consumer_preserves_retained_tap_history_including_silence_and_new_gains() {
    let original =
        || vec![bus(&[Tap::Input(0)], vec![delay::<2>()]), bus(&[Tap::Input(1)], vec![]), bus(&[Tap::Bus(1), Tap::Bus(0)], vec![])];
    let mut live = Router::new_with_alignment(48_000, 5, 2, original(), &[false, false, true]).unwrap();
    live.process(&[Input::Silence(3), Input::Mono(&[1., 2., 3.])]).unwrap();
    assert_eq!(live.output(2).unwrap(), [[0.; 2], [0.; 2], [1.; 2]]);

    let mut edited =
        vec![bus(&[Tap::Input(1)], vec![]), bus(&[Tap::Input(0)], vec![delay::<2>()]), bus(&[Tap::Bus(1), Tap::Bus(0)], vec![])];
    edited[2].sends[1].gain = 0.5;
    edited[2].sends[1].pan = 1.;
    let mut next = Router::new_with_alignment(48_000, 5, 2, edited, &[false, false, true]).unwrap();
    // Source bus moved, the receiving bus is a fresh rack, sends changed order and gain.
    live.activate_edit(&mut next, &[(0, 1), (1, 0)]).unwrap();
    live.process(&[Input::Silence(4), Input::Silence(4)]).unwrap();
    assert_eq!(live.output(2).unwrap(), [[0., 1.], [0., 1.5], [0., 0.], [0., 0.]]);
}

#[test]
fn a_live_edit_cannot_use_inaccurate_placeholder_timing_even_if_the_old_graph_did_not_align() {
    let graph = |effects| vec![bus(&[Tap::Input(0)], effects), bus(&[Tap::Input(0), Tap::Bus(0)], vec![])];
    let mut running = Router::new_with_alignment(48_000, 5, 1, graph(vec![delay::<3>()]), &[]).unwrap();
    for placeholders in [vec![], vec![Effect::Gain(1.)], vec![delay::<2>()]] {
        let mut edit = Router::new_with_alignment(48_000, 5, 1, graph(placeholders), &[false, true]).unwrap();
        assert_eq!(running.activate_edit(&mut edit, &[(0, 0)]), Err(RoutingError::InvalidRetainedRack { old: 0, new: 0 }));
    }
    let mut correct = Router::new_with_alignment(48_000, 5, 1, graph(vec![delay::<3>()]), &[false, true]).unwrap();
    running.activate_edit(&mut correct, &[(0, 0)]).unwrap();
    running.process(&[Input::Mono(&[1.; 5])]).unwrap();
    assert_eq!(running.output(1).unwrap(), [[0.; 2], [0.; 2], [0.; 2], [2.; 2], [2.; 2]]);
}

#[test]
fn extending_a_producer_keeps_intermediate_tap_history_and_primes_its_changed_final_tap() {
    let graph = |effects| {
        vec![
            bus(&[Tap::Input(0)], effects),
            bus(&[Tap::Input(1)], vec![delay::<2>()]),
            bus(&[Tap::Bus(0), Tap::Bus(1)], vec![]),
            bus(&[Tap::Stage(0, 0), Tap::Bus(1)], vec![]),
        ]
    };
    let prepare = |effects| Router::new_with_alignment(48_000, 2, 2, graph(effects), &[false, false, true, true]).unwrap();
    let mut live = prepare(vec![Effect::Gain(1.)]);
    let inputs = [Input::Mono(&[1., 2.]), Input::Silence(2)];
    live.process(&inputs).unwrap();
    let mut edit = prepare(vec![Effect::Gain(1.), Effect::Gain(0.), Effect::ExtendPrefix(1)]);
    live.activate_edit(&mut edit, &[(0, 0), (1, 1)]).unwrap();
    live.process(&inputs).unwrap();
    assert_eq!(live.output(2).unwrap(), [[0.; 2]; 2]);
    assert_eq!(live.output(3).unwrap(), [[1.; 2], [2.; 2]]);
}

#[test]
fn automatic_aligns_each_split_separately_and_keeps_the_independent_input_immediate() {
    let graph = || {
        vec![
            bus(&[Tap::Input(0)], vec![delay::<5>()]),
            bus(&[Tap::Input(1)], vec![delay::<2>()]),
            bus(&[Tap::Input(0), Tap::Bus(0), Tap::Input(1), Tap::Bus(1), Tap::Input(2)], vec![]),
            bus(&[Tap::Input(0)], vec![]),
        ]
    };
    let mut auto = Router::new(48_000, 6, 3, graph()).unwrap();
    let mut off = Router::new_with_alignment_modes(48_000, 6, 3, graph(), &[AlignmentMode::Off; 4]).unwrap();
    let mut on = Router::new_with_alignment_modes(48_000, 6, 3, graph(), &[AlignmentMode::On; 4]).unwrap();
    let pulse = |amplitude| [amplitude, 0., 0., 0., 0., 0.];
    let (a, b, c) = (pulse(1.), pulse(2.), pulse(4.));
    for r in [&mut auto, &mut off, &mut on] {
        r.process(&[Input::Mono(&a), Input::Mono(&b), Input::Mono(&c)]).unwrap();
        assert_eq!(r.output(3).unwrap(), a.map(|s| [s; 2]));
    }
    assert_eq!(auto.output(2).unwrap(), [4., 0., 4., 0., 0., 2.].map(|s| [s; 2]));
    assert_eq!(off.output(2).unwrap(), [7., 0., 2., 0., 0., 1.].map(|s| [s; 2]));
    assert_eq!(on.output(2).unwrap(), [0., 0., 0., 0., 0., 10.].map(|s| [s; 2]));
}

#[test]
fn copies_of_a_whole_mix_align_while_a_separate_constituent_keeps_its_timing() {
    let graph = vec![
        bus(&[Tap::Input(0), Tap::Input(1)], vec![]),
        bus(&[Tap::Bus(0)], vec![delay::<3>()]),
        bus(&[Tap::Bus(0), Tap::Stage(1, 0), Tap::Input(0)], vec![]),
    ];
    let mut auto = Router::new(48_000, 4, 2, graph).unwrap();
    auto.process(&[Input::Mono(&[1., 0., 0., 0.]), Input::Mono(&[2., 0., 0., 0.])]).unwrap();
    assert_eq!(auto.output(2).unwrap(), [[1.; 2], [0.; 2], [0.; 2], [6.; 2]]);
}

#[test]
fn an_opaque_processor_breaks_absolute_alignment_but_can_feed_a_new_known_split() {
    let graph = || {
        vec![
            bus(&[Tap::Input(0)], vec![Effect::Custom(Box::new(External)), delay::<3>()]),
            bus(&[Tap::Stage(0, 0), Tap::Bus(0), Tap::Input(0)], vec![]),
        ]
    };
    let mut auto = Router::new(48_000, 4, 1, graph()).unwrap();
    auto.process(&[Input::Mono(&[1., 0., 0., 0.])]).unwrap();
    assert_eq!(auto.output(1).unwrap(), [[1.; 2], [0.; 2], [0.; 2], [2.; 2]]);
    assert_eq!(
        Router::new_with_alignment_modes(48_000, 4, 1, graph(), &[AlignmentMode::Automatic, AlignmentMode::On]).err(),
        Some(RoutingError::UnknownPathDelay { bus: 1, tap: Tap::Stage(0, 0) })
    );
}
