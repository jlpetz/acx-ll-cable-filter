# 18. Packaging, signing, licences and the user setup guide

## GitHub tester builds

The workflow `.github/workflows/tester-release.yml` builds the native x64 apps, cable tools, example effect and driver on
hosted Windows runners. A successful `main` run provides a downloadable tester archive. Version tags can publish the ZIP
and its SHA-256 as a GitHub prerelease. The driver uses a fresh test certificate for each build. The archive includes its
public certificate. The signing key stays on the ephemeral runner. [Tester setup and removal](../tester-build.md)

## Rehearse signing the cable setup helper

After the coordinator authorizes `acx-ll-cable.exe` and the source's `signing` environment is configured, choose
**Actions → Cable setup helper signing rehearsal → Run workflow** on `main`. SignBouncer can also start it through
**Setup → Connect a release workflow and rehearse**. The operator reviews one signing round for the user-mode helper.
The repository's Actions variable `SIGNING_CERTIFICATE_REPOSITORY` points to the queue's public certificate repository.
The build resolves its `main` revision once and saves the public certificate and revision with this helper's signing request.
Verification uses that saved certificate and checks its fingerprint against the one approved by the private coordinator.
The source workflow attaches and timestamps the signature, verifies the publisher and executable bytes, and retains
the signed helper in the run's `verified-…` artifact for 30 days.
[SignBouncer source protocol](https://github.com/jlpetz/SignBouncer/blob/v0.2.4/template/source/README.md)

The tagged tester workflow continues to publish the test-signed driver bundle. The production installer, driver signing
and final distribution decision remain open.

## Packaging
- **Target:** the original app target is Windows 11 (22000+). The bundled ACX driver uses KMDF 1.35 and its current package targets Windows 11 24H2 or newer. Use that minimum for the downloadable cable and mixer bundle.
- **CPU:** x86-64-v3 (AVX2, BMI1/2, FMA, F16C, LZCNT, MOVBE), the owner's decision (2026-10-28): Intel Core and Xeon from Haswell (2013) on, but for Lakefield's Core i3/i5 L-series, and AMD from Zen (2017) on, with its Excavator APUs. `.cargo/config.toml` lists what it leaves out (many Pentium, Celeron and Atom chips). Both exes refuse any other CPU at start-up, with the reason, and exit with code 5 (`crates/nf-app/src/cpu_check.rs`). Proposed (ours): the installer checks the CPU too, before it installs anything.
- **Before a release, check the CPU gate's asm:** build both exes' asm and run `python tools/check_cpu_gate_asm.py` (its docstring has the commands). It fails if what runs before the gate has a VEX, BMI, LZCNT or MOVBE instruction, which would crash the very CPUs the gate is for, without a word (`doc/dev/build-report.md` §11). LLVM decides that code, so run it after every toolchain update as well. Proposed (ours): pin the release's nightly in `rust-toolchain.toml`, so the check covers the compiler that built the release.
- **Windows App Runtime 2.x:** the mixer and legacy settings window require x64 version 2.6.4 or later with Reactor 0.101. The cable and headless tools run independently. [Reactor runtime requirement](https://docs.rs/windows-reactor/0.101.0/windows_reactor/)
  - It installs per user without UAC (`--quiet`), so an installer can chain it.
  - Learn lists the Visual C++ Redistributable as a prerequisite for unpackaged apps. Check whether
    a Rust/Reactor exe needs it (TMR's tmr.exe is a test case). Both exes import VCRUNTIME140.dll
    today (`llvm-readobj --coff-imports`, 2026-10-28). `-C target-feature=+crt-static` would link
    the C runtime in instead; `cpu_check`'s every-feature test allows that.
  - Self-contained alternative: about 56 MiB of DLLs.
- **Large-page privilege (#6):** the installer runs elevated once and grants `SeLockMemoryPrivilege` to the installing user (`LsaAddAccountRights`, or secedit as TMR does). It takes effect at the next sign-in. Whether the app then runs without admin is unconfirmed (#6): a standard account should keep the right; an admin account under UAC may lose it in its filtered token and get the 4 KB + VirtualLock fallback. Grant to the interactive user's SID, not the elevated process's account. Without it, the app falls back to locked 4 KB pages and says so.
- **Binary size:** ONNX Runtime (if the ort path ships) is the largest part. The GTCRN LADSPA plugin (Linux) self-reports about 6-12 MB with a minimal static build and ~22 MB with the stock download; the Windows size is unmeasured. Hand-written ports (#6) remove it.

## Signing
- **Microsoft Artifact Signing:** takes individual developers only in the US or Canada; organisations in more countries qualify (paid Azure subscription).
- **Otherwise:** an OV certificate (about $200-400 a year, secondary source).
- **Unsigned builds** get SmartScreen warnings, and Defender has deleted similar unsigned audio tools outright (aec-client).

## Licences
- **NOTICE file:** every model's code and weights licence, plus attribution.
  - nnnoiseless/RNNoise: BSD-3.
  - UL-UNAS: MIT; note the probable China-only patent filing (#7).
  - sonora: BSD-3-Clause. Check whether the repo carries WebRTC's PATENTS file, and reproduce it if so.
  - FastEnhancer and DeepFilterNet: see #5 and #7.
- **Training-data notes:** recorded per model pack (#3).

## User setup guide
0. Requirements: Windows 11 and an x86-64-v3 CPU (most Intel Core from 2013 and AMD from 2017 on; see Packaging). On another CPU noise-filter says at start-up which features it lacks, and exits.
1. Install VB-Cable (the user's job; the app never installs drivers).
   - Set its Latency in its control panel to 3 x the largest buffer its statistics show in use (the b128/b256/b512/b1024
     counters; a bucket turns red, and its error count rises, when the Latency is too small for it). On the dev VM that is
     3 x 1024 = 3072 samples: 3 x 512 dropped audio. Lowering it barely shortens the delay (measured 2026-11-01, #13), so
     don't go below what stays error-free.
   - After changing it, restart the cable (or reboot): on the dev VM the cable passed only silence until its device was
     restarted.
   - Set CABLE Input and CABLE Output to 48 kHz in Windows Sound settings, to match the app.
   - Run the control panel as administrator. The manual says Internal SR changes persist only then; the latency setting probably does too (unverified; check once on a desktop).
2. Don't make CABLE Input the default playback device. In Discord, Teams or OBS, select CABLE Output as the mic.
3. Turn off the voice app's own noise suppression and echo cancellation (Discord, Teams) while the app does them. They add delay and process the audio twice, and two echo cancellers fight each other.
4. Sound → Communications tab: "Do nothing", to stop other audio being turned down.
5. Avoid Bluetooth headsets for low latency.
