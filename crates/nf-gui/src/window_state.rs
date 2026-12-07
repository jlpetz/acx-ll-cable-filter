//! Reactor's placement observer omits minimized windows. Observe the two transitions on the window's UI thread.

use std::cell::Cell;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, SIZE_MINIMIZED, WM_NCDESTROY, WM_SIZE};
use windows_reactor::{Component, ComponentContext};

struct Observer {
    minimized: Cell<bool>,
    notify: Box<dyn Fn(bool)>,
}

/// Call once from the root component's `create`. Delivers the initial minimized state, then each change until the window closes.
pub fn observe_minimized<C: Component>(context: &ComponentContext<C>, message: fn(bool) -> C::Message)
where
    C::Message: Send,
{
    let completion = context.completion();
    let _ = context.run_window(move |window| {
        let hwnd = HWND(window.as_raw());
        // SAFETY: Reactor supplies the HWND of this live window on its UI thread.
        let minimized = unsafe { IsIconic(hwnd) }.as_bool();
        let observer = Box::new(Observer {
            minimized: Cell::new(minimized),
            notify: Box::new(move |value| {
                let _ = completion.clone().complete(message(value));
            }),
        });
        let data = Box::into_raw(observer) as usize;
        // SAFETY: unique per registration. Successful registration transfers the box to the WM_NCDESTROY handler on this same thread.
        if !unsafe { SetWindowSubclass(hwnd, Some(observe_size), data, data) }.as_bool() {
            // SAFETY: Windows has no reference to the allocation after a failed registration.
            drop(unsafe { Box::from_raw(data as *mut Observer) });
            log::warn!("Could not observe the window's minimized state");
        }
        message(minimized)
    });
}

unsafe extern "system" fn observe_size(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, id: usize, data: usize) -> LRESULT {
    match msg {
        WM_SIZE => {
            let minimized = wparam.0 == SIZE_MINIMIZED as usize;
            // SAFETY: the subclass owns `data` while installed. The callback queues a Reactor message without running the component here.
            let observer = unsafe { &*(data as *const Observer) };
            if minimized != observer.minimized.replace(minimized) {
                (observer.notify)(minimized);
            }
        }
        WM_NCDESTROY => {
            // SAFETY: final message for this HWND; remove our callback before relinquishing its allocation.
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(observe_size), id);
                drop(Box::from_raw(data as *mut Observer));
            }
        }
        _ => {}
    }
    // SAFETY: the rest of the subclass chain receives the original message.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}
