//! Drive the installed-device tests through the shipped WinUI executable. All lookups are scoped to the child process.
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use std::{env, thread};

use llcable_wasapi::sched::Com;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, PostMessageW, SW_MINIMIZE, SW_RESTORE, ShowWindowAsync, WM_CLOSE};
use windows::core::{BSTR, Interface};

type Element = IUIAutomationElement;

fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "Timed out waiting for {what}");
        thread::sleep(Duration::from_millis(25));
    }
}

// Includes startup failures and assertions unwinding in a test. Only ever terminate the process we launched.
struct MixerProcess(Child);
impl Drop for MixerProcess {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

pub(super) struct Panel {
    child: MixerProcess,
    ui: IUIAutomation,
    window: Element,
    _com: Com,
}

impl Panel {
    pub(super) fn launch(mixer: bool) -> Self {
        let profile = env::var_os("LLCABLE_MIXER_TEST_PROFILE").expect("start this test with isolated_profile");
        assert_eq!(env::var_os("APPDATA"), Some(profile));
        let exe = env::var_os("LLCABLE_MIXER_EXE")
            .map(PathBuf::from)
            .unwrap_or_else(|| env::current_exe().unwrap().with_file_name("llcable-mixer.exe"));
        let com = Com::mta().expect("UI Automation test thread must be MTA");
        // SAFETY: this thread owns the COM apartment and the returned UI Automation interfaces.
        let ui: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.unwrap();
        let mut child =
            MixerProcess(Command::new(&exe).arg(if mixer { "--mixer" } else { "--cables" }).spawn().unwrap_or_else(|e| {
                panic!("Launch {}: {e}. Build the shipping mixer and set LLCABLE_MIXER_EXE to its path.", exe.display())
            }));
        // SAFETY: the PID is from the live child handle and the desktop element stays valid on this apartment.
        let window = unsafe {
            let root = ui.GetRootElement().unwrap();
            let pid = ui.CreatePropertyCondition(UIA_ProcessIdPropertyId, &(child.0.id() as i32).into()).unwrap();
            let title = ui.CreatePropertyCondition(UIA_NamePropertyId, &"LLCable · Control panel & mixer".into()).unwrap();
            let window = ui.CreateAndCondition(&pid, &title).unwrap();
            until("the mixer's top-level window", || {
                assert!(child.0.try_wait().unwrap().is_none(), "The mixer exited before opening its window");
                root.FindFirst(TreeScope_Children, &window).ok()
            })
        };
        Self { child, ui, window, _com: com }
    }

    pub(super) fn pid(&self) -> u32 {
        self.child.0.id()
    }

    fn find(&self, parent: &Element, property: UIA_PROPERTY_ID, value: VARIANT) -> Vec<Element> {
        // SAFETY: the property condition copies its variant and all array accesses stay within the returned length.
        unsafe {
            let condition = self.ui.CreatePropertyCondition(property, &value).unwrap();
            let Ok(items) = parent.FindAll(TreeScope_Descendants, &condition) else { return vec![] };
            (0..items.Length().unwrap_or(0)).filter_map(|i| items.GetElement(i).ok()).collect()
        }
    }

    fn pattern_at<T: Interface>(&self, parent: &Element, name: &str, pattern: UIA_PATTERN_ID) -> Option<T> {
        self.find(parent, UIA_NamePropertyId, name.into()).into_iter().find_map(|item| {
            // SAFETY: GetCurrentPatternAs checks the requested interface on this live element. A control can disappear during an update.
            unsafe { item.CurrentIsEnabled().ok()?.as_bool().then(|| item.GetCurrentPatternAs(pattern).ok()).flatten() }
        })
    }

    fn named<T: Interface>(&self, name: &str, pattern: UIA_PATTERN_ID) -> T {
        until(name, || self.pattern_at(&self.window, name, pattern))
    }

    /// Resolve the enabled button before starting a timed recording. Only the actual click belongs in the measured interval.
    pub(super) fn button_action(&self, name: &str) -> impl FnOnce() {
        let button: IUIAutomationInvokePattern = self.named(name, UIA_InvokePatternId);
        // SAFETY: the test and the UIA pattern stay on this COM apartment.
        move || unsafe { button.Invoke().unwrap() }
    }

    pub(super) fn click(&self, name: &str) {
        until(name, || {
            // SAFETY: these patterns belong to enabled controls in our child window.
            unsafe {
                if let Some(button) = self.pattern_at::<IUIAutomationInvokePattern>(&self.window, name, UIA_InvokePatternId) {
                    button.Invoke().unwrap();
                    Some(())
                } else {
                    self.pattern_at::<IUIAutomationTogglePattern>(&self.window, name, UIA_TogglePatternId)?.Toggle().unwrap();
                    Some(())
                }
            }
        });
    }

    pub(super) fn wait_button_enabled(&self, name: &str, enabled: bool) {
        until(&format!("'{name}' enabled={enabled}"), || {
            self.find(&self.window, UIA_NamePropertyId, name.into()).into_iter().find_map(|item| {
                // SAFETY: query the button in our child window; its content text may have the same name.
                unsafe {
                    (item.CurrentControlType().ok()? == UIA_ButtonControlTypeId && item.CurrentIsEnabled().ok()?.as_bool() == enabled)
                        .then_some(())
                }
            })
        });
    }

    pub(super) fn selected(&self, name: &str) -> String {
        let combo: IUIAutomationSelectionPattern = self.named(name, UIA_SelectionPatternId);
        // SAFETY: this is a single-selection picker. The test calls this only for a picker with a selected item.
        unsafe { String::from_utf16_lossy(&combo.GetCurrentSelection().unwrap().GetElement(0).unwrap().CurrentName().unwrap()) }
    }

    pub(super) fn select(&self, name: &str, option: &str) {
        let combo: IUIAutomationExpandCollapsePattern = self.named(name, UIA_ExpandCollapsePatternId);
        // SAFETY: the combo and its option are UIA provider interfaces on this thread.
        unsafe {
            combo.Expand().unwrap();
            let item: IUIAutomationSelectionItemPattern = self.named(option, UIA_SelectionItemPatternId);
            item.Select().unwrap();
            let _ = combo.Collapse();
        }
    }

    pub(super) fn set(&self, name: &str, value: &str) {
        until(name, || {
            // SAFETY: RangeValue for a NumberBox and Value for a TextBox are obtained from the enabled control by name.
            unsafe {
                if let Some(number) = self.pattern_at::<IUIAutomationRangeValuePattern>(&self.window, name, UIA_RangeValuePatternId) {
                    number.SetValue(value.parse().unwrap()).unwrap();
                } else {
                    self.pattern_at::<IUIAutomationValuePattern>(&self.window, name, UIA_ValuePatternId)?
                        .SetValue(&BSTR::from(value))
                        .unwrap();
                }
            }
            Some(())
        });
    }

    pub(super) fn texts(&self) -> Vec<String> {
        self.find(&self.window, UIA_ControlTypePropertyId, UIA_TextControlTypeId.0.into())
            .into_iter()
            // SAFETY: each result is a text element in this child. Items removed between enumeration and read are retried by wait_text.
            .filter_map(|item| unsafe { item.CurrentName() }.ok().map(|s| String::from_utf16_lossy(&s)))
            .collect()
    }

    pub(super) fn wait_text(&self, label: &str) {
        until(label, || (!self.find(&self.window, UIA_NamePropertyId, label.into()).is_empty()).then_some(()));
    }

    pub(super) fn wait_gone(&self, label: &str) {
        until(&format!("'{label}' to disappear"), || self.find(&self.window, UIA_NamePropertyId, label.into()).is_empty().then_some(()));
    }

    pub(super) fn minimise(&self, minimised: bool) {
        // SAFETY: the HWND came from this process's UIA window and is used only to change and query its own placement.
        unsafe {
            let hwnd = self.window.CurrentNativeWindowHandle().unwrap();
            let _ = ShowWindowAsync(hwnd, if minimised { SW_MINIMIZE } else { SW_RESTORE });
            until("mixer window placement", || (IsIconic(hwnd).as_bool() == minimised).then_some(()));
        }
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        // SAFETY: WM_CLOSE goes only to the mixer's window. Give it time to save settings and release its audio and plug-in workers.
        unsafe {
            if let Ok(hwnd) = self.window.CurrentNativeWindowHandle() {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        let start = Instant::now();
        while self.child.0.try_wait().ok().flatten().is_none() && start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(25));
        }
    }
}
