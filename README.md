# ACX-LL-Cable

ACX-LL-Cable is a low-latency virtual audio cable for Windows. Each cable has one playback input and one or two recording outputs. The optional mixer captures a source once, splits or mixes stereo audio, and applies effects on the routes you choose.

Download a Windows x64 tester build from GitHub to try the cable and both apps without compiling them. The package includes a test-signed driver for a test-mode machine. [Download and setup](doc/tester-build.md)

## Try a plain cable

With Cable A installed, select **LLCable-A In** as the output of a player and **LLCable-A Out** as the input of a recorder. Play a clip and record it. **LLCable-A Out-5ms** carries the same signal with a 5 ms default engine period for apps that use Windows' default timing. The cable also works with the filter app closed. Some pickers append **(ACX-LL-Cable A)**. Older installations may show **Speakers**, **Microphone** and **Call Microphone** respectively.

In Windows Sound, a blue arrow points **into** the playback socket and an amber arrow points **out of** the recording plug. See the [Playback tab](doc/design/llcable-windows-playback.png) and [Recording tab](doc/design/llcable-windows-recording.png). After upgrading an older installation, `driver\scripts\Update-CableAppearance.ps1 -Label A -WhatIf` previews a refresh of its factory names and icons. Omit `-WhatIf` in an elevated shell to apply it.

## Try the live mixer

Open `target\v3\release\llcable-mixer.exe`. **Cables** lists installed cables. Turn on **Monitor cables** to read driver statistics once a second while viewing the panel. Monitoring starts off. **Reset cable counters** starts a new count of underrun frames and missing playback packets from the next reading. A red `!` marks a loss since that reset. The **Device total** column keeps the history since the cable device started. Live route counters start over each time you start audio.

Select **Check Windows effects** on a cable to see which effects Windows reports for each active recording output in **Standard** and **Communications** mode. This one-time check works with monitoring off and audio stopped. Windows reports effect types such as noise suppression. For processing applied by the mixer itself, see **Live route diagnostics**.

For playback and recording in other applications, choose **LLCable-A In** and **LLCable-A Out** and leave the mixer stopped.

Open **Mixer**, select **LLCable-B Out** as the destination, connect **LLCable-A In · render tap** and select **Start audio**. Play a clip into **LLCable-A In** and record **LLCable-B Out**. B hears the apps playing into A, even while a separate feed supplies **LLCable-A Out**. To hear what a recorder on A hears, choose **LLCable-A Out** as the source instead. **Output effects** adds processing to B. An empty rack forwards stereo unchanged.

**Windows shared monitor** is an alternative for ordinary shared playback. It delivered default-period playback sooner on the dev box. Use **render tap** for small-period or exclusive players. [Measured playback-to-recorder latency](doc/todo/24-routing-graph.md#direct-per-cable-render-tap-2026-11-29)

Each send can use the original source, the signal after a particular stage, or the result of its whole rack. **Wiring** shows the selected point. Playback devices can also serve as destinations.

Source, send and destination racks accept ordered stages. AEC uses a selected reference, ducking lowers one signal in response to another, and a gate can close a branch independently of the denoiser. The stereo EQ has separate low, mid and high gains and works at the incoming packet size. RNNoise, Sonora suppression and the isolated CLAP voice host operate in mono on their own branches. An untouched stereo send preserves left and right.

Add **Voice Colour** to a mic send to move between lower/higher pitch and darker/brighter tone. **Scream** gives a separate send a low, raspy horror voice. A dry send from the same mic can stay untouched. The tester bundle includes both voice effects, **LLCable EQ** and **Gain** as standalone Windows x64 CLAP files under `effects`.

Pick **Automatic gain (Sonora AGC2)** in **Add effect** to level speech on one branch. It works with echo cancellation and denoising switched off. For a noisy microphone, put a denoiser or gate ahead of automatic gain so the gain stage receives a quieter background.

**Align effect delays** defaults to **Automatic**. If a destination mixes your mic with a denoised copy of that same mic, the mixer delays the dry copy just enough for the two to arrive together. A music input in that mix and a separate dry mic output keep their own timing. **Off** keeps every send at its earliest arrival. **On** also aligns independent inputs using their known effect delays. Sends that Automatic adjusts show the added delay in frames and milliseconds.

Select **Apply changes** to add or remove a cable or playback destination while audio runs. If the recording sources stay the same, the other destinations keep playing, their meters keep counting, and a new send can listen between two running effects. A change to which sources are captured briefly restarts the route.

**Pause feed** releases just the selected cable for ordinary Windows playback. **Resume feed** reconnects it using its current mix. If Windows disables an active destination cable, the mixer reconnects it when it returns. **Stop audio** releases all the devices.

## Try the single-chain settings app

The development box has A and B installed. This route uses B as the source and A as the filtered output. A speech clip with some background noise makes RNNoise easy to hear.

1. Set your player's output to **LLCable-B In**.
2. Open `target\v3\release\noise-filter.exe`. Under **Devices**, select **LLCable-B Out** for **Microphone** and **Direct to driver** for **Output route**. If **Allow direct output…** appears, use it to approve the helper for this app session.
3. Leave **Echo cancellation (WebRTC AEC3)** off for this clip. Enable **Noise reduction**, select RNNoise if a model choice is shown, and press **Start**.
4. Select **LLCable-A Out** in your recorder, play the clip and watch the input and output meters. Record the same passage with RNNoise on and off to hear the difference. **Stop** releases the devices. Minimising the window keeps the filter running.

For a first signal check without a player or recorder, start the route above and expand **Measure latency**. In **Virtual cables** mode, set **Play probe on** to **LLCable-B In** and **Capture app output from** to **LLCable-A Out**. **Run test** temporarily puts processing in passthrough while it sends and records its sweeps. Use the speech clip to hear the filter.

This window runs one voice chain. **Direct cable** selects any installed cable. Automatic selects A, or the only installed cable. The CLI accepts the same choice with `--direct-cable B`. Choosing a specific cable keeps its saved identity through a Windows endpoint change. Other cables can carry plain audio while this chain runs.

To try the gate on its own, turn off echo cancellation and the noise filter. Choose **Static** under **Noise gate**, then open **Gate settings** to set its threshold or move it within the pipeline. **Processing presets** saves and recalls the stage choices, gate position and external effect parameters. Loading a preset keeps the current microphone, echo reference and output cable.

## Try the design prototype with simulated audio

```powershell
cargo run -p nf-gui --example mixer_v2
```

The example mic feeds **LLCable-A Out** dry for OBS and **LLCable-B Out** after RNNoise for Discord. B opens selected. Click **+ LLCable-C In** and open **Wiring** to see C join the filtered mic. Click a wire and choose **Disconnect** to remove just that send. Each effect appears in processing order. **All sends** in the mixer shows every connection together.

Click the selected output again for a meters-only view. Right-click an output or use **…** for its diagnostics and effects. Compact spacing and blue low-level bands are the initial defaults. **Appearance** saves your choices. Routes and effects last for the window session. Switch **Demo signal** off to see digital silence.

**Diagnostics** shows the denoiser and gate stages reached by the selected mix, their settings, and simulated levels. **Open live settings** takes you to measured reduction, gate attenuation, speech probability and latency sweeps on the actual route.

## Build the app from a checkout

On a configured Windows development machine, build the mixer, single-chain app and companion executables together. `llcable-status.exe` reads driver telemetry from a terminal. Keep `llcable-broker.exe` and `nf-fx-host.exe` beside the apps for session-approved direct feeds and isolated plug-ins.

```powershell
cargo build --release --target-dir target/v3
.\target\v3\release\llcable-mixer.exe
```

For cable setup on a development machine, see the [driver guide](driver/README.md#building-and-installing-an-elevated-windows-powershell). For the bundled CLAP effects or a compatible third-party plugin, see [Running an external effect](doc/todo/17-post-effects.md#running-an-external-effect).

## Embed in another app

| Component | Use it for |
| --- | --- |
| `driver/` and `acx-ll-cable` | Install and manage independent cable instances. Normal WASAPI clients can use each cable directly. |
| `llcable-sdk` | Discover cables and roles, read aggregate diagnostics, write directly to a cable’s recording outputs, or read its playback input with `RenderTap`. |
| `llcable-routing` | Build mono/stereo packet graphs, split dry and processed signals, mix, pan and duck in a host of your choice. |
| `llcable-audio` and `llcable-wasapi` | Run the graph against native Windows devices and per-cable rings. |
| `llcable-effects` | Add native voice effects. Enable its `clap` feature for the isolated external voice-effect host. |
| `llcable-control` | Build a local control panel. Enable `voice` to embed the single-chain engine and its latency tools. |

Start with the [standalone client example](examples/independent-client/src/main.rs) or the [live routing example](crates/llcable-audio/examples/route.rs). Cable discovery, diagnostics, direct feeds and render taps all work with `llcable-sdk` alone. Add `llcable-routing` for in-memory mixing or `llcable-audio` to open WASAPI devices. The first-party Rust crates are MIT or Apache-2.0. The optional native denoisers reuse `nnnoiseless` and Sonora with their respective upstream notices. The repository's [vendor notes](vendor/README.md) describe the Sonora patch.

If you import `llcable-effects` or the legacy voice engine into another Cargo workspace, copy the root manifest's `[patch.crates-io]` entry for Sonora and adjust its path to this checkout. Cargo applies patches from the consuming workspace root. The SDK, audio host and routing graph work on their own without this patch.
