//! A render tap lends a read-only section and a wait-only event. The broker keeps the driver request and revokes it on logout.

use super::*;
use crate::tap::Mapping;

pub(crate) struct BrokerTap {
    pub(crate) mapping: Mapping,
    pub(crate) wake: OwnedHandle,
    session: Arc<Session>,
    id: CableId,
    token: Arc<()>,
}

impl BrokerTap {
    pub(crate) fn connected(&self) -> bool {
        self.session.connected()
    }
}

impl Drop for BrokerTap {
    fn drop(&mut self) {
        let mut leases = self.session.tap_leases.lock().unwrap_or_else(|e| e.into_inner());
        if leases.release(self.id, &self.token) {
            let _ = self.session.exchange(Some((TAP_STOP, self.id)));
        }
    }
}

pub(crate) fn open_tap(id: CableId) -> io::Result<BrokerTap> {
    let session = APPROVED.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|s| s.connected()).ok_or_else(denied)?;
    open_tap_with(session, id)
}

pub(super) fn open_tap_with(session: Arc<Session>, id: CableId) -> io::Result<BrokerTap> {
    let mut leases = session.tap_leases.lock().unwrap_or_else(|e| e.into_inner());
    let handle = session.exchange(Some((TAP_START, id)))?;
    // SAFETY: the authenticated helper duplicated a section with just FILE_MAP_READ into this process.
    let section = unsafe { Owned::new(HANDLE(handle as usize as _)) };
    let (mapping, wake) = (|| -> io::Result<_> {
        let mapping = Mapping::map(*section, false)?;
        if !mapping.attached() {
            return Err(io::Error::from_raw_os_error(windows::Win32::Foundation::ERROR_DEVICE_REMOVED.0 as i32));
        }
        let handle = session.exchange(Some((TAP_EVENT, id)))?;
        // SAFETY: the authenticated helper transferred its tap event with SYNCHRONIZE access only.
        Ok((mapping, unsafe { OwnedHandle::from_raw_handle(handle as usize as _) }))
    })()
    .inspect_err(|_| {
        let _ = session.exchange(Some((TAP_STOP, id)));
    })?;
    let token = leases.replace(id);
    drop(leases);
    Ok(BrokerTap { mapping, wake, session, id, token })
}
