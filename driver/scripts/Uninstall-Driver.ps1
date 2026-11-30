<#
.SYNOPSIS
    Removes every cable (and the old driver's devices) and our driver packages from the driver store.

.DESCRIPTION
    TODO 19, the per-cable design, section 9: acx-ll-cable remove --all --forget (every device of ours, the old driver's
    proven legacy devices included), then the cable packages deleted from the driver store. The WDK sample shares the
    original INF name and one legacy hardware ID. -KeepIdentities keeps the setup's store, so cables added again keep their
    cable identities. Windows can assign new endpoint IDs after a full removal. -BuildTool builds the setup tool first.

    Exit codes: 0 done; 7 Windows wants a restart to finish (a device's removal, or a package's deletion, with or without
    other errors beside it: stop there, restart, then run this again); 2 the setup tool's error, or a package pnputil couldn't
    delete; 1 this script's own check (not elevated, no tool).

.EXAMPLE
    .\Uninstall-Driver.ps1
.EXAMPLE
    .\Uninstall-Driver.ps1 -KeepIdentities
#>
param([switch]$KeepIdentities, [switch]$BuildTool)

. (Join-Path $PSScriptRoot 'common.ps1')
. (Join-Path $PSScriptRoot 'PackageIdentity.ps1')
Assert-Admin
$tool = Get-CableTool -Build:$BuildTool

Write-Step 'Remove identified LLCable devices (acx-ll-cable remove-owned-devices)'
# An older executable in a source checkout must fail before any removal. Its `remove --all` did not check the legacy INF.
$arguments = @('remove-owned-devices')
if (-not $KeepIdentities) { $arguments += '--forget' }
# A removal Windows finishes at the next restart stops here: the packages are deleted on the run after it
Exit-ForToolCode (Invoke-CableTool $tool $arguments) 'removing the devices (the packages are deleted by the run after it)'

Write-Step "Delete identified LLCable packages from the driver store"
$published = @(Get-WindowsDriver -Online | ForEach-Object {
    Get-OwnedCablePackage $_ { param($path) Test-CableInf $tool $path }
})
if ($published.Count -eq 0) { Write-Ok 'none there' }
$failed = @()
$restart = @()
foreach ($d in $published) {
    # Our devices were already removed. If another device is still using a package leave it in place.
    pnputil /delete-driver $d.Driver
    if ($LASTEXITCODE -eq 0) { Write-Ok "deleted $($d.Driver)" }
    elseif ($LASTEXITCODE -eq $RebootRequired) { Write-Note "deleted $($d.Driver); Windows wants a restart to finish"; $restart += $d.Driver }
    else { Write-Note "pnputil couldn't delete $($d.Driver) ($LASTEXITCODE)"; $failed += $d.Driver }
}
if ($failed.Count -gt 0) {
    Write-Host "   not deleted: $($failed -join ', '): check which devices still use these packages, then run this again." -ForegroundColor Red
}
# A restart Windows wants comes first, whatever else failed: the run after it says what is still there
if ($restart.Count -gt 0) {
    Write-Note "Windows wants a restart to finish deleting $($restart -join ', '): restart, then run this again. Exit 7."
    exit 7
}
if ($failed.Count -gt 0) { exit 2 }
exit 0
