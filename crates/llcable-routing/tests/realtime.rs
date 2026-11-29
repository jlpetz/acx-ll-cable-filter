//! Check the public processing entry points under allocation counting, including the first packet.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use llcable_routing::{Bus, BusSpec, Ducking, Effect, EffectSpec, GraphSpec, Input, PacketEffect, Router, Send, Tap};

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

struct CountAlloc;
// SAFETY: unchanged layout/pointer forwarded to System, thread-local accounting has no allocator dependency.
unsafe impl GlobalAlloc for CountAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = CALLS.try_with(|n| n.set(n.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        let _ = CALLS.try_with(|n| n.set(n.get() + 1));
        unsafe { System.dealloc(p, layout) }
    }
}

#[global_allocator]
static ALLOC: CountAlloc = CountAlloc;

#[test]
fn dry_split_mix_and_sidechain_neither_allocate_nor_free_on_first_or_later_packets() {
    let mut router = GraphSpec {
        input_count: 2,
        buses: vec![BusSpec { sends: vec![Send::unity(Tap::Input(0))], effects: vec![] }, BusSpec {
            sends: vec![Send::unity(Tap::Bus(0)), Send::unity(Tap::Input(1))],
            effects: vec![EffectSpec::Duck { key: Tap::Input(0), settings: Ducking::default() }],
        }],
    }
    .build(48_000, 480)
    .unwrap();
    let stereo = [[0.6, 0.2]; 480];
    let before = CALLS.get();
    for frames in [1, 128, 480, 3, 0, 160] {
        router.process(&[Input::Stereo(&stereo[..frames]), Input::Silence(frames)]).unwrap();
        router.process_stereo(&[&stereo[..frames], &stereo[..frames]]).unwrap();
        std::hint::black_box(router.output(1).unwrap());
    }
    let after = CALLS.get();
    assert_eq!(after, before);
}

#[test]
fn activating_or_refusing_a_graph_at_the_packet_boundary_neither_allocates_nor_frees() {
    let graph = GraphSpec {
        input_count: 1,
        buses: vec![BusSpec { sends: vec![Send::unity(Tap::Input(0))], effects: vec![EffectSpec::Gain(0.5)] }],
    };
    let mut active = graph.build(48_000, 2).unwrap();
    let mut next = graph.build(48_000, 2).unwrap();
    let before = CALLS.get();
    assert!(active.activate_edit(&mut next, &[(0, 0), (0, 0)]).is_err());
    active.activate_edit(&mut next, &[(0, 0)]).unwrap();
    active.process_stereo(&[&[[1., 0.], [0., 1.]]]).unwrap();
    assert_eq!(CALLS.get(), before);
    assert_eq!(active.output(0).unwrap(), [[0.5, 0.], [0., 0.5]]);
}

#[test]
fn compensated_merges_and_delay_history_transfer_neither_allocate_nor_free() {
    struct OneFrame([f32; 2]);
    impl PacketEffect for OneFrame {
        fn latency_frames(&self, _: usize) -> Option<usize> {
            Some(1)
        }
        fn process(&mut self, stereo: &mut [[f32; 2]], _: Option<Input<'_>>) {
            for frame in stereo {
                std::mem::swap(frame, &mut self.0);
            }
        }
    }
    let build = || {
        let source = Send::unity(Tap::Input(0));
        Router::new_with_alignment(
            48_000,
            128,
            1,
            vec![Bus { sends: vec![source], effects: vec![Effect::Custom(Box::new(OneFrame([0.; 2])))] }, Bus {
                sends: vec![source, Send::unity(Tap::Bus(0))],
                effects: vec![],
            }],
            &[false, true],
        )
        .unwrap()
    };
    let (mut live, mut edit) = (build(), build());
    let input = [[0.5, -0.25]; 128];
    let before = CALLS.get();
    live.process_stereo(&[&input[..31]]).unwrap();
    live.activate_edit(&mut edit, &[(0, 0)]).unwrap();
    for frames in [0, 1, 128, 13] {
        live.process_stereo(&[&input[..frames]]).unwrap();
    }
    assert_eq!(CALLS.get(), before);
    assert_eq!(live.output(1).unwrap(), [[1., -0.5]; 13]);
}
