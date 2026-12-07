# noise-filter TODO

Active work for the noise-filter app (a Rust, Windows 11 mic noise filter and echo canceller). Each
entry holds status, decisions and the next step. The reasoning lives in `doc/todo/NN-slug.md`, and
verified research numbers in `doc/research-2026-10.md`. `python todo_check.py` checks entry sizes and
gives the next free number.

Phases: 0 offline (WAV in, WAV out), 1 live noise filter, 2 echo cancellation, 3 GUI and tray.

---

## Active Tasks

---

### 1. [project] Repo, workspace and crate layout
**Priority**: High (phase 0) | **Status**: own git repo at `C:\Users\Administrator\Downloads\noise-filter`, copied out of the TMR workspace 2026-10-26; v0 built (crates `nf-core`, `nf-mem`, `nf-stages`, `nf-engine`, `nf-gui`, `nf-app`); first commit 2026-10-28 (f9b0d35, the owner's OK).
- Decided (owner, 2026-10-26): Windows 11 only; its own repo, outside TMR; public release is the intent; its own TODO list; CLAP hosting for post-effect plugins, with a published host profile, and the AEC and noise filter in the same format (#17; the owner's OK, 2026-11-02); large pages by default (#6); GTCRN dropped (#5); the FastEnhancer licence question waits until we get there (#5).
- Owner's wish (tentative, 'should probably publish the spec'): a standard stage interface, published so others can add stages such as a voice changer (#3, #17).
- Decided (owner, 2026-10-28): the x86-64-v3 CPU baseline, like TMR; both exes check the CPU first and refuse others (exit 5). TMR's commit rules, rustfmt settings and fmt-then-clippy routine (`CLAUDE.md`).
- Pin exact versions: `wasapi =0.26.0`, `windows-reactor =0.100.0`, `sonora =0.3.0` (since 2026-11-20; vendored, its FTZ/DAZ guard made a feature, off by default, #10; the earlier vendored `mul_add` patch went with the v3 baseline), later `ort =2.0.0-rc.15`.
- The old pre-move copy at `C:\Users\Administrator\Downloads\TMR\noise-filter` was deleted 2026-11-02 (the owner's OK; it held only a TODO.md, `doc/` and `todo_check.py` from 2026-10-26).
**Next**: start future sessions in this folder; keep the crate layout as the stage interface (#17) and model stages (#5) land.
**Detail**: this entry; project rules in `CLAUDE.md`

---

### 2. [dsp] Offline harness: WAV in, WAV out, through the whole chain
**Priority**: High (phase 0) | **Status**: built 2026-11-02 (68b25ef): `nf_stages::harness` and the conformance tests check each stage's measured offset against its declared latency to the sample (RNNoise 480, AEC3 430, the chain in all 8 combinations), parity with the libraries driven directly, and CPU per block; `process`, `--warm-up` and `bench` run on it.
- Runs the same chain the live app runs (AEC → noise stage with its floor/gate), through the same stage interface (#17), on WAV files, faster than real time, with no audio devices. It's the base for #3's conformance test, #13 layer 0 and #14's batch scoring.
- Checks: the measured stream offset equals each model's declared `latency_samples − hop` to the sample (the hop of buffering only shows live, #13); output matches each model's reference; CPU per frame (p50/p99/max).
- Runs under `cargo test`, which the project rules allow on the dev box. `cargo bench` isn't on that list: ask the owner, or time frames in an ignored test.
- `harness::check_stage` (2026-11-02, e374c2c): the profile, the offset at 4 block phases, finite output after hostile input and a parity hook, in one call; RNNoise, AEC3 and UL-UNAS use it.
**Next**: recorded mic+reference pairs for the echo canceller (offline AEC scoring with #14).
**Detail**: `doc/todo/2-offline-harness.md`

---

### 3. [models] Model packs: the published format for ONNX noise models
**Priority**: High (phase 0) | **Status**: spec v0 drafted (`doc/spec/model-pack-v0.md`, with the host profile `doc/spec/host-profile-v0.md`) and the `NoiseModel` trait built, with a re-blocker for hops other than 480 (2026-11-02, 68b25ef).
- Effects are CLAP plugins (owner). Making the AEC and noise filter CLAP-shaped stages too is our proposal, awaiting the owner (#17). A model pack is data the noise stage loads: manifest + ONNX + licences + checksums, no code; `spectral` or `waveform`; explicit cache pairs, layout, output kind, latency; separate code/weights/data licences and patent notes; sherpa-onnx key names; the manifest wins over embedded metadata; reject custom ops and outside paths.
- Models needing custom DSP (RNNoise, DFN3) are built into the noise stage in Rust.
- Always output full band at 48 kHz; 16 kHz models via a 1536/768 STFT (bins 0-256, ×1/3) plus a pluggable high-band policy, A/B'd in #14.
- The first ONNX pack built 2026-11-02 (88d1caa): UL-UNAS through a 48 kHz host STFT with its 16 kHz bins mapped in; the spec gained what it needed (external data refused, the high-band policy).
**Next**: settle the draft STFT keys with a second pack (#5); the reusable conformance check (#2).
**Detail**: `doc/todo/3-model-spec.md`

---

### 4. [models] RNNoise baseline (`nnnoiseless`)
**Priority**: High (phase 0) | **Status**: chosen as the baseline (owner, 2026-10-26); the noise stage's first model, through the harness (2026-11-02): offset 480 to the sample, bit-equal to nnnoiseless; on the fetched speech-in-cafe takes the noise falls 11.7-34.1 dB in pauses.
- Pure Rust, BSD-3 code and weights, 48 kHz, 10 ms frames (matches AEC3 and WASAPI), 20 ms algorithmic latency, ~0.4% of a core. Weakest quality, so it's the bring-up model and later the eco mode. Its VAD output can drive the gate (#11).
- Gotchas: `default-features = false`; warm up the state before streaming (first-call and reset allocations); dev-profile `opt-level` for dependencies. It can't load RNNoise 0.2 models.
- Resets never allocate since 2026-11-02 (b53a965): spare states are refilled off the audio thread. In the Lab's 357 clips UL-UNAS beat it (#5).
**Next**: the baseline the next models are scored against (#5, #14).
**Detail**: `doc/todo/4-rnnoise-baseline.md`; `doc/research-2026-10.md` (Noise models)

---

### 5. [models] Candidate models: FastEnhancer, UL-UNAS, DeepFilterNet3
**Priority**: Medium | **Status**: UL-UNAS integrated for evaluation 2026-11-02 (88d1caa): the `onnx` build, `--model ulunas`, RNNoise the default. Latency 2400 samples (50 ms live, 2 blocks behind on its worker); on the fetched test audio it cut more noise in pauses than RNNoise on 27 of 30 takes (cafe 22.7 vs 19.9 dB, keyboard 29.9 vs 18.4, fan 29.3 vs 26.1), speech kept alike. Weights licences fact-checked 2026-10-26 (#7). GTCRN dropped (owner, 2026-10-26).
- FastEnhancer-B 48k: 21.3 ms, full band, no resampler, the best paper fit. Its published weights can't ship without the author's grant (no weights licence; AI-Hub and non-commercial training data); our own retrain at a 10 ms hop is the alternative (#7). Asking the author waits until we get there (owner).
- UL-UNAS: 32 ms, 16 kHz, MIT weights in the repo (probably fine to ship); a China-only patent filing probably covers it (CN119673187, unconfirmed), to be listed in the NOTICE (#18). Run it through `ort`; tract mis-carries its GRU state (tract #2629).
- DeepFilterNet3: standard weights plausibly open; _ll is a bigger model (9.7M params) with weaker evidence. Opt-in only.
- Open (owner): does dropping GTCRN over its patent filings also cover UL-UNAS, which probably shares the family? Until answered, UL-UNAS stays the next integration.
- RNNoise (#4) is the fallback. Choose by #13 and #14 on the owner's own mic, not by paper scores.
- Sonora's native WebRTC noise suppressor is available in the packet mixer. Compare Moderate with RNNoise and UL-UNAS on the same Lab clips (#14), one denoiser per run.
- Live A/B on the cables (8cb6913): 8-19 dB more noise cut in pauses, speech alike, app path 64.5 ms at depth 1 (auto with the exclusive mic, b53a965) against RNNoise's 34.4. The Lab (357 clips, e374c2c): DNSMOS OVRL +0.26 [+0.12, +0.41], SIGMOS OVRL +0.68 [+0.54, +0.82].
**Next**: the owner's patent answer and a listen (WAVs in the VM's `Downloads\nf-quality\ab-*`); a lower-latency candidate (FastEnhancer, or our 10 ms-hop retrain, #7).
**Detail**: `doc/todo/5-candidate-models.md`; `doc/research-2026-10.md` (Noise models), `doc/todo/7-retraining.md`

---

### 6. [models] Inference memory: large pages by default, and hand-written ports
**Priority**: Medium | **Status**: decided (owner, 2026-10-26): large pages by default; requiring `SeLockMemoryPrivilege` is fine.
- The privilege is granted once, elevated (the installer, or a `--setup-large-pages` step as in TMR), and takes effect at the next sign-in. Running without admin afterwards is unconfirmed: XMRig says yes for Windows 10+, but an admin account's UAC-filtered token may drop the right. Test both account types.
- One large-page block, allocated at start-up, holds weights, state, scratch and audio buffers (TMR's direct `VirtualAlloc2` path, never placeholder-replace). Without the privilege, or without contiguous memory: 4 KB pages pinned with `VirtualLock` (which needs no privilege), plus a warning (our proposal; refusing to start is the alternative). Size the block at start-up; a model switch that doesn't fit restarts the engine.
- Also: a hard working-set minimum (keeps code and heaps resident), pre-faulted buffers, MMCSS threads (#8). ORT path: preallocated outputs, a kept arena, optionally a pinned env allocator. Hand ports: zero allocations per frame.
- Answered 2026-10-25: no INT8 or GPU inference; FP32 on the CPU, one thread.
- Measured 2026-11-02 (88d1caa): each UL-UNAS run makes 3,710 C-runtime allocations and frees (about 305 KB), about 1 ms a run; building a session about 898,000. So ORT runs on an inference worker (CLAUDE.md's exception) and the audio thread allocates nothing.
**Next**: an outside check with WPR/ETW on a desktop (admin); the port order (a hand port removes the per-run allocations).
**Detail**: `doc/todo/6-inference-memory.md`

---

### 7. [models] Retraining route: clean-licence data, a 10 ms hop, lower latency
**Priority**: Low | **Status**: fact-checked 2026-10-26.
- Re-implementing every candidate in Rust is unblocked (MIT, or MIT/Apache for DFN). Only shipping some published weights is in question: UL-UNAS probably fine; DFN3 plausible; FastEnhancer-48k not without a grant. UL-UNAS's probable China-only patent goes in the notices. GTCRN, the best-licensed, was dropped by the owner (the least attractive of the set).
- FastEnhancer-48k retrains easily: `hop 480`, `n_fft 960` gives 20 ms and matches WASAPI; 1 GPU; clean data from DNS5 fullband, VCTK, Freesound CC0, FSD50K CC0/BY. ShareAlike sources mean the result may be CC BY-SA. Independent retrains have under-performed, so budget for iteration.
**Next**: read wall-clock time from FastEnhancer's TensorBoard logs and estimate the cost; decide after #14 compares the published models.
**Detail**: `doc/todo/7-retraining.md`

---

### 8. [engine] Audio I/O: mic capture, cable render, loopback reference
**Priority**: High (phase 1) | **Status**: built in v0 (nf-engine), reviewed 2026-10-26, run live on VB-CABLE 2026-11-01/02 (bursty delivery found and handled; exclusive streams added, #13).
- `wasapi` crate. Exclusive mode by default for the mic (3.33 ms) and the output (2 ms; never on Windows' default playback device), falling back to shared (IAudioClient3 small periods where the driver allows, else 10 ms) with a note (owner, 2026-11-02).
- Mic in RAW mode where supported. The reference is a loopback of the chosen speakers, zero-filled through silence. `SetDuckingPreference(TRUE)` on our sessions.
- **Requirement:** every audio thread (capture, DSP, render, inference worker) registers with MMCSS "Pro Audio" (`AvSetMmThreadCharacteristicsW`). MMCSS gives it priority 23-26 (High category; `SystemResponsiveness` keeps 20% for others) and tags it Deadline QoS. Without the tag, a minimised or occluded window puts the process at Low QoS. MMCSS priority also weighs foreground state, so check dropouts with the window minimised in phase 1.
- Threads are joined by SPSC rings; no allocation or locks on audio threads; device-change rebuilds on a control thread.
- The output target (one period + one block + margin) now starts at 14 ms with the exclusive output and walks down with the adaptive target (6.8 ms on the cables, #13).
**Next**: run the minimised-window audio soak on Reactor 0.101 (TODO 25). Real-hardware delivery is in TODO 21.
**Detail**: `doc/todo/8-audio-io.md`

---

### 9. [engine] Clock drift and buffer control
**Priority**: High (phase 1-2) | **Status**: built in v0; simulated against stepped device clocks (nf-engine `pipeline/tests/events.rs`).
- Mic, speakers and cable run on three clocks. A PI controller (nf-core `DriftController`) on each FIFO's fill drives a ±1-sample-per-block slip (`SlipResampler`); a small target fill, not a big safety margin. The output fill is interpolated from the device clock and calibrated to the padding, so the latency holds still as clocks beat; coarse corrections handle stalls and late wakes.
- Small IAudioClient3 periods rule out RATEADJUST, so drift is corrected in the app.
- The output path's 9-13 ms delay steps in quality takes (2026-11-01) were the output cable inserting silence, not the engine (2026-11-02, bf5534e); the output's events are now logged per block and reported.
**Next**: with #8; measure real drift (ppm over 30+ minutes) on the owner's device pairs (`devices --check` fits it per clock).
**Detail**: `doc/todo/8-audio-io.md`

---

### 10. [aec] Echo cancellation (WebRTC AEC3 via `sonora`)
**Priority**: High (phase 2) | **Status**: integrated in v0 (`Aec3Stage`). Live on the cables 2026-11-01: the reference timeline rebuilt (`reference.rs`: 450 gaps a minute to none, the echo path still), and the quality scene made causal, and a chain recorder added. With a calibrated, realistic echo delay (`quality --echo-delay`, default 25 ms) the echo drops 45-62 dB a far-only turn, as offline; an echo arriving sooner than the reference's lead (12-14 ms) after its tap cancels less (13 ms 45 dB, 10 ms 39, 5 ms 17, 0 ms 11). One earlier take, 14 dB, stays unexplained.
- `sonora` =0.3.0 (2026-11-20): AEC3 allocates nothing per block (0.2.0: 43.5), its output bit-identical to 0.2.0's, 47 µs a block (49.5). Its per-call FTZ/DAZ (formally UB in Rust) is a feature of a vendored 0.3.0 (`--features sonora-denormal-guard`; `vendor/`), off (the owner, 2026-11-22): with our ~1e-9 dither it buys nothing measurable and changes no output bit (the 2026-11-21 matrix). The stage dithers its mic if #17 hosts it elsewhere; asked sonora for an opt-out (sonora #54, 2026-11-22); drop `vendor/` if it lands. AEC3 config (sonora #41) shipped, unused. 10 ms frames; `MaxProcessingRate::Rate48kHz` (the default caps the chain at 16 kHz).
- Residual echo: the noise model keeps leftover far-end echo (it's speech), so AEC3's suppressor stays on. One 10 ms frame clock for all stages.
- CLAP-shaped (#17, the owner's call): the mic on the main input, the speaker reference on a second input port, one output.
- Order: AEC → noise model → gate. Opt-in "using speakers" mode. Stop the cable being picked as the reference. Show AEC3 delay and ERLE. Warn when NS is on without AEC on speakers.
- Later: an optional Windows Voice Clarity path; a neural AEC (LocalVQE, 16 kHz, GGML) as a v2 experiment.
- The owner's dither setting is live. On the dev VM, bypass and latency-measurement passthrough each emitted 48,000 consecutive frames of exact silence and preserved the returning stereo marker at the recorder. Active AEC3 can leave a -75 to -89 dBFS residual with the far end playing. A separate exact-mute stage is planned under TODO 17. Its trigger still needs the owner's decision.
**Next**: test the echo-path guard on real speakers in phase 2 and collect the recorded pairs in TODO 2. On the staged 5 ms echo it improved far-only attenuation from 22 to 59 dB with a 20 ms wait. See the detail for the guard and dither evidence.
**Detail**: `doc/todo/10-aec.md`

---

### 11. [dsp] Noise floor and gate
**Priority**: Medium (phase 1) | **Status**: the app has a model attenuation floor and an independent gate. The gate can run alone or at any of the four boundaries around AEC, noise reduction and the external effect.
- Floor = maximum attenuation: mix delay-matched dry signal into the model's output, in the same frames, with no added latency. It also hides model artifacts.
- Gate: static or auto threshold, hold, linear-in-dB attack/release, no lookahead. Auto follows the signal at the selected position.
- Our call (2026-10-26, not the owner's): "hold open on speech (VAD)" defaults to off. RNNoise's VAD fires on 87-100% of pure-noise blocks, which held the Auto gate open.
- Open: at the default 6 dB margin, RNNoise's residual bursts sometimes open the gate (9-12 dB measured better, speech effect at those margins not measured); some gaps take 0.7-2 s to close after a talk spurt.
**Next**: tune the margin and rise rates on real recordings in the Lab (#14).
**Detail**: `doc/todo/11-floor-gate-meter.md`

---

### 12. [dsp] Input level meter
**Priority**: Medium (phase 1) | **Status**: the settings window and CLI show input and output peak/RMS. The window has a resettable input clip indicator, gain reduction, speech probability and a meter toggle.
- The window reads live levels at about 20 Hz with meters enabled. Closing it stops the current engine.
**Next**: check meter pausing and resuming on Reactor 0.101 (TODO 25) alongside TODO 8. Check the clip indication on a real microphone.
**Detail**: `doc/todo/11-floor-gate-meter.md`

---

### 13. [lab] Latency measurement
**Priority**: High (phases 0-2) | **Status**: layers 1 (readout) and 2 (sweep test, virtual or acoustic) built in v0, layer 2 run on the dev VM's VB-CABLE loop and a cable-only mode built and run (2026-11-01): each cable is 52-62 ms by itself. A per-block latency budget built and run the same day: readout 64 ms = mic delivery 16 + output queue 22 + render side 26 (the design was 32: a block + the queue), the chain's 9-19 ms on top.
- Layer 0 offline conformance (#2). Layer 1 always-on readout: capture QPC stamps (`BufferInfo`) vs cable play-out (`AudioClock`), with Chromium's sanity checks and ring occupancy subtracted (console in phase 1). Layer 2 virtual loop (two cables). Layer 3 real mic and speakers, captured together.
- Probes: sweep or a coded pulse for bypassed and acoustic paths; clean speech with GCC-PHAT (Hilbert-envelope fallback) through the model; AEC off or an exclude-self process-loopback reference.
- Echo-path delay is measured, not predicted: loopback stamps are mix time, not play-out, and AEC3 mostly ignores `set_stream_delay_ms`. Log engine period, RAW mode and cable settings with every result.
- Latency options (2026-11-01), the defaults since 2026-11-02 (owner: the lowest latency by default, with switches to turn each off, e.g. for recording the raw mic): exclusive output (2 ms), exclusive mic (3.33 ms), adaptive output target. Readout 64.9 ms shared, 34.6 exclusive output, 24.8 both, 18.1 both + adaptive (app path 28 ms with the chain); no glitches in 30-60 s takes.
- Three 30-minute soaks (2026-11-02/03): readout about 20 ms, one output underrun each at 110-128 s; the flight recorder (e6a2624) shows VB-CABLE's output clock stalling about 3 ms then, with the thread, the mic and our queue fine. The first walk waits for a second window since b53a965.
- The report flags disturbed sweeps. The direct route measured 18.2–18.4 ms app plus cable at 128 frames. On 2026-11-29 a kernel trace reproduced the legacy exclusive-output hold. WDF Verifier's lock and unlock checks yielded the audio thread for 15.25 ms of a 15.73 ms wake. The earlier statistics IOCTL stall had a separate Verifier stack.
- Matched exclusive probe, 2026-11-30: LLCable-A's sample transit measured 0.66–0.79 ms across runs before and after the driver update. The readout, chain and cable account for the legacy path's 37.93–38.41 ms within 0.32 ms. VB-CABLE measured 29.11–29.78 ms cable-only.
**Next**: measure acoustic latency on physical hardware. The short-packet path remains deferred until a packet-capable stage is introduced into the legacy host. The owner chose option B, live switching.
**Detail**: `doc/todo/13-latency-measurement.md`

---

### 14. [lab] Quality analyser: the Lab mode (MOS)
**Priority**: Medium (phase 0 batch, later GUI) | **Status**: in the app (owner). Phase 0 built: `quality` live over the cables (2026-11-01) and `noise-filter lab` offline (2026-11-02, e374c2c): a deterministic playlist from the test audio, every model, DNSMOS P.835 and SIGMOS (packs, licences rechecked 2026-11-02) and the level measures, paired differences with cluster-robust 95% CIs. The echo test flags rig slips and sets their turns apart.
- Record once, process many: the same input (WAV playlist, or a saved raw take plus loopback) through every model. Also score the live output, to catch real-time glitches.
- Metrics (Lab download): DNSMOS P.835/P.808 (MIT + CC BY 4.0, 16 kHz only), SIGMOS (MIT, full band, no published accuracy), AECMOS (MIT, mode B). Optional: ScoreQ. Left out: NISQA, SQUIM subjective (non-commercial), UTMOS.
- Test audio (2026-11-01): `python -I tools/fetch_test_audio.py` fetches a licence-checked starter set (19 takes: speech, noise, music, an AEC pair) into `%LOCALAPPDATA%\noise-filter\test-audio`; no audio in git. Catalogue: `doc/todo/14-test-audio-catalogue-2026-11-01.md`.
- Statistics over distinct clips (~50 paired), paired differences with 95% CIs. Final say: blind A/B or CCR, loudness-matched (BS.1770); ABX only for "is there a difference?".
**Next**: a cleaner speech set for pause figures at high SNR (VCTK's own room noise masks half the clips); the owner's listening A/B. Phase 1: live capture saving raw take and loopback (the chain recorder, `quality --save`, is its first part). Phase 2: AECMOS. Later: the Lab page (#15).
**Detail**: `doc/todo/14-quality-lab.md`

---

### 15. [gui] Settings window (Reactor)
**Priority**: High for v0.1 | **Status**: the live v2 mixer and single-chain window use the shared control and audio components. Both run on the virtual dev box.
- The window selects the mic, echo reference and output route. It controls AEC, the noise model, gate position and one CLAP effect, shows meters and latency, and saves named processing presets independently of the route.
- Settings survive close and reopen. Minimise keeps the process alive. Closing stops the engine. The tray and background engine are TODO 16.
- V2 has passive cable diagnostics, an on-demand Windows capture effects check, output-centric mixing, shared/source/send/output effects, routing presets and live wiring. The design previews remain available separately.
**Next**: TODO 25 covers the Reactor upgrade and Simple/Advanced proposal. The physical Windows 11 and standard-user trial follows. Compare the effects Windows reports for Standard and Communications on both cable outputs. The quality Lab page remains open.
**Detail**: `doc/todo/15-gui-tray.md`

---

### 16. [engine] Tray, engine process, settings and autostart
**Priority**: Medium (phase 3) | **Status**: designed.
- The always-on engine owns the tray icon (Shell_NotifyIcon): open settings, pause, quit. Settings persist; start with Windows via HKCU Run.
**Next**: with #15.
**Detail**: `doc/todo/15-gui-tray.md`

---

### 17. [plugins] Stage format: CLAP for effects, the AEC and the noise filter (owner)
**Priority**: Medium (shapes phase 0) | **Status**: CLAP chosen for plugins (owner, 2026-10-26); the AEC and the noise filter are CLAP-shaped stages too (owner, 2026-11-02: "the best and most modern alt to VST3"). The stage interface built 2026-11-02 (68b25ef): descriptors, ports (the AEC's reference on a non-main input), activation, params, state and typed extensions, in-process Rust; AEC3 and the noise stage on it.
- AEC takes the mic on its main input and the speaker reference on a second input. The noise stage loads its model (#3), applies the attenuation floor and publishes speech probability. The app's independent gate can use that probability after the denoiser.
- Our own stages run in-process and can share their DSP with standalone `.clap` files. CLAP is the mixer's sole external plugin format. Third-party plugins run in an isolated worker with a delayed dry fallback.
- VST3 hosting is deferred (owner, 2026-12-02). Revisit it when we or a user need a specific Windows effect and there is no practical way to use it as CLAP. The detail file describes the trial.
- The published spec covers the CLAP host profile (48 kHz, 480-frame blocks, port layout per role and extensions) and the model-pack format (#3).
- The native V2 AGC2 stage works independently of echo cancellation and denoising. On the speech fixture it lifted quiet speech by 5.0 dB and preserved digital silence with zero audio-thread heap operations. The detail file records peak behavior and CPU time.
- Studio silence (deferred). A digitally muted microphone can still produce a small residual from AEC while the far end speaks. Proposed opt-in behaviour lets the mic's effects ring out, then writes exact zero samples to that mic branch until signal returns. The mixer's manual output mute exists today.
- The legacy app hosts one external CLAP. V2 stacks isolated mono CLAP effects. DISTRHO 3BandEQ passed live parameter edits, preset recall and worker-exit fallback. The bundled Gain, three-band EQ, Voice Colour and Scream load as standalone CLAPs. V2 also runs the EQ and both voice effects natively at stereo packet size. Fixed plugin latency is included in host alignment and dry fallback.
**Next**: export the denoiser and AEC with their port and latency contracts. Native CLAP editors and studio silence are later work.
**Detail**: `doc/todo/17-post-effects.md`

---

### 18. [release] Packaging, signing, licences and the user setup guide
**Priority**: High for tester builds | **Status**: the GitHub tester workflow builds the x64 apps, helper executables, sample CLAP and a test-signed driver. It packages a ZIP, checksum, public test certificate and licence notices. See `doc/tester-build.md` for downloads and installation.
- Tester target: Windows 11 24H2 or newer, x86-64-v3, x64 VC++ runtime and Windows App Runtime for the GUIs. The release workflow checks startup assembly with `tools/check_cpu_gate_asm.py`.
- Large-page setup: the installer runs elevated once and grants `SeLockMemoryPrivilege` to the user (as TMR's `--setup-large-pages` does); it takes effect at the next sign-in (#6).
- A NOTICE file for every model's code and weights licence, and known patents (#7).
- User guide: VB-Cable latency ~1440-1536 samples, cable format 48 kHz; Sound → Communications "Do nothing"; turn off Discord/Teams NS and AEC; avoid Bluetooth headsets.
- Open: ship the console launcher `noise-filter-cli.exe` as `noise-filter.com` too? A plain `noise-filter ...` then works in terminals, but Win+R and Start search pick the .com and flash a console.
**Next**: try the GitHub ZIP on a clean Windows 11 test PC. The production installer and signing purchase are deferred until closer to release (owner, 2026-11-30).
**Detail**: `doc/todo/18-release.md`

---

### 19. [driver] Our own virtual mic
**Priority**: High | **Status**: all installed cables are discoverable. A and B run independently with two outputs each. Both GUIs can select a direct target and v2 can feed several. The SDK and mixer can tap a cable’s playback independently of its recording feed (TODO 24). Setup: `driver/README.md`.
- Owner's criteria: latency and quality at least VB-CABLE's; controllable from inside the app; open source others can reuse.
- Built on Microsoft's ACX AudioCodec sample and low-latency-audio. The driver-base notes cover licences and tools. TODO 23 covers certification and TODO 22 the Microsoft report.
- The VM passed the seven spike checks, hour soaks at 128 and 96 frames, and exclusive float32 and 24-in-32 on both outputs. B also passed shared 24-in-32 with 24,000 exact stereo frames. The shared recorder and direct feed refused a format conflict in either start order. Original endpoint formats were restored.
- Latency (2026-11-23): speakers to mic by the device stamps 1.91 ms, Call Microphone 1.62, VB-CABLE 50-62; the ring to the recorder in the spike file's table.
- Shared Windows Communications capture passed on both outputs, including stereo to mono PCM16. One packet of fill delivered to Out in 9.65 ms and Out-5ms in 4.59 ms (median).
- Under Verifier, A recorded bit-exactly through B's disable/enable and removal/re-add. All three IDs survived disable and changed on uninstall. Both replacement microphones opened by CableId and role (6a9cc7e, ed38955).
- Windows Sound on the dev box shows `LLCable-<label> In`, `Out` and `Out-5ms` with directional icons. An in-place package update also changed the Windows endpoint IDs. The per-cable design records the upgrade and audio checks.
- Fixed the 415-frame Media Player startup loss on the dev VM. The installed driver passed 100 restarts and 16 full plays. Release checks require zero unexplained loss, including clip edges (spike notes).
- Sound-panel disable and microphone variant switches passed on the VM, including bit-exact recordings and restoring default roles across new endpoint IDs.
**Next**: (1) Sign in as a real standard user and check diagnostics, broker consent and session isolation. (2) Measure latency, CPU and format negotiation on physical Windows 11, including the remaining matched direct-ring versus WASAPI comparison at 160 frames and at 96 if supported. (3) At the owner’s next planned reboot, remove and re-add throwaway cable Z across the restart and compare its Windows endpoint IDs. Verifier/HLK and the Windows timestamp report are tracked in TODO 23 and 22.
**Detail**: `doc/todo/19-per-cable-design.md`, `doc/todo/19-virtual-mic-ude.md`, `doc/todo/19-driver-base-2026-10-28.md`, `doc/todo/19-spike-2026-11-20.md`

---

### 21. [engine] Device health and calibration
**Priority**: Medium (phase 1-2) | **Status**: asked by the owner (2026-11-01); `noise-filter devices --check` built 2026-11-02 (bf5534e): a verdict per stream with the figures and what to try, drift fitted per clock; thresholds provisional, from the cables. Calibration not started.
- Owner: tell the user when a device or driver delivers in bursts or late, so they can fix it; and a calibration that sizes the buffers to the devices, not too big or small.
- Proposed: a health readout per stream (steady or bursty, how late, drift, glitches, with a plain verdict and what to try), and a calibration (passive: measure delivery and set the starting targets; active with speakers: time the echo path and check it against the reference's lead, #10).
- Most of the measures exist: the latency budget (#13), the reference's facts (#10), the counters, the live probe.
**Next**: real-hardware runs to set the thresholds (the two live wording bugs fixed 2026-11-02, b53a965); then the GUI's readout and the calibration.
**Detail**: `doc/todo/21-device-health.md`

---

### 22. [driver] Report to Microsoft: an endpoint's default period can't change without re-creating the device
**Priority**: Low | **Status**: open (asked by the owner 2026-11-23); nothing posted.
- `PKEY_AudioEngine_OEMPeriod` (the endpoint's default engine period, 5-9 ms) halves call apps' latency on our mic (10 -> 5 ms), but Windows reads it only when the endpoint is created at install: runtime writes with Audiosrv, AudioEndpointBuilder or device restarts don't apply it. With it set, IAudioClient3's small periods collapse to the OEM period (128-480 frames -> 240). Creating or re-creating a device, or changing its driver, needs admin (`SwDeviceCreate`'s documentation).
- The owner: "Having to re-register devices in this way seems strange, I would assume [it] wasn't intended."
**Next**: the owner picks where to post (Feedback Hub's Audio area, MicrosoftDocs/windows-driver-docs, microsoft/low-latency-audio) and posts the draft; recheck its figures on Windows 11 first if possible.
**Detail**: `doc/todo/22-oemperiod-report.md` (the findings, the questions, a draft)

---

### 23. [driver] Pre-release driver validation
**Priority**: High before public release | **Status**: the dev box passed both Windows 11 static-analysis profiles and three standalone WDK tests on cable B, including I/O before and after a disable/enable. Formal HLK testing is still open.
- Driver Verifier rounds beyond `/standard` (which stays on in development): kernel synchronization delay fuzzing, low resources simulation, code integrity, additional DDI compliance, force pending I/O with invariant MDL checking, power framework delay fuzzing.
- Every Release package now gates signing on x64 ApiValidator. The shared KMDF control device passed removal, last-cable restart, stale-handle and access checks under standard Verifier on 2026-11-30. A recorded 1,248,000 bit-exact stereo frames while another cable was removed and re-added.
- The 24H2 and 25H2 CodeQL suites covered all 15 driver compilation units and reported zero must-fix findings. The detail file records the 3 and 64 advisory findings, their review, and the commands to generate each target's Driver Verification Log. CI repeats both profiles for driver changes and tester release tags.
**Next**: run the matching Static Tools Logo, Device Fundamentals and applicable Audio playlists on a Windows 11 target with a separate HLK controller. Keep the `.hlkx` results. Additional Driver Verifier rounds start with code integrity at the owner’s next reboot. These tests can precede a production signing purchase.
**Detail**: `doc/todo/23-driver-validation.md`

---

### 24. [engine] Routing graph: split and merge feeds (groundwork for a mixer)
**Priority**: High | **Status**: reusable packet graph and live WinUI mixer built. Verified stereo fan-out, two-source mixing, independent playback, live destination and rack edits, and per-cable recovery. Destination edits kept the sibling's clip bit-exact in both A/B orders. Adding RNNoise after a running source AEC3 now matches cold-start latency while the AEC-only output stays bit-exact.
- The graph runs shared stages once and splits, sums, balances and ducks native packets. Consecutive compatible speech stages share a 480-frame buffer. Direct branches keep the source clock. Independent WASAPI sinks have their own bounded queue.
- The owner chose mono and stereo for the first routing implementation. Preserve left and right on stereo routes. Surround is a later feature.
- The cables use the same QPC time base. A split can write each ring in one pass. Each reader keeps its own packet timing and headroom. External clocks need drift control and heavy stages get a worker with a deadline.
- Each cable now exposes its playback input through a render tap. The mixer routed shared 128- and 480-frame players into B bit-exactly while A Out carried an independent feed. Two shared apps playing into A were mixed correctly as each started and stopped. The detail file compares delivery against WASAPI.
- **Align effect delays** defaults to **Automatic**. Copies of the same signal align where they meet. Independent dry outputs keep their original timing. Each mix can override this with **Off** or **On**.
**Next**: validate sustained multi-device clock behavior on physical hardware. Surround and arbitrary channel mapping remain later work.
**Detail**: `doc/todo/24-routing-graph.md`

---

### 25. [gui] Move to Reactor 0.101 and simplify the first mixer route
**Priority**: High before the Windows 11 trial | **Status**: the non-GUI dependencies are updated. The shared-capture timestamp investigation found a stalled test reader and fixed split-packet loss accounting in both apps. Both GUIs currently use Reactor 0.100.

**Next**: port both GUIs to 0.101, preserve the interactions covered by the old harness, and verify minimised audio and meters. Keep legacy available. Try the single-mic workflow in the mixer before deciding whether a separate Simple mode is needed. The physical Windows 11 tester ZIP and Inno trial follow in the order in the detail.

**Detail**: `doc/todo/25-reactor-upgrade.md`
