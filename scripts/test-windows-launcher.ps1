#requires -Version 7.0
$ErrorActionPreference = 'Stop'
Add-Type -Path "$PSScriptRoot/windows-launcher.cs"
$root = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
$cache = Join-Path $root '캐시 cache'
$zip = Join-Path $root 'package.zip'
$manifest = Join-Path $root 'files.sha256'

function Prepare-Package {
    $hashes = [IO.File]::OpenRead($manifest)
    $payload = [IO.File]::OpenRead($zip)
    try { [WindowsLauncher]::Prepare($cache, $hashes, $payload) }
    finally { $hashes.Dispose(); $payload.Dispose() }
}

try {
    $source = Join-Path $root 'source'
    New-Item -ItemType Directory -Path "$source/platforms" -Force | Out-Null
    Set-Content -LiteralPath "$source/rusty-plumber.exe" -Value 'sample'
    Set-Content -LiteralPath "$source/platforms/qwindows.dll" -Value 'plugin'
    $entries = foreach ($name in 'rusty-plumber.exe','platforms/qwindows.dll') {
        $hash = (Get-FileHash -LiteralPath "$source/$name" -Algorithm SHA256).Hash
        "$hash $name"
    }
    Set-Content -LiteralPath $manifest -Value $entries -Encoding utf8NoBOM
    Compress-Archive -Path "$source/*" -DestinationPath $zip
    $folder = Prepare-Package
    $dll = Join-Path $folder 'platforms/qwindows.dll'
    if ((Get-Content -LiteralPath $dll) -ne 'plugin') { throw 'First extraction failed.' }
    $stamp = [datetime]::UtcNow.Date.AddDays(-1)
    [IO.File]::SetLastWriteTimeUtc($dll, $stamp)
    if ((Prepare-Package) -ne $folder -or [IO.File]::GetLastWriteTimeUtc($dll) -ne $stamp) {
        throw 'Cache reuse failed.'
    }
    Set-Content -LiteralPath $dll -Value 'broken'
    $null = Prepare-Package
    if ((Get-Content -LiteralPath $dll) -ne 'plugin') { throw 'Damaged DLL reused.' }
    Set-Content -LiteralPath "$folder/unexpected.dll" -Value 'extra'
    $null = Prepare-Package
    if (Test-Path -LiteralPath "$folder/unexpected.dll") { throw 'Unexpected DLL reused.' }
    [IO.File]::Delete($dll)
    $archive = [IO.Compression.ZipFile]::Open($zip, 'Update')
    try { $null = $archive.CreateEntry('../escaped') } finally { $archive.Dispose() }
    $failed = $false
    try { $null = Prepare-Package } catch [IO.InvalidDataException] { $failed = $true }
    if (!$failed -or (Test-Path -LiteralPath "$cache/escaped") -or (Test-Path -LiteralPath $dll)) {
        throw 'Unsafe package accepted.'
    }
    Compress-Archive -Path "$source/*" -DestinationPath $zip -Force
    $null = Prepare-Package
    if (!(Test-Path -LiteralPath $dll)) { throw 'Missing DLL not recovered.' }

    $t = $false; $m = $false; $v = $false; $r = $false
    [WindowsLauncher]::ParseOptions(
        [string[]]@('--cpu', '--verify-install', '--recover-update', '--data-dir', 'custom'),
        [ref]$t, [ref]$m, [ref]$v, [ref]$r
    )
    if ($t -or $m -or !$v -or !$r) { throw 'New 5b-2 CLI options were not parsed.' }
    $badOption = $false
    try {
        [WindowsLauncher]::ParseOptions([string[]]@('--unknown-option'), [ref]$t, [ref]$m, [ref]$v, [ref]$r)
    } catch [ArgumentException] {
        $badOption = $true
    }
    if (!$badOption) { throw 'Unknown option was accepted.' }
    Write-Host 'PASS extraction, reuse, damaged/extra/missing DLL, path traversal, CLI options and recovery'
} finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
