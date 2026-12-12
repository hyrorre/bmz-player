#Requires -Version 7.0
# Run in the same PowerShell session as Cargo. The SDK stays outside the package.
param(
    [string]$CacheDirectory = (Join-Path $PSScriptRoot '../.local')
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$release = 'ASIO-SDK_2.3.4_2025-10-15'
$sha256 = 'D5EBF0C20DD2C5F43771FD0C1418F4B361BF52434EE670097CFA6B3A335E2ECA'
$cache = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($CacheDirectory)
$destination = Join-Path $cache $release
$sdk = Join-Path $destination 'ASIOSDK'
$stamp = Join-Path $destination 'archive.sha256'

if (-not (Test-Path -LiteralPath $destination)) {
    $archive = New-TemporaryFile
    try {
        Invoke-WebRequest -Uri "https://download.steinberg.net/sdk_downloads/$release.zip" -OutFile $archive.FullName
        if ((Get-FileHash -LiteralPath $archive.FullName -Algorithm SHA256).Hash -ne $sha256) {
            throw 'ASIO SDK checksum mismatch'
        }
        [IO.Compression.ZipFile]::ExtractToDirectory($archive.FullName, $destination)
        [IO.File]::WriteAllText($stamp, $sha256)
    } finally {
        Remove-Item -LiteralPath $archive.FullName -Force
    }
}

if (-not (Test-Path -LiteralPath $stamp -PathType Leaf) -or [IO.File]::ReadAllText($stamp) -ne $sha256) {
    throw "Unrecognized ASIO SDK cache at $destination. Choose a different -CacheDirectory."
}
foreach ($header in 'common/asio.h', 'common/asiosys.h', 'host/asiodrivers.h', 'host/pc/asiolist.h') {
    if (-not (Test-Path -LiteralPath (Join-Path $sdk $header) -PathType Leaf)) {
        throw "Missing ASIO SDK header $header in $sdk. Choose a different -CacheDirectory."
    }
}

$env:CPAL_ASIO_DIR = $sdk
Write-Host "CPAL_ASIO_DIR=$sdk"
