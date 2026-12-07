# Trying a Windows tester build

For a tagged build, download `llcable-windows-x64-test.zip` and its `.sha256` file from GitHub Releases. For the latest `main`, sign in to GitHub, open the most recent successful **Windows tester build** run and download its `llcable-windows-x64-test` artifact. Extract the artifact to reach the same ZIP and checksum. The ZIP’s `BUILD.txt` records the source commit. [GitHub Releases](https://github.com/jlpetz/acx-ll-cable-filter/releases) · [Windows tester builds](https://github.com/jlpetz/acx-ll-cable-filter/actions/workflows/tester-release.yml)

1. Use a **test PC or VM** running Windows 11 24H2 or newer, x64, with an x86-64-v3 CPU. Install the x64 Visual C++ Redistributable for the cable setup tool and companion executables. For either GUI, also install the x64 Windows App Runtime **2.x, version 2.6.4 or later**. A plain cable runs with the apps closed. [Visual C++ Redistributable](https://learn.microsoft.com/cpp/windows/latest-supported-vc-redist) · [Windows App Runtime downloads](https://learn.microsoft.com/windows/apps/windows-app-sdk/downloads)
2. Check the ZIP against the SHA-256 file from the same run. Unblock the downloaded ZIP in Windows Properties, then extract it into a folder writable only by trusted users. The elevated setup scripts run the bundled cable tool. Keep the folders together.

   ```powershell
   $zip = '.\llcable-windows-x64-test.zip'
   $expected = ((Get-Content "$zip.sha256" -Raw).Trim() -split '\s+')[0]
   if ((Get-FileHash $zip).Hash -ne $expected) { throw 'Tester ZIP checksum mismatch' }
   ```

3. The driver uses a **90-day test certificate** created just for that build. It needs a test machine with Secure Boot off and Windows test signing active. If using BitLocker, have the recovery key available before changing boot settings. From an elevated PowerShell, `bcdedit /set testsigning on` enables test signing at the next restart. Restart the test machine yourself. [Windows test signing](https://learn.microsoft.com/windows-hardware/drivers/install/the-testsigning-boot-configuration-option)
4. From the extracted folder in an **elevated Windows PowerShell**, allow the unblocked setup scripts in this session, trust this build's public certificate and install cable A. Exit `7` means Windows requested a restart. Restart, then repeat the install command in a new elevated session. Each build has its own certificate. When upgrading, close both apps and tools, trust the new build’s certificate, and use its install script.

   ```powershell
   Set-ExecutionPolicy -Scope Process -ExecutionPolicy RemoteSigned -Force
   foreach ($store in 'Root', 'TrustedPublisher') {
       Import-Certificate -FilePath .\LLCable-Test.cer -CertStoreLocation "Cert:\LocalMachine\$store" | Out-Null
   }
   .\driver\scripts\Install-Driver.ps1
   ```

5. To try the cable alone, select **LLCable-A In** in a player and **LLCable-A Out** in a recorder. For a second cable, run `.\driver\scripts\Cable.ps1 add B` elevated. Open `bin\llcable-mixer.exe` or the single-chain `bin\noise-filter.exe` as your **ordinary user**. Keep the broker and effect host beside them. `bin\llcable-status.exe` reads cable diagnostics. [Mixer and routing examples](https://github.com/jlpetz/acx-ll-cable-filter#try-the-live-mixer)
6. The `effects` folder contains **Gain**, **LLCable EQ**, **Voice Colour** and **Scream** as standalone Windows x64 `.clap` files. Try the native **Voice Colour** or **Scream** on a mic send in the mixer. To try the exported effects, choose a file in the CLAP effect editor in either app or install it in another CLAP host. The distributed plugins target baseline x64 and can be used independently of the cable and mixer.

To uninstall all project cables and their driver, close both apps and any diagnostics tools, then run `.\driver\scripts\Uninstall-Driver.ps1` elevated. Its `-KeepIdentities` option preserves cable identities for a later reinstall. After uninstalling, remove each build certificate you trusted, using its own `.cer`. If this machine was put into test mode solely for LLCable, run `bcdedit /set testsigning off`, restart, then restore its previous Secure Boot setting.

```powershell
$cert = Get-PfxCertificate -FilePath .\LLCable-Test.cer
foreach ($store in 'Root', 'TrustedPublisher') {
    $entry = "Cert:\LocalMachine\$store\$($cert.Thumbprint)"
    if (Test-Path -LiteralPath $entry) { Remove-Item -LiteralPath $entry }
}
```

This build contains the native speech and routing stages. The `licenses` folder carries their notices, including the RNNoise implementation and embedded model. ONNX evaluation packs and additional third-party effects are separate downloads. Driver certification and a production installer are tracked separately.
