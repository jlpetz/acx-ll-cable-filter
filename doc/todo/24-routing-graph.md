# TODO 24: a routing graph (groundwork for a mixer)

## Working implementation on the development box, 2026-11-27

`llcable-routing` processes the frames delivered in each capture packet. `llcable-audio` captures each selected endpoint once and feeds independent direct rings. A separately clocked playback destination has a bounded queue and its own worker. The legacy voice application also uses the shared Windows conversion and scheduling code. The [build and quick start](../../README.md) covers both windows and the independent SDK client.

With one virtual stereo source, two recording clients verified 236,703 consecutive frames at unity and 236,575 at quarter gain after joining, with every checked sample exact. A separate two-input test played distinct tones into each input and checked all four tones in each output recording. With direct and external playback enabled together, all 283,775 direct frames matched. The Windows shared playback branch through VB-CABLE matched 275,918 of 275,950 frames at quarter gain. These checks exercise identity, channel preservation and gain. They do not measure acoustic or end-to-end latency.

The driver's first pass after a fresh reader joins discards pre-existing ring contents and can deliver a packet of silence. The live runtime reports startup silence and subsequent underruns separately. The passive panel shows the raw cumulative counters.

The release mixer passed a separate check through its WinUI controls. All three cable-only sweeps matched on A.
A player then sent 600 Hz on the left and 1 kHz on the right into A. With a −12 dB destination stage on B, an
independent WASAPI recorder measured 0.08038 left and 0.04019 right, the expected amplitudes for inputs of 0.32
and 0.16. The mixer's stage diagnostics read −9.9 dBFS in and −21.9 dBFS out. Both feeds were idle after Stop.

On the recorded speech-and-fan fixture, RNNoise cut stationary fan level by 47.9 dB and Sonora Moderate by 14.8 dB. The aligned speech projection changed by −0.5 and −3.7 dB respectively. Wall-clock p99 on the dev VM was 39.8 and 9.3 µs per 128-frame callback. The [comparison example](../../crates/llcable-effects/examples/compare_noise.rs) reproduces the procedure. Real speech, double-talk, other noise types and physical-device timing remain important release checks.

### Dry-branch timing on the dev box, 2026-11-29

The [branch probe](../../crates/llcable-audio/examples/branch_probe.rs) wrote a six-second clip to VB-A and recorded the
two native low-latency outputs in separate WASAPI clients. Each of the 288,000 stereo frames encoded its source position.
A separate monitoring bus stamped the router's input before either destination ran. Every 1,009th frame was a timing
marker (286 per clip). The receiving client stamped the whole packet after its read, on the same monotonic host clock.
These are application receipt times. A 128-frame recording packet at 48 kHz spans 2.667 ms.

All runs used 48 kHz, a 128-frame source playback period and 256-frame target fill, a 144-frame source capture period,
128-frame destination readers, and 8,192-frame direct rings with 144-frame starting fill. Arrival times below are in milliseconds.

| Pair, order | B chain | Router input to A median | p99 | Source submission to A median |
| --- | --- | ---: | ---: | ---: |
| 1, first | Empty | 4.524 | 7.053 | 60.779 |
| 1, second | RNNoise | 5.085 | 7.714 | 65.363 |
| 2, first | RNNoise | 6.079 | 8.734 | 66.180 |
| 2, second | Empty | 4.082 | 7.064 | 63.500 |
| 3, first | Empty | 6.099 | 8.698 | 68.254 |
| 3, second | RNNoise | 5.607 | 8.675 | 72.318 |

A delivered all 1,728,000 stereo frames bit-exact and in order. Dry B matched every frame in each of its three runs.
Wet B delivered nonzero finite dual-mono output. Neither destination reported steady-state underruns or ring drops.
The paired router-input-to-A median changes with B wet were +0.561, +1.997 and −0.492 ms. The largest individual A
receipt was 9.215 ms. The measurements show no additional 10 ms hop on A. Each session started its readers independently,
so these paired differences also include packet phase. The source-submission column includes the VB-A playback and capture path.

In a second test, one running session kept both readers, the source and the direct rings open. It alternated B between an
empty chain and RNNoise five times. Each two-second window began 300 ms after the change and contained 95 timing markers.

| Pair | Router input to A median, dry / wet (ms) | p99, dry / wet (ms) | Source submission to A median, dry / wet (ms) |
| --- | ---: | ---: | ---: |
| 1 | 5.068 / 5.588 | 8.105 / 8.587 | 63.975 / 64.004 |
| 2 | 6.092 / 5.592 | 7.646 / 8.147 | 63.974 / 63.934 |
| 3 | 5.069 / 5.091 | 7.577 / 7.684 | 64.035 / 63.897 |

With the same readers, the paired wet-minus-dry median changes from router input to A were +0.520, −0.500 and +0.022 ms.
A reproduced all 687,744 source frames in sequence, including all five transitions. Its 682 marker arrivals peaked at
8.587 ms from router input. B reproduced the exact stereo code in the three dry windows and delivered active, finite dual
mono in each wet window. These packet-level figures are specific to the virtual endpoints and scheduling on the dev box.

### Continuity through a destination edit and device cycle, 2026-11-29

The same probe kept the source, dry A route and A recorder running while releasing B, changing its send gain from 0.25 to
0.5, and resuming it. It then disabled B's Windows devnode, observed B go offline, re-enabled it and waited for automatic
reattachment. A received all 219,136 source frames bit-exact and consecutive, including the device cycle. Its driver attach
count stayed at 12. B's recording contained 38,256 exact frames at gain 0.25 before the edit, 38,528 silent frames while
released, and 38,256 exact frames at gain 0.5 in each of the post-resume and post-reattachment samples.

### Adding and removing destinations during playback, 2026-11-29

The release engine started with only A configured. During a coded stereo clip it added B before A in the output list
and added an independent WASAPI playback device. It changed the playback gain, then removed both new destinations.
A received all 201,216 submitted frames in sequence and bit-exact, including the changes. Its driver attachment count
stayed at 17. B received 38,400 exact quarter-gain frames in the sample window. Both new destinations recorded silence
before addition and after removal. Switching the external sink from unity to quarter gain produced left/right mean
ratios of 0.253 and 0.261 on the same device. A preceding deliberately invalid playback selection released its tentative
B attachment and left A running. In a separate run with B continuous and A joining, B received all 154,880 frames
bit-exact and its attachment count stayed at 9. These were 128-frame virtual cable readers on the dev VM.

The mixer's Wiring controls were also tested against the installed cables with an isolated settings profile. Starting
audio, applying the addition and removal of B, then stopping audio produced one attachment and one release per cable.
A kept its original attachment through both edits.

A source rack can publish an intermediate stage to a new subscriber while its existing consumers keep their DSP history.
An offline test added and removed a subscriber between Sonora AEC3 and RNNoise mid-hop. The full-chain audio matched an
uninterrupted reference sample-for-sample, and the intermediate audio matched a separate AEC-only reference. A real-time
allocation test covered the tapped pair from its first packet. Both branches use the same 480-frame adapter for those
running stages.

**Extending a running source chain, 2026-11-29.** A subscribed after AEC3. During a partially filled block, the mixer
appended RNNoise and added B after it. GCC-PHAT measured speech arrival through the actual mixer plan and packet
processor at 48 kHz. Before the fix B lagged the input by 1,869.99 frames after the edit, versus 1,390.02 frames on
a cold start. Both now measure 1,390.02 frames (28.96 ms). All 96,000 stereo frames on A were bit-identical to the
uninterrupted reference, including the edit. The measurement uses deterministic input and excludes Windows endpoint
scheduling. B was measured after its new denoiser had half a second to settle.

The new model joins the existing source chain's 480-frame adapter. AEC keeps its learned state, partially filled
input and position in the current block. The newly added model starts with fresh state. Per-send and per-output
effects keep their separate racks. Removing the last subscriber from a tail stops its processing. A retired model's
memory, and an idle CLAP helper if present, can remain until the rack is released.

### Receiving another app's playback on a cable, 2026-11-29

The release probe played a different code on each stereo channel into `LLCable-A In`. The production mixer session
subscribed to A's WASAPI playback monitor and wrote directly to B's ring with no audio processing. An independent
recorder on `LLCable-B Out` read 128-frame packets. The probe also recorded `LLCable-A Out` to check that playback
actually reached the source cable. The player started before the mixer and sent one second of silence before the clip.
Each coded marker was timestamped after the player submitted its packet, when the mixer saw it and when the B recorder
read it, all against the same host clock. The test covers packet delivery on the dev VM.

| Shared playback at A In (three starts) | Player to mixer p50 | Mixer to B recorder p50 | Player to B recorder p50 | Player to B recorder p99 |
| --- | ---: | ---: | ---: | ---: |
| Default period (480 frames), 960-frame playback target | 19.84–19.90 ms | 14.22–15.69 ms | 34.17–35.59 ms | 39.81–41.60 ms |

All 864,000 frames reached B bit-exact and consecutive, including both clip edges. All 858 markers arrived in
480-frame monitor packets. Input gaps, ring drops and steady underruns were zero in all three runs. The ring counted
128–512 silent frames while starting the reader before the clip. The component medians above were measured separately.

**Open compatibility finding.** At the 128-frame shared playback minimum (`IAudioClient3`, 256-frame playback target),
A's recording output received all 288,000 expected frames. The simultaneous Windows playback monitor delivered only
silence to the mixer and B. No timing can be assigned to those missing samples. The session kept processing and the
transport reported zero losses. With the same `IAudioClient3` player explicitly requesting the 480-frame default,
a separate control run delivered all 96,000 frames to B. Trying the monitor in the native mix format, changing stream
start order or requesting a small period on the silent keepalive did not restore small-period playback. With no
keepalive, A Out still received the signal and the monitor supplied no packets. These observations don't establish
which Windows component separates the two streams.

**Workaround verified on standalone A.** In the mixer, select `LLCable-A Out` as the source feeding B, then play to
`LLCable-A In` at the 128-frame shared minimum. The mixer read the driver's playback-to-recording loopback in
128-frame packets. B received all 864,000 coded stereo frames across three starts, with zero gaps, repeats, ring drops
or steady underruns. All three readers counted 128 silent frames during startup before the clip. Across the three starts
the player-to-recorder median was 16.37–19.33 ms and p99 was 17.37–19.88 ms (858 markers). These timings include
the low-period player's 256-frame target fill. Keep A standalone for this route: if an app feeds A's ring, A Out
receives that feed.

On a later start the mixer counted 128 startup frames and 128 run underrun frames. B's driver retained one event
covering all 256 frames at ring position `[0,0)`. Both silent packets preceded the producer's first publication.
The mixer sampled the startup counter before publishing and learned of the second miss at the next callback.
It now publishes the prime and first source packet together. A delayed counter increase observed while the reader
is still short of that first publication's end can only be startup silence. At or beyond the boundary, an ambiguous
increase counts as a run underrun. The raw cable counters and the one-packet prime retain their original meaning.
The probe checks coded samples even when the transport reports an underrun. With engineering access it correlates
each driver event's ring position and time to input wakes, first recorder receipt and routed clip markers.
Across 12 subsequent starts, B received all 1,728,000 stereo frames and 1,716 markers, with no source gaps, ring
drops, run underruns or unexpected audio. Each initial driver event covered 128 frames at `[0,0)`.
Per-run player-to-recorder p50 was 15.50–17.38 ms and p99 was 17.30–19.45 ms. A deterministic reader model
checks the rarer delayed startup update as well as real starvation at and beyond the first publication's end.

The driver's plain playback-to-recording path and the Windows playback monitor are different sources. A Out can
carry A's app feed while something else plays into A In. This motivated reading A In directly in the driver.
Windows documents the loopback flag on ordinary shared capture and lists only `EVENTCALLBACK` for
`InitializeSharedAudioStream`. [WASAPI loopback](https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording),
[IAudioClient3 flags](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudioclient3-initializesharedaudiostream).

### Direct per-cable render tap, 2026-11-29

The SDK reads the finalized playback packets directly from each cable. A separate writer fed A Out a continuous,
distinct stereo signal throughout these tests. B subscribed to A In through the production mixer session. B received
all **1,152,000 coded stereo frames** across four starts per playback period, including both clip edges. A's recorder
kept its own feed. There were zero input gaps, ring drops or active underruns. The B reader initially consumed
128–512 silent frames before the first publication. Those startup frames are counted separately.

| Shared player at A In | Player submission to mixer p50 | Player submission to B recorder p50 | Player submission to B recorder p99 |
| --- | ---: | ---: | ---: |
| 128 frames, 256-frame playback target | 12.73–12.78 ms | 16.31–17.34 ms | 17.33–18.01 ms |
| 480 frames, 960-frame playback target | 40.06–40.18 ms | 56.35–56.82 ms | 61.64–62.21 ms |

Times are host receipt measurements on virtual devices under Driver Verifier. A control with the Windows shared
monitor delivered a 480-frame player in 34.52 ms median. It delivered silence for the 128-frame player while A Out
independently received all 144,000 frames. The monitor observes the shared Windows mix earlier. The tap waits for
playback packets to retire because ACX can replace a previously submitted packet. The two sources are selectable.

Two shared players on A produced the expected stereo sum at B, including either player alone and silence after
both stopped. Pause and end of stream now publish the last valid frames and notify readers promptly. When a tap
clocks the graph by itself, the mixer uses packet events during playback and a local clock during silence. If a
tap is the first of multiple inputs, a steady 128-frame graph clock keeps one player's start and stop from changing
the pace of its siblings. Independent physical sources keep their clock compensation. On two cables, B remained
audible across A's transitions. A second test compared every frame of the continuing B signal across six starts.
All **864,000 coded stereo frames** reached the recorder without skips, repeats, changed samples or active underruns.
A separate 30-second run with 128-frame playback delivered all 1,440,000 stereo frames, with 18.47 ms median
and 20.98 ms p99 from player submission to receipt. Both drivers' loss counters stayed flat across A's start and stop.

Exclusive playback passed all four float32/24-in-32 and render-first/capture-first combinations. Each compared
24,000 tapped stereo frames. A held reader received a removal error when B was disabled. After re-enable a new
reader opened on B before the old handle closed. The brokered reader received read-only memory and a wait-only
event. Closing its broker connection revoked the view. A restricted interactive diagnostics handle could not
open the tap on either cable. Live multi-player coverage used ordinary shared apps on a single Windows render pin.

### Aligning effect delays at a merge, 2026-11-29

Each destination saves its **Align effect delays** mode in its mix or preset. The compiler counts the processing delay to each
audible send's selected tap. Direct subscribers to the original signal keep their timing. Shared voice framing counts once,
including for a send that subscribes between two fused stages.
The applied delay in frames and milliseconds comes from the accepted live graph. Automatic displays it beside each adjusted send.
The offline mixer test sums two native denoisers with dry audio. Each of 8,192 stereo frames matched the expected sum on
both cold start and live reconfiguration, including the initial fill. The independent dry output stayed bit-exact.

A new delay line starts with silence while its history fills. Unchanged lines retain their history across live edits. The control
compensates delays declared by effects. Microphone distance, Windows device buffers and clock drift are separate measurements.

**Automatic, Off and On (2026-11-30).** Automatic is the default. If a mic splits into a dry and a processed branch, then the
branches meet again, only the faster copy waits. A music track joining the same mix stays at its own timing. Two copies of the
same upstream mix can also be aligned. A combined mic-and-music send and a separate mic send have different origins, so Automatic
leaves them alone. It uses the routing graph and the effects' reported delays. An unreported difference is left uncompensated.

Off disables compensation at this destination. On aligns all audible sends, including independent sources, to the longest known
effect path. If that calculation is ambiguous, On identifies the bus and tap that need attention. Rust hosts can select a mode
per bus with `Router::new_with_alignment_modes` or `GraphSpec::build_with_alignment_modes`.

The original mixer saved `false` even when the user never touched the switch. Older `false` values and missing settings now load as
Automatic. An older `true` loads as On. New saves record the named mode so an explicit Off survives reopening or loading a preset.

In the live test on installed LLCables A and B, the mixer added AGC2 on one send and started with Automatic. An independent WASAPI
recorder on B received all 19 impulses as sums. Switching to Off while running produced 19 dry/processed pairs exactly 480 frames
(10 ms) apart. Switching to On restored the 19 sums. A preserved all 19 original dry impulses at their original level and spacing.
All four recordings had zero capture gaps and playback underruns. The test uses an isolated mixer profile. Run it with
`cargo test -p llcable-mixer align_an_agc_send -- --ignored --nocapture` on idle virtual cables.

### Running the probes

To reproduce, take the virtual source's recording and matching playback IDs from `noise-filter-cli devices`.
With `$capture` and `$playback` holding those IDs, run the following commands on idle virtual endpoints.
`continuity` temporarily disables and re-enables the virtual Windows device labelled B. `destinations` only edits the live
patch. Use two idle virtual cable pairs for its optional WASAPI check: one for the source and another for the external
destination. The duration for `switch`, `continuity` and `destinations` caps the source run. Each stops playback when its checks finish.

```powershell
cargo build --release -p llcable-audio --example branch_probe
& .\target\release\examples\branch_probe.exe monitor A B 6 default
# Returns failure on the affected dev VM when A Out receives the test signal and B receives silence.
& .\target\release\examples\branch_probe.exe monitor A B 6 min
& .\target\release\examples\branch_probe.exe cable-out A B 6 min
foreach ($period in 'min','default') {
    & .\target\release\examples\branch_probe.exe tap A B 6 $period
    if ($LASTEXITCODE) { throw "Tap failed at $period" }
    & .\target\release\examples\branch_probe.exe tap-mix A B 5 $period
    if ($LASTEXITCODE) { throw "Two-player tap failed at $period" }
    & .\target\release\examples\branch_probe.exe tap-pair A B 5 $period
    if ($LASTEXITCODE) { throw "Two-cable mix failed at $period" }
    & .\target\release\examples\branch_probe.exe tap-pair-coded A B 3 $period
    if ($LASTEXITCODE) { throw "Continuing cable lost samples at $period" }
}
& .\target\release\nf-vmic-test.exe formats --tap
foreach ($mode in 'dry','rnnoise','rnnoise','dry','dry','rnnoise') {
    & .\target\release\examples\branch_probe.exe $mode $capture $playback A B 6
    if ($LASTEXITCODE) { throw "Probe failed in $mode" }
}
& .\target\release\examples\branch_probe.exe switch $capture $playback A B 25
if ($LASTEXITCODE) { throw "Live switching probe failed" }
cargo build --release -p nf-vmic --bin acx-ll-cable
& .\target\release\examples\branch_probe.exe continuity $capture $playback A B 60 .\target\release\acx-ll-cable.exe
& .\target\release\examples\branch_probe.exe destinations $capture $playback A B 20
# Include a WASAPI output. $externalPlayback and $externalCapture are the playback and recording ends of the other virtual pair.
& .\target\release\examples\branch_probe.exe destinations $capture $playback A B 20 $externalPlayback $externalCapture
cargo test -p llcable-mixer apply_wiring_edits_on_installed_cables -- --ignored --nocapture
cargo test -p llcable-mixer adding_rnnoise_after_running_aec -- --nocapture
```

## The owner's intent (2026-11-26)
"Our app is a low latency driver for an audio cable with pluggable filters that can be added into the input/output
pipeline of the cable. But if I want multiple pipelines off the same feed ..." and, on Voicemeeter (VB-Audio's mixer
for its cables): "You can split the cable at different points or merge and split different channels/cables in the app.
Having a low latency path for that in the driver or user land filters would be a feature I think we eventually want to
add ... I don't want to build a Voice Meter app just yet, but this driver and user component should have the ground work
for it."

The initial scope was driver and engine groundwork. The owner subsequently asked for the destination-focused v2 mixer.
The owner chose mono and stereo for its first routing implementation. The mixer preserves both channels on dry routes.
A mono voice stage downmixes at its input, and its output can feed either channel or both. The legacy single-chain app
still averages the capture channels for its voice processing.

## Why in the app (the owner, 2026-11-26)
One capture feeding every destination lets the physical microphone be opened in exclusive mode, which admits a single
client: several apps opening the mic themselves would force it to shared mode. With VB-CABLE A as the mic on the dev VM (TODO 13), mic delivery was about
0.7 ms exclusive against 17-19 ms shared, app + output cable 38.5-41.0 ms with the defaults against 46.7-49.4 with the mic
shared. Exclusive is the default since 2026-11-02, with the shared fallback for a device that refuses it (some drivers,
Bluetooth hands-free, or Windows' "Allow applications to take exclusive control" turned off). Two costs to show the user:
other apps record from the cables while the app holds the mic, and exclusive mode bypasses the shared Windows audio engine.
Processing in the microphone's own hardware can still apply.

## The model (ours, for the owner and Astra)
A routing graph evaluated block by block on the engine's real-time thread, in topological order:
- **Sources:** a recording endpoint, a cable's playback input through its render tap, or another Windows playback device's WASAPI monitor.
- **Stages:** the filters we have (AEC, the noise models, the gate, a CLAP effect) and any later ones.
- A split gives consumers a read-only view of the same samples in one pass. A branch that changes samples writes into
  preallocated scratch. The split needs no extra audio period. Measure processing time with all intended branches active.
- **Mix (merge):** the sum of several inputs with a gain each. Inputs on one clock mix in the same cycle; each input's
  path latency is known (every node reports its own), and a mix can delay the earlier inputs to align them (optional per
  mix: off for a mic and a separate music feed, on for a dry and a processed copy of one voice).
- **Channel map:** split stereo into two monos, merge monos, route channels across feeds.
- **Sinks:** a cable's app ring (the direct route, lowest latency) or a WASAPI output.

### Routing with no effects

The owner wants routing to work with no effects and to pay only for the processing enabled on each path.
A standalone cable already connects its Windows playback and recording endpoints with the app closed. An app-managed
route should also start with an empty chain. Forward each available packet on a dry branch, preserving its channels.
Schedule effect calls and their buffering only on branches that pass through those effects. A user can explicitly enable
time alignment where branches meet. Device periods, ring headroom and any required clock adaptation still apply.

The mixer's dry-branch acceptance check is recorded above. Empty chains forward each input packet and create no plugin
worker. RNNoise assembles 480-frame hops on its branch. The single-chain app's separate [short-packet path](../dev/short-packet-path.md)
has its own eligibility rules. A loaded CLAP effect's live bypass keeps its worker and delay.

## Clocks (the part that decides latency)
- Our cables use the same QPC time base at the same nominal rate. Each reader starts independently and has its own
  packet size, phase, ring headroom and restart handling. A split needs no extra queue between the app's branches.
  For a mix, identify the source frame positions and account for the processing delay of each input.
- **A device on its own clock** (a USB or Bluetooth mic, real speakers, VB-CABLE) joins through an adapter on its own
  thread: a lock-free queue and drift control (slips or resampling, as the WASAPI output already does, TODO 9). That
  costs it one queue (a period and a margin); only it pays.
- **The graph's clock:** the physical mic's when one is the main input (today), or one of our cables' when the graph
  feeds only our cables; to choose per graph later.

## Heavy nodes
A node too slow for the shared thread (a large model used by one branch) runs on its own worker with a deadline and a
fallback, as the model pipeline and the CLAP host already do (TODO 6, TODO 17), so one slow branch can't hold up the
others.

## Groundwork in the driver (TODO 19)
- **One app ring per cable, a low-latency sink:** built in step 1 (per-cable state; one writer per cable).
- **A render tap per cable:** the driver publishes finalized playback frames into a separate bounded ring while an authorized
  reader is attached. Existing saved mixer selections for LLCable playback use this source. Other playback devices use WASAPI loopback.
- Each direct ring currently carries 48 kHz stereo float32 (`crates/nf-vmic/src/protocol.rs`). It can carry distinct
  left and right samples or the same mono sample on both channels. Surround would require a new ring layout.
- **Mixing stays in user mode:** the driver only moves samples, which keeps it small and the mixer free to change.

## Groundwork in the engine (TODO 19's E1, Astra's)
- E1's fan-out is built as a small graph core (nodes, edges, topological order, latency per node) even though the
  window shows only simple routes (a destination dry, from a shared chain, or with its own).
- Our cables' branches run inline on the capture thread and write their rings directly; only a foreign-clock destination
  (WASAPI) or a heavy branch gets its own thread and queue (the amendment to TODO 19's design, E1).
- A ring's attachment stays on the thread that made it (Windows cancels a thread's pending I/O when it exits,
  `device.rs`), but writing samples into the mapped ring is plain memory any thread can do: the capture thread writes
  every cable's ring while the attachments live on a thread that outlives them.
- Settings describe the graph by stable ids (cables by CableId), versioned; presets for the simple routes.

## Remaining work

Surround cables and arbitrary per-channel mapping in the GUI remain open. Separately clocked Windows sources can already feed one mix.
Long-duration clock-drift and acoustic tests on physical devices remain release checks.
