#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory, Position=0)]
    [ValidateSet('test', 'release')]
    [string] $Mode,
    [string] $Qmake = $env:QMAKE,
    [switch] $SingleExe
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

function Invoke-Checked([string] $Tool, [string[]] $Arguments) {
    & $Tool @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Tool failed ($LASTEXITCODE)" }
}

function Get-PackageVersion([string] $CargoTomlPath) {
    $inPackage = $false
    foreach ($line in Get-Content -LiteralPath $CargoTomlPath) {
        if ($line -match '^\s*\[([^\]]+)\]\s*$') {
            $inPackage = ($Matches[1].Trim() -eq 'package')
            continue
        }
        if ($inPackage -and $line -match '^\s*version\s*=\s*"([^"]+)"') {
            return $Matches[1]
        }
    }
    throw "Could not determine package version from $CargoTomlPath"
}

function Test-UpdateChannelEnv() {
    $hasUrl = Test-Path Env:RP_UPDATE_MANIFEST_URL
    $hasPub = Test-Path Env:RP_UPDATE_PUBKEY_HEX
    $hasChan = Test-Path Env:RP_UPDATE_CHANNEL
    $url = if ($hasUrl) { $env:RP_UPDATE_MANIFEST_URL } else { $null }
    $pub = if ($hasPub) { $env:RP_UPDATE_PUBKEY_HEX } else { $null }
    $channel = if ($hasChan) { $env:RP_UPDATE_CHANNEL } else { $null }

    if (!$hasUrl -and !$hasPub) {
        if ($hasChan) {
            throw 'RP_UPDATE_CHANNEL is set without RP_UPDATE_MANIFEST_URL and RP_UPDATE_PUBKEY_HEX.'
        }
        Write-Host 'Update channel unconfigured (development build)'
        return
    }
    if (!$hasUrl -or !$hasPub) {
        throw 'Set both RP_UPDATE_MANIFEST_URL and RP_UPDATE_PUBKEY_HEX, or unset both for a development build.'
    }
    if ($url.Length -gt 4092 -or $url -cnotmatch '^https://[\x21-\x7e]+$' -or
        $url.Contains('\') -or $url.Contains('#') -or $url.Contains('?') -or $url.EndsWith('/')) {
        throw 'RP_UPDATE_MANIFEST_URL must be an ASCII https:// URL (<= 4092 chars) without whitespace, query, fragment, backslash, or trailing slash.'
    }
    $rest = $url.Substring(8)
    $slashIdx = $rest.IndexOf('/')
    if ($slashIdx -le 0) {
        throw 'RP_UPDATE_MANIFEST_URL must include both host and manifest path.'
    }
    $hostPart = $rest.Substring(0, $slashIdx)
    $pathPart = $rest.Substring($slashIdx + 1)
    if ($hostPart.Length -gt 253 -or !$pathPart -or $pathPart.StartsWith('/')) {
        throw 'RP_UPDATE_MANIFEST_URL has an invalid host or path.'
    }
    foreach ($label in $hostPart.Split('.')) {
        if ($label -cnotmatch '^[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?$') {
            throw "RP_UPDATE_MANIFEST_URL has an invalid host label: $label"
        }
    }
    foreach ($seg in $pathPart.Split('/')) {
        if ($seg -eq '.' -or $seg -eq '..') {
            throw 'RP_UPDATE_MANIFEST_URL path cannot contain . or .. segments.'
        }
    }
    for ($i = 0; $i -lt $pathPart.Length; $i++) {
        if ($pathPart[$i] -eq '%') {
            if ($i + 2 -ge $pathPart.Length) {
                throw 'RP_UPDATE_MANIFEST_URL has an incomplete percent-encoding.'
            }
            $hex = $pathPart.Substring($i + 1, 2)
            if ($hex -cnotmatch '^[0-9a-fA-F]{2}$') {
                throw "RP_UPDATE_MANIFEST_URL has an invalid percent-encoding: %$hex"
            }
            $b = [Convert]::ToByte($hex, 16)
            if ($b -lt 0x20 -or $b -eq 0x7f -or $b -in @(0x25, 0x2f, 0x5c, 0x2e, 0x3f, 0x23)) {
                throw "RP_UPDATE_MANIFEST_URL contains a forbidden percent-encoded byte: %$hex"
            }
            $i += 2
        }
    }
    if ($pub -cnotmatch '^[0-9a-fA-F]{64}$') {
        throw 'RP_UPDATE_PUBKEY_HEX must be an exact 64-character hex string with no surrounding whitespace.'
    }
    if ($hasChan -and $channel -cnotmatch '^[a-z0-9_-]{1,32}$') {
        throw 'RP_UPDATE_CHANNEL must match lowercase ^[a-z0-9_-]{1,32}$ with no whitespace.'
    }
    $ch = if ($hasChan) { $channel } else { 'stable' }
    Write-Host "Update channel configured ($ch): $url"
}

function Invoke-PackagedSelfTest([string] $ExePath, [string] $WorkDir) {
    $stderr = [IO.Path]::GetTempFileName()
    try {
        $check = Start-Process -FilePath $ExePath -ArgumentList '--self-test' -WorkingDirectory $WorkDir `
            -RedirectStandardError $stderr -PassThru -Wait
        if ($check.ExitCode -ne 0) {
            # Report only the check location, never the rest of the GUI process's stderr.
            $hit = Select-String -LiteralPath $stderr -Pattern '^UI check failed at [0-9]+$' `
                -CaseSensitive -ErrorAction SilentlyContinue | Select-Object -First 1
            $detail = if ($hit) { $hit.Line } else { 'no UI check location reported' }
            $font = Select-String -LiteralPath $stderr -CaseSensitive -ErrorAction SilentlyContinue `
                -Pattern '^First font: complete=[01] expected=\[[\p{L}\p{N} ._-]{0,80}\] actual=\[[\p{L}\p{N} ._-]{0,80}\]$' |
                Select-Object -First 1
            if ($hit -and $font) { $detail += "; $($font.Line)" }
            throw "Packaged Qt self-test failed ($($check.ExitCode)): $detail"
        }
    } finally {
        Remove-Item -LiteralPath $stderr -Force -ErrorAction Continue
    }
}

function Invoke-VerifyInstall([string] $ExePath, [string] $WorkDir, [string] $ExpectedVersion) {
    $psi = New-Object Diagnostics.ProcessStartInfo
    $psi.FileName = $ExePath
    $psi.Arguments = '--verify-install'
    $psi.WorkingDirectory = $WorkDir
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $proc = [Diagnostics.Process]::Start($psi)
    try {
        $outTask = $proc.StandardOutput.ReadToEndAsync()
        $errTask = $proc.StandardError.ReadToEndAsync()
        if (!$proc.WaitForExit(15000)) {
            try { $proc.Kill($true) } catch {}
            try { [void]$proc.WaitForExit(5000) } catch {}
            throw "$ExePath --verify-install timed out."
        }
        $stdout = if ($outTask.Wait(2000)) { $outTask.Result.Trim() } else { '' }
        $stderr = if ($errTask.Wait(2000)) { $errTask.Result.Trim() } else { '' }
        $expected = "rusty-plumber $ExpectedVersion"
        if ($proc.ExitCode -ne 0 -or $stdout -ne $expected) {
            throw "$ExePath --verify-install failed (exit $($proc.ExitCode), stdout '$stdout', expected '$expected', stderr '$stderr')."
        }
    } finally {
        $proc.Dispose()
    }
}

function Write-PortableZipFile([string] $Stage, [string] $OutPath) {
    if (Test-Path -LiteralPath $OutPath) { Remove-Item -LiteralPath $OutPath -Force }
    $files = Get-ChildItem -LiteralPath $Stage -Recurse -File | Sort-Object {
        [IO.Path]::GetRelativePath($Stage, $_.FullName).Replace('\', '/')
    }
    $fs = [IO.File]::Open($OutPath, [IO.FileMode]::Create, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
    try {
        $archive = New-Object IO.Compression.ZipArchive($fs, [IO.Compression.ZipArchiveMode]::Create, $true)
        try {
            foreach ($file in $files) {
                $relative = [IO.Path]::GetRelativePath($Stage, $file.FullName).Replace('\', '/')
                $entry = $archive.CreateEntry($relative, [IO.Compression.CompressionLevel]::Optimal)
                $entryStream = $entry.Open()
                try {
                    $srcStream = [IO.File]::OpenRead($file.FullName)
                    try { $srcStream.CopyTo($entryStream) } finally { $srcStream.Dispose() }
                } finally { $entryStream.Dispose() }
            }
        } finally { $archive.Dispose() }
    } finally { $fs.Dispose() }
}

function Test-PortableZip([string] $ZipPath, [string[]] $RequiredFiles) {
    $zipLen = (Get-Item -LiteralPath $ZipPath).Length
    if ($zipLen -le 0 -or $zipLen -gt 268435456) {
        throw "Portable ZIP size ($zipLen bytes) exceeds 256 MiB limit."
    }
    $archive = [IO.Compression.ZipFile]::OpenRead($ZipPath)
    try {
        $entries = @($archive.Entries)
        if ($entries.Count -eq 0 -or $entries.Count -gt 8192) {
            throw "Unexpected Portable ZIP entry count ($($entries.Count))."
        }
        $names = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
        $exactNames = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::Ordinal)
        $expanded = 0L
        foreach ($entry in $entries) {
            $name = $entry.FullName
            if (!$name -or $name.Length -gt 1024 -or $name.StartsWith('/') -or $name.EndsWith('/') -or $name.Contains('\')) {
                throw "Unsafe Portable ZIP entry path: $name"
            }
            foreach ($part in $name.Split('/')) {
                if (!$part -or $part -eq '.' -or $part -eq '..' -or $part.Length -gt 255 -or
                    $part.EndsWith('.') -or $part.EndsWith(' ') -or
                    $part -cnotmatch '^[\x20-\x7e]+$' -or $part -match '[\\/:*?"<>|~]' -or
                    $part -ieq 'userdata' -or $part -ilike '.update-*') {
                    throw "Unsafe or protected Portable ZIP path component: $name"
                }
                $stem = ($part.Split('.')[0]).TrimEnd().ToUpperInvariant()
                if ($stem -match '^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9])$') {
                    throw "Reserved Windows device name in Portable ZIP: $name"
                }
            }
            if (!$names.Add($name)) {
                throw "Duplicate or case-colliding Portable ZIP entry: $name"
            }
            [void]$exactNames.Add($name)
            $expanded += $entry.Length
            if ($expanded -gt 1073741824) {
                throw "Portable ZIP expanded size ($expanded bytes) exceeds 1 GiB limit."
            }
        }
        foreach ($req in $RequiredFiles) {
            if (!$exactNames.Contains($req)) { throw "Portable ZIP missing required file: $req" }
        }
        $extraMd = @($exactNames | Where-Object { $_ -like '*.md' -and $_ -notin @('USAGE.md', 'THIRD_PARTY.md', 'AI_API.md') })
        if ($extraMd.Count -gt 0) {
            throw "Portable ZIP contains unexpected Markdown: $($extraMd -join ', ')"
        }
        $forbiddenDlls = @(
            'opengl32sw.dll', 'dxcompiler.dll', 'dxil.dll', 'd3dcompiler_47.dll',
            'Qt6Network.dll', 'Qt6Svg.dll', 'Qt6Concurrent.dll', 'qoffscreen.dll'
        )
        $presentForbidden = @($entries | Where-Object {
            $leaf = Split-Path -Leaf $_.FullName
            $forbiddenDlls -contains $leaf
        } | ForEach-Object { $_.FullName })
        if ($presentForbidden.Count -gt 0) {
            throw "Portable ZIP contains excluded bloat DLL(s): $($presentForbidden -join ', ')"
        }
        $dlls = @($entries | Where-Object { $_.FullName -like '*.dll' })
        Write-Host "Portable ZIP validated ($($entries.Count) files, $zipLen bytes compressed, $expanded bytes expanded, $($dlls.Count) DLLs)"
        Write-Host "DLL count $($dlls.Count)"
        $dlls | Sort-Object Length -Descending | Select-Object -First 10 | ForEach-Object {
            Write-Host ("  DLL {0}: {1} bytes (compressed {2} bytes)" -f $_.FullName, $_.Length, $_.CompressedLength)
        }
    } finally {
        $archive.Dispose()
    }
}

function New-ValidatedPortableZip([string] $Stage, [string] $ZipPath, [string[]] $RequiredFiles) {
    $tmp = "$ZipPath.tmp"
    try {
        Write-PortableZipFile $Stage $tmp
        Test-PortableZip $tmp $RequiredFiles
        [IO.File]::Move($tmp, $ZipPath, $true)
    } finally {
        if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force }
    }
}

function Report-ManifestInteropTools() {
    $pyFound = $null
    foreach ($cand in @(@('python3'), @('python'), @('py', '-3'))) {
        try {
            $exe = $cand[0]
            $extra = if ($cand.Count -gt 1) { $cand[1..($cand.Count - 1)] } else { @() }
            & $exe @extra -c "import sys; raise SystemExit(0 if sys.version_info[0] == 3 else 1)" *> $null
            if ($LASTEXITCODE -eq 0) { $pyFound = ($cand -join ' '); break }
        } catch {}
    }
    $sslFound = $null
    $sslCandidates = @()
    if ($env:OPENSSL_BIN) { $sslCandidates += $env:OPENSSL_BIN }
    $sslCandidates += 'openssl'
    foreach ($base in @($env:ProgramFiles, ${env:ProgramFiles(x86)})) {
        if ($base) {
            $sslCandidates += (Join-Path $base 'Git\usr\bin\openssl.exe')
            $sslCandidates += (Join-Path $base 'OpenSSL-Win64\bin\openssl.exe')
        }
    }
    foreach ($cand in $sslCandidates) {
        try {
            & $cand version *> $null
            if ($LASTEXITCODE -eq 0) { $sslFound = $cand; break }
        } catch {}
    }
    if ($pyFound -and $sslFound) {
        Write-Host "Manifest interop tools ready (python: $pyFound, openssl: $sslFound)"
    } else {
        Write-Warning "Manifest interop tools missing (python: $(if ($pyFound) { $pyFound } else { 'missing' }), openssl: $(if ($sslFound) { $sslFound } else { 'missing' })); Python/OpenSSL interop sub-check in cargo test will be skipped unless CI/RP_REQUIRE_MANIFEST_INTEROP is set."
    }
}

function New-SingleExe([string] $Package, [string] $Stage, [string] $Compiler, [string] $AppVersion) {
    $work = Join-Path $Stage 'single-exe'
    $manifest = Join-Path $work 'files.sha256'
    $launcher = Join-Path $work 'launcher.exe'
    $output = [IO.Path]::ChangeExtension($Package, '.exe')
    $oldTestRoot = $env:RP_PACKAGE_TEST_ROOT
    $beforePath = $env:PATH
    $beforePlugins = $env:QT_PLUGIN_PATH
    $beforePlatformPlugins = $env:QT_QPA_PLATFORM_PLUGIN_PATH
    $entries = Get-ChildItem -LiteralPath $Stage -Recurse -File | Sort-Object FullName | ForEach-Object {
        $relative = [IO.Path]::GetRelativePath($Stage, $_.FullName).Replace('\','/')
        $digest = (Get-FileHash -Algorithm SHA256 -LiteralPath $_.FullName).Hash
        "$digest $relative"
    }
    New-Item -ItemType Directory -Path $work | Out-Null
    Set-Content -LiteralPath $manifest -Value $entries -Encoding utf8NoBOM
    $key = (Get-FileHash -Algorithm SHA256 -LiteralPath $manifest).Hash
    Copy-Item -LiteralPath $Package -Destination "$work/package.zip"
    $compression = Get-Item -Path "$env:SystemRoot/Microsoft.NET/assembly/GAC_MSIL/System.IO.Compression/v4.0_*/System.IO.Compression.dll" -ErrorAction SilentlyContinue |
        Select-Object -First 1 -ExpandProperty FullName
    if (!$compression) { $compression = 'System.IO.Compression.dll' }
    # .NET Framework의 csc.exe가 혼합된 경로 구분자를 잘못 해석하므로 Windows 경로로 통일한다.
    $source = Join-Path $PSScriptRoot 'windows-launcher.cs'
    $icon = Join-Path $root 'assets\rusty-plumber.ico'
    Push-Location -LiteralPath $work
    try {
        Invoke-Checked $Compiler @('/nologo','/target:winexe','/platform:x64','/optimize+',
            '/codepage:65001',"/reference:$compression",'/out:launcher.exe',
            '/resource:package.zip,package.zip','/resource:files.sha256,files.sha256',
            "/win32icon:$icon",$source)
        $env:RP_PACKAGE_TEST_ROOT = Join-Path $work 'cache'
        $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
        $env:QT_PLUGIN_PATH = $null
        $env:QT_QPA_PLATFORM_PLUGIN_PATH = $null
        $cached = Join-Path $env:RP_PACKAGE_TEST_ROOT "$key/rusty-plumber.exe"
        foreach ($pass in 'extract','reuse') {
            Invoke-VerifyInstall $launcher $work $AppVersion
            if ($pass -eq 'extract') {
                $stamp = [datetime]::UtcNow.Date.AddDays(-1)
                [IO.File]::SetLastWriteTimeUtc($cached, $stamp)
            } elseif ([IO.File]::GetLastWriteTimeUtc($cached) -ne $stamp) {
                throw 'Single EXE cache was not reused.'
            }
            Write-Host "Single EXE $pass passed"
        }
        Write-Host 'Single EXE verify-install passed'
        if (Test-Path -LiteralPath (Join-Path $work 'userdata')) {
            throw 'Single EXE verification unexpectedly created userdata directory.'
        }
        [IO.File]::Move($launcher, $output, $true)
        Write-Host "Created $output"
    } finally {
        $env:RP_PACKAGE_TEST_ROOT = $oldTestRoot
        $env:PATH = $beforePath
        $env:QT_PLUGIN_PATH = $beforePlugins
        $env:QT_QPA_PLATFORM_PLUGIN_PATH = $beforePlatformPlugins
        Pop-Location
    }
}

$root = Split-Path -Parent $PSScriptRoot
$oldPath = $env:PATH
$oldQmake = $env:QMAKE
$oldPlatform = $env:QT_QPA_PLATFORM
$oldPlugins = $env:QT_PLUGIN_PATH
$stage = $null
Push-Location -LiteralPath $root
try {
    if (!$IsWindows) { throw 'Use the x64 Native Tools Command Prompt on Windows.' }
    $appVersion = Get-PackageVersion (Join-Path $root 'Cargo.toml')
    Test-UpdateChannelEnv
    if ($SingleExe) {
        $compiler = Join-Path $env:SystemRoot 'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
        if (!(Test-Path -LiteralPath $compiler -PathType Leaf)) {
            throw 'Single EXE requires .NET Framework 4.8 x64 with csc.exe.'
        }
    }
    foreach ($tool in 'cl.exe','rc.exe','cargo.exe','rustc.exe') {
        Get-Command $tool -CommandType Application -ErrorAction Stop | Out-Null
    }
    if (!$Qmake) { $Qmake = 'qmake.exe' }
    $env:QMAKE = (Get-Command $Qmake -CommandType Application -ErrorAction Stop).Source
    $bin = Split-Path -Parent $env:QMAKE
    $env:PATH = "$bin;$oldPath"
    $qtVersion = Invoke-Checked $env:QMAKE @('-query','QT_VERSION')
    Write-Host "Qt version $qtVersion"
    if ($qtVersion -ne '6.12.1') { throw "Expected Qt 6.12.1, but qmake reports $qtVersion." }
    $deploy = Join-Path $bin 'windeployqt.exe'
    $plugins = Invoke-Checked $env:QMAKE @('-query','QT_INSTALL_PLUGINS')
    if (!(Test-Path -LiteralPath $deploy) -or !(Test-Path -LiteralPath "$plugins/platforms/qwindows.dll")) {
        throw 'Select qmake.exe from a Qt 6 MSVC 2022 x64 desktop kit.'
    }
    $target = 'x86_64-pc-windows-msvc'
    $out = Join-Path $root 'target'
    $options = @('--locked','--target',$target,'--target-dir',$out)
    $config = 'debug'
    if ($Mode -eq 'release') {
        $config = 'release'
        $options += '--release'
        Invoke-Checked 'cargo.exe' (@('build') + $options)
    } else {
        Report-ManifestInteropTools
        Invoke-Checked 'cargo.exe' (@('build','--bins','--tests') + $options)
        Invoke-Checked 'cargo.exe' (@('test') + $options)
    }

    $name = "rusty-plumber-windows-x64-$Mode"
    $stage = (New-Item -ItemType Directory -Path (Join-Path $out ([guid]::NewGuid().ToString()))).FullName
    $app = Join-Path $stage 'rusty-plumber.exe'
    Copy-Item -LiteralPath "$out/$target/$config/rusty-plumber.exe" -Destination $app
    Invoke-Checked $deploy @(
        '--release',
        '--no-compiler-runtime',
        '--no-translations',
        '--no-opengl-sw',
        '--no-system-d3d-compiler',
        '--no-system-dxc-compiler',
        '--skip-plugin-types', 'generic,iconengines,networkinformation,tls',
        '--exclude-plugins', 'qgif,qico,qsvg',
        $app
    )
    foreach ($dll in 'Qt6Core.dll','Qt6Gui.dll','Qt6Widgets.dll',
                     'Qt6OpenGL.dll','Qt6OpenGLWidgets.dll','platforms/qwindows.dll') {
        if (!(Test-Path -LiteralPath "$stage/$dll")) { throw "Missing deployed file $dll" }
    }
    Copy-Item -LiteralPath "$plugins/platforms/qoffscreen.dll" -Destination "$stage/platforms" -Force
    Set-Content -LiteralPath "$stage/qt.conf" -Value "[Paths]`nPrefix=." -Encoding ascii
    $translations = Invoke-Checked $env:QMAKE @('-query','QT_INSTALL_TRANSLATIONS')
    if (Test-Path -LiteralPath "$translations/qtbase_ko.qm") {
        New-Item -ItemType Directory -Path "$stage/translations" -Force | Out-Null
        Copy-Item -LiteralPath "$translations/qtbase_ko.qm" -Destination "$stage/translations"
    } else {
        Write-Warning 'Missing qtbase_ko.qm. Install Qt Korean translations for fallback dialogs.'
    }
    $env:QT_PLUGIN_PATH = $stage
    $env:QT_QPA_PLATFORM = 'offscreen'
    $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
    Invoke-PackagedSelfTest $app $stage
    Remove-Item -LiteralPath "$stage/platforms/qoffscreen.dll" -Force
    $env:QT_QPA_PLATFORM = $oldPlatform
    Invoke-VerifyInstall $app $stage $appVersion
    Write-Host "Verify install passed (rusty-plumber $appVersion)"
    if ((Test-Path -LiteralPath "$stage/userdata") -or (Get-ChildItem -LiteralPath $stage -Filter '.update-*')) {
        throw 'Staged package directory was polluted with userdata or update metadata during self-test.'
    }
    $env:PATH = $oldPath

    foreach ($file in 'LICENSE','USAGE.md','THIRD_PARTY.md','AI_API.md',
                       'assets/licenses/*.txt') {
        $folder = Split-Path -Parent $file
        if ($folder) { New-Item -ItemType Directory -Path "$stage/$folder" -Force | Out-Null }
        Copy-Item -Path $file -Destination "$stage/$folder"
    }
    $zip = Join-Path $out "$name.zip"
    $requiredZipFiles = @(
        'rusty-plumber.exe', 'Qt6Core.dll', 'Qt6Gui.dll', 'Qt6Widgets.dll',
        'Qt6OpenGL.dll', 'Qt6OpenGLWidgets.dll',
        'platforms/qwindows.dll', 'qt.conf',
        'LICENSE', 'USAGE.md', 'THIRD_PARTY.md', 'AI_API.md',
        'assets/licenses/Pretendard-OFL.txt', 'assets/licenses/NerdFontsSymbolsOnly.txt',
        'assets/licenses/rust-notices.txt'
    )
    New-ValidatedPortableZip $stage $zip $requiredZipFiles
    Write-Host "Created $zip"
    if ($SingleExe) { New-SingleExe $zip $stage $compiler $appVersion }
} finally {
    $env:PATH = $oldPath
    $env:QMAKE = $oldQmake
    $env:QT_QPA_PLATFORM = $oldPlatform
    $env:QT_PLUGIN_PATH = $oldPlugins
    if ($stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    Pop-Location
}
