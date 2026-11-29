//! Count heap operations on this thread, including frees and the first packet after activation.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct CountAlloc;
thread_local! { static CALLS: Cell<usize> = const { Cell::new(0) }; }

// SAFETY: each pointer and layout is forwarded unchanged to System. Const-initialized per-thread accounting cannot recurse.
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

pub fn calls() -> usize {
    CALLS.get()
}
