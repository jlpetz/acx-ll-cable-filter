#Requires -Version 7.6
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/../../template/source/SigningEnvironment.ps1"
$dir = [IO.Directory]::CreateTempSubdirectory('queue-leaf-')
$originalRepo = $env:SIGNING_CERTIFICATE_REPOSITORY
$originalLeaf = $env:SIGNING_CERTIFICATE_BASE64
$cert = $null
$rsa = [Security.Cryptography.RSA]::Create(2048)
try {
    $req = [Security.Cryptography.X509Certificates.CertificateRequest]::new('CN=Queue fixture',$rsa,'SHA256',[Security.Cryptography.RSASignaturePadding]::Pkcs1)
    $eku = [Security.Cryptography.OidCollection]::new()
    $null = $eku.Add([Security.Cryptography.Oid]::new('1.3.6.1.5.5.7.3.3'))
    $req.CertificateExtensions.Add([Security.Cryptography.X509Certificates.X509EnhancedKeyUsageExtension]::new($eku,$false))
    $now = [DateTimeOffset]::UtcNow
    $cert = $req.CreateSelfSigned($now.AddDays(-1),$now.AddDays(5))
    $pin = $cert.GetCertHashString('SHA256')
    $doc = @{schema=1;queueId='e'*32;certificateBase64=[Convert]::ToBase64String($cert.RawData);certificateSha256=$pin}
    $commit = 'b' * 40
    function Invoke-RestMethod([string]$Uri,$MaximumRedirection,$ConnectionTimeoutSeconds,$OperationTimeoutSeconds,$ErrorAction) {
        if ($MaximumRedirection -ne 0) { throw 'Unexpected redirect handling.' }
        switch ($Uri) {
            'https://api.github.com/repos/example/certificates/git/ref/heads/main' { return @{ref='refs/heads/main';object=@{type='commit';sha=$commit}} }
            "https://raw.githubusercontent.com/example/certificates/$commit/signbouncer/certificate.json" { return ($doc | ConvertTo-Json -Compress) }
            default { throw 'Unexpected network request in the release certificate fixture.' }
        }
    }
    $file = Join-Path $dir.FullName 'build.cer'
    $env:SIGNING_CERTIFICATE_REPOSITORY = $null
    $env:SIGNING_CERTIFICATE_BASE64 = $doc.certificateBase64
    Write-ReleaseCertificate $file
    if ((Get-FileHash $file).Hash -cne $pin -or (Test-Path "$file.source.json")) { throw 'Legacy certificate resolution failed.' }
    $env:SIGNING_CERTIFICATE_REPOSITORY = 'example/certificates'
    $env:SIGNING_CERTIFICATE_BASE64 = 'unused-legacy-value'
    Write-ReleaseCertificate $file
    $source = Get-Content "$file.source.json" -Raw | ConvertFrom-Json
    if ((Get-FileHash $file).Hash -cne $pin -or $source.revision -cne $commit -or $source.queueId -cne $doc.queueId) {
        throw 'Certificate or immutable release provenance was not retained.'
    }
    $doc.certificateSha256 = '0' * 64
    $env:SIGNING_CERTIFICATE_BASE64 = $doc.certificateBase64
    $rejected = $false
    try { Write-ReleaseCertificate (Join-Path $dir.FullName 'bad.cer') } catch { $rejected = $_.Exception.Message -match 'fingerprint' }
    if (!$rejected) { throw 'A corrupt publication fell back to a per-project certificate.' }
    Write-Host 'Legacy and queue release certificate resolution passed.'
} finally {
    $env:SIGNING_CERTIFICATE_REPOSITORY = $originalRepo
    $env:SIGNING_CERTIFICATE_BASE64 = $originalLeaf
    if ($cert) { $cert.Dispose() }
    $rsa.Dispose()
    foreach ($name in 'build.cer','build.cer.source.json','bad.cer','bad.cer.source.json') { [IO.File]::Delete((Join-Path $dir.FullName $name)) }
    $dir.Delete()
}
