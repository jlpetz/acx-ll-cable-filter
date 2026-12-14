#Requires -Version 7.6
# Application-repository jobs retain the unsigned executables and SignTool's templates between build, package and verification.
function Invoke-ReleaseDigestGeneration([string]$SignTool, [string]$Directory, [string]$Certificate, [string[]]$Files) {
    & $SignTool sign /dg $Directory /nph /fd SHA256 /f $Certificate @Files
    if ($LASTEXITCODE -ne 0) { throw "Failed to create Authenticode signing requests (SignTool exit $LASTEXITCODE)." }
}

function New-ReleaseSigningTemplates([string]$SignTool, [string[]]$Names, [string]$Originals, [string]$Templates, [string]$Certificate) {
    $null = New-Item -ItemType Directory -Path $Templates -ErrorAction Stop
    # SignTool /dg can write to the PE while preparing a request. Preserve the exact unsigned bytes for later verification.
    $work = [IO.Directory]::CreateTempSubdirectory('release-request-')
    try {
        $files = @(foreach ($name in $Names) {
            $original = Join-Path $Originals $name
            if ((Get-AuthenticodeSignature -LiteralPath $original).Status -ne 'NotSigned') { throw "Expected an unsigned executable for $name." }
            $copy = Join-Path $work.FullName $name
            [IO.File]::Copy($original, $copy)
            $copy
        })
        Invoke-ReleaseDigestGeneration $SignTool $Templates $Certificate $files
    } finally {
        foreach ($name in $Names) { [IO.File]::Delete((Join-Path $work.FullName $name)) }
        $work.Delete()
    }
    foreach ($name in $Names) {
        foreach ($suffix in '.p7u', '.dig') {
            $part = Get-Item -LiteralPath (Join-Path $Templates "$name$suffix") -ErrorAction Stop
            if (!$part.Length) { throw "Empty SignTool output for $name$suffix." }
        }
    }
}

function Read-ReleaseBase64([string]$Path, [int]$Bytes) {
    $file = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    if ($file -isnot [IO.FileInfo] -or $file.LinkType -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        $file.Length -ne (4 * [Math]::Ceiling($Bytes / 3.0))) { throw "Unexpected size or type for $($file.Name)." }
    $encoded = [IO.File]::ReadAllText($file.FullName, [Text.Encoding]::ASCII)
    $decoded = [Convert]::FromBase64String($encoded)
    if ($decoded.Length -ne $Bytes -or [Convert]::ToBase64String($decoded) -cne $encoded) { throw "Invalid base64 in $($file.Name)." }
    return ,$decoded
}

function Complete-ReleaseSigningBatch([string]$SignTool, [string[]]$Names, [string]$Originals, [string]$Templates,
    [string]$Signatures, [string]$Destination, [string]$Certificate, [string]$CertificateSha256, [uri]$TimestampUrl = "http://timestamp.digicert.com") {
    $expected = @($Names | ForEach-Object { "$_.dig.signed" })
    $items = @(Get-ChildItem -LiteralPath $Signatures -Force -ErrorAction Stop)
    if ($items.Count -ne $expected.Count -or ($items | Where-Object { $_.Name -cnotin $expected })) {
        throw 'The signer returned an unexpected set of signature files.'
    }
    $leaf = [Security.Cryptography.X509Certificates.X509CertificateLoader]::LoadCertificateFromFile($Certificate)
    try {
        if ($leaf.GetCertHashString([Security.Cryptography.HashAlgorithmName]::SHA256) -cne $CertificateSha256) {
            throw 'The request certificate differs from the leaf approved by the signing policy.'
        }
        $rsa = [Security.Cryptography.X509Certificates.RSACertificateExtensions]::GetRSAPublicKey($leaf)
        if (!$rsa) { throw 'This signing protocol requires an RSA code-signing certificate.' }
        try {
            foreach ($name in $Names) {
                $digest = Read-ReleaseBase64 (Join-Path $Templates "$name.dig") 32
                $signature = Read-ReleaseBase64 (Join-Path $Signatures "$name.dig.signed") ($rsa.KeySize / 8)
                if (!$rsa.VerifyHash($digest, $signature, 'SHA256', [Security.Cryptography.RSASignaturePadding]::Pkcs1)) {
                    throw "The returned signature does not match the original signing request for $name."
                }
            }
        } finally { $rsa.Dispose() }
    } finally { $leaf.Dispose() }

    # /di reads the archived .p7u and the detached signature using the executable's basename.
    # Work on fresh copies. Publish the batch to downstream steps only after every timestamp succeeds.
    $work = [IO.Directory]::CreateTempSubdirectory('release-attach-')
    $staging = [IO.DirectoryInfo]::new("$Destination-$([guid]::NewGuid().ToString('N'))")
    try {
        $staging.Create()
        $files = @(foreach ($name in $Names) {
            $path = Join-Path $staging.FullName $name
            [IO.File]::Copy((Join-Path $Originals $name), $path)
            $path
        })
        # /di needs /dg's placeholder in each PE. Recreate it on the fresh copies and bind them to the archived request.
        Invoke-ReleaseDigestGeneration $SignTool $work.FullName $Certificate $files
        foreach ($name in $Names) {
            if ([IO.File]::ReadAllText((Join-Path $work.FullName "$name.dig")) -cne [IO.File]::ReadAllText((Join-Path $Templates "$name.dig"))) {
                throw "The executable no longer matches the approved signing request for $name."
            }
            [IO.File]::Copy((Join-Path $Templates "$name.p7u"), (Join-Path $work.FullName "$name.p7u"), $true)
            [IO.File]::Copy((Join-Path $Signatures "$name.dig.signed"), (Join-Path $work.FullName "$name.dig.signed"))
        }
        & $SignTool sign /di $work.FullName @files
        if ($LASTEXITCODE -ne 0) { throw "Failed to attach the Authenticode signatures (SignTool exit $LASTEXITCODE)." }
        & $SignTool timestamp /tr $TimestampUrl.AbsoluteUri /td SHA256 @files
        if ($LASTEXITCODE -ne 0) { throw "RFC 3161 timestamping failed (SignTool exit $LASTEXITCODE)." }
        [IO.Directory]::Move($staging.FullName, $Destination)
    } finally {
        # These new directories contain only the fixed filenames copied above. Leave unexpected entries for inspection.
        foreach ($name in $Names) {
            [IO.File]::Delete((Join-Path $work.FullName "$name.dig"))
            [IO.File]::Delete((Join-Path $work.FullName "$name.p7u"))
            [IO.File]::Delete((Join-Path $work.FullName "$name.dig.signed"))
            if ([IO.Directory]::Exists($staging.FullName)) { [IO.File]::Delete((Join-Path $staging.FullName $name)) }
        }
        $work.Delete()
        if ([IO.Directory]::Exists($staging.FullName)) { $staging.Delete() }
    }
}

function Assert-SigningOnlyChange([string]$Original, [string]$Signed) {
    # Authenticode may change only CheckSum and the security directory and append zero alignment padding and WIN_CERTIFICATE.
    # Comparing all original bytes also covers overlays, including Inno's compressed installer data.
    [byte[]]$before = [IO.File]::ReadAllBytes($Original)
    [byte[]]$after = [IO.File]::ReadAllBytes($Signed)
    if ([BitConverter]::ToUInt16($before, 0) -ne 0x5a4d) { throw "Missing MZ header: $Original" }
    $pe = [BitConverter]::ToInt32($before, 0x3c)
    $optional = $pe + 24
    if ($pe -lt 0x40 -or [BitConverter]::ToUInt32($before, $pe) -ne 0x4550 -or
        [BitConverter]::ToUInt16($before, $pe + 4) -ne 0x8664 -or [BitConverter]::ToUInt16($before, $optional) -ne 0x20b -or
        [BitConverter]::ToUInt16($before, $pe + 20) -lt 152 -or [BitConverter]::ToUInt32($before, $optional + 108) -lt 5) {
        throw "Expected an x64 PE32+ file with a certificate directory: $Original"
    }
    $checksum = $optional + 64
    $security = $optional + 112 + 4 * 8
    if ([BitConverter]::ToUInt64($before, $security) -ne 0) { throw "Expected unsigned input: $Original" }
    $start = [BitConverter]::ToUInt32($after, $security)
    $size = [BitConverter]::ToUInt32($after, $security + 4)
    $alignedSize = ($before.LongLength + 7) -band -8L
    if ($start -ne $alignedSize -or $size -lt 8 -or ([long]$start + $size) -ne $after.LongLength) {
        throw "Unexpected Authenticode directory or file length in $Signed."
    }
    for ($i = $before.Length; $i -lt $start; $i++) {
        if ($after[$i] -ne 0) { throw "Unexpected pre-signature padding in $Signed." }
    }
    [Array]::Copy($before, $checksum, $after, $checksum, 4)
    [Array]::Copy($before, $security, $after, $security, 8)
    $hash = [Security.Cryptography.SHA256]::Create()
    try {
        if ([Convert]::ToHexString($hash.ComputeHash($before)) -ne [Convert]::ToHexString($hash.ComputeHash($after, 0, $before.Length))) {
            throw "The signing result contains changes to the original PE: $Signed"
        }
    } finally {
        $hash.Dispose()
    }
}

function Assert-TrustedSignature([string]$File, [string]$SignTool, [string]$CertificateSha256) {
    & $signTool verify /pa /all /tw $File
    if ($LASTEXITCODE -ne 0) { throw "SignTool verification failed or warned for $File (exit $LASTEXITCODE)." }
    $signature = Get-AuthenticodeSignature -LiteralPath $File
    $hashAlgorithm = [Security.Cryptography.HashAlgorithmName]::SHA256
    if ($signature.SignatureType -ne 'Authenticode' -or $signature.Status -ne 'Valid' -or
        $signature.SignerCertificate.GetCertHashString($hashAlgorithm) -ne $CertificateSha256 -or -not $signature.TimeStamperCertificate) {
        throw "Expected a valid, timestamped Authenticode signature from certificate SHA-256 $CertificateSha256 on $File."
    }
    # /tw requires a timestamp but accepts the older Authenticode countersignature too. Read the embedded RFC 3161 token
    # and its message-imprint algorithm after Windows has verified both chains.
    $stream = [IO.File]::OpenRead($File)
    $peReader = [Reflection.PortableExecutable.PEReader]::new($stream)
    try {
        $directory = $peReader.PEHeaders.PEHeader.CertificateTableDirectory
        $stream.Position = $directory.RelativeVirtualAddress
        $binary = [IO.BinaryReader]::new($stream)
        $length = $binary.ReadUInt32()
        if ($length -lt 8 -or (([long]$length + 7) -band -8L) -ne $directory.Size -or
            $binary.ReadUInt16() -ne 0x200 -or $binary.ReadUInt16() -ne 2) {
            throw "Expected one embedded PKCS#7 certificate record on $File."
        }
        $cms = [Security.Cryptography.Pkcs.SignedCms]::new()
        $cms.Decode($binary.ReadBytes($length - 8))
    } finally {
        $peReader.Dispose()
        $stream.Dispose()
    }
    $sha256 = '2.16.840.1.101.3.4.2.1'
    $info = $cms.SignerInfos[0]
    $timestamps = @($info.UnsignedAttributes | Where-Object { $_.Oid.Value -eq '1.3.6.1.4.1.311.3.3.1' })
    $token = $null
    $consumed = 0
    if ($cms.SignerInfos.Count -ne 1 -or $info.Certificate.GetCertHashString($hashAlgorithm) -ne $CertificateSha256 -or
        $info.DigestAlgorithm.Value -ne $sha256 -or
        $timestamps.Count -ne 1 -or $timestamps[0].Values.Count -ne 1 -or
        -not [Security.Cryptography.Pkcs.Rfc3161TimestampToken]::TryDecode($timestamps[0].Values[0].RawData, [ref]$token, [ref]$consumed) -or
        $consumed -ne $timestamps[0].Values[0].RawData.Length -or $token.TokenInfo.HashAlgorithmId.Value -ne $sha256) {
        throw "Expected one SHA-256 signature with an RFC 3161 SHA-256 timestamp on $File."
    }
}
