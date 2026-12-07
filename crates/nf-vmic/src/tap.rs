//! A cable's played packets, independent of the signal feeding its recording outputs. The driver owns all shared bytes.
//! Opening and closing a tap belong on a control path. Reading and querying it do not allocate, wait or issue per-packet I/O.

use std::io;
use std::mem::{offset_of, size_of};
use std::os::windows::io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering, fence};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DEVICE_REMOVED, ERROR_INVALID_DATA, ERROR_INVALID_FUNCTION, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED,
    HANDLE, INVALID_HANDLE_VALUE,
};
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED};
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
    VirtualLock,
};
use windows::Win32::System::Threading::CreateEventW;
use windows::core::{Owned, PCWSTR};

use crate::Device;
use crate::broker::{self, BrokerTap};
use crate::device::{DETACH_WAIT_MS, io_error, is_set, new_event, win32};
use crate::identity::CableId;
use crate::protocol::{IOCTL_TAP, MAGIC, control_path};

/// Number of 48 kHz stereo frames retained. This bounds reader lateness, independent of the playback period.
pub const RENDER_TAP_CAPACITY: usize = 8192;
const VERSION: u32 = 1;
const ATTACHED: u32 = 1;
const RUNNING: u32 = 2;
const CONFLICT: u32 = 4;
const PROTECTED: u32 = 8;
const FLOAT32: u32 = 1;
const PCM24_IN_32: u32 = 2;

#[repr(C)]
struct Attach {
    magic: u32,
    version: u32,
    bytes: u32,
    reserved: u32,
    event_handle: u64,
}

#[repr(C)]
struct Header {
    magic: AtomicU32,
    version: AtomicU32,
    sequence: AtomicU32,
    state: AtomicU32,
    format: AtomicU32,
    packet: AtomicU32,
    write: AtomicU64,
    valid_from: AtomicU64,
    reserved: [AtomicU8; 24],
}

#[repr(C)]
struct Buffer {
    header: Header,
    slots: [[AtomicU32; 2]; RENDER_TAP_CAPACITY],
}

const _: () = assert!(size_of::<Attach>() == 24 && offset_of!(Attach, event_handle) == 16);
const _: () = assert!(size_of::<Header>() == 64 && offset_of!(Header, sequence) == 8 && offset_of!(Header, write) == 24);
const _: () = assert!(offset_of!(Buffer, slots) == 64 && size_of::<Buffer>() == 64 + 8 * RENDER_TAP_CAPACITY);

pub(crate) struct Mapping(NonNull<Buffer>);

impl Mapping {
    fn create() -> io::Result<(Self, Owned<HANDLE>)> {
        // SAFETY: anonymous zero-filled pagefile section of exactly the fixed output size.
        let h = unsafe { CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, size_of::<Buffer>() as u32, PCWSTR::null()) }
            .map_err(io_error)?;
        // SAFETY: the call returned ownership of the section.
        let section = unsafe { Owned::new(h) };
        Ok((Self::map(*section, true)?, section))
    }

    pub(crate) fn map(section: HANDLE, writable: bool) -> io::Result<Self> {
        let access = if writable { FILE_MAP_READ | FILE_MAP_WRITE } else { FILE_MAP_READ };
        // SAFETY: map the fixed ABI size. Windows checks the section size and requested access rights.
        let view = unsafe { MapViewOfFile(section, access, 0, 0, size_of::<Buffer>()) };
        let mapping = Self(NonNull::new(view.Value.cast()).ok_or_else(io::Error::last_os_error)?);
        // SAFETY: a live committed view covering the entire fixed buffer. Keep the client's own PTEs resident before audio processing.
        unsafe { VirtualLock(view.Value, size_of::<Buffer>()) }.map_err(io_error)?;
        Ok(mapping)
    }

    fn buffer(&self) -> &Buffer {
        // SAFETY: a page-aligned mapping outliving the borrow. All shared observations are atomic; all bit patterns are valid.
        unsafe { self.0.as_ref() }
    }

    pub(crate) fn attached(&self) -> bool {
        self.buffer().header.state.load(Ordering::Acquire) & ATTACHED != 0
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: this object owns its view. Any associated pending request has completed before it is dropped.
        let _ = unsafe { UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.0.as_ptr().cast() }) };
    }
}

/// The pending TAP I/O and its stable buffers. The broker owns this object even when it lends read-only access to another process.
pub(crate) struct TapAttachment {
    device: Device,
    mapping: Option<Mapping>,
    wake: OwnedHandle,
    completion: Option<Owned<HANDLE>>,
    overlapped: NonNull<OVERLAPPED>,
}

impl TapAttachment {
    pub(crate) fn attach(device: Device) -> io::Result<(Self, Owned<HANDLE>)> {
        let (mapping, section) = Mapping::create()?;
        // SAFETY: private auto-reset event; the driver signals it after publishing packets or state.
        let wake = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }.map_err(io_error)?;
        // SAFETY: CreateEventW returned an owned handle.
        let wake = unsafe { OwnedHandle::from_raw_handle(wake.0) };
        let completion = new_event()?;
        let mut overlapped = Box::new(OVERLAPPED { hEvent: *completion, ..Default::default() });
        let input = Attach {
            magic: MAGIC,
            version: VERSION,
            bytes: size_of::<Attach>() as u32,
            reserved: 0,
            event_handle: wake.as_raw_handle() as usize as u64,
        };
        // SAFETY: the kernel copies the fixed input inside the call. Output and OVERLAPPED stay allocated until completion.
        let result = unsafe {
            DeviceIoControl(
                device.handle(),
                IOCTL_TAP,
                Some((&raw const input).cast()),
                input.bytes,
                Some(mapping.0.as_ptr().cast()),
                size_of::<Buffer>() as u32,
                None,
                Some(&raw mut *overlapped),
            )
        };
        match result {
            Ok(()) => return Err(io::Error::other("the driver completed the render tap before publishing it")),
            Err(e) if win32(&e) == Some(ERROR_IO_PENDING) => {}
            Err(e) => return Err(io_error(e)),
        }
        let tap =
            Self { device, mapping: Some(mapping), wake, completion: Some(completion), overlapped: NonNull::from(Box::leak(overlapped)) };
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            if tap.finished() {
                return Err(tap.completion_error());
            }
            let header = &tap.view().buffer().header;
            if header.state.load(Ordering::Acquire) & ATTACHED != 0 {
                if header.magic.load(Ordering::Relaxed) != MAGIC || header.version.load(Ordering::Relaxed) != VERSION {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "incompatible render tap layout"));
                }
                return Ok((tap, section));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "the driver did not publish the render tap"));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    pub(crate) fn finished(&self) -> bool {
        self.completion.as_ref().is_some_and(is_set)
    }

    fn completion_error(&self) -> io::Error {
        let mut bytes = 0;
        // SAFETY: we own the OVERLAPPED and its completion event has been signalled.
        unsafe { GetOverlappedResult(self.device.handle(), self.overlapped.as_ptr(), &raw mut bytes, false) }
            .err()
            .map(io_error)
            .unwrap_or_else(|| io::Error::from_raw_os_error(ERROR_DEVICE_REMOVED.0 as i32))
    }

    fn view(&self) -> &Mapping {
        self.mapping.as_ref().expect("live render tap owns its mapping")
    }

    pub(crate) fn wake(&self) -> BorrowedHandle<'_> {
        self.wake.as_handle()
    }
}

impl Drop for TapAttachment {
    fn drop(&mut self) {
        let mut bytes = 0;
        // SAFETY: cancel only this request, and fence unloading its buffers on actual completion.
        unsafe {
            let _ = CancelIoEx(self.device.handle(), Some(self.overlapped.as_ptr()));
            let _ = GetOverlappedResultEx(self.device.handle(), self.overlapped.as_ptr(), &raw mut bytes, DETACH_WAIT_MS, false);
        }
        if self.finished() {
            // SAFETY: the request completed. Reclaim the Box leaked by attach.
            drop(unsafe { Box::from_raw(self.overlapped.as_ptr()) });
        } else {
            // Windows can still access both pointers. Retain both allocations in this exceptional timeout case.
            std::mem::forget(self.mapping.take());
            std::mem::forget(self.completion.take());
        }
    }
}

enum Lease {
    Direct(TapAttachment),
    Broker(BrokerTap),
}

/// One contiguous part of the playback timeline. The first sample in `read`'s output has this absolute frame position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TapPacket {
    pub frames: usize,
    pub position: u64,
    /// Previously unread frames discarded from the driver's bounded history.
    pub lost_frames: u64,
}

/// Receives the render side of a cable even when a separate producer feeds that cable's microphones. Opens the driver
/// directly when elevated, otherwise through the SDK's already approved broker session. One tap attachment per cable.
pub struct RenderTap {
    lease: Lease,
    cursor: u64,
}

impl RenderTap {
    pub fn open(id: CableId) -> io::Result<Self> {
        let lease = match Device::open_path(&control_path(&id)) {
            Ok(device) => TapAttachment::attach(device).map(|(tap, _)| Lease::Direct(tap)),
            Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED.0 as i32) => broker::open_tap(id).map(Lease::Broker),
            Err(e) => return Err(e),
        }
        .map_err(|e| match e.raw_os_error() {
            Some(code) if code == ERROR_INVALID_FUNCTION.0 as i32 || code == ERROR_INVALID_DATA.0 as i32 => io::Error::new(
                io::ErrorKind::Unsupported,
                "update the installed LLCable driver and broker to a version with render tap support",
            ),
            _ => e,
        })?;
        Ok(Self { lease, cursor: 0 })
    }

    fn view(&self) -> &Mapping {
        match &self.lease {
            Lease::Direct(tap) => tap.view(),
            Lease::Broker(tap) => &tap.mapping,
        }
    }

    /// Auto-reset event for a single reader, including in a multi-object wait. Notifications coalesce.
    /// The tap owns the event for the lifetime of the borrow.
    ///
    /// ```compile_fail,E0505
    /// fn close_before_wait(tap: nf_vmic::tap::RenderTap) {
    ///     let event = tap.event();
    ///     drop(tap);
    ///     std::hint::black_box(event);
    /// }
    /// ```
    pub fn event(&self) -> BorrowedHandle<'_> {
        match &self.lease {
            Lease::Direct(tap) => tap.wake(),
            Lease::Broker(tap) => tap.wake.as_handle(),
        }
    }

    /// An active, readable playback stream is running. A stopped stream can still have pending frames.
    pub fn running(&self) -> bool {
        let state = self.view().buffer().header.state.load(Ordering::Acquire);
        state & (ATTACHED | RUNNING | CONFLICT | PROTECTED) == ATTACHED | RUNNING
    }

    /// Last driver packet size, or the 128-frame startup period until playback provides a packet size.
    pub fn period(&self) -> usize {
        let frames = self.view().buffer().header.packet.load(Ordering::Acquire) as usize;
        if frames == 0 { 128 } else { frames }
    }

    /// Drain ready frames into caller-owned storage. `None` means idle, protected, caught up or currently being published.
    /// On success samples are stereo float32, including when the playback endpoint runs in 24-in-32 integer format.
    pub fn read(&mut self, output: &mut [[f32; 2]]) -> io::Result<Option<TapPacket>> {
        match &self.lease {
            Lease::Direct(tap) if tap.finished() => return Err(tap.completion_error()),
            Lease::Broker(tap) if !tap.connected() => return Err(io::Error::from_raw_os_error(ERROR_OPERATION_ABORTED.0 as i32)),
            _ => {}
        }
        let packet = self.view().buffer().read(self.cursor, output)?;
        if let Some(p) = packet {
            self.cursor = p.position + p.frames as u64;
        }
        Ok(packet)
    }
}

impl Buffer {
    fn read(&self, cursor: u64, output: &mut [[f32; 2]]) -> io::Result<Option<TapPacket>> {
        if output.is_empty() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let h = &self.header;
        for _ in 0..4 {
            let seq = h.sequence.load(Ordering::Acquire);
            if seq & 1 != 0 {
                continue;
            }
            let state = h.state.load(Ordering::Relaxed);
            let format = h.format.load(Ordering::Relaxed);
            let write = h.write.load(Ordering::Relaxed);
            let retained = h.valid_from.load(Ordering::Relaxed).max(write.saturating_sub(RENDER_TAP_CAPACITY as u64));
            let position = cursor.max(retained);
            let n = write.saturating_sub(position).min(output.len() as u64) as usize;
            let readable = state & (ATTACHED | PROTECTED | CONFLICT) == ATTACHED && (format == FLOAT32 || format == PCM24_IN_32);
            if readable {
                for (i, frame) in output[..n].iter_mut().enumerate() {
                    let slot = &self.slots[(position as usize + i) & (RENDER_TAP_CAPACITY - 1)];
                    *frame = std::array::from_fn(|c| {
                        let word = slot[c].load(Ordering::Relaxed);
                        if format == FLOAT32 { f32::from_bits(word) } else { ((word as i32) >> 8) as f32 * (1.0 / 8_388_608.0) }
                    });
                }
            }
            fence(Ordering::Acquire);
            if h.sequence.load(Ordering::Relaxed) != seq {
                continue;
            }
            if state & ATTACHED == 0 {
                return Err(io::Error::from_raw_os_error(ERROR_DEVICE_REMOVED.0 as i32));
            }
            if state & CONFLICT != 0 {
                return Err(io::Error::new(io::ErrorKind::Unsupported, "the cable has multiple independent render streams"));
            }
            if retained > write || cursor > write {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if state & PROTECTED != 0 || n == 0 {
                return Ok(None);
            }
            if !readable {
                return Err(io::ErrorKind::InvalidData.into());
            }
            return Ok(Some(TapPacket { position, frames: n, lost_frames: position - cursor }));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod lifetime_test;

#[cfg(test)]
mod tests {
    use Ordering::Relaxed;

    use super::*;

    #[test]
    fn reads_across_ring_wrap_and_reports_only_the_discarded_frames() {
        let (map, _) = Mapping::create().unwrap();
        let b = map.buffer();
        let h = &b.header;
        h.state.store(ATTACHED | RUNNING, Relaxed);
        h.format.store(FLOAT32, Relaxed);
        let cap = RENDER_TAP_CAPACITY as u64;
        h.write.store(cap + 4, Relaxed);
        h.valid_from.store(cap - 1, Relaxed);
        for n in cap - 1..cap + 4 {
            let sample = (n - (cap - 1)) as f32;
            let slot = &b.slots[(n % cap) as usize];
            slot[0].store(sample.to_bits(), Relaxed);
            slot[1].store((-sample).to_bits(), Relaxed);
        }
        let mut frames = [[0.; 2]; 3];
        let first = b.read(cap - 7, &mut frames).unwrap().unwrap();
        assert_eq!(first, TapPacket { position: cap - 1, frames: 3, lost_frames: 6 });
        assert_eq!(frames, [[0., -0.], [1., -1.], [2., -2.]]);
        // Clean stop keeps the remaining already-played frames available once.
        h.state.store(ATTACHED, Relaxed);
        let last = b.read(first.position + first.frames as u64, &mut frames).unwrap().unwrap();
        assert_eq!(last, TapPacket { position: cap + 2, frames: 2, lost_frames: 0 });
        assert_eq!(&frames[..2], &[[3., -3.], [4., -4.]]);
        assert_eq!(b.read(cap + 4, &mut frames).unwrap(), None);
    }

    #[test]
    fn decodes_signed_pcm_and_excludes_partial_protected_and_conflicting_publications() {
        let (map, _) = Mapping::create().unwrap();
        let b = map.buffer();
        let h = &b.header;
        h.state.store(ATTACHED | RUNNING, Relaxed);
        h.format.store(PCM24_IN_32, Relaxed);
        h.write.store(1, Relaxed);
        b.slots[0][0].store(0x8000_00ff, Relaxed);
        b.slots[0][1].store(0x7fff_ffff, Relaxed);
        let mut frame = [[0.; 2]; 1];
        h.sequence.store(1, Relaxed);
        assert_eq!(b.read(0, &mut frame).unwrap(), None);
        h.sequence.store(2, Relaxed);
        assert_eq!(b.read(0, &mut frame).unwrap().unwrap().frames, 1);
        assert_eq!(frame[0], [-1., 8_388_607. / 8_388_608.]);
        frame.fill([0.; 2]);
        h.state.store(ATTACHED | PROTECTED, Relaxed);
        assert_eq!(b.read(0, &mut frame).unwrap(), None);
        assert_eq!(frame[0], [0.; 2]);
        h.state.store(ATTACHED | CONFLICT, Relaxed);
        assert_eq!(b.read(0, &mut frame).unwrap_err().kind(), io::ErrorKind::Unsupported);
        h.state.store(0, Relaxed);
        assert_eq!(b.read(0, &mut frame).unwrap_err().raw_os_error(), Some(ERROR_DEVICE_REMOVED.0 as i32));
    }
}
