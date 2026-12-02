# 17. One stage format (CLAP) for echo cancel, noise filter and effects

Status: the owner chose CLAP for plugins on 2026-10-26, and on 2026-11-02 OK'd the proposal below: the
AEC and the noise filter are CLAP-shaped stages too ("the best and most modern alt to VST3"). The stage
interface v0 is built (2026-11-02, "Built" below). The filter now hosts one external CLAP effect after the built-in stages.

## Running an external effect

In the settings window, choose a `.clap` file under **CLAP effect**, then start the filter. The window shows the effect's
editable parameters. Changes and bypass apply while audio runs. The settings file records the path, plugin selection,
bypass and parameter values. The `run`, `latency` and offline `process` commands accept the same file with `--config`.

To try the independent gain plugin from a checkout, run `cargo build --release -p nf-fx --example gain` and copy
`target/release/examples/gain.dll` to `Gain.clap` (use the configured Cargo target directory). The plugin uses the
public CLAP ABI. Its gain ranges from 0 to 2, with 1 at unity.

The tester build also contains **LLCable EQ**, **Voice Colour** and **Scream**. EQ shares the mixer's three-band filter implementation.
Voice Colour has two independent axes, pitch (±6 semitones) and dark to bright. Scream pairs a deeper pitch with adjustable rasp.
The voice processors declare 12 ms nominal latency and preserve digital silence. Each export processes stereo with independent channel
histories in stereo hosts. The mixer's native **Stereo EQ**, **Voice Colour** and **Scream** entries use the same DSP at the incoming
stereo packet size. Loading a `.clap` file uses the isolated mono voice adapter. Build the three exports with
`cargo build --release -p llcable-clap --examples`. The release workflow sets `CARGO_ENCODED_RUSTFLAGS=-Ctarget-cpu=x86-64` for these
files so an external DAW can load them on a baseline x64 CPU.
The tester packaging step renames `llcable_eq.dll`, `voice_colour.dll` and `scream.dll` to their display names with a `.clap` extension.

The external host accepts one mono or stereo main port in each direction at 48 kHz. It queries the activated plugin's
fixed latency and adds it to the reported chain delay. The delayed-dry fallback keeps sample time through bypass or a missed deadline.
The host accepts up to 48,000 frames of declared latency to bound each instance's preallocated dry history.
It sends each 480-frame block to a restricted worker process. A mic delivering one block at a time adds 10 ms of worker delay,
including during bypass. Shared mics whose delivery is unknown start at two blocks. A longer mic period raises the depth as
needed up to four blocks. The depth stays fixed for the run. For offline reproduction or a known input, `effect.worker_blocks`
can specify 1–4 blocks explicitly. An ordinary offline WAV render defaults to one block.
When the processed block misses its deadline, the app plays the dry audio from the same instant. Removing the effect
removes the host delay. The legacy app hosts one external effect. The v2 mixer's ordered racks can host multiple
instances. AEC and denoiser exports remain open.

### EQ and creative voice validation

The four portable Windows x64 files passed all applicable functional checks in CLAP validator 0.4.1. Its 176 results included
125 passes, 48 skipped checks for optional features and three warnings from its denormal timing test. Timing the same exports on
precomputed normal and subnormal inputs showed no slowdown in their processing callbacks on the dev box.
[CLAP validator 0.4.1](https://github.com/free-audio/clap-validator/releases/tag/0.4.1)

At 48 kHz, with 128-frame stereo speech packets, native Voice Colour took 14–17 µs at p99 across two active settings, and Scream
took 16 µs at p99. There were 5,616 packets per setting and the packet deadline was 2,667 µs. These are offline dev-box DSP timings.
The routing test split stereo input into dry and neutral Voice Colour branches, then mixed them with automatic alignment.
The dry-only destination stayed immediate and the mix was exactly twice the original waveform after 576 frames.
Pitch changes intentionally alter the waveform, so individual transients can move around the declared window center.

On the installed dev-box cables at 128 frames, a dry A In → B Out route and the same route with centered Voice Colour each
delivered all 240,000 stereo frames in order, bit-exact. A Out carried a separate feed throughout. Both runs had zero
active underruns and one 128-frame silence packet at attachment, before playback. Across 238 markers per run, median
playback submission to recorder arrival was 15.40 ms dry and 28.28 ms with Voice Colour.

### Processing controls and reusable chains

The settings window keeps a stage's on/off control separate from its implementation. RNNoise is built in. A build with model-pack
support lists installed denoisers, and AEC currently has one implementation, WebRTC AEC3. The gate runs independently and can sit
before echo cancellation, before noise reduction, after noise reduction or after the external effect. Its speech hold requires an
upstream model that supplies a time-aligned speech probability.

A named processing preset captures these choices and the selected external plugin's identity, bypass and parameter values. It can
be loaded onto another route while keeping that route's devices, access mode and meters. In v2 each source, send and
destination can have its own ordered rack. Instances of the same EQ have separate parameter settings.

On the dev VM, an independently built [Clack Gain](https://github.com/prokopyl/clack/tree/27ca283/plugin/examples/gain)
at quarter gain produced the expected 48,517 samples in an aligned offline WAV. With the same effect feeding cable A
directly, the recorder measured −12.04 dB against the source over seven seconds. All 616,320 delay-aligned samples
in the live chain recording matched quarter gain exactly. The recorder reported a capture gap during that run.

### Live mixer edits with a published EQ, 2026-11-29

The v2 acceptance test loaded the Windows x64 `3BandEQ.clap` from the upstream release into the restricted worker.
The binary exposes six parameters and reports the name `3 Band EQ` and the CLAP ID `studio.kx.distrho.MVerb`, as in
its published descriptor. Our preset identifies an effect by both its file and plugin ID. The test uses the upstream
binary on demand. [DISTRHO v1.7](https://github.com/DISTRHO/DPF-Plugins/releases/tag/v1.7),
[EQ descriptor](https://github.com/DISTRHO/DPF-Plugins/blob/v1.7/plugins/3BandEQ/DistrhoPluginInfo.h).

The real mixer component, running under Reactor's test runtime with a temporary settings folder, sent LLCable-A Out
to B through the EQ. An independent recorder measured a continuous 1 kHz tone at B. Applying a change to **Master**
from 0 to −12 dB kept the same worker process alive. The recorded level changed from 0.000 to −12.041 dB.
The test saved that preset, wrote −3 dB into the active patch, reopened the component and loaded the named preset.
The second take started at −12.041 dB. Terminating that test's worker during playback returned the output to
0.000 dB. Across 1,400 two-millisecond windows per transition the lowest recorded gain was −12.041 dB.
Both takes reported zero capture gaps and playback underruns. This exercises the mixer's mono voice CLAP path.

To repeat, set `LLCABLE_TEST_DPF_EQ` to the path of the upstream `3BandEQ.clap`. Build the `nf-fx-host` executable
and put it beside the mixer **test executable** (Cargo prints its path with `cargo test -p llcable-mixer --no-run`).
With A and B idle, run
`cargo test -p llcable-mixer independent_eq_survives_a_live_edit_and_preset_reload -- --ignored --nocapture`.

## Every stage CLAP-shaped (proposed 2026-10-26; the owner's OK, 2026-11-02)
- **Two inputs is not a problem for the AEC.** CLAP's audio-ports extension allows one main input
  and output (at index 0) plus further, non-main ports. A second input port is the usual sidechain.
  - **AEC stage:** main input = mic; second input port = speaker reference (already resampled to the
    mic clock by the engine, #9); main output = echo-cancelled mic.
  - **Latency:** reported with CLAP's latency extension. It may change only during `activate`; if
    active, the plugin calls `request_restart`.
- **Noise stage:** a stage that loads model packs (#3), which are data rather than plugins. RNNoise
  and DFN3 are built in.
  - The floor and gate live inside it as parameters, because they need the model's gain and VAD.
  - It publishes its speech probability through a namespaced extension. A third-party denoiser
    without it gets a level-based gate instead.
- **Chain:** AEC → noise stage → effects (a voice changer, EQ). Each stage gets the same host
  profile.
- **Our stages:**
  - Run in-process through a Rust interface that mirrors CLAP's model (activate with rate and block
    size, process with ports, latency, params, state), so there's no FFI on the hot path.
  - The standalone `.clap` exports share the native Rust DSP. The mixer currently loads external effects in CLAP format.
    For authors, `clap-wrapper` can package a CLAP for a VST3 host. [clap-wrapper](https://github.com/free-audio/clap-wrapper)
  - In those hosts, routing the speaker reference to the AEC's sidechain is the user's job.
- **Users can swap stages:** a third-party CLAP denoiser can replace ours.
- **What doesn't change:** clock-drift handling, reference alignment and the 10 ms block size are
  the engine's job before it calls any stage.
- **What it gives the owner's ask:** one published format for every stage (the CLAP host profile),
  plus the model-pack format for ONNX models inside the noise stage.

## The owner's ask
No universal plugin system fits this case, so the app should provide one: a standard interface,
published so that others can add stages after AEC and noise suppression, e.g. a voice changer.
Publishing is tentative ('should probably publish the spec').

## Optional automatic gain control

Built on 2026-11-29. The V2 mixer's **Add effect → Automatic gain (Sonora AGC2)** works in a source, send or output rack.
`llcable_effects::automatic_gain_control()` exposes the same processor to Rust hosts. It uses adaptive digital gain and the peak
limiter with hardware volume control off. It starts at unity gain, allows 18 dB of boost, targets 15 dB headroom, changes gain
at up to 12 dB/s and limits the estimated background level to −60 dBFS. The stage has no dither or post-limiter trim.

`cargo run --release -p llcable-effects --example compare_agc` feeds dry and processed graphs the same 48 kHz recorded voice and
fan fixture from `tools/fetch_test_audio.py`. Room noise varies in practice. These figures describe this recording on the dev VM.

| Signal | Dry RMS | AGC2 RMS | AGC2 p99 time per 10 ms packet |
| --- | ---: | ---: | ---: |
| Quiet speech and fan | −49.1 dBFS | −44.1 dBFS | 35.8 µs |
| Loud speech and fan | −25.6 dBFS | −22.7 dBFS | 39.6 µs |
| Fan alone after speech | −60.5 dBFS | −60.5 dBFS | 35.4 µs |
| Digital silence | Exact zero | Exact zero | 29.2 µs |

The dry callback took 0.5–0.6 µs at p99. The processed callback allocated and freed nothing, including its first packet.
A ±0.99 transient peaked at −0.3 dBFS. Three isolated samples in 384,000 loud-speech frames reached the positive PCM rail,
with zero consecutive same-polarity rail samples. The stock configuration raised the fan-only pause by 6.8 dB and put 64 loud
samples on a rail. These measurements informed the gentler preset. Turning down an already clipped recording cannot recover its peaks.

An impulse delivered at four offsets within a packet measured 480 frames (10 ms) end to end through AGC2 alone. Consecutive compatible
voice stages share the adapter. In the Sonora suppression → AGC2 test, both the intermediate tap and the AGC2 output peaked at frame
814 relative to the input. A dry sibling stays stereo and keeps its timing. TODO 11 covers the separate gate.

## Exact mute: an output guarantee (not built)
Whose: the end stage itself is the owner's, agreed on 2026-11-22 for later ("the exact-zero end stage later", TODO 10's
detail, "Dither and FTZ/DAZ": our proposal then, an end stage writing exact zeros once the tails had finished). Treating it
as an explicit output guarantee, triggered by the mic's own digital silence (below), is ours (2026-11-23, from TODO 10's
matrix and Astra's review), the owner's to confirm.

Studio use needs exact digital silence out while the mic sends exact zeros (a mute), and the filters don't give it by
themselves (`doc/dev/dither-matrix-2026-11-21.md`):
- float32 never gets to zero while a filter runs: the engine's mic dither (about -180 dBFS) travels through, as it has to
  (TODO 10: a clean mic stalls RNNoise and degrades UL-UNAS);
- 24-bit gets there after the tails in every chain (RNNoise at 130 ms, the AEC3 chains at 330-370), but not with AEC3
  running while the far end plays: AEC3 then puts out -75 to -89 dBFS from a silent mic, and no gate after it gets that to
  24-bit zero (with today's dither, the peak over the phase's second half is -75.1 dBFS with AEC3 alone and -120.4 at the
  lowest, UL-UNAS and its gate after AEC3; 24-bit rounds a sample to zero only under about -144.5).

So the guarantee has to be the host's, at the chain's end (the matrix's option F): once the mic as captured (before the
engine's dither) has been exact zeros for longer than the chain's latency plus a tail, an end stage writes exact zeros, and it
stops when the mic's first nonzero sample reaches the output, the chain's latency after it, so no live audio is cut. The
trigger is the mic alone: the reference is live while the far end plays and AEC3's output from a silent mic doesn't settle,
so neither the stages' outputs nor CLAP's tail extension can say when. Open: the tail to wait (the matrix's times to 24-bit
zero above), and whether the cut from -75 dBFS is faded.

For v2, the proposal is an opt-in setting on the processed mic branch before summing. A digitally muted mic would leave
music and other live sources in the destination audible. A quiet room still contains nonzero samples. The trigger would never
threshold those samples. The mixer's manual destination mute already silences the whole mix when the user chooses it.

## Effects details (CLAP chosen by the owner, 2026-10-26)
- **Models (our proposal, part of #17, awaiting the owner):** our own declarative model-pack spec (#3).
- **Effects:** don't invent a binary plugin ABI. No plugins would exist for it on day one, and CLAP
  already defines threading, state, parameters, latency and GUI. "Publishing the spec" for effects
  then means a short **host profile**, not a new format:
  - **What the app guarantees:** 48 kHz float; fixed 480-frame blocks (`activate(48000, 480,
    480)`); mono or stereo; no MIDI or transport.
  - **Supported CLAP extensions:** audio-ports, params, state, latency, gui, log, thread-check.
  - **Namespaced feature tags** for our stages. CLAP has no denoise or speech tag; the nearest are
    `restoration` and `de-esser`.
  - **Optionally one namespaced extension:** a per-block speech-probability value from the noise
    model, so a voice changer can gate on it.

## Formats (verified at primary sources)
- **CLAP:**
  - MIT licence; 1.x is API/ABI stable (1.2.10, 2026-07-13).
  - First-class on Windows: a Win32 HWND GUI, and search paths `%COMMONPROGRAMFILES%\CLAP`,
    `%LOCALAPPDATA%\Programs\Common\CLAP` and `CLAP_PATH`.
  - Rust host: `clack-host` 0.2.0 (2026-09-12, MIT OR Apache-2.0, Windows in CI, MSRV 1.85). It
    calls itself "feature-complete" but warns of breaking changes.
  - Plugins in our categories: Graillon 3.x voice changer (free edition; Auburn's blog says CLAP,
    its product page doesn't), FabFilter Pro-Q 4, u-he Presswerk.
  - `clap-wrapper` (MIT) lets authors ship the same plugin as VST3.
- **VST3:**
  - The SDK has been MIT since 3.8.0 (2025-10-20); latest 3.8.1.
  - The Rust `vst3` crate provides low-level bindings. A higher-level Rust host library is an option for the deferred trial below.
- **VST2:** not distributable without a pre-October-2018 Steinberg agreement. No.

### When to revisit VST3 hosting

The owner deferred the trial on 2026-12-02. Start it only when our project or a user needs a named Windows VST3 effect and
there is no practical CLAP route for that use. A working CLAP build from the author or a bridge that can select, configure
and recall that effect in our mixer would already meet the need.

If that case arises, try the named effect with a Rust VST3 loader inside `nf-fx-host`. Select the loader where the worker
currently opens a CLAP file. Reuse the rack, shared audio buffers, latency reporting and dry fallback. Our own effects continue
to export as CLAP. One candidate is the MIT-licensed `vst3-host`. Its `process_audio` method currently takes a lock to update
its meters on every block, so check the chosen version for a lock-free path that fits our audio thread.
[Rust VST3 host](https://github.com/HelgeSverre/rust-vst3-host) · [Audio processing code](https://github.com/HelgeSverre/rust-vst3-host/blob/main/vst3-host/src/plugin.rs#L1964-L1989)

Use the requested effect and its actual settings for the Windows trial. Check that it processes audio, responds to changes
and sounds the same after reopening a saved mix. Measure the added delay, check that a parallel dry send stays aligned,
and exercise the existing fallback if the worker exits. Use those results to decide whether to ship the loader.

## Isolation
- **Real-time rules for plugins are advisory, never enforced** (CLAP: avoid malloc, locks and I/O
  on the audio thread; VST3 similar). An in-process plugin can stall or crash the mic chain.
- **Run third-party plugins in one separate fx-host process,** like Bitwig's "Together" mode (Bitwig
  keeps audio playing after a plugin crash).
  - **Audio:** a shared-memory section (`CreateFileMapping2`, build 20348+) kept resident with
    `VirtualLock`. Private VirtualAlloc2 memory can't be shared, and large pages are pointless for a
    few KB per block.
  - **Signalling:** an event pair per 10 ms block, with the fx-host's audio thread under MMCSS "Pro
    Audio".
  - **Watchdog** (our own design; Windows' 10-failure APO rule counts load and format failures, not
    runtime deadline misses):
    - on a missed deadline or a dead process, pass the clean audio through for that block;
    - restart the fx-host;
    - disable the plugin after N failures.
  - **Open:** jitter of a per-block cross-process round trip, which decides between synchronous
    calls and one extra block of latency.
- **GUIs:** plugin editors need an HWND and the main thread. Parenting across processes links the
  two input queues ("like juggling chainsaws"). So the fx-host owns editors as its own top-level
  windows, and the Reactor window only sends "open the editor for slot N".
  - The draft `clap.webview/3` extension (HTML GUI over messages) could render inside the Reactor
    process through WebView2 later; few plugins support it yet.
- **Alternative sandbox: WCLAP** (CLAP compiled to wasm32, run in-process under Wasmtime). It costs
  about 1.5× CPU and is immature (`wclap-bridge` is properly tested only on macOS).

## Built (2026-11-02): the stage interface v0
The decisions in this section are ours, within the owner's 2026-11-02 decision, unless a line says otherwise.
- **The trait** (`crates/nf-core/src/stage/`): `nf_core::stage::Stage`, CLAP's model in Rust, in-process, no
  FFI and no clack dependency.
  - descriptor (id, name, vendor, url, version, description, feature tags; the role is parsed from a tag). Its text,
    the ports' and the params' are `Cow<'static, str>` (`nf_core::stage::Text`): literals for our stages, owned
    strings for what is only known at run time (a pack's manifest, a third-party plugin's descriptor in the fx-host);
  - audio ports (main mono in and out at index 0; the AEC's speaker reference on a non-main input);
  - `activate(&Activation)` (always `Activation::HOST`, 48000/480/480);
  - `process(ProcessIo { inputs, output })`, `reset`, `latency`;
  - params (list, value, set), state (a `b"NFST"` blob of the params). `set_param` takes `&mut self`: whoever holds
    the stage calls it, on the processing thread between blocks while it is active, which is where CLAP delivers
    its in-events. No other thread reaches a stage;
  - extensions as typed getters returning `Option<&dyn Ext>`: `clap.gain-adjustment-metering/0`, and ours
    `noise-filter.speech-probability/0` and `noise-filter.aec-telemetry/0`.
- **The host profile** is `doc/spec/host-profile-v0.md`. `check_host_profile` enforces its role, port and param
  rules; `Chain::activate` and the harness run it, and the chain refuses a stage in the wrong slot.
- **Our stages on it:**
  - AEC3 (`noise-filter.echo-cancel`): ports "Mic" + "Speaker reference", latency 430, no params, telemetry.
  - The noise stage (`noise-filter.denoise`, `nf_core::noise::NoiseStage`): any model through an internal
    `NoiseModel` trait (#3), RNNoise now; the floor and gate inside it as params 1-9 over `ChainControls`' atomics
    (the owner's decision: inside the noise stage); gain adjustment always; speech probability when the model
    has a VAD.
- **The chain is their host:**
  - bypass, passthrough and priming stay host-level slot state (no `IS_BYPASS` param);
  - the latency is cached at activate;
  - the reference is the only sidechain source, the same block in every slot (not delayed by upstream slots, so
    the engine's lead holds for the AEC slot only; a later slot's sidechain leads by the upstream latency on top);
  - `ChainReport::noise` and `Chain::aec_stats` are read from the extensions.
- **The engine builds its chain with `nf_stages::build_chain`**, the constructor the offline tools use.
- **Unchanged:** the engine's behaviour, latency, budget and readout. The output is bit-identical to the tree
  before (`crates/nf-stages/tests/refactor_parity.rs`, 20 s of toggled scenes with and without AEC3: outputs,
  reports, meters and latencies).
- **Deviations from CLAP that the `.clap` export must adapt** (also in the host profile):
  - the host chooses the rate and any frame count in `[min, max]`, but our stages take only 48 kHz in 480-frame
    blocks: the wrapper buffers host blocks into 480 (reuse `nf_core::dsp::reblock`), adds that delay to its reported
    latency, and resamples or refuses other rates;
  - `activate` runs on the processing thread (easyfft's per-thread warm-up): a foreign host's first block would
    allocate;
  - AEC3's `reset` keeps the converged echo path and delay estimate, where CLAP's clears all processing state;
  - the gain adjustment is measured over the block (output against latency-aligned input), not the last sample, and
    is NaN before the first block where the draft says zero (map it to 0 dB); the draft id
    `clap.gain-adjustment-metering/0` may change;
  - `start/stop_processing`, `deactivate`, process status, `steady_time` and events aren't modelled: no-ops or
    constants in the export.
- **Provisional:** the namespace `noise-filter` (ids `noise-filter.*`, tags `noise-filter:*`) is one macro,
  `nf_core::namespaced!`. Nothing persists the ids yet.
- **Two paths write the noise params:** `ChainControls::apply` (the GUI and the config, from any thread, unclamped:
  tests use a -200 dB floor) and `set_param` (clamped, by the stage's holder). Harmless while nothing in the app calls
  `set_param`; whether the GUI writes through params is TODO 15's call.
- **External effect parameters** appear in the GUI and reach the worker as CLAP parameter events. The worker reads
  the latest value for each parameter from bounded atomic storage. Pack-specific `controls[]` remain a separate task.

## Next
1. Freeze the namespace (reverse-DNS) and the ids before anything is published. Recheck the CLAP facts the code
   cites (the param flag bits, `IS_ENUM` requiring `IS_STEPPED`, the standard feature tags, the gain-adjustment
   draft) against the headers then.
2. Extend the first `clack-plugin` exports to the noise and AEC stages. The AEC needs a second reference input and the denoiser
   needs its latency and speech-probability behaviour mapped for external hosts.
3. Expand the `clap-sys` host beyond its generic parameter editor when effects require native editors, state chunks or
   additional host extensions. The worker already supplies the CLAP thread-check extension.
4. The exact-mute end stage ("Exact mute" above; the owner's, for later), the studio case's output guarantee (ours, the
   owner's to confirm).
