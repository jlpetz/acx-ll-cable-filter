# Reactor 0.101 and a single Simple/Advanced app

The owner asked for an assessment before the physical Windows 11 test. The sequence below is proposed. The tester ZIP from `38dfa03` is the working 0.100 comparison build.

## Scope of the port

On 2026-12-07 an isolated copy of `38dfa03` was checked against `windows-reactor = "=0.101.0"` after removing the two obsolete `test` feature requests. `cargo check` reported 107 production diagnostics in `nf-gui`. To see the mixer independently, a second check exposed just its three shared `nf-gui` modules and ported the shared meter. That reached the real `llcable-mixer` binary and reported 70 production diagnostics. These are first compiler passes. Several call sites use the same changed API.

- Both entry points still have `App::run_component`. Port the existing screens incrementally. Headers and content now have typed setters, keyed lists use `keyed(...)`, and some controls need an explicit conversion to `View`. Exercise the wiring canvas and Voice Colour pad with a pointer through a refresh.
- Sixteen background task call sites use the removed `spawn_background_with_rejection`. Preserve their completion, cancellation and error handling. Test closing and reopening during a device scan, diagnostics refresh and plugin selection.
- Six test modules use the removed public Reactor harness. They contain 21 tests across the live apps and design examples, including four opt-in live checks. Move state and routing assertions into ordinary Rust tests. Use Windows UI Automation to exercise actual events, including expanders during meter refresh, preset recall, and pointer capture. Map existing coverage before retiring a test. [Upstream test API removal](https://github.com/microsoft/windows-rs/pull/5389)
- The GUI runtime floor rises from x64 Windows App Runtime 2.4 to 2.6.4. The dev account has 2.7.0.0. Update the tester guide and prerequisite checks when packaging the first 0.101 build. The Reactor crate declares Rust 1.95, which the tester workflow's pinned nightly already satisfies. Scope the documented compiler minimum to the crates that need it. [Versioned Reactor documentation](https://docs.rs/windows-reactor/0.101.0/windows_reactor/) · [Published manifest](https://github.com/microsoft/windows-rs/blob/101/crates/libs/reactor/Cargo.toml)

Reactor now supports an application-owned tray icon and window lifetime. Reopening a closed window creates a fresh component. Keep the audio session owned above that window if tray operation is enabled. Minimise is a separate case: the placement observer intentionally excludes it. Verify real minimise/restore, UI polling stopped and resumed, the effect worker still advancing, and a continuous virtual recording without unexplained frame loss (TODO 8 and 12). Keep explicit Quit and the existing headless cable workflow. [Tray lifecycle](https://github.com/microsoft/windows-rs/pull/5046) · [Window placement](https://github.com/microsoft/windows-rs/pull/5040)

## Simple and Advanced

Use the existing mixer's `llcable_audio::Session` and routing graph for both views. Simple exposes one mic, optional echo reference, ordered effects and one destination. Advanced exposes the other sources, sends and mixes. A view change selects controls and leaves all running routes intact. Verify that two recordings continue across the switch and that opening cable diagnostics starts no feed.

The legacy window owns an `nf_engine::Engine`. Its processing presets keep the selected devices, while the mixer saves a whole routing graph. Legacy also has adaptive gate and timing controls, optional ONNX model selection and an acoustic latency sweep. The mixer gate currently exposes a threshold and its sweep measures a cable. Carry these behaviours forward explicitly and test importing existing settings without overwriting originals. Retain the legacy GUI and CLI entry points through that comparison.

## Follow-up order

1. Run both uplifted apps on the dev box, including the interaction and minimised-window checks. Produce a new GitHub tester ZIP.
2. Try the ZIP on a clean physical Windows 11 host. Begin with bare cable playback, then standard-user diagnostics and broker consent, a dry and processed mic split, real speaker echo and latency, and at least 30 minutes across independent device clocks (TODO 10, 13, 18, 19 and 24).
3. After the first clean ZIP install, trial a thin Inno wrapper on a disposable VM for fresh install, upgrade with presets, restart handling and uninstall. The longer hardware checks can continue alongside it. Formal HLK remains in TODO 23. [Tester guide](../tester-build.md)

## Dependency audit

`cargo-outdated` 0.19.0 resolved the relative Sonora patch against its own temporary directory. Version 0.20.0 fixes this. `cargo outdated --workspace --depth 2` completed using the real vendored patch. `cargo update --dry-run --verbose` reports what Cargo can update under our current requirements, including transitive dependencies. [Upstream fix](https://github.com/kbknapp/cargo-outdated/pull/444)

At `38dfa03` the compatible direct updates were `realfft` 3.5.0 → 3.5.1, `log` 0.4.34 → 0.4.35 and `serde_json` 1.0.154 → 1.0.156. Other direct updates were Reactor 0.100 → 0.101, `windows` 0.62.2 and `windows-sys` 0.61.2 → 0.101, `wasapi` 0.26 → 0.28 and `libloading` 0.8.9 → 0.9.1. Assess the audio and plugin-host changes separately. WASAPI 0.28 still uses the 0.62 series of Windows COM types. [WASAPI manifest](https://docs.rs/crate/wasapi/0.28.0/source/Cargo.toml)
