# AudioCodec.inf and the AudioCodec service name are shared with the WDK sample. The setup tool
# reads the applicable INF models through SetupAPI, using the same rules as legacy device migration.
function Test-CableInf([string]$Tool, [string]$Path) {
    $ErrorActionPreference = 'Continue' # Even an unreadable INF leaves the package in the store, including under Windows PowerShell 5.1.
    & $Tool is-cable-inf $Path | Out-Host
    $LASTEXITCODE -eq 0
}

function Get-OwnedCablePackage($Package, [scriptblock]$CheckInf) {
    # Only a published, third-party package with its exact Driver Store INF available is eligible.
    if ($Package.Inbox -or $Package.Driver -notmatch '^oem[0-9]+\.inf$' -or
        -not $Package.OriginalFileName -or (Split-Path -Leaf $Package.OriginalFileName) -ine 'AudioCodec.inf') {
        return
    }
    if (& $CheckInf $Package.OriginalFileName) { return $Package }
    Write-Host "   leaving $($Package.Driver) in the store: could not identify it as an LLCable package."
}
