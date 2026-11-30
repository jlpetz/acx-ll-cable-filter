# 13. Latency measurement

Status: designed 2026-10-26 and fact-checked the same day (WASAPI timing, probes and estimators,
existing tools). Sources are Microsoft Learn, the Chromium and wasapi 0.26.0 sources, 3GPP TS
26.132, ITU-T P.501 and the OboeTester source, unless a line says otherwise.

## Layers
0. **Offline conformance (#2):** the measured stream offset equals `latency_samples − hop`. The hop
   of buffering only exists live (layers 1-3). Also CPU per frame. Phase 0.
1. **Always-on readout** from WASAPI timestamps (below). Phase 1, printed to the console until the
   GUI exists.
2. **Virtual loop (no physical audio):** probe → cable A → app (cable A's output as its mic) →
   cable B. Capture cable A's and cable B's outputs together; the difference = app + cable B.
   - Needs two cables (VB-CABLE + CABLE A, or Voicemeeter's two virtual inputs). With one cable:
     calibrate the cable alone and add layer 1.
   - Use the QPC timestamps to split the total into cable A transit, app pipeline and cable B
     transit. Phase 1.
3. **Real mic and speakers:** the probe plays on the speakers; capture the physical mic directly and
   the cable output together. The difference = what the app adds compared with Discord reading the
   raw mic (speaker, air and mic delays cancel). Also gives the absolute acoustic round trip.
   Phase 2. Oblique's RTL Utility also supports acoustic coupling, so it is a precedent for this
   mode.

## Layer 1: the always-on readout
- **Timing data:**
  - Capture: `GetBuffer`'s device position and QPC time (100 ns units) for each packet. The wasapi
    crate's `BufferInfo{flags, index, timestamp}` exposes them; frame k of a packet was captured at
    `timestamp + k/fs`.
  - Render (the cable): `AudioClock::get_position` → (pos, qpc). Play-out time of frame j =
    `qpc + (j − pos·fs/freq)/fs`. wasapi can't tell S_FALSE from S_OK here, and the position reads
    0 for a few ms after Start.
  - QPC is one timebase for the whole machine, so capture and play-out stamps subtract directly.
- **Sanity checks (Chromium's, in production):**
  - drop stamps flagged `TIMESTAMP_ERROR`, or more than 500 ms from now, or going backwards;
  - count index gaps and `DATA_DISCONTINUITY` as glitches;
  - subtract the samples waiting in the app's own rings from each capture time.
- **Readout:** carry each sample's capture time through the pipeline. Latency = play-out − capture,
  shown as the median and p95 over 1 s, next to the model's paper latency (window − hop +
  lookahead, plus one hop of buffering).
- **Not covered:** the VB-Cable pipe, the consuming app's buffering, and ADC/DAC time the driver
  doesn't stamp. Show the last loop-measured value for those.
- **Not trustworthy until validated:** stamp accuracy on VB-Cable and USB devices is undocumented.
  Check the QPC-predicted cable transit against a layer-2 loop measurement once per device type.
- **Don't display `GetStreamLatency`:** it's a fixed "maximum latency" hint for sizing writes, not
  a measurement.
- **Drift:** independent clocks typically differ by 30-50 ppm, so watch the slope (latency creeping
  at tens of µs per second means the drift controller (#9) isn't holding).

## Echo-path timing
- **The reference's stamps aren't play-out times.** Without a hardware loopback pin, WASAPI copies
  the engine's mix into the loopback buffer, so a reference packet's QPC is roughly mix time. The
  speaker's own buffering, the DAC and the air path come on top. Measure them (layer 3, or AEC3's
  `delay_ms`) rather than predict them.
- **AEC3 mostly ignores `set_stream_delay_ms`.** Upstream uses it only to seed alignment after a
  reset, unless `use_external_delay_estimator` is on (off by default). Rely on AEC3's own
  estimator. Check that sonora keeps this behaviour.
- **sonora 0.2.0 statistics** for tuning, no probe needed: ERL, ERLE, `delay_ms`,
  `delay_median_ms`, `delay_standard_deviation_ms`, `residual_echo_likelihood`, divergent-filter
  fraction.

## Probes and estimators, by path
- **Virtual loop, processing bypassed:**
  - an exponential sine sweep (Farina; robust to clock mismatch, harmonics separate out); or
  - an OboeTester-style Manchester-coded random pulse (Apache-2.0; normalised cross-correlation,
    coarse then fine; confidence = correlation − noise/signal, minimum 0.2 for that analyser).

  Use a matched filter and parabolic sub-sample peak interpolation.
- **Acoustic loop:**
  - a long exponential sweep, repeated a few times;
  - take the first direct-path peak, not the strongest;
  - in a noisy room, average more, use an SNR-weighted estimator, or MLS (better than sweeps when
    background noise isn't white, per Stan et al. 2002).
- **Through the noise model:** sweeps, clicks and PN bursts get removed, so use clean speech.
  Optionally add a CSS-like voiced lead-in (P.501's is 48.62 ms of voiced sound, then 200 ms of
  PN, then a 101.38 ms pause).
  - Generate it ourselves: ITU's text is "all rights reserved", and the signal database terms
    weren't checked.
  - Correlate the app's own mic input against the cable output, not against the generated probe.
    In mode B the room and speakers then cancel out.
  - GCC-PHAT (β ≈ 0.7-0.8), limited to the speech band, over 1-2 s windows; take the median.
  - Gate on peak-to-sidelobe ratio, and watch for false peaks one pitch period away.
  - Fallback: 3GPP TS 26.132 takes the peak of the Hilbert envelope of the cross-correlation,
    which tolerates the phase changes that speech processing introduces.
- **Through the AEC:**
  - **Latency:** turn AEC off, or take the reference from process loopback that excludes our own
    process (`new_application_loopback_client(pid, false)`), so our probe isn't in it. Notes on that
    path: the wasapi doc comment for `include_tree` is inverted relative to its code; process
    loopback mixes every other process on every endpoint; it needs build 20348+ and has no
    AudioClock.
  - **Tuning:** far-end speech, then near-end speech over it (double talk), reading the sonora
    statistics above.

## Measurement hygiene
- **Mic mode:** open the mic in RAW mode where supported, so OEM or Windows effects don't suppress
  the probe or add delay. Record whether RAW was in effect.
- **Engine period:** record it with every result (`get_current_shared_mode_engine_period`). Another
  app requesting small buffers changes it for every stream on that endpoint.
- **VB-Cable:** pin its Internal SR to 48 kHz (otherwise it resamples and Max Latency scales), and
  log its Latency setting.
- **Repetition:** repeat over minutes and while a game runs, and graph latency over time.
  DeepFilterNet's LADSPA plugin creeps from about 55 ms to over 100 ms under load.
- **Scope:** we measure up to the cable output. Discord's own capture and jitter buffering is out of
  reach.

## Measurements
**Dev VM, VB-CABLE, virtual loop** (2026-10-31 to 11-01): `latency --probe "CABLE-A Input" --capture "CABLE Output" --mic
"CABLE-A Output" --output "CABLE Input" --mode virtual --reps 5`, release build at x86-64-v3, the chain in passthrough
(RNNoise's 10 ms offset). Each row is one run.

| Cable Latency (base and A) | Probe to app input | App + output cable | End to end | App's live readout | Cable errors |
|---|---|---|---|---|---|
| 7168 (default) | 60.1 ms | 125.4 ms | 185.4 ms | 63.1 ms | not watched |
| 3 x 512 or 768 | 52-59 ms | 118-124 ms | 175-179 ms | 56-66 ms | rising; b256 and b512 red |
| 3 x 1024 = 3072 | 56.0 / 61.8 ms | 123.2 / 127.3 ms | 179.0 / 189.6 ms | 66.3 / 63.7 ms | none |

- VB-CABLE settles at about 55-60 ms a hop whatever its Latency setting, and wanders by 5-10 ms from run to run, which is as
  large as any difference between settings. Cable B as the output, at the default, measured 125.4 ms app + cable with a
  17 ms spread between sweeps.
- After a Latency change both cables passed only silence ("peak silent" in the report) until `pnputil /restart-device` on
  their devices.
- The app's live readout (56-66 ms) is above its design: 32 ms, a block of input and the 22 ms output target, plus a render
  side the design left out. (First written here as 32-42 ms, with the chain's 10 ms in it; the readout doesn't hold the
  chain, "Budget" below, so it's 24-34 ms over, and the app's own path is the readout plus the chain.) The cable-only runs
  below show the readout is right: the excess is the engine's.

**Cable only** (2026-11-01): `latency --cable-only --reps 5`, each cable's Input to its own Output, both streams at a 10 ms
period (as the engine's mic was). Each figure is one run's median; the sweeps within a run spread by 1-2 ms.

| Cable (its Latency) | Probe to capture |
|---|---|
| A (3072) | 60.8 / 52.3 ms |
| Base (3072) | 62.3 / 60.2 ms |
| B (7168, the default) | 61.7 ms |

- Each cable costs 52-62 ms by itself: all of the virtual loop's input path (52-62 ms). So the engine's own part of app +
  output cable (118-127 ms) is about 60-65 ms, near what its readout says (though that part is the readout plus the chain's
  10 ms, so it's 5-10 ms short of them: "Budget" below). VB-CABLE's stamps don't inflate the readout; the readout holds
  about 24-34 ms more than its 32 ms design.
- Not yet explained. Candidates: the shared-mode audio engine's period on each side (a capture packet waits up to a period
  before the app is woken; the mix runs a period ahead of the device), which the design sum leaves out; and the output
  target (a period + a block + the margin, 22 ms), whose block may be more than it needs.
- Ruled out (2026-11-23, TODO 19's `nf-vmic-test stamps`): the capture stamps. VB-CABLE's are its packets' first frames'
  (the client receives a packet 11.0-11.1 ms after its device time at a 10 ms period), so they neither inflate nor shorten
  the readout. (A late stamp reads low, the opposite of both gaps here; our own driver's were a packet late until 9a32c5c.)

## Cable-only mode (built and run 2026-11-01)
`latency --cable-only --probe "CABLE-A Input" --capture "CABLE-A Output" [--reps N]` plays the same sweep train with no engine
(`nf_engine::cable_latency_test`, on the calling thread, COM MTA and MMCSS while streaming) and times each sweep from the
probe's play-out (its AudioClock, as the engine test does) to its arrival in the capture (the packets' QPC stamps). The report
is the engine test's, labelled "cable only": median, spread, each repetition, the lowest confidence, and both streams' formats
and periods. Both tests share the play-and-record loop and the analysis. `run`'s options, `--mode` and `--through-model` are
refused with it. Its results are under Measurements.

Reading it against the engine test (the report's "compare with" line says the same):
- **Which figure is which.** The engine report's app figure (output capture minus the tap) already holds the output cable, so
  its end to end is input path + app. The fair comparisons are cable-only on cable A against the input path, and cable-only on
  the output cable against the output cable's share of app + output cable (what's left of it is the engine's own part).
  Adding cable(A) + app + cable(output) would count the output cable twice.
- **Same timing, different capture clients.** Both tests time the probe by its AudioClock and the arrival by the capture
  packets' QPC stamps (the engine's tap is stamped from the mic packets' QPC too). But cable-only records with the test's own
  shared-mode event capture at the default period, while the engine's mic opens with IAudioClient3's low-latency period and RAW
  when it can. If VB-CABLE's stamps depend on the client's period, cable(A) can differ from the input path for that alone:
  compare the periods on the two reports' conditions lines. Since 2026-11-30 `--capture-period-frames N` can request
  the recorder's period explicitly.

## The readout against the sweeps, with our driver as the reference (2026-11-23)
The 2026-11-01 runs' parts didn't add up: the readout + the chain + the output cable alone came to 8-10 ms more than the
sweep's "app + output cable" ("Budget" below). Rerun with TODO 19's driver as the output cable, whose own path is fixed
and known (its loopback: 1 ms behind on one QPC time line; the cable alone 1.91 ms, spread 0.18), beside VB-CABLE. The
sweeps time both ends by capture stamps, right on both cables since TODO 19's 9a32c5c. `nf-scratch/latency/compare.sh`;
mic CABLE-A, the chain 10 ms (RNNoise), 5 sweeps a run.

| Output (all shared 10 ms, fixed target, unless said) | App + output cable | Readout (+ chain) | Output cable alone | Left over |
|---|---|---|---|---|
| Ours, run 1 | 67.82 | 47.72 (57.72) | 1.91 | 8.2 |
| Ours, runs 2-4 | 64.71 / 66.99 / 66.60 | 53.89 / 47.25 / 45.86 | 1.91 | -1.1 / 7.8 / 8.8 |
| VB-CABLE | 123.47 | 54.16 (64.16) | 50.72 | 8.6 |
| Ours, exclusive output 3.33 ms and mic (today's defaults) | 38.56 | 24.61 (34.61) | 1.91 (shared) | about 2 |
| VB-CABLE, exclusive output 2 ms and mic | 63.70 | 24.57 (34.57) | 50.72 (shared; exclusive is 20-30 ms less) | - |

- With shared output, what the readout leaves out changes from run to run, from -1 to +9 ms, on our fixed cable as on
  VB-CABLE: when the readout's render side read 13.5 ms the parts added up; at 7-8 ms, 8 ms was missing. The sweeps held
  65-67 ms throughout. So the shared output's readout carries a per-run offset, early by up to about a period: not the
  cable, not the chain (exclusive output leaves about 2 ms). So the 2026-11-01 gap was this offset plus VB-CABLE's own
  run-to-run wander (its cable alone read 60-62 ms then, 50.7 now), which turned its sign.
- **Found (2026-11-23, `latency --save-blocks FILE`: every block's facts from the first, the chain recorder armed before
  the start; `nf-scratch/latency/trials.sh`).** The engine started the shared output before the mic. Its 22 ms prefill
  drained while the mic's first packet was on its way, and when that came 14-16 ms in, the output was already dry (its
  padding 0 at the first block): the engine, reading a period ahead, had played silence the pipeline never wrote. The
  device's clock counts that silence and the pipeline's frame count doesn't, so every later frame played that much after
  `play_time_hns` said, for the whole run. The proof, 8 runs: the readout's gap against the sweeps plus the steady frames
  the device held taken but unplayed (index - pending - padding - clock position) came to the same 706 +/- 40 frames in
  every run, 7 with a gap of 7.7-8.1 ms (369-389 frames) and the one whose first packet came 5 ms in (padding 96, never
  dry) with 0.10 ms. The clock's origin (QPC less position over the rate) held within 0.5 ms from the first block to the
  thousandth: no jump later on. The sound's latency didn't move with it (the sweeps 65.7-68.7 ms, the clean run's 67.1):
  the queue's target holds it.
- **Fixed (0d319f1):** a shared output starts once the mic has its first packet (audio.rs, `start_streams`; a wait of 100
  ms at most, the mic's event set again for the loop). 8 runs after it: the gap -0.36 to +0.47 ms, the output never dry at
  the first block (padding 96 or 576). An exclusive output starts as before: it counts its own silence.
- Left: the sweeps themselves now spread 60.1-66.4 ms from run to run (65.7-68.7 before); the readout's budget, now right,
  can say which part moves (the cables' bursty mic delivery, the engine's phase). And the 2 ms with exclusive output, set
  against the shared cable-alone figure. The matched exclusive probe below closes that comparison.
- **The spread, measured (2026-11-23 evening, `nf-scratch/latency/spread.sh`: 8 runs each; VB-CABLE A as the mic cable,
  our driver as the output cable, passthrough; blocks saved per run).** App + output cable, the runs' medians:

  | Options | Run medians | Run to run | What moves |
  |---|---|---|---|
  | Today's defaults (exclusive mic and output, adaptive target) | 38.50-41.00 ms | 2.5 ms | a mic glitch, then the queue's recovery (4 runs) |
  | The mic shared (10 ms), the output exclusive | 46.70-49.42 ms | 2.7 ms | mic delivery 17.2-18.9 ms |
  | The output shared (10 ms), the mic exclusive | 52.82-59.86 ms | 7.0 ms | render side 11.4-18.4 ms |

  So the all-shared spread is mostly the shared output's render side, the engine's phase against our writes (one run in 8
  at 11.4 ms, the rest 17.4-18.4), and less the shared mic's delivery phase. The readout's budget carries both, so the
  readout tracks them (run 8 of the shared output: readout 40.9 ms against 46.6-48.0). With the defaults four runs (1, 5,
  7, 8) agreed within 0.6 ms (38.50-39.08, sweeps within 1 ms); in the other four the sweeps stepped down 3.00 ms at a time
  across the run (spread 7.9-10.3 ms). Not the adaptive target settling, as first written here (corrected by Astra's
  review, 2026-11-24, from the saved blocks): the target was 736 frames (15.33 ms) in every block of all eight runs. Each
  of the four had a mic glitch at one block and an output underrun at the next (160 frames of silence); the queue then
  stood that much high, and the drift controller trimmed it back by up to about 1.5 ms a second, so sweeps two seconds
  apart came 3 ms apart. The report's events line counts the underrun over the test but says nothing per sweep, and its
  median mixes them in.
- **The report now names a disturbed sweep (083a8d1, ba98d71, 2026-11-24; a workflow, reviewed).** The tap carries each
  block's facts (its output corrections, mic glitches and stalls, fill and target: a stack copy into the existing ring, no
  allocation); a sweep is disturbed by an event within its window (its app latency and 25 ms past its last sample, 100 ms
  at least) or by the queue still recovering (the filter's estimate over 1 ms from its level before the event, a start
  2.5 ms or more off the target, or the drift loop's net slips over 24 a second). The report gives the undisturbed sweeps'
  median and spread beside all of them, names each disturbed sweep and why, and its "events" line adds the blocks' mic
  glitches and stalls. Replayed offline on the saved runs: defaults 1, 5, 7, 8 and every output-shared run whole, 2, 3, 4
  and 6 named. Live after the merge onto 09e5520: three runs with the defaults, 38.01-38.70 ms, none disturbed.
- **The late wake (offline, the saved blocks of defaults 2, 3, 4, 6):** neither device. The thread woke on its cadence, then
  lost 12.7-15.8 ms inside that one wake before its block (normally 0.03 ms, p99 0.11); the mic's stamps stayed on their
  10 ms grid and its FIFO then held two blocks; the output's next answer came 2+ periods late (counted as 160 frames of
  stale silence), and its clock's origin moved 9.5-12.4 ms and stayed (3.3 ms the counted silence, the rest the driver's
  position not advancing through the hold). The data has no time inside a wake, so preemption (the VM, Verifier) can't be
  told from a blocking call (the exclusive output's or the mic's GetBuffer/ReleaseBuffer). Open, with proposals (ours):
  time the output service and the mic drain per wake in ThreadFacts; check live whether our driver plays the 160 frames a
  late answer counts as played (if not, the fill reads 3.3 ms high after one); count the mic's zero-filled frames per
  block; mark the tap's and the train's start in the --save-blocks CSV. The thresholds (24 slips a second, 2.5 ms, 1 ms)
  come from one day of the dev box's cables.
- **The direct driver route (Astra's 09e5520) reads high, found by our review of it (2026-11-24):** its readout times each
  frame at the capture pass that releases its packet, not at the recorder's stamp (the packet's start), so it reads up to
  a packet high (about 10 ms at 480 frames: Astra's 20.14 ms readout against 9.91 measured); its output period shows 0
  because the route sets none; and its fill target is exactly one reader packet, with no block, margin or adaptive term
  and nothing raising it after an underrun. Proposed (ours, for the owner): fix both here, as the latency report's.
- **The direct route, fixed (93fc2f6, 7c14a11; the owner, 2026-11-24: ours, on our review of 09e5520; a workflow,
  reviewed).** The readout's headline is the sample time (the recorder's stamp, what the sweep measures), with the delivery
  time (the driver's pass handing the packet over) beside it; the reader's period is printed (it read 0.00 ms); no fixed
  offset anywhere. The fill target stays one reader packet while it runs clean, gains bounded headroom when the driver
  reports a real underrun and loses it again after clean running (three failed lowerings keep it; ours). Live under
  Verifier (p66, `nf-scratch/latency/direct-1124-170354`, VB-CABLE A as the mic, 3 runs a period): the sweep against the
  readout plus the chain's 10 ms, 23.5-24.5 against 23.9-25.0 ms at a 10 ms reader, 18.2-18.4 against 18.5-18.9 at 2.67 ms
  (128 frames), 18.1-18.7 against about 19.4 at 3.33 ms (160): within about 1 ms everywhere (the most, 0.93 ms against
  one run's median, 0.63 against its one undisturbed sweep; Astra's check, 2026-11-24), where it read a packet high before
  (Astra's 20.14 ms readout against 9.91). The headline worth quoting: app + output cable 18.19-18.43 ms on the direct
  route at 128 frames, against about 38 ms on the previous default route (WASAPI, exclusive both); the full path from the
  probe to the recorder, VB-CABLE A's input on this VM included, 74.18-81.11 ms. The delivery figure moves with the phase,
  within a packet. Two runs'
  re-anchors were named as disturbed sweeps. Left (ours): the sample time comes from the last pass's QPC, taken after its
  deadline, so it reads the pass lateness late (0.15-0.3 ms); exact needs the pass's deadline in the ring header (a
  version bump by the owner's rule).
- **A lead on the late wake (2026-11-24, from the STATS stall's trace):** under Driver Verifier any of our driver's spin
  locks taken from PASSIVE_LEVEL can stall its caller for milliseconds (Force IRQL checking's memory trim; TODO 19's spike
  file). The 12.7-15.8 ms holds were on runs with the exclusive output on our driver: if that wake made such a call into
  AudioCodec.sys, they may be a dev-box artefact. The later trace below identifies the specific path.
- **Exclusive-output hold traced, 2026-11-29.** Two kernel ETW captures used the legacy WASAPI route, exclusive VB-CABLE A mic,
  exclusive LLCable-A playback at 160 frames, virtual sweeps and `--save-blocks`. Matched each block's wake and output clock QPC to
  the MMCSS audio thread's context switches. In the second capture, block 1083 spent 15.728 ms inside the wake and left 480 mic frames
  queued. Within `EventRender::hand_next` → `AudioRenderClient::write_to_device`, ACX dispatched the request through KMDF.
  `Wdf01000!FxVerifierLock::Lock` and `::Unlock` each yielded the thread 16 times. The 32 off-CPU intervals accounted for 15.252 ms.
  The next block was serviced inside the same wake. Repeated deadline misses triggered the mic's 5 ms recovery and invalidated that
  latency run. Its pre-restart blocks and stacks establish the cause of the reproduced hold. Three independent 6.21–9.52 ms holds
  in the first trace showed the same 32 yields during the exclusive write. No other audio test or build ran during capture.
- The historical blocks have no stacks. Their behavior matches the reproduced audio-thread hold. The earlier statistics IOCTL trace
  separately caught Force IRQL memory trimming. The mixer writes its direct cable feed through mapped memory. Leave its buffering
  and Verifier settings as they are. Physical-device tests remain.

### Matched exclusive cable-only probe (2026-11-30)

The dev box ran the legacy WASAPI passthrough route at its starting output target, with VB-CABLE A as the exclusive mic.
The cable-only probe then opened each destination at the **same playback period and format** the route got. Capture
was shared at 480 frames (10 ms). Each run had five correlated sweeps. Reversing the cable and mode order gave the second
cable-only median. All 45 cable-only sweeps were valid, including the separate 128-frame recorder run.

| Destination at 48 kHz | Shared cable-only, run medians | Exclusive cable-only, run medians | Legacy app + output cable, run medians |
|---|---:|---:|---:|
| LLCable-A, exclusive 160 frames, float32 | 1.66, 1.90 ms | 0.69, 0.79 ms | 38.41, 37.93 ms |
| VB-CABLE, exclusive 96 frames, PCM16 | 52.76, 55.02 ms | 29.11, 29.78 ms | 94.50, 59.20 ms |

On LLCable, the second route's 27.28 ms readout + 10 ms chain offset + independently measured 0.69–0.79 ms
accounts for its 37.93 ms sweep within 0.14 ms. The same calculation using the first route's 27.94 ms readout
agrees with its 38.41 ms sweep within 0.32 ms. On VB-CABLE the readouts were 23.95 and 24.17 ms, with the same
10 ms chain offset. The two output-path medians differed by 35.30 ms. Independent cable-only measurements do not
explain that variation. No mic glitches, output underruns, zeros, drops or re-anchors were reported in either route.

Reproduce with `latency --cable-only --probe <playback> --capture <recording> --exclusive-probe-frames <160-or-96> --reps 5`.
Omit the exclusive flag for the shared comparison. Adding `--capture-period-frames 128` on LLCable gave 0.80 ms at a
confirmed 2.67 ms recorder period. The 16-frame exclusive request failed with exit 2 as expected. Cable-only measures
from the playback sample's AudioClock time to the recording sample's packet timestamp. For the time when the recording
app can actually read its packet, use the ring-write-to-recorder marker test in TODO 19.

After installing the shared-control-device driver from `702e6e5`, repeated both exclusive LLCable runs with the same
settings. All five sweeps in each run were valid. Cable-only was 0.66 ms and app + output cable was 38.30 ms.
The 27.34 ms readout + 10 ms chain offset + 0.66 ms transit accounts for 38.00 ms, within 0.30 ms of the sweep.

## Budget (built and run 2026-11-01)
The readout now comes split into where each block's first sample spends its time (engine.md, "The latency budget", has the
definitions): **mic delivery + wait + output queue + render side = the readout**, block for block (`pipeline/tests/budget.rs`),
and the chain's offset beside it. Telemetry has the means and p95s over the readout's last 100 blocks and the run's totals;
`chain_blocks.csv` has the parts per block; the quality and latency reports print the means over the take or the test; `run`'s
status line (`[mic+wait+queue+render]`) and the GUI show the means.
- **Mic delivery** (measured): the first sample's capture stamp to the wake that read it. A block-sized packet read as it
  fills gives 10 ms; the cables' 19-21 ms packets put the mean at about 16.
- **Wait** (measured): that wake to the block's write: the wake's own work (reading the mic, servicing the reference, with
  AEC on the loopback's drain, and the hand-overs), the blocks before it in the same wake, and its own chain (0.05-0.15 ms);
  more only for a block whose samples came over two wakes. Expected near 0 on the cables (their packets are whole blocks).
- **Output queue** (measured): the fill the drift loop holds. Its mean is the target, 22 ms, whatever the delivery. A late
  block finds less queued (the device played on), so delivery + queue holds still block for block, and so does the readout.
- **Render side** (derived, the rest): from the queue's drain to the AudioClock's play-out. Half the output's period (5 ms:
  the queue is calibrated to the middle of the padding's steps), plus whatever the shared-mode engine and VB-CABLE hold
  after taking a sample, by their clock.
- **Chain** (reported): 8.96, 10 or 18.96 ms. **The readout doesn't hold it:** it times the block's first output sample,
  which carries the input from the chain's offset before. So the readout's design was a block + the output target (32 ms),
  not 42, and the design leaves the render side out. The sweep's "app + output cable" holds the readout, the chain and the
  output cable, so the first run's 125.4 ms leaves 52 ms for the output cable after 63.1 + 10. Cable-only put that cable at
  60-62 ms, 8-10 ms more: within the runs' wander, but worth a second look.

**Reading for the cables:** with mic ≈ 16, wait ≈ 0 and queue ≈ 22, the render side is what's left of 56-66 ms: 18-28 ms,
which is 13-23 ms over its half period. So most of the excess over the 32 ms design is on the render side (the engine and
cable after the take), and about 6 ms is the bursty mic. A live take will say. The output opens at the cable's default
10 ms shared-mode period (no IAudioClient3), so a smaller render period is a candidate if the render side is the engine's.

**Steady delivery** would take the mic's ~6 ms of bursts off delivery and the readout. The queue's mean is the target
whatever the delivery, and the render side doesn't depend on it, so neither shrinks unless the target changes.

**The spare block.** The code doesn't say what the target's block is for (engine.md left "whether one period + the margin
is enough" to be measured), but its arithmetic shows it. The loop holds the mean of the fills read before each write, so
the lowest fill is the target less how far a block came after the mean. Steady delivery leaves the block unused; bursts
use it. With the target a block lower (12 ms) in the event simulation (`the_spare_block_is_what_bursts_need`, and the
ignored `a_block_lower_target_sweep`, 1 ms wake jitter):
- steady delivery ran clean at every phase (10.5 ms left at the lowest);
- the cables' bursts in turn (blocks 20.7 and 10.7 ms old) left 5 ms, with one underrun at one phase;
- one wake in five missed left nothing, with 2-28 underruns a minute at the worst phases.

With today's target all of them ran clean (10-16 ms left).

**An adaptive output target**, like the reference's, would need:
- A need measured from the bursts: how far a block's mic delivery runs above its mean, or how far the queue dips under the
  target. Take a high percentile over long enough to see a drifting cable's phases.
- A target of the device's own need (half a period at its worst phase in the simulation; the design reasons a whole one)
  + the margin + that need. Start at today's, lower it only after the need has stayed under for minutes, and raise it at
  once when the queue runs short (zeros refill to the target, as now).
- Moves without a click: the drift loop's slips (`DriftController::set_target`; at 1500 ppm, about 7 s per 10 ms).
- The deficit and drop thresholds following it, and its target published each second (today only at the start).

The cables' need is about 5 ms (delivery 21 ms at most against a mean of 16), so it would take 5-10 ms off there (a whole
or half period for the device), and 10-15 ms with steady delivery. Which device need holds is for a live run to show.

**Found on the way: a dry spell moves the readout for good.** In the simulation, after the output runs dry, the device's
clock has counted the silence it played, so the readout reads low by that silence for the rest of the run. A 40 ms mic
stall took it from 37.7 to 16.1 ms. A 60 ms one put the play-out before the capture, and there was no readout at all for
5.6 s in one run and for the 20 s left in another. The real latency was back where it was, and the budget shows the drop
all on the render side (5 to -16 ms). `FillOffset` re-anchors the fill after a dry device; the readout has nothing like
it. Whether WASAPI's clock counts an underrun's silence is unverified. A live render side that goes negative after
`render_underruns` grows would show it.

**Measured live** (2026-11-01, the cables, release build):

| Run | Mic delivery | Wait | Output queue | Render side | Readout | Chain on top | App path |
|---|---|---|---|---|---|---|---|
| `latency --mode virtual`, passthrough | 16.4 | 0.0 | 22.2 | 25.7 | 64.2 | 10.0 | 74.2 ms |
| `quality --test echo --no-ns` (AEC3) | 17.0 | 0.1 | 21.9 | 25.6 | 64.6 | 9.0 | 73.6 ms |

The render side is the largest part: about 20 ms beyond its half-period convention, between leaving our buffer and the
output's play-out by its clock (the shared-mode engine's period and VB-CABLE's own render side). Candidates, largest
first:
1. **The render side:** exclusive mode on the output cable (only the app plays into it; built as `--exclusive-output`,
   below), or a smaller engine period (VB-CABLE offers none below 10 ms in shared mode; our own driver, #19, can).
2. **The output queue's spare block:** an adaptive output target (above; built as `--adaptive-output`, below), 3-4 ms
   on the cables' bursts, 8 with steady delivery.
3. **Mic delivery's 6 ms beyond a block:** VB-CABLE's bursts (#8's detail file); a device matter.
The chain's 9-19 ms belongs to the algorithms (#5, #7).

**The options, A/B live** (2026-11-01, the same day, `latency --mode virtual --reps 5`, passthrough; the options were
opt-in then: `--exclusive-output`, `--exclusive-mic`, `--adaptive-output`):

| Options | Mic + wait | Queue | Render side | Readout | App path (+ chain 10) | App + output cable | Spread |
|---|---|---|---|---|---|---|---|
| none (shared) | 17.1 | 21.9 | 25.9 | 64.9 | 74.9 | 126.3 | 3.2 |
| exclusive output (2 ms, 16-bit) | 18.1 | 13.8 | 2.8 | 34.6 | 44.6 | 73.9 | 6.1 |
| exclusive mic (3.33 ms, 16-bit) | 0.8 + 6.7 | 22.6 | 16.1 | 46.1 | 56.1 | 107.9 | 1.3 |
| both exclusive | 0.8 + 6.7 | 14.1 | 3.2 | 24.8 | 34.8 | 63.7 | 1.3 |
| both + adaptive (target 14 to 6.8 ms in 169 s) | 0.8 + 6.7 | 6.8 | 3.8 | 18.1 | 28.1 | 52.0 | 1.2 |

- Exclusive output removes the shared engine's render side (26 to 3 ms) and the output cable gets faster too: app + output
  cable fell 52 ms against the readout's 30.
- The exclusive mic delivers every 3.33 ms with no bursts (mic delivery 0.8 ms; the wait is the block filling), and the
  spread between sweeps fell to about 1 ms.
- Glitches: none. `quality --test noise` with both exclusive (30 s) and with all three (60 s, after the target came
  down): 0 mic glitches, 0 underruns, 0 stalls; the noise filter's figures unchanged (-25 to -27 dB in pauses, speech
  -0.3 to -0.4 dB). `quality --test echo` at 25 ms with both exclusive: a median 54.5 dB a far-only turn, no dropouts.
- The trade-offs: exclusive mode locks the endpoint (fine for the output cable, which only the app plays into; with the
  mic, other apps can't open it directly), 16-bit only on VB-CABLE, and a fresher mic needs a longer reference lead (18.3
  ms with the exclusive mic against 12-14 shared), which raises the shortest echo AEC3 can cancel by about as much (#10).
  The adaptive target trades the spare block for at most three extra underruns a run on rare 10-15 ms hiccups.

**Now the defaults** (the owner, 2026-11-02): "By default apply the lowest processing default (exclusives, adaptive queues)
etc. We should however keep in mind that some users may want to toggle it off for recording streams etc. Though as long as
the final output is not exclusive that shouldn't be a problem most of the time." The final output, the cable's recording
side that Discord or OBS read, stays shared; only our render into the cable and our mic capture are exclusive. Built the
same day:
- `IoConfig`'s three default to on; a settings file or engine config without them gets them on, one that saved them off
  keeps them off (e074ff7's window wrote all three as `false`, so a `settings.json` it saved keeps them off until the
  window's switches turn them on). `--no-exclusive-output`, `--no-exclusive-mic`, `--no-adaptive-output` turn one off; the
  plain flags turn one back on over a config; `--help` says what each costs and when to turn it off (recording the raw mic
  in another app; a device that misbehaves in exclusive mode; a recording that must have no glitch).
- The window: three switches in Diagnostics > Latency, each with a line on what it does and costs (gui.md, section 7).
- A refusal is ordinary now: a note (`EngineStatus::notes`), informational in the window, `note:` in `run`, with the stream,
  why, the cost (20-30 ms output, 10-20 mic, from the table above), the fix, and where to turn it off (the window's switch,
  the CLI's flag; engine.md, "Exclusive mode"). A format check that takes nothing leaves the initialise to say why, so "in
  use" and "not allowed" aren't reported as "no format".
- Ours, not the owner's (a review's finding): never the output exclusive on Windows' default playback device (the speakers
  picked by mistake, or CABLE Input left the default): held exclusively, no other app could play sound. It runs shared
  there, its warning says so, and a change of default to or from the output restarts the streams.
- Two copies on the same devices: the window and a CLI `run`/`latency`/`quality` on the same mic or cable can't both run
  now (the second's shared open is refused, `AUDCLNT_E_DEVICE_IN_USE`; its start error names another copy of the filter as
  the likely holder). Stop the window's filter before a lab run on its devices, and before `latency --cable-only` on a
  cable the window holds.
- `latency` and `quality` measure what the product does by default, at once: the adaptive target is then at its fixed
  start (14 ms with the exclusive output), which they say before measuring; `--settle` waits for it (up to 308 s), as they
  did with `--adaptive-output` before. Their conditions give the target at the test's end, neutrally ("at the fixed
  target", or "down from" it), as a strike or a timed-out `--settle` reads the same as a run's first two minutes. The
  18.1 ms row above is the settled one; an unsettled run should read about the "both exclusive" row's 24.8.
- The echo test's default delay (25 ms) is over the exclusive mic's floor (about 20 ms, #10).
- The original `latency --cable-only` measurements used shared playback and capture. The 2026-11-30 measurements above
  use `--exclusive-probe-frames N` to match the full `--mode virtual` run's playback conditions.

**The latency options** (built 2026-11-01, each opt-in then so a live A/B could compare them; engine.md, "Exclusive mode"
and "The output target"). What each should take off the cables' readout of 64 ms (mic 16.4 + wait 0 + queue 22.2 + render
25.7), by the event simulations and the design; the live runs will say:

| Option | Mic + wait | Output queue | Render side | Readout | What it cuts |
|---|---|---|---|---|---|
| none (today) | 16.4 | 22.2 | 25.7 | 64 | |
| `--exclusive-output` (2 ms, 16-bit) | 16.4 | 14 | 3 + the cable's own | 33-43 | the target's period (10 → 2 ms: 8 ms), and the render side's engine pass: 23 ms if the 20 ms over the half period is all the engine's, 13 if half is VB-CABLE's |
| `--exclusive-mic` (3.33 ms) | 10.5-16 | 22.2 | 25.7 | 58-64 | the mic's bursts (6 ms), if they're VB-CABLE's schedule beating against the engine's pass; nothing if the cable bursts by itself |
| `--adaptive-output` (shared) | 16.4 | 18-19 | 25.7 | 60-61 | the spare block, as far as the bursts allow (they need 5-6 ms over a 12 ms floor), after its 2-minute window and a walk down of up to a minute |
| all three, steady delivery | 10.5 | 5-6 | 3 + the cable's own | 19-29 | up to 45 ms |

- The budget shows each cut where it lands: the queue's mean is the target (14 ms exclusive, the adaptive one where it
  settled); the exclusive render side is the device's two buffers (1.5 periods: 3 ms at 2 ms) plus what VB-CABLE holds past
  its clock; with the exclusive mic, mic delivery reads about 3.6 ms and the wait about 6.7 (a block's first sample comes
  with its 3.33 ms packet and waits for the other two).
- The adaptive target takes four minutes to move (a window, and a second, its trial, to confirm it) and then walks down
  (a tenth of the way a second, at most 0.5 ms: a step drove the queue 1.4 ms under the new target for 10 s, under the
  floor in exclusive mode), so `latency --settle` and `quality --settle` wait for it to settle (up to 308 s) before they
  measure; in a shorter run it is the fixed one.
  Its floor is a whole period + the margin (12 ms shared, 4 ms exclusive), the design's reasoning rather than the
  simulation's half period, plus 1 ms of headroom over the largest dip in two minutes; it never goes over the fixed
  target.
- **What the adaptive target costs:** below the fixed target, a rare hiccup of 10-15 ms that the spare block covered (a
  missed wake) runs the device dry: a glitch. In the event simulations, with the event after the target has come down,
  a wake 15 ms late did so in half the phases and drifts tried, and one 10 ms late at the worst phase. An underrun under
  the fixed target is a strike: back to the fixed target at once, held there by the need it showed for 10 minutes (20
  after a second strike), and fixed for the run after a third, so a run has at most three underruns more than with the
  fixed target. Without that memory hiccups rarer than the two-minute window came back each time (a wake 15 ms late every
  150 s: 7 underruns in 1000 s, none with the fixed target); with it, three in 50 minutes and none after. The live runs
  should watch the output underruns over a long `run` (and the target in its status line jumping back to 22 or 14 ms).
- The chain's 9-10 ms comes on top of all of these; the cable's own transit (52-62 ms, cable-only) isn't in the readout,
  and the latency test's "app + output cable" says whether exclusive mode changes it.

## Soak runs (built 2026-11-02)
`run --seconds N` (up to a day) stops after N seconds and, like any `run`, ends with a summary of the whole run (app.md):
the dropouts (and the reference's after its first 5 s), the output's events, the readout (the seconds' medians, and their
p95s with the worst second), the budget's means and the median second's p95s, the drift, the output target, clipped seconds
and real-time heap allocations. After the loop it waits for one more once-a-second publication (up to 1.5 s,
`Telemetry::publishes`) and counts it, so an event in the final second isn't lost. Exit 6 when it wasn't clean (mic glitches
or stalls, output underruns or coarse drops, a fault, or a real-time heap allocation), 3 when Ctrl+C cut it short, else 0: a
30-60 minute soak reads as one result. Only with `--seconds`: a run without it exits 0 whatever its summary says (ours: an
interactive run isn't a test, and the adaptive target allows up to three underruns a run). The latency p95 is the seconds'
p95s (their median and the worst), not one over every block, which would need a per-block histogram in the engine.

## Soak (2026-11-02)
`run --mic "CABLE-A Output" --output "CABLE Input" --aec --reference "CABLE-B Input" --seconds 1800` on the dev VM's cables,
the defaults (exclusive mic and output, the adaptive target), a silent mic (nothing played into cable A), the engine-track
build (bf5534e). The log is `Downloads\nf-scratch\soak-1.txt` (outside the repo). Exit 6: it glitched once.
- **Latency:** readout 20.4 ms median (the seconds' medians 18.7-28.0; the worst, 28.3 ms, at 137 s, just after the
  underrun below), p95 20.7; budget 0.8 + 6.8 + 8.9 + 5.5 = 22.0 ms, the chain's 19.0 on top: 40.9 ms. CPU about 100 us
  a block; 0 real-time heap allocations; 0 mic glitches or stalls.
- **One output underrun, at about 122 s:** the adaptive target's first walk down (14 to 9.9 ms in 9 s, heading for about
  6.8) went under what the cable needed. The strike put it back to 14 ms; it walked down again from 233 s, held at 10.9
  from 270 s, and came down to 6.8 by 751 s, with no underrun in the 17 minutes after. As designed (at most three strikes),
  but a slower first walk, or one that stops at the measured need plus more than 1 ms, would avoid it. Built: the trial
  below (first as two stages). What ran the cable dry isn't known (the run kept no chain recording): the queue was at 10.6 ms against
  the 9.9 target, so a block about 8 ms or more late, or a late answer to the exclusive output's event; the render side
  read 2 ms (a period) higher for the rest of the run after it, which a stale period not counted in the device stream's
  index would do. A soak with the chain recorder armed would say.
- **The reference** (cable B's loopback, carrying only the keep-alive's silence): 171 short takes after the first 5 s, in
  three bursts (about 66 by 19 min, 113 by 23.5 min, 175 by 26 min) and 2 jumps (one before 19 min, one at 26 min). Each
  jump makes AEC3 reconverge for 5-10 s. Cable B's loopback hiccupping, as in #10's traces; real speakers to compare.
- **Unexplained:** the output drift reading climbed from about 0 to +98 ppm over the last 30 s of the run, with the latency
  unchanged. Check in the next soak whether it's real (VB-CABLE changing rate) or the reading.

## The first lowering after a trial (built 2026-11-02, ours)
`out_target.rs` ("Two windows before the first lowering"; engine.md, "The output target"). Until proven (the run's start,
and after a strike), a window that would lower the target starts a trial instead: the target holds where it is (the
fixed target) for a second window, and comes down only if that one passes without an underrun and allows it too, on its
own need; a trial whose window doesn't allow it has failed, and the next window that allows one starts another. Proven,
each lowering goes at once. The end point is the same, a window later: in the soak's case 14 ms to 240 s, 6.8 by about
290 s instead of 165. `latency --settle` and `quality --settle` wait past the trial (it's published,
`output_target_on_trial`), up to 308 s instead of 188.
- **First built as two stages** (the same day, replaced after review): the first lowering stopped halfway and held there
  for the second window. The verifier's sweep and ours showed it no safer than the soak needed: the soak ran dry with its
  queue at 10.6 ms, on a block 8 ms or more late (about 10 in the simulations, a missed wake), and held halfway
  (10.1-10.4 ms), or at a period + a block (12 ms, tried next), the target ran short with a block 10 ms late (a block more
  than a block late, with the fill under a period, is a deficit: zeros), where the fixed target rode out 13.5. A first
  lowering under 2 ms also went at once and counted as proven, so the next, however big, skipped the halfway stop.
- **Simulated** (`pipeline/tests/exclusive.rs`, `the_first_lowering_waits_for_a_second_window`; the soak's conditions,
  both exclusive, 160-frame packets up to 1.8 ms late): the trial and the old single stage end at 6.8 ms within the jitter
  their windows saw, nothing underrunning. A block 11 ms late at 129 s (the single stage 9 s into its walk, at 9.7 ms, as
  the soak's was at 9.9) runs the single stage dry, a strike back to 14 ms for ten minutes; the trial, at 14 ms, rides it
  out and fails on it, another trial passes once it has left the window, and the target ends within 0.3 ms of the same
  point. A block 13 ms late at 180 s, mid-trial, is ridden out too. On a 5 ms shared device (`budget.rs`,
  `an_underrun_raises_the_adaptive_target_at_once`) a wake 13 ms late at 200 s runs the single stage's lowered target dry
  and not the trial; it ends at the single stage's end point. A wake 15 ms late every 150 s (`events.rs`,
  `rare_hiccups_cost_the_adaptive_target_at_most_three_underruns`) fails every trial: no underrun in 50 minutes, where the
  single stage struck three times.
- **What the trial covers** (swept by hand, the same conditions, a block late by X on top of its jitter): at 129, 150, 180
  and 230 s up to 13.5 ms (14 ran it dry at 150 and 230); the single stage 9 s into its walk up to 10.5 (11 ran it dry).
  A hiccup rarer than the two windows, coming after them, is the strikes' business as before; one larger than the fixed
  target covers runs it dry either way.
- **The traces** in `%LOCALAPPDATA%\noise-filter\traces` (the cables' shared mic and loopback, 20-30 s each), the mic's
  delivery looped to 330 s on a shared 10 ms device (`timeline.rs`, ignored `traces_and_the_adaptive_target`, which
  prints): needs of 3.4-6.9 ms; the single stage settles at 16.7-20.0 ms by 180 s, the trial at 16.4-19.9 by 300 s, and
  neither underruns. They hold no hiccup the first window misses, so they show the end point kept, not the underrun
  avoided; the exclusive mic's delivery (the soak's case) is the simulation's above.
- **For the live check:** a 30-minute soak on the cables, the defaults. Expect the target at 14 ms to 240 s, then 6.8 by
  about 290 s, and no underrun in the first four minutes. With the chain recorder armed (`quality --save`, or a recorder
  in a longer run) an underrun would show what ran dry. The cost to check against: 7 ms more latency for minutes 2 to 4
  than the single stage had.

## Soak 2 (2026-11-02, the engine fixes, b53a965)
The same command and conditions as the first soak; the log is `Downloads\nf-scratch\soak-2.txt`. Exit 6.
- **The new first walk works:** the target held at 14 ms in its trial until about 344 s, walked to 6.9 by about 390 s,
  and nothing underran during or after it.
- **The exclusive mic was perfectly steady:** 180,100 wakes of one block each, none of two or more.
- **One output underrun anyway, at about 110 s, at the fixed 14 ms target** (before any lowering): a hiccup bigger than
  the fixed target covers. The first soak's underrun was at about 122 s, 9 s into its first walk, so it may have been the
  same kind of event rather than the walk. Two soaks, both near the two-minute mark: suspicious, not yet explained.
  (Times are from the count of status lines, which skips a second now and then: 1734 lines for 1801 s.)
- **The reference had 1,109 short takes** (the first soak 171), mostly from about 92 s to 595 s and again at about
  1234-1251 s, and 2 jumps: cable B's loopback, carrying only the keep-alive's silence, misbehaving for minutes at a time.
- **Latency:** readout 20.1 ms median, p95 20.6; app path 40.3 ms with AEC3 and RNNoise. 0 real-time heap allocations.
- **The output drift reading** again read high at the end (+69.6 ppm; the first soak +97.9), with the latency steady.
- **Next:** a flight recorder (the last seconds of per-block facts kept in memory and written out when an underrun or a
  reference jump happens), so a soak or a user's run shows what ran dry.

## The flight recorder (built 2026-11-03, ours)
For the soaks' unexplained underruns (both near two minutes, the second at the fixed 14 ms target) and the second soak's
reference trouble: `run --flight [DIR]` keeps the last 10 s of every block's facts and writes them out, 3 s after, when
something goes wrong (engine.md, "The flight recorder"; app.md, "The flight recorder"). What it adds over the chain recorder:
- **It follows the engine** across its restarts (a ring a run) and keeps recording after each dump; memory bounded at
  0.4 MB (4.6 MB more with `--flight-audio`'s 5 s of audio). On the audio thread it costs the chain recorder's copy a block.
- **The thread's own facts** a block (`ThreadFacts`, now in `chain_blocks.csv` too): the wake that processed it, the longest
  gap between wakes before it, the wakes (and those the exclusive output's event made) and stalls since the block before,
  the mic's glitches, the block's own time, a model's misses. With the mic's delivery and the output's padding and fill
  they tell a held-up thread from a device that stopped delivering from an output that ran dry; `summary.txt` reads the
  window that way (a heuristic, said so) and gives the facts around the trigger in words. That takes the exclusive output
  (the soaks' setup): with a shared one the thread wakes on the mic's events alone, and a held thread and a mic's driver
  that held its packets back look the same; the reading says so rather than blame either.
- **Triggers:** an output underrun, deficit or coarse drop; a mic stall, glitch, skip or overflow; a wake 40 ms late or a
  block of 5 ms (after the run's first second); the reference's jump, a burst of short takes (5 in a second) or its loss
  (after its start-up); a model miss; a fault. Triggers within half a second share a dump (the most serious leads it);
  another kind's in a post-roll gets its own. At most one dump a minute and 3 in all for each kind, 20 a run, so the
  reference's minutes of short takes (soak 2: from 92 s to 595 s, and at 1234 s) can't crowd out the underrun at 110 s or
  one later; the newest 20 kept in the folder.
- **Fixed with it (review, 2026-11-03):** a stall now needs a wake with nothing from the mic. With the exclusive output the
  wait reports the output's event first, so a thread held up past 100 ms counted a stall although the mic's packets were
  waiting: telemetry's stall count (a soak's exit 6) and the reading both blamed the mic. A dump is now cut as its
  post-roll's last block comes in, whatever the drain's batches (a starved drain had shortened the pre-roll). The run's
  first mic packet is no glitch, though many drivers flag it discontinuous (unverified on real mics; the cables don't).
- **Tested** with the fake devices (`pipeline/tests/flight.rs`, the loop's waits simulated: a 150 ms mic stall at 20 s
  makes one dump, its window the 10 s before and 3 s after, read as the mic stopping; a thread held 120 ms with the
  exclusive output, no stall and read as the thread; a mic held back 60 ms with it, the mic; with a shared output a held
  thread and a held-back mic read the same), and the core's and the threads' own tests (flight.rs, soak 2's shape among
  them).
- **For the next soak** (the same conditions as soaks 1 and 2):
  `noise-filter-cli run --mic "CABLE-A Output" --output "CABLE Input" --aec --reference "CABLE-B Input" --seconds 1800
  --flight C:\Users\Administrator\Downloads\nf-scratch\flight-soak-3`. Each dump is noted in the log as it's written
  (`flight: ...`), and the summary lists them; each folder's `summary.txt` says what triggered and what the facts around
  it show. Expect a dump for the reference's first burst of short takes and one for any underrun; `--flight-audio` adds the
  WAVs (the mic is silent in these soaks, so they say little).

## Soak 3 (2026-11-03, the flight recorder, e6a2624)
The same command and conditions with `--flight`; the log is `Downloads\nf-scratch\soak-3.txt`, the dumps in
`Downloads\nf-scratch\flight-soak-3`. Exit 6: one output underrun, at 128 s.
- **All three soaks had their one underrun near two minutes:** 122, 110 and 128 s.
- **The flight recorder's dump says it isn't the app.** At block 12802 the audio thread woke every 3.0 ms (the longest gap
  in the 200 ms before 3.1 ms, no wait timed out, the slowest block 100 us), the mic was on time (its block 0.9 ms old),
  and the output queue was full (padding 649 samples, 13.5 ms; the fill 14.5 ms against the 14 ms target). What moved was
  the output device's own clock: 343 frames in 9.1 ms (37.5 a ms against 48), then 428 in 10.1 ms, about 3 ms held back;
  the readout stepped from 23.5 to 26.7 ms and stayed. So VB-CABLE's render side re-syncs (its clock stalls about 3 ms)
  about two minutes after the stream opens, as the cables' 11 ms steps elsewhere (#9) suggest. Real hardware should not do
  this; our own driver (#19) won't.
- **A counting quirk, found and fixed (4f30e5e):** that block counted an output underrun with `out_silence` 0. Our bug:
  stream.rs's `Output` wrapper forwarded `take_underruns` to the exclusive sink but not `take_silence`, whose default was
  0, so live the silence an exclusive underrun played never reached the counters or the CSV (the tests used the sink
  directly). Both are forwarded now, and neither has a default, so a sink or wrapper that leaves one out won't compile.
  The underrun itself was most likely the exclusive output's late-answer rule counting stale periods when VB-CABLE's clock
  stepped. The owner's call (2026-11-03): no engine changes for VB-CABLE's own quirks, since the goal is our own driver.
  A 3-minute check run after the fix was clean (the two-minute step didn't come), so the silence report is still to be
  seen live.
- **The echo reference:** three more dumps (bursts of short takes at 642 and 1053 s, a timeline jump at 1708 s), each with
  the audio thread and the mic on time: cable B's loopback delivering late. 137 short takes and 3 jumps over the run.
- **Otherwise:** readout 20.2 ms median, p95 20.6; app path 40.3 ms; 180,001 wakes of one block; 0 real-time heap
  allocations; the output drift reading ended at -0.7 ppm (not high this time).

## Real hardware: what of VB-CABLE's behaviour comes back (2026-11-03)
The owner asked whether the quirks the soaks showed would come back on real hardware or in our own driver, and so need
handling. Our reading (the owner's go for items 2 and 3, 2026-11-03):
- **Bursty delivery** (packets in twos and threes): real on USB and Bluetooth devices; the adaptive target handles it.
- **A clock that stalls or steps:** real (USB clock recovery, a driver re-syncing). What it broke was our rule, not the
  audio: the late-answer check extrapolated a stalled reading past everything handed. Fixed (item 2(a), 3ca7d3f): past
  2 periods since the last answer the gap proves it late; between 1.5 and 2 only the position the device reported can.
  Late answers are counted apart (`output_late_answers`, chain_blocks.csv's `out_late`, the report's "a late answer")
  and don't raise the adaptive target, which a deeper queue can't help.
- **Late answers of our own:** real on any PC whose drivers hold the CPU past a 2 ms period (DPC latency; MMCSS can't
  preempt a DPC). Item 2(b), the exclusive period guard (engine.md, "Exclusive mode"): three missed deadlines in ten
  minutes of one run (late answers on the output, capture glitches on the exclusive mic; not in the run's first 5 s) step
  that stream up a period by one restart (2, 2.5, 3.33, 5, 10 ms, then shared mode), remembered by endpoint for the
  process, with a note naming LatencyMon. Why these numbers: one click is a one-off to put up with, three in ten minutes
  is a PC that will keep doing it; per run, so a restart starts clean; for the process, not saved, so a fixed driver or
  another PC isn't held back. Not done: stepping back down later (each try would cost clicks and a restart). The
  thresholds are ours, to set on real hardware.
- **Loopback hiccups and the echo floor:** a real risk with any speakers. Item 3 was two parts:
  - (a) The speakers' keep-alive at IAudioClient3's smallest shared period, for shorter loopback packets and so a
    shorter lead. Dropped on a closer look (ours, 2026-11-03): the speakers' engine period sets their own output path
    as well as the loopback's packets, so a smaller one brings the echo sooner by about as much as it brings the
    reference sooner, and the margin AEC3 needs doesn't reliably grow (by how Windows stamps loopback packets it could
    shrink). It would also switch every app on the speakers to the small period (CPU, power, and glitches on a PC with
    bad DPC latency), and the rig can't tell (its echo delay is synthetic).
  - (b) A mic wait only when the echo path is shorter than the lead: the echo-path guard (TODO 10's detail; engine.md),
    built 2026-11-03. It measures rather than predicts, so it holds whatever the stamps mean. Live on the cables
    (2026-11-04) a 5 ms echo's far-only turns went from 22 to 59 dB at a 20 ms wait, a 10 ms echo's to 59 dB at 10 ms.

## Short packet path (2026-11-20)

The owner chose option B for a future implementation. With echo cancellation and the noise filter both off, processing
each 160-frame mic packet as it arrives would save 6.67 ms of block fill. Enabling the noise filter would switch to
480-frame blocks and keep the streams open for the rest of the run. Implementation is deferred. The estimate is
950-1050 changed lines for B, or 750-850 for the stream restart in option A. [Design and estimate](../dev/short-packet-path.md)

## Precedents
- **RTL Utility 1.0.13:** free; a train of narrow impulses plus correlation. Its guide warns WASAPI
  shared-mode results are often invalid from its CLI.
- **OboeTester:** the coded-pulse design above.
- **jack_delay:** tone phases, ~1/1000-sample accuracy, linear paths only.
- **WebRTC's ADM loopback test:** one impulse per second, ms resolution.

## Output
- **Into #14's scorecard:** latency (median, p95, spread), CPU p50/p99, dropouts, plus the
  conditions (engine period, RAW, cable settings).
- **Saved per device pair,** so tuning (periods, drift target, floor, gate) has a baseline.
