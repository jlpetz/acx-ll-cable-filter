# Reactor 0.101 and a simpler first route in the mixer

The owner chose to update the other dependencies first, with both GUIs and their existing tests still on Reactor 0.100. The tester ZIP from `38dfa03` is the comparison build for the physical Windows 11 trial.

## Scope of the port

On 2026-12-07 an isolated copy of `38dfa03` was checked against `windows-reactor = "=0.101.0"` after removing the two obsolete `test` feature requests. `cargo check` reported 107 production diagnostics in `nf-gui`. To see the mixer independently, a second check exposed just its three shared `nf-gui` modules and ported the shared meter. That reached the real `llcable-mixer` binary and reported 70 production diagnostics. These are first compiler passes. Several call sites use the same changed API.

- Both entry points still have `App::run_component`. Port the existing screens incrementally. Headers and content now have typed setters, keyed lists use `keyed(...)`, and some controls need an explicit conversion to `View`. Exercise the wiring canvas and Voice Colour pad with a pointer through a refresh.
- Sixteen background task call sites use the removed `spawn_background_with_rejection`. Preserve their completion, cancellation and error handling. Test closing and reopening during a device scan, diagnostics refresh and plugin selection.
- Six test modules use the removed public Reactor harness. They contain 21 tests across the live apps and design examples, including four opt-in live checks. Move state and routing assertions into ordinary Rust tests. Use Windows UI Automation to exercise actual events, including expanders during meter refresh, preset recall, and pointer capture. Map existing coverage before retiring a test. [Upstream test API removal](https://github.com/microsoft/windows-rs/pull/5389)
- The GUI runtime floor rose from x64 Windows App Runtime 2.4 to 2.6.4. The tester guide names the new minimum and the dev account has 2.7.0.0. The GUI crates declare Rust 1.95, which the tester workflow's pinned nightly satisfies. [Versioned Reactor documentation](https://docs.rs/windows-reactor/0.101.0/windows_reactor/) · [Published manifest](https://github.com/microsoft/windows-rs/blob/101/crates/libs/reactor/Cargo.toml)

Reactor now supports an application-owned tray icon and window lifetime. Reopening a closed window creates a fresh component. Keep the audio session owned above that window if tray operation is enabled. Minimise is a separate case: the placement observer intentionally excludes it. Verify real minimise/restore, UI polling stopped and resumed, the effect worker still advancing, and a continuous virtual recording without unexplained frame loss (TODO 8 and 12). Keep explicit Quit and the existing headless cable workflow. [Tray lifecycle](https://github.com/microsoft/windows-rs/pull/5046) · [Window placement](https://github.com/microsoft/windows-rs/pull/5040)

The Reactor maintainer confirmed that the old in-memory view recorder has no successor. Microsoft's suite operates real controls with Windows UI Automation. On the dev box, `tools/test_gui_expanders.ps1 -TargetProcessId <PID>` checked the rebuilt legacy window on a private desktop. It expanded Diagnostics and Measure latency, verified the contents in both, observed a device refresh start and finish, and closed one section while the other stayed open. A separate small window on exact 0.101 kept both sections open across five timer refreshes. Run the same shipped-window test after the port. [Maintainer's answer](https://github.com/microsoft/windows-rs/issues/5434) · [Microsoft's tests](https://github.com/microsoft/windows-rs/blob/101/crates/tests/libs/reactor/readme.md)

The 21 old-harness tests cover seven offline production GUI interactions, four opt-in device scenarios and ten prototype interactions. Use ordinary Rust tests for routing, alarm severity, geometry and cancelled gestures. Exercise preset save/load, expanding sections and route edits through real controls. Retain independent audio and driver assertions for live edits, delay alignment, Windows effects and worker failure. Run actual pointer capture and hit testing on an interactive desktop.

The legacy preset regression now also runs through real controls. `tools/test_gui_preset.ps1 -TargetProcessId <PID>` saved a Static gate preset, switched the gate Off, loaded the preset and observed Static again. It removed its test preset and restored Off. Both that test and `tools/test_gui_expanders.ps1` passed on the stopped 0.100 window with a disposable profile on a private desktop.

## Testing the port

Run `cargo test --locked --workspace` for the offline suite and `cargo test --locked -p nf-gui --examples` for the 31 routing and mixer preview tests. The tester workflow runs the previews too.

For the four installed-device mixer tests, use a Windows desktop with idle LLCables A and B, VB-Audio Cable A and the DISTRHO 3BandEQ v1.7 CLAP. Run `.\tools\test_mixer_window.ps1 -EqPlugin <path-to-3BandEQ.clap>` in PowerShell. It builds the release app and test runner first. Each scenario uses disposable settings and operates the real WinUI controls. The tests independently inspect driver attachments or record the output to check routing, alignment, CLAP settings and recovery after a worker exit.

On the 0.101 legacy window, the preset and expander comparisons passed. Minimising paused the meter and status polls, and restoring resumed them. Closing during device discovery exited normally, including after a relaunch with the same profile. The shipping mixer's wiring buttons connected and disconnected A and B, and its Voice Colour controls saved both axes and reset them to centre. These checks ran on a private desktop. Physical pointer capture, release outside a socket and right-click removal during a redraw remain interactive desktop checks.

The mixer also cancelled the native CLAP picker twice and returned to an editable patch each time. Closing while a cable statistics read was in flight exited cleanly. Reopening the same profile kept the route stopped, retained the empty CLAP slot and took a fresh statistics sample when monitoring was enabled.

The dev-box suite passed 1,261 default workspace tests, 31 GUI example tests and strict workspace Clippy. Through the shipping mixer, an independent recorder measured unity gain across minimise/restore, 0 to −12.041 dB on Apply, then −12.041 dB back to dry when the restored preset's CLAP worker was terminated. Each recording covered 3,900 consecutive 2 ms windows with no capture gaps or playback underruns. This test gives the real WinUI Apply action time to complete while the tone is still playing. Alignment produced 19 summed impulses with Automatic or On, 19 pairs separated by 480 frames with Off, and 19 dry impulses on the second cable.

## Mixer or separate Simple mode

The owner is undecided on v3. On an empty profile the app opens to the cable control panel. During the dev-box trial it took three clicks to prepare a dry route: open **Mixer**, select **LLCable-A Out**, then choose **Connect** beside the recording source. **Start audio** runs it. Launching directly into the mixer saves the first click. The saved route contained one send and zero effects. The trial used a virtual recording endpoint in place of a physical mic. It exposed an empty stopped mixer with an enabled Start button. The stopped status now gives the next action and enables Start once there is a send. A saved route with a missing device can still surface the planner's specific error.

Our proposal is to try this first route with a new user before introducing a mode switch. A cable-only user can stay on the opening control panel for diagnostics. A mic user can add an echo reference or an effect, then add sources and destinations as needed.

If the trial calls for separate Simple and Advanced views, both can use the mixer's `llcable_audio::Session` and routing graph. A view change selects controls and leaves all running routes intact. Verify that recordings on two destinations continue across a switch.

The legacy window owns an `nf_engine::Engine`. Its processing presets keep the selected devices, while the mixer saves a whole routing graph. Legacy also has adaptive gate and timing controls, optional ONNX model selection and an acoustic latency sweep. The mixer gate currently exposes a threshold and its sweep measures a cable. Carry these behaviours forward explicitly and test importing existing settings without overwriting originals. Retain the legacy GUI and CLI entry points through that comparison.

## Follow-up order

1. Update the audio, Windows and plugin-host dependencies and run the existing Reactor 0.100 suite and virtual-device checks. Keep this as a separate regression baseline.
2. Port the existing GUIs to Reactor 0.101, run the interaction and minimised-window checks, and produce a new GitHub tester ZIP. Keep legacy available for the workflow comparison above.
3. Try the ZIP on a clean physical Windows 11 host. Begin with bare cable playback, then standard-user diagnostics and broker consent, a dry and processed mic split, real speaker echo and latency, and at least 30 minutes across independent device clocks (TODO 10, 13, 18, 19 and 24).
4. After the first clean ZIP install, trial a thin Inno wrapper on a disposable VM for fresh install, upgrade with presets, restart handling and uninstall. The longer hardware checks can continue alongside it. Formal HLK remains in TODO 23. [Tester guide](../tester-build.md)

## Dependency audit

`cargo-outdated` 0.19.0 resolved the relative Sonora patch against its own temporary directory. Version 0.20.0 fixes this. `cargo outdated --workspace --depth 2` completed using the real vendored patch. `cargo update --dry-run --verbose` reports what Cargo can update under our current requirements, including transitive dependencies. [Upstream fix](https://github.com/kbknapp/cargo-outdated/pull/444)

Updated `realfft` 3.5.0 → 3.5.1, `log` 0.4.34 → 0.4.35, `serde_json` 1.0.154 → 1.0.156, `windows` 0.62.2 and `windows-sys` 0.61.2 → 0.101.0, `wasapi` 0.26 → 0.28 and `libloading` 0.8.9 → 0.9.1. WASAPI 0.28 exposes Windows 0.62.2 COM types, so the WASAPI-facing code explicitly uses those bindings. This accounts for both Windows versions in the dependency report. [WASAPI manifest](https://docs.rs/crate/wasapi/0.28.0/source/Cargo.toml)

The standalone SDK example has a separate `Cargo.lock`. Moving `nf-vmic-test` into its own package took its normal and build dependency graph from 48 packages to 29. The example resolves only the 0.101 Windows bindings. Tester CI checks this boundary and builds the example with `--locked`. Run `cargo update --manifest-path examples/independent-client/Cargo.toml --dry-run --verbose` alongside the root dry run. The lockfile under `vendor/sonora-0.3.0` belongs to the upstream source snapshot.

Once WASAPI 0.29 ships, revisit the three callers of `wasapi-windows` in `llcable-wasapi`, `nf-engine` and `nf-vmic-test`. Upstream plans to switch to Windows Core 0.101 and change its public COM and handle access. Repeat capture, format negotiation and timestamp checks after migrating those callers. SDK clients can already wait on a render tap using `std::os::windows::io::BorrowedHandle`, independent of the Windows bindings version. [WASAPI maintainer's roadmap](https://github.com/HEnquist/wasapi-rs/issues/98)

The 0.100 regression baseline passed strict workspace Clippy, 1,255 default Rust tests, 31 GUI example tests, 127 Python tests and both offline PowerShell checks. Four released CLAPs loaded in the rebuilt restricted worker, including its exit and dry fallback checks. Installed cables A and B passed live checks for 24-in-32 negotiation in both open orders, bit-exact capture, digital silence and returning markers, adding and removing a mixer route while another ran, and detecting Windows effects in both capture categories.

With cable A at 128 frames, three shared and three exclusive `stamps` runs per dependency version checked all eight restarts each. A shorter shared run (`--packets 40 --resumes 4`) intermittently reported a first-run timestamp 8 or 16 frames off the driver's packet grid after a capture discontinuity. Both release tools passed 16/16 in a rotating comparison. Debug reproduced the 16-frame offset on both sides of the upgrade, including a fresh build of `c4afbb3`.

### Timestamp investigation on the dev box, 2026-12-07

The original probe held the WASAPI packet through a synchronous read of the driver's statistics. A recorded read took 22.41 ms. The entire shared buffer held 280 frames (5.83 ms) at 48 kHz. Of 35 debug runs at 128 frames, 26 had position gaps during the uninterrupted first recording. The old test passed 34 of the 35. Microsoft documents that holding a packet longer than one processing period can lose captured audio. [IAudioCaptureClient::GetBuffer](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer)

In the failing run these three successive buffers show where the 16-frame offset came from. Times are relative to the first recorded device timestamp.

| WASAPI first-frame position | Frames received | Device time (ms) | Discontinuity flag |
| ---: | ---: | ---: | --- |
| 26,112 | 16 | 45.3334 | Set |
| 26,112 | 8 | 45.6667 | Clear |
| 26,240 | 128 | 48.0000 | Clear |

The first and third stamps land on the driver's 128-frame grid. The middle stamp is exactly 16 samples later than the first, and WASAPI repeats the first buffer's position. The two pieces fill the 24-frame tail of the 280-frame buffer. There are **104 missing frames** before the next full packet. The old mixer counted 120. On the same input the legacy mic and echo-reference paths could insert 16 extra zeros. This trace confirms the 16+8 order. The inverse 8+16 order produces the earlier 8-frame signature and has an offline regression test.

Both capture implementations now recognise this continuation only when the shared buffer geometry, flags, repeated position and adjacent valid timestamps agree. They deliver all the samples Windows supplied and retain the actual gap. `stamps --verbose` preserves raw positions for inspection. The probe releases audio before sampling statistics on a worker. It retains the original tolerance for driver timestamps. A proven fragment or a position gap within a continuous run gives `INCONCLUSIVE`. Unexplained off-grid stamps, missing timestamps and incorrect driver steps still fail.

With the fix, all 36 short shared trials passed (18 debug and 18 release), with 144/144 restarts compared and zero first-run position gaps. The worker's longest statistics read was 32.20 ms. Seven configurations passed in both builds, comparing another 112/112 restarts across exclusive 128/480 frames, shared RAW 160/default, shared communications, `Out-5ms` and shared DEFAULT 128. An independent 128-frame ring feed delivered 144,000/144,000 stereo frames bit-exactly with zero gaps, repeats or underruns. The four installed-device mixer tests and the two-app PCM capture test passed. The workspace had 1,262 passing tests and strict Clippy was clean. All audio checks used the dev box's virtual devices.
