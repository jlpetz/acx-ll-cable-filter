<#
.SYNOPSIS
    Installs the built, test-signed package: cable A the first time, or every cable moved to the new build.

.DESCRIPTION
    TODO 19, the per-cable design (doc/todo/19-per-cable-design.md, section 9). The cables' device nodes are made only by the
    setup tool, acx-ll-cable (crates\nf-vmic): the driver refuses a node devcon makes (Code 31). In order:
      1. The checks: an elevated shell, test signing active, the test certificate trusted, a built package.
      2. The package added to the driver store only (pnputil /add-driver, no /install).
      3. One of:
         - the old driver's devices present (ROOT\AudioCodec*, ROOT\NoiseFilterCableB), or cables an earlier migration
           recorded and didn't make: the migration (acx-ll-cable migrate). Nothing changes unless the package makes A and B;
           then A and B are recorded in the setup's store, every device of ours is disabled until the old image unloads, the
           old devices are removed, and A (its variant, or -Variant if given) and B (if the old B was there; -CableBMics) are
           made on the new package. A run that stops part way (a failure, a restart Windows needs) is finished by running this
           again: a cable it made and didn't record is checked and recorded, and the run that finishes writes the whole
           migration's endpoint map (-EndpointMap);
         - cables present: acx-ll-cable update, which moves every cable to the package together (each stops for a few
           seconds) and puts every cable back if the old image doesn't unload (an app holds a cable's control device). With
           -Variant, cable A is then switched to it (acx-ll-cable variant A), as -Variant switched the device before cables;
         - none: acx-ll-cable add A --mics <Variant>.
      4. The status.

    -Variant keeps its meaning, for cable A: both microphones (the default), the call one, or the low-latency one. Other
    cables come with Cable.ps1 add. -BuildTool builds the setup tool first. -EndpointMap <file> writes a JSON map for
    the migration, update or first add. During an update Windows may assign new endpoint IDs even on the same device node.
    The update map covers the package update; a subsequent -Variant change can replace A's endpoints again.

    Exit codes: 0 done; 7 Windows wants a restart to finish, with or without other errors beside it (stop there: restart, then
    run this again, which finishes what is left and says what is still wrong); 2 the setup tool's error (its steps above say
    what changed); 1 this script's own check (not elevated, test signing, no package, no tool).

.EXAMPLE
    .\Install-Driver.ps1
.EXAMPLE
    .\Install-Driver.ps1 -Variant call -BuildTool
.EXAMPLE
    .\Install-Driver.ps1 -EndpointMap C:\temp\endpoint-map.json
#>
param(
    [ValidateSet('Release', 'Debug')][string]$Configuration = 'Release',
    [ValidateSet('both', 'call', 'low-latency')][string]$Variant = 'both',
    [ValidateSet('both', 'call', 'low-latency')][string]$CableBMics = 'both',
    [string]$EndpointMap,
    [switch]$BuildTool
)

. (Join-Path $PSScriptRoot 'common.ps1')
. (Join-Path $PSScriptRoot 'PackageIdentity.ps1')
Assert-Admin
if (-not (Get-TestSigningActive)) { throw 'Test signing is not active. See TESTING.md in the download or Setup-TestSigning.ps1 in a source checkout for the steps, including a restart.' }
$package = Join-Path $DriverRoot "out\$Configuration\$PackageName"
$inf = Join-Path $package $InfName
if (-not (Test-Path -LiteralPath $inf)) { throw "Missing package ($inf). Re-extract the complete tester ZIP or run Build-Driver.ps1 in a source checkout." }
$catalog = Join-Path $package "$PackageName.cat"
$signature = Get-AuthenticodeSignature -LiteralPath $catalog
if ($signature.Status -ne 'Valid' -or -not (Test-CertTrusted $signature.SignerCertificate)) {
    throw 'Trust the public certificate that signed this package in LocalMachine\Root and LocalMachine\TrustedPublisher. See TESTING.md in a downloaded tester build.'
}
$tool = Get-CableTool -Build:$BuildTool
if (-not (Test-CableInf $tool $inf)) { throw "Could not identify $inf as an LLCable driver package." }
# Decide from the setup tool's proven nodes. A different device using the WDK sample's service
# must stop the install before staging: our INF registers that same service.
$mode = & $tool install-mode
if ($LASTEXITCODE -ne 0 -or $mode -notin @('add', 'update', 'migrate')) {
    throw 'The setup tool could not establish a safe installation mode. See its diagnostic above.'
}

Write-Step "Add the package to the driver store (pnputil /add-driver, no device installed)"
pnputil /add-driver $inf
if ($LASTEXITCODE -eq $RebootRequired) {
    Write-Note 'pnputil says Windows wants a restart before the package can be used: restart, then run this again. Exit 7.'
    exit 7
}
if ($LASTEXITCODE -ne 0) { throw "pnputil /add-driver failed ($LASTEXITCODE)" }

$status = { & (Join-Path $PSScriptRoot 'Get-DriverStatus.ps1') -Configuration $Configuration }
$map = @()
if ($EndpointMap) { $map = @('--endpoint-map', $EndpointMap) }
$pending = @(Get-PendingCables)
$switchA = $false
if ($mode -eq 'migrate' -or $pending.Count -gt 0) {
    if ($pending.Count -gt 0) { Write-Note "an earlier migration left these cables to make, record or map: $($pending -join ', ')" }
    Write-Step 'Migrate the old driver''s devices to cables (acx-ll-cable migrate)'
    $arguments = @('migrate', $package)
    if ($PSBoundParameters.ContainsKey('Variant')) { $arguments += @('--a-mics', $Variant) }
    if ($PSBoundParameters.ContainsKey('CableBMics')) { $arguments += @('--b-mics', $CableBMics) }
    $code = Invoke-CableTool $tool ($arguments + $map)
    Exit-ForToolCode $code 'the migration' $status
} elseif ($mode -eq 'update') {
    Write-Step 'Move every cable to the new package (acx-ll-cable update)'
    . (Join-Path $PSScriptRoot 'Update-DefaultAudio.ps1')
    $arguments = @('update', $package) + $map
    $code = Invoke-CableEndpointChange $tool $arguments
    Exit-ForToolCode $code 'the update' $status
    $switchA = $PSBoundParameters.ContainsKey('Variant')
} else {
    Write-Step "Make cable A ($Variant)"
    $code = Invoke-CableTool $tool (@('add', 'A', '--mics', $Variant) + $map)
    Exit-ForToolCode $code 'cable A' $status
}

if ($switchA) {
    # -Variant applies to cable A. Its default assignments must follow the second endpoint change too.
    Write-Step "Cable A's variant: $Variant (acx-ll-cable variant A $Variant)"
    if ($EndpointMap) { Write-Note 'The endpoint map describes the package update. Switching variant can give A new endpoints again.' }
    $code = Invoke-CableEndpointChange $tool @('variant', 'A', $Variant)
    Exit-ForToolCode $code "cable A's variant switch (the update is done)" $status
}

& $status
exit 0
