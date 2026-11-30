# TODO 23: pre-release driver validation

The owner agreed on 2026-11-23 that the driver gets a dedicated validation phase before release: Driver Verifier rounds with
the flags beyond `/standard`, and Microsoft's HLK tests. The scope and order below are ours, to refine with the owner.

## Driver Verifier beyond /standard
`/standard` (flags 0x001209bb, the KMDF verifier included) stays on during development (the owner, 2026-11-23). These go in
dedicated rounds, one set at a time, because they inject failures and delays on purpose:

| Flag | What it does | Why it matters for this driver | Priority |
|---|---|---|---|
| 0x00800000 Kernel synchronization delay fuzzing | Random delays around locks and thread switches | The app ring, its copy and the loopback ring are shared between the timer DPC and passive-level requests under spin locks: races there are the likeliest bugs to slip through | High |
| 0x00040000 Systematic low resources simulation (or 0x00000004 randomized) | Fails the driver's allocations, a call site at a time | Every error path: stream creation, ATTACH, the device's start | High |
| 0x02000000 Code integrity checks | Checks the image's memory protections | Planned for the owner's next reboot | High |
| 0x00080000 DDI compliance checking (additional) | More DDI rules | Cheap; can raise false positives | Medium |
| 0x00000200 Force pending I/O and 0x00004000 Invariant MDL checking for the driver | Stress asynchronous requests and mapped buffers | The control device holds a pending ATTACH and maps the app's ring through an MDL | Medium |
| 0x00008000 Power framework delay fuzzing | Delays power transitions | Sleep and resume | Medium |

Not for us: NDIS/WiFi, VM switch, port/miniport checking; IRP logging is a diagnostic.

## HLK and other tools
- The HLK's Device Fundamentals tests, runnable without the full HLK controller: PnP (disable, enable, remove, surprise
  removal), sleep, hibernate and reboot cycles, concurrent I/O stress, and the penetration tests, which fuzz the control
  device's IOCTLs. The last matters most here: the driver takes memory and requests from user mode.
- The HLK audio tests that apply to a virtual endpoint.
- KMDF's own verifier (WDF Verifier: handle tracking, fault injection).
- `Build-Driver.ps1` runs InfVerif on every configuration. Every Release package, including `-NoSign`, must pass the WDK's x64 ApiValidator before signing. The
  packaged driver passed with the matching x64 universal DDI and module lists. A desktop-only import and a missing tool
  each failed the gate on the dev box.
- Physical Windows 11 machines (the owner's).
- The driver uses one shared KMDF control device with a queue and stable public path per cable. Its last PnP device
  deletes the shared control device during cleanup. The file context holds its original cable binding for the life of
  the handle. A new cable can claim the public name while an old handle remains open. See the
  [documented deletion order](https://learn.microsoft.com/en-us/windows-hardware/drivers/wdf/using-control-device-objects#deleting-a-control-device-object)
  and [Microsoft's sideband control-device sample](https://github.com/microsoft/Windows-driver-samples/blob/main/general/toaster/toastDrv/kmdf/filter/sideband/filter.c).

## Windows 11 driver static analysis, 2026-11-30

The dev box rebuilt the x64 Release solution under both Microsoft WHCP profiles. The CodeQL databases contain all 15 C++ translation units, including
the common library. `InfVerif /h` passed on the generated INF. The matching Driver Verification Log (DVL) generators consumed the full SARIF.

| Windows profile | CLI | Full suite | Must-fix subset | Advisory results | Must-fix results |
|---|---|---:|---:|---:|---:|
| 24H2 | 2.15.4 | 45 | 7 | 3 | 0 |
| 25H2 | 2.20.1 | 95 | 31 | 64 | 0 |

Review of the three advisory groups:

- Both suites flagged padding in `NF_CONTROL_CONTEXT` and `ACX_RTPACKET`. Both allocations use `ExAllocatePool2(POOL_FLAG_NON_PAGED, ...)`, which
  zeroes the whole allocation, including padding. [Microsoft's pool allocation contract](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/wdm/nf-wdm-exallocatepool2)
- The 24H2 IRQL result and one of 25H2's 56 IRQL results trace `TransitionDpc` from a hypothetical passive-level entry. The driver registers it with
  `KeInitializeDpc` and schedules it with `KeInsertQueueDpc`. The other 55 reports give a preceding IRQL of 15, including lock releases and helpers
  invoked with the stream lock held. Review found no matching low-IRQL caller. Keep the SARIF for comparison after lock or callback changes.
- The six remaining 25H2 results point to three floating-point restore sites in the sample's `ToneGenerator.cpp` and `WaveReader.cpp`. Each checks the
  save result and restores on the same thread. The reviewed code between save and restore contains no unbalanced IRQL change. All results are retained.

`driver/scripts/Test-DriverStatic.ps1 -Target 25H2 -OutputDirectory <new-directory>` runs one profile. Use `24H2` for the other. The
`Driver static validation` workflow runs both on driver changes and release tags. It archives `AudioCodec.sarif`, the separate `mustfix.sarif` and
`AudioCodec.DVL.XML`. A truncated query set or missing compilation unit fails the job. The build uses the project's current WDK. DVL generation
uses the release-matched Microsoft WDK tool from NuGet (26100.1882 for 24H2, 28000.1761 for 25H2). The newer 28000.2526 generator expected rules
absent from the published profiles and marked 59 and five rules skipped, respectively. [WHCP version matrix and suites](https://learn.microsoft.com/en-us/windows-hardware/drivers/devtest/static-tools-and-codeql)

Formal acceptance still requires running the target's Static Tools Logo test and applicable Device Fundamentals and Audio playlists with a test-signed
candidate. Stage the matching XML at `%SystemDrive%\DVL` on the Windows 11 test client. Use a separate HLK controller, record its kit and playlist
versions and retain the `.hlkx` results. Microsoft's 25H2 waiver for a DVL version mismatch is specific to the May 2026 kit. The lab can run before
buying a production signing certificate. [DVL guidance](https://learn.microsoft.com/en-us/windows-hardware/drivers/develop/creating-a-driver-verification-log) ·
[Static Tools Logo test](https://learn.microsoft.com/en-us/windows-hardware/test/hlk/testref/6ab6df93-423c-4af6-ad48-8ea1049155ae) ·
[HLK prerequisites](https://learn.microsoft.com/en-us/windows-hardware/test/hlk/getstarted/windows-hlk-prerequisites)

## Standalone Device Fundamentals on the installed driver, 2026-11-30

Scoped Microsoft's x64 TAEF/WDTF tests to cable B's exact PnP instance on the Server 2025 dev box. Each command returned one pass and zero failures.

| WDK test DLL | What it exercised |
|---|---|
| `Utility_DeviceStatusCheck.dll` | Windows reported device problem code 0. |
| `Devfund_Device_IO.dll` | Five seconds of the WDTF generic Simple I/O plug-in on B. |
| `Devfund_PNP_DisableEnable_With_IO_BeforeAndAfter_wlk_basic.dll` | Five minutes of I/O, one disable/enable cycle, then another five minutes of I/O. |

Afterward A and B were present and healthy, B In and Out had their original float32 formats, and all six Windows default device assignments matched
the starting state. These runs exercised device I/O and PnP. The separate shared-format audio test in TODO 19 covered the samples themselves.
The reboot-capable `Devfund_PnPDTest_WLK_Functional` variant was reported **blocked** by TAEF and awaits a planned restart. The official
Windows 11 Audio and Device Fundamentals playlist results and `.hlkx` still require the HLK lab.
[Running Device Fundamentals tests from the command line](https://learn.microsoft.com/en-us/windows-hardware/drivers/devtest/run-devfund-tests-via-the-command-line)

## Shared control device under Verifier, 2026-11-30

Installed the signed 128-frame Release package built from `702e6e5` on A and B, with standard Driver Verifier active.

- Removed and re-added a third cable while A was feeding a 128-frame recorder. Across 26 seconds, all 1,248,000 stereo
  frames were bit-exact and in order, with zero gaps, repeats, corrupt frames or driver underruns. The third cable's
  pending feed received `ERROR_DEVICE_REMOVED`. Its held read-only handle kept returning `ERROR_BAD_COMMAND` after
  re-add, while a fresh handle at the same public path succeeded.
- Held B's render tap and engineering statistics handle across disable/enable while A remained installed. The retired
  statistics handle failed before and after B came back. The new tap still worked after closing the old tap.
- Disabled A, then B, while keeping B's diagnostics handle open. Re-enabled B, then A. New handles worked while the
  original still reported removal. Closing the original left B's replacement working. The regression below repeats this case.
- Restricted interactive-token diagnostics and privileged access checks passed. All four float/24-in-32 and open-order
  cases passed through the loopback and render tap. Five feeder exits during streaming completed through cancellation.
- The package update gave all six Windows audio endpoints new IDs. Its map resolved all six and all six default audio
  roles pointed to the same logical devices. Subsequent disable/enable cycles preserved the updated IDs. Both cables
  finished enabled with the same identities and microphone variants. No reboot was needed.

## Dev-box rules that carry over
- Commit and `sync` before every install; never install over a build with a removal bug while Verifier is on.
- Never stop a process with Git Bash's `kill` or `pkill`, nor `taskkill /T` (2026-11-23: a bash kill ended services.exe's
  tree and bugchecked the box, 0xEF): stop test processes by image name.

## Holding a diagnostics handle across the last cable restart

From an elevated PowerShell in the repository root, with A and B installed, enabled and idle, run the following.
It disables A then B, holds an old B diagnostics handle across the restart, and enables B then A. A fresh B handle must
work while the old handle continues to report removal. The test restores the original enabled state on failure. The
PowerShell wrapper saves the six Windows default audio roles and verifies them after the test.

```powershell
. .\driver\scripts\Set-DefaultAudio.ps1
$defaults = foreach ($flow in 0,1) { foreach ($role in 0..2) {
    $id = [NfPolicyConfig]::GetRole($flow, $role)
    if (!$id) { throw "A default for flow $flow, role $role is missing. Stopped before changing the cables." }
    [pscustomobject]@{ Flow=$flow; Role=$role; Id=$id }
} }
$optIn = $env:LLCABLE_TEST_CYCLE_AB
try {
    $env:LLCABLE_TEST_CYCLE_AB = '1'
    cargo test -p nf-vmic --lib device::lifetime_test::last_cable_restart_keeps_old_diagnostics_retired -- --ignored --exact --nocapture
    if ($LASTEXITCODE) { throw "The live regression failed (exit $LASTEXITCODE)." }
} finally {
    $env:LLCABLE_TEST_CYCLE_AB = $optIn
    $missed = foreach ($d in $defaults) {
        try {
            if ([NfPolicyConfig]::GetRole($d.Flow, $d.Role) -ne $d.Id) { [NfPolicyConfig]::SetRole($d.Id, $d.Role) }
            if ([NfPolicyConfig]::GetRole($d.Flow, $d.Role) -ne $d.Id) { $d }
        } catch { $d }
    }
    if ($missed) { $missed | Format-Table; throw "Restore the default roles shown above." }
}
```
