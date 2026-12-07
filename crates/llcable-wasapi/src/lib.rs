//! Endpoint-format conversion and Windows audio threads shared by the packet router and the voice engine.
mod capture;
pub mod convert;
mod render;
pub mod sched;
pub use capture::{Capture, CaptureInfo, CapturePosition, Packet};
pub use render::Playback;

/// Borrow the kernel event for a Win32 wait. The WASAPI handle keeps ownership.
pub fn event_handle(event: &wasapi::Handle) -> windows::Win32::Foundation::HANDLE {
    windows::Win32::Foundation::HANDLE(event.as_handle().0)
}
