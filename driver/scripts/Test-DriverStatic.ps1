<#
.SYNOPSIS
    Rebuilds the x64 Release driver under the WHCP CodeQL version for the selected Windows release.
    Produces a Driver Verification Log and SARIF with the full results. Any must-fix finding fails the run.
.EXAMPLE
    .\Test-DriverStatic.ps1 -Target 25H2 -OutputDirectory C:\work\LLCable-25H2
#>
[CmdletBinding()]
param(
    [ValidateSet('24H2', '25H2')][string]$Target = '25H2',
    [Parameter(Mandatory)][string]$OutputDirectory,
    [string]$CodeQL
)

. (Join-Path $PSScriptRoot 'common.ps1')
$ProgressPreference = 'SilentlyContinue'
$output = [IO.Path]::GetFullPath($OutputDirectory)
if (Test-Path -LiteralPath $output) { throw "Choose a new output directory for this analysis: $output" }
$reports = Join-Path $output 'reports'
New-Item -ItemType Directory -Path $reports -Force | Out-Null

# Microsoft's WHCP release table ties the CLI, query suites and dependency versions together.
if ($Target -eq '24H2') {
    $version = '2.15.4'
    $sha256 = 'eb3d014f036dc5c4fee1b90b9a2b3066bb7e0c92b33035a0e23c08ba04dd4e9c'
    $dvlKit = '10.0.26100.1882'
    $dvlKitHash = '79b35f24d0663d6ef2331c5c1afadf02586da16128d0b10fd89c0a6f8833fe53'
    $fullRuleCount = 45
    $mustFixRuleCount = 7
    $packs = @('microsoft/windows-drivers@1.1.0', 'codeql/cpp-queries@0.9.0')
    # This version of the pack ships partial suites. Microsoft publishes the combined entry points separately.
    $suiteUrl = 'https://raw.githubusercontent.com/microsoft/Windows-Driver-Developer-Supplemental-Tools/e30dd9e3139233b50083937fb3961d204f6abd72/suites'
    $required = Join-Path $output 'windows_driver_recommended.qls'
    $mustFix = Join-Path $output 'windows_driver_mustfix.qls'
    foreach ($suite in $required, $mustFix) {
        Invoke-WebRequest -UseBasicParsing -Uri "$suiteUrl/$(Split-Path -Leaf $suite)" -OutFile $suite
    }
} else {
    $version = '2.20.1'
    $sha256 = 'e24a28b245161c813923f295ab43df8e81a8fa53f275da8729ce9f6563ab37dd'
    $dvlKit = '10.0.28000.1761-preview'
    $dvlKitHash = '1c060c9246ef9f54e5735d2fb8780ddd2a58fb2db67bbb198829b984d8eed995'
    $fullRuleCount = 95
    $mustFixRuleCount = 31
    $packs = @('microsoft/windows-drivers@1.8.0', 'microsoft/cpp-queries@0.0.4')
    $required = 'microsoft/windows-drivers@1.8.0:windows-driver-suites/mustrun.qls'
    $mustFix = 'microsoft/windows-drivers@1.8.0:windows-driver-suites/mustfix.qls'
}

if (-not $CodeQL) {
    $archive = Join-Path $output 'codeql-win64.zip'
    & curl.exe --fail --silent --show-error --location --retry 3 --output $archive `
        "https://github.com/github/codeql-cli-binaries/releases/download/v$version/codeql-win64.zip"
    if ($LASTEXITCODE -ne 0 -or (Get-FileHash -LiteralPath $archive).Hash -ne $sha256) { throw 'CodeQL CLI download or checksum failed.' }
    & tar.exe -xf $archive -C $output
    if ($LASTEXITCODE -ne 0) { throw 'CodeQL CLI extraction failed.' }
    $CodeQL = Join-Path $output 'codeql\codeql.exe'
}
$installed = (& $CodeQL version --format=json) | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $installed.version -ne $version) { throw "The $Target analysis requires CodeQL CLI $version." }

# Keep pack versions isolated even when the other release profile has also run on this machine.
$cache = "--common-caches=$output\cache"
& $CodeQL pack download $cache @packs
if ($LASTEXITCODE -ne 0) { throw 'CodeQL pack download failed.' }

$db = Join-Path $output 'db'
$intDir = "x64\WHCP-$Target/"
$build = '"{0}" "{1}" /t:Rebuild /p:Configuration=Release /p:Platform=x64 /p:SignMode=Off /p:SkipPackageVerification=true /p:ApiValidator_Enable=false /p:IntDir={2} /nr:false /m:1 /nologo /v:minimal' -f (Find-MSBuild), $Solution, $intDir
& $CodeQL database create $db --language=cpp "--source-root=$DriverRoot\src" "--command=$build" $cache
if ($LASTEXITCODE -ne 0) { throw 'CodeQL failed to trace the driver rebuild.' }

$archivedSources = @(& tar.exe -tf "$db\src.zip" | Where-Object { $_ -like '*.cpp' })
if ($LASTEXITCODE -ne 0) { throw 'Could not read the source archive from the CodeQL build.' }
$projects = Get-ChildItem -LiteralPath "$DriverRoot\src" -Filter '*.vcxproj' -Recurse -File
$units = foreach ($project in $projects) {
    foreach ($item in (Select-Xml -LiteralPath $project.FullName -XPath "//*[local-name()='ClCompile'][@Include]")) {
        $source = Get-Item -LiteralPath (Join-Path $project.DirectoryName $item.Node.Include)
        $relative = $source.FullName.Substring($DriverRoot.Length).Replace('\', '/')
        if (-not ($archivedSources -like "*/driver$relative")) { throw "CodeQL did not capture $relative." }
        $relative
    }
}
if (-not $units) { throw 'Found no driver compilation units to check.' }
Write-Host "Verified CodeQL extracted all $($units.Count) project compilation units."

$infverif = Find-WdkTool 'InfVerif.exe'
& $infverif /h (Join-Path $ProjectDir "$intDir$InfName")
if ($LASTEXITCODE -ne 0) { throw 'The rebuilt driver failed InfVerif /h.' }

$sarif = Join-Path $reports 'AudioCodec.sarif'
$fixSarif = Join-Path $output 'mustfix.sarif'
foreach ($run in @(@($required, $sarif), @($mustFix, $fixSarif))) {
    & $CodeQL database analyze $db $run[0] $cache --threads=2 --ram=4096 --format=sarifv2.1.0 "--output=$($run[1])"
    if ($LASTEXITCODE -ne 0) { throw "CodeQL analysis failed for $($run[0])." }
}

# The installed WDK builds the product. Its DVL generator may expect rule IDs from a different WHCP release.
# Extract the release-specific Microsoft tool privately, without replacing anything in the installed WDK.
$nupkg = Join-Path $output 'wdk.nupkg'
& curl.exe --fail --silent --show-error --location --retry 3 --output $nupkg `
    "https://api.nuget.org/v3-flatcontainer/microsoft.windows.wdk.x64/$dvlKit/microsoft.windows.wdk.x64.$dvlKit.nupkg"
if ($LASTEXITCODE -ne 0 -or (Get-FileHash -LiteralPath $nupkg).Hash -ne $dvlKitHash) { throw 'WDK DVL download or checksum failed.' }
& tar.exe -xf $nupkg -C $output c/tools/dvl
if ($LASTEXITCODE -ne 0) { throw 'WDK DVL extraction failed.' }
$dvl = Join-Path $output 'c\tools\dvl\dvl.exe'
Push-Location $reports
try {
    & $dvl /manualCreate $PackageName x64 /sarifPath $reports
    if ($LASTEXITCODE -ne 0) { throw 'The WDK failed to generate the Driver Verification Log.' }
} finally { Pop-Location }

$dvlPath = Join-Path $reports "$PackageName.DVL.XML"
if (-not (Test-Path -LiteralPath $dvlPath -PathType Leaf)) { throw "Missing $dvlPath." }
$scores = ([xml](Get-Content -LiteralPath $dvlPath -Raw)).Data.AssessmentScore
if (-not ($scores | Where-Object ScoreName -eq "$PackageName.x64.Semmle.Summary") -or
    -not ($scores | Where-Object ScoreUnit -eq 'DVL Checksum Value') -or
    ($scores | Where-Object ScoreUnit -like '*SKIPPED*')) { throw "Incomplete CodeQL assessment in $dvlPath." }
$full = (Get-Content -LiteralPath $sarif -Raw | ConvertFrom-Json).runs[0]
$fixes = (Get-Content -LiteralPath $fixSarif -Raw | ConvertFrom-Json).runs[0]
Copy-Item -LiteralPath $fixSarif -Destination $reports
if (-not $full.invocations[0].executionSuccessful -or -not $fixes.invocations[0].executionSuccessful -or
    $full.tool.driver.rules.Count -ne $fullRuleCount -or $fixes.tool.driver.rules.Count -ne $mustFixRuleCount -or
    ($fixes.tool.driver.rules.id | Where-Object { $_ -notin $full.tool.driver.rules.id })) {
    throw 'The full suite or the must-fix subset did not run in full. Check the archived reports.'
}
Write-Host "$Target WHCP CodeQL $version. $($full.results.Count) total findings, $($fixes.results.Count) must-fix. DVL and SARIF in $reports"
foreach ($finding in $fixes.results) {
    $location = $finding.locations[0].physicalLocation
    Write-Host "$($finding.ruleId) $($location.artifactLocation.uri) line $($location.region.startLine) $($finding.message.text)"
}
if ($fixes.results.Count) { throw "$($fixes.results.Count) must-fix CodeQL findings." }
