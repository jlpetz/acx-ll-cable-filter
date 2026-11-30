use windows::Win32::Foundation::{ERROR_BAD_COMMAND, ERROR_DEVICE_NOT_CONNECTED, ERROR_DEVICE_REMOVED, ERROR_NO_SUCH_DEVICE};

use super::*;
use crate::identity::Label;
use crate::protocol::control_path;
use crate::setup::plan::Health;
use crate::setup::{self, Done, Present};

/// Both labels were healthy and enabled before the test. Retry any unfinished enables during an assertion's unwind.
#[derive(Default)]
struct Restore(Vec<Label>);

impl Restore {
    fn disable(&mut self, label: &Label) {
        self.0.push(label.clone());
        assert_eq!(setup::disable(label, &mut |s| eprintln!("{s}")), Ok(Done::Changed));
    }

    fn enable_last(&mut self) {
        let label = self.0.last().unwrap();
        assert_eq!(setup::enable(label, &mut |s| eprintln!("{s}")), Ok(Done::Changed));
        self.0.pop();
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        for label in self.0.iter().rev() {
            if !matches!(setup::enable(label, &mut |s| eprintln!("{s}")), Ok(Done::Changed | Done::Nothing)) {
                eprintln!("Recovery required: acx-ll-cable enable {label}");
            }
        }
    }
}

fn assert_retired(old: &Device) {
    let error = old.read_diagnostics().expect_err("an old B file returned a valid snapshot");
    let accepted = [ERROR_BAD_COMMAND, ERROR_NO_SUCH_DEVICE, ERROR_DEVICE_REMOVED, ERROR_DEVICE_NOT_CONNECTED];
    assert!(accepted.iter().any(|code| Some(code.0 as i32) == error.raw_os_error()), "unexpected retired-file result: {error}");
}

#[test]
#[ignore = "elevated live regression: temporarily disables both A and B; use the six-role wrapper in TODO 23"]
fn last_cable_restart_keeps_old_diagnostics_retired() {
    assert_eq!(std::env::var("LLCABLE_TEST_CYCLE_AB").as_deref(), Ok("1"), "use the opt-in procedure in TODO 23");
    let nodes = Present::read().unwrap().nodes;
    assert_eq!(nodes.len(), 2, "requires exactly two installed cable nodes");
    let [a, b] = ["A", "B"].map(|label| {
        let node = nodes.iter().find(|n| n.cable.as_ref().is_some_and(|c| c.label.as_str() == label)).expect("requires A and B");
        assert!(node.health == Health::Working && !node.disable_pending(), "requires enabled, healthy {label}");
        let cable = node.cable.as_ref().unwrap();
        let path = control_path(&cable.id);
        let diagnostic = Device::diagnostics(cable.id).unwrap();
        assert!(!diagnostic.attached && diagnostic.capture_streams == 0, "close the feed and recording apps on {label}");
        let admin = Device::open_path(&path).expect("run elevated");
        let before = admin.stats().unwrap().stream.map(|s| s.timer_passes);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(admin.stats().unwrap().stream.map(|s| s.timer_passes), before, "stop playback on {label}");
        (cable.label.clone(), cable.id)
    });

    let old = Device::open_with_access(&control_path(&b.1), GENERIC_READ.0).unwrap();
    let mut restore = Restore::default();
    restore.disable(&a.0);
    old.read_diagnostics().expect("B should survive disabling A");
    restore.disable(&b.0);
    assert_retired(&old);
    restore.enable_last(); // B returns while the old file is still open.
    let fresh = Device::open_with_access(&control_path(&b.1), GENERIC_READ.0).expect("open replacement B");
    fresh.read_diagnostics().unwrap();
    assert_retired(&old);
    restore.enable_last(); // A returns too.
    Device::diagnostics(a.1).unwrap();
    assert_retired(&old);
    drop(old);
    fresh.read_diagnostics().expect("closing the retired file affected replacement B");
}
