#Requires -Version 7.6
function Find-ReleaseSignTool {
    $kits = Get-ItemPropertyValue 'HKLM:\SOFTWARE\Microsoft\Windows Kits\Installed Roots' -Name KitsRoot10
    $versions = Get-ChildItem -LiteralPath (Join-Path $kits 'bin') -Directory |
        Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } | Sort-Object { [version]$_.Name } -Descending
    foreach ($version in $versions) {
        $path = Join-Path $version.FullName 'x64/signtool.exe'
        if (!(Test-Path -LiteralPath $path -PathType Leaf)) { continue }
        $signature = Get-AuthenticodeSignature -LiteralPath $path
        if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch '(^|, )O=Microsoft Corporation(,|$)') {
            throw 'The installed x64 SDK SignTool failed the Microsoft signature check.'
        }
        return $path
    }
    throw 'Install the Windows SDK Signing Tools feature (x64).'
}

function Write-ReleaseCertificate([string]$Destination) {
    if (!$env:SIGNING_CERTIFICATE_BASE64) { throw 'Configure the SIGNING_CERTIFICATE_BASE64 repository secret with the public DER certificate.' }
    $bytes = [Convert]::FromBase64String($env:SIGNING_CERTIFICATE_BASE64)
    $leaf = [Security.Cryptography.X509Certificates.X509CertificateLoader]::LoadCertificate($bytes)
    try {
        if ([Convert]::ToBase64String($leaf.RawData) -cne [Convert]::ToBase64String($bytes)) { throw 'Expected exactly one DER certificate.' }
        $eku = $leaf.Extensions | Where-Object { $_.Oid.Value -eq '2.5.29.37' }
        if ('1.3.6.1.5.5.7.3.3' -notin @($eku.EnhancedKeyUsages.Value)) { throw 'Expected code-signing usage on the public certificate.' }
        [IO.File]::WriteAllBytes($Destination, $bytes)
    } finally { $leaf.Dispose() }
}
