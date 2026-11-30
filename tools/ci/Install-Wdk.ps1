# The windows-2025-vs2026 image has the VS driver extension and x64 Spectre libraries.
# Install the matching 28000 SDK and WDK from Microsoft's WinGet manifests, without requiring a Store account.
$ErrorActionPreference = 'Stop'
$installerRoot = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer'
$visualStudio = & (Join-Path $installerRoot 'vswhere.exe') -latest -prerelease -version '[18,19)' `
    -requires Component.Microsoft.Windows.DriverKit Microsoft.VisualStudio.Component.VC.Runtimes.x86.x64.Spectre -property installationPath
if (!$visualStudio) { throw 'This job needs Visual Studio 2026 with the WDK extension and x64 Spectre libraries.' }

$kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10'
$packages = @(
    @{
        File = 'winsdksetup.exe'
        Uri = 'https://download.microsoft.com/download/06fc99ac-527e-451e-a536-8866695a2e7e/KIT_BUNDLE_WINDOWSSDK_MEDIACREATION/winsdksetup.exe'
        Sha256 = '02988ea51eab2a2db53e19735e51c97a6d221ada74b9174fa0868870b9403ba0'
        Header = 'Include\10.0.28000.0\um\Windows.h'
    },
    @{
        File = 'wdksetup.exe'
        Uri = 'https://download.microsoft.com/download/eb29e759-d7ad-4541-b60c-e9774ad8c593/KIT_BUNDLE_WDK_MEDIACREATION/wdksetup.exe'
        Sha256 = 'c80040a9dba50460cae149580a41c05b32742fb0463683945905f55949caef78'
        Header = 'Include\10.0.28000.0\km\acx\km\1.1\acx.h'
    }
)
foreach ($package in $packages) {
    $header = Join-Path $kits $package.Header
    if (Test-Path -LiteralPath $header -PathType Leaf) { continue }
    $installer = Join-Path $env:RUNNER_TEMP $package.File
    Invoke-WebRequest -Uri $package.Uri -OutFile $installer
    if ((Get-FileHash -LiteralPath $installer).Hash -ne $package.Sha256) { throw "Unexpected SHA-256 for $($package.File)" }
    $setup = Start-Process -FilePath $installer -ArgumentList '/quiet', '/norestart' -Wait -PassThru -WindowStyle Hidden
    if ($setup.ExitCode -ne 0 -or !(Test-Path -LiteralPath $header -PathType Leaf)) {
        throw "$($package.File) failed to provision $header (exit $($setup.ExitCode))"
    }
}
