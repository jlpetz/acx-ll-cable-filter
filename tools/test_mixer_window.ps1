<#
.SYNOPSIS
    Run the mixer's four opt-in real-window checks with idle virtual devices and disposable settings.
.EXAMPLE
    .\tools\test_mixer_window.ps1 -EqPlugin C:\effects\3BandEQ.clap
#>
param([Parameter(Mandatory)][string]$EqPlugin)
$ErrorActionPreference = 'Stop'
$eq = (Get-Item -LiteralPath $EqPlugin).FullName
Push-Location (Join-Path $PSScriptRoot '..')
$previousMixer = $env:LLCABLE_MIXER_EXE
$previousEq = $env:LLCABLE_TEST_DPF_EQ
$stage = $null
try {
    if ($env:LLCABLE_MIXER_TEST_PROFILE) { throw 'Start in a normal shell so each test can create its own disposable profile.' }
    $built = @(cargo build --locked --release -p llcable-mixer -p nf-fx --bins --message-format=json-render-diagnostics)
    if ($LASTEXITCODE) { throw 'Building the mixer and worker failed.' }
    $tests = @(cargo test --locked -p llcable-mixer --no-run --message-format=json-render-diagnostics)
    if ($LASTEXITCODE) { throw 'Building the real-window tests failed.' }
    function Find-Executable($records, $name) {
        $paths = @($records | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object { $_.target.name -eq $name -and $_.executable } | ForEach-Object executable)
        if ($paths.Count -ne 1) { throw "Expected one executable for $name, found $($paths.Count)." }
        $paths[0]
    }
    $env:LLCABLE_MIXER_EXE = Find-Executable $built 'llcable-mixer'
    $env:LLCABLE_TEST_DPF_EQ = $eq
    $worker = Find-Executable $built 'nf-fx-host'
    $runner = Find-Executable $tests 'llcable-mixer'
    # The independent CLAP inspector also needs its worker beside the test executable.
    $stage = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ("llcable-window-" + [guid]::NewGuid()))
    Copy-Item -LiteralPath $runner -Destination (Join-Path $stage.FullName 'mixer-tests.exe')
    Copy-Item -LiteralPath $worker -Destination (Join-Path $stage.FullName 'nf-fx-host.exe')
    & (Join-Path $stage.FullName 'mixer-tests.exe') --ignored --test-threads 1 --nocapture
    if ($LASTEXITCODE) { throw 'Mixer real-window checks failed.' }
} finally {
    $env:LLCABLE_MIXER_EXE = $previousMixer
    $env:LLCABLE_TEST_DPF_EQ = $previousEq
    Pop-Location
    if ($stage) {
        foreach ($exe in 'mixer-tests.exe','nf-fx-host.exe') {
            $file = Join-Path $stage.FullName $exe
            if (Test-Path -LiteralPath $file) { Remove-Item -LiteralPath $file }
        }
        Remove-Item -LiteralPath $stage.FullName
    }
}
