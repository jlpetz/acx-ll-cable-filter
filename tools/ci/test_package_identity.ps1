# Offline regression. No device enumeration, elevation or calls to pnputil.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\..\driver\scripts\PackageIdentity.ps1')
$known = 'C:\mock-store\llcable\AudioCodec.inf'
$sample = 'C:\mock-store\wdk-sample\AudioCodec.inf'
$oem = 'C:\mock-store\codec\AudioCodec.inf'
$inputs = @(
    @{ Driver = 'oem31.inf'; OriginalFileName = $known },
    @{ Driver = 'oem32.inf'; OriginalFileName = $sample },
    @{ Driver = 'oem33.inf'; OriginalFileName = $oem },
    @{ Driver = 'AudioCodec.inf'; OriginalFileName = $known },
    @{ Driver = 'oem34.inf'; OriginalFileName = $known; Inbox = $true },
    @{ Driver = 'oem35.inf'; OriginalFileName = $null }
)
$accepted = @($inputs | ForEach-Object { Get-OwnedCablePackage $_ { param($path) $path -eq $known } })
if ($accepted.Count -ne 1 -or $accepted[0].Driver -ne 'oem31.inf') { throw 'Package filter selected a foreign or inbox INF.' }
$uninstall = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot '..\..\driver\scripts\Uninstall-Driver.ps1')
if (-not $uninstall.Contains("`$arguments = @('remove-owned-devices')")) { throw 'Older setup tools must fail before removing devices.' }
if ($uninstall -notmatch '(?m)^\s*pnputil /delete-driver \$d\.Driver\s*$' -or $uninstall -match '(?im)^\s*pnputil .*?/(uninstall|force)') {
    throw 'Package cleanup must let Windows refuse packages still used by other devices.'
}
Write-Output 'Package cleanup selected only the recognised published cable INF.'
