use std::thread;

use windows::Win32::Foundation::{ERROR_BAD_COMMAND, ERROR_BUSY};

use super::*;
use crate::cables;
use crate::identity::Label;
use crate::protocol::STATS_ATTACHED;
use crate::setup::plan::Health;
use crate::setup::{self, Done};

struct RestoreCable<'a>(Option<&'a Label>);

impl Drop for RestoreCable<'_> {
    fn drop(&mut self) {
        let Some(label) = self.0 else { return };
        match setup::enable(label, &mut |s| eprintln!("{s}")) {
            Ok(Done::Changed | Done::Nothing) => {}
            result => eprintln!("Cable B recovery needs attention: {result:?}"),
        }
    }
}

#[test]
#[ignore = "requires elevation and an idle, enabled LLCable-B with the render-tap driver; temporarily disables B"]
fn held_tap_survives_disable_and_cannot_revoke_replacement() {
    let label: Label = "B".parse().unwrap();
    let cables = cables::present().unwrap();
    let mut matches = cables.iter().filter(|c| c.cable.label == label);
    let cable = matches.next().expect("requires an installed cable B");
    assert!(matches.next().is_none(), "multiple devices are labelled B");
    assert!(
        cables.iter().any(|c| c.cable.label != label && c.health == Health::Working),
        "requires a second active cable to keep the shared control device online"
    );
    assert_eq!(cable.health, Health::Working, "requires B already enabled");
    let id = cable.cable.id;

    // Check both directions before disrupting this device, and require direct administrative access, avoiding a UAC prompt.
    let device = Device::open_path(&control_path(&id)).expect("requires direct administrative access");
    let before = device.stats().unwrap();
    thread::sleep(Duration::from_millis(200));
    let after = device.stats().unwrap();
    assert_eq!((before.flags | after.flags) & STATS_ATTACHED, 0, "B has an attached feed");
    assert_eq!(before.stream.map(|s| s.timer_passes), after.stream.map(|s| s.timer_passes), "B has an active audio stream");
    let mut old = RenderTap::open(id).expect("first tap, B must have no other tap");
    let mut frame = [[0.; 2]; 1];
    assert_eq!(old.read(&mut frame).unwrap(), None, "B started playing");
    let mut restore = RestoreCable(Some(&label));
    assert_eq!(setup::disable(&label, &mut |s| eprintln!("{s}")), Ok(Done::Changed));
    assert_eq!(old.read(&mut frame).unwrap_err().raw_os_error(), Some(ERROR_DEVICE_REMOVED.0 as i32));
    assert_eq!(device.stats().err().and_then(|e| e.raw_os_error()), Some(ERROR_BAD_COMMAND.0 as i32), "old stats while B is disabled");

    assert_eq!(setup::enable(&label, &mut |s| eprintln!("{s}")), Ok(Done::Changed));
    restore.0 = None; // The enable checked that B and its endpoints came back.
    let mut replacement = RenderTap::open(id).expect("fresh tap before the stale handle has closed");
    assert!(replacement.view().attached());
    assert_eq!(device.stats().err().and_then(|e| e.raw_os_error()), Some(ERROR_BAD_COMMAND.0 as i32), "old stats after B is re-enabled");
    assert_eq!(old.read(&mut frame).unwrap_err().raw_os_error(), Some(ERROR_DEVICE_REMOVED.0 as i32));
    drop(old);
    assert!(replacement.read(&mut frame).is_ok(), "closing the old handle affected the replacement");
    assert_eq!(RenderTap::open(id).err().and_then(|e| e.raw_os_error()), Some(ERROR_BUSY.0 as i32));
    drop(replacement);
    assert!(RenderTap::open(id).unwrap().view().attached());
}
