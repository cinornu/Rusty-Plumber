#requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Position=0)]
    [ValidateSet('test', 'release')]
    [string] $Mode,
    [string] $Qmake = $env:QMAKE,
    [switch] $SingleExe,
    [switch] $StaticQt,
    [switch] $StaticCrt,
    [switch] $AllowMissingQtTranslations,
    [switch] $CheckParser
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

function Assert-BuildOptions([string] $BuildMode, [bool] $UseSingleExe, [bool] $UseStaticQt, [bool] $AllowMissingTrans, [bool] $UseStaticCrt = $false) {
    if (!$BuildMode) {
        throw 'Specify -Mode test or release.'
    }
    if ($UseStaticQt -and $UseSingleExe) {
        throw '-StaticQt and -SingleExe are mutually exclusive; static Qt already builds a single-EXE Portable ZIP without a launcher.'
    }
    if ($AllowMissingTrans -and !$UseStaticQt) {
        throw '-AllowMissingQtTranslations is only valid with -StaticQt.'
    }
    if ($UseStaticCrt -and !$UseStaticQt) {
        throw '-StaticCrt is only valid with -StaticQt.'
    }
}

function Get-QtConfigFlags([string] $QconfigText) {
    $logical = [Collections.Generic.List[string]]::new()
    $current = ''
    foreach ($raw in ($QconfigText -split '\r?\n')) {
        if ($raw.EndsWith('\')) {
            $current += $raw.Substring(0, $raw.Length - 1) + ' '
        } else {
            $logical.Add($current + $raw)
            $current = ''
        }
    }
    if ($current) { $logical.Add($current) }
    $flags = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($line in $logical) {
        $hashIdx = $line.IndexOf('#')
        $clean = if ($hashIdx -ge 0) { $line.Substring(0, $hashIdx) } else { $line }
        $clean = $clean.Trim()
        if ($clean -cnotmatch '^QT_CONFIG(?![A-Za-z0-9_.])\s*(\+=|-=|=)(.*)$') { continue }
        $op = $Matches[1]
        $rhs = $Matches[2]
        if ($op -eq '=') { $flags.Clear() }
        $enable = ($op -ne '-=')
        foreach ($tok in ($rhs -split '\s+')) {
            if (!$tok) { continue }
            if ($enable) { [void]$flags.Add($tok) } else { [void]$flags.Remove($tok) }
        }
    }
    return ,$flags
}

function Test-StaticQtConfig([string] $QconfigText) {
    $flags = Get-QtConfigFlags $QconfigText
    return ($flags.Contains('static') -and !$flags.Contains('shared'))
}

function Test-StaticRuntimeConfig([string] $QconfigText) {
    $flags = Get-QtConfigFlags $QconfigText
    return $flags.Contains('static_runtime')
}

function Get-StaticLinkInputs([string] $Makefile) {
    $lines = [regex]::Matches($Makefile, '(?m)^LIBS\s*=\s*([^\r\n]+)')
    if ($lines.Count -ne 1) { throw 'Expected one qmake LIBS line.' }
    $libs = foreach ($token in [regex]::Matches($lines[0].Groups[1].Value, '(?:"[^"]*"|\S[^"\s]*)+')) {
        $arg = $token.Value.Replace('"', '')
        if ($arg -notmatch '^(?:[-/]LIBPATH:.+|.+\.(?:lib|obj))$' -or $arg.Contains('$')) {
            throw "Unexpected qmake link input: $arg"
        }
        $arg
    }
    foreach ($name in 'qwindows', 'qoffscreen', 'qjpeg', 'Qt6Core', 'Qt6Gui', 'Qt6Widgets', 'Qt6OpenGL', 'Qt6OpenGLWidgets') {
        if (!($libs -match "(^|[\\/])$name\.lib$")) { throw "Missing static input: $name.lib" }
    }
    $libs
}

function Test-StaticImports([string[]] $Dump, [switch] $RequireStaticCrt) {
    $dlls = @(@($Dump.Trim()) -match '^[^\s]+\.dll$')
    if (!$dlls.Count -or ($dlls -match '^(Qt\d|qwindows\.|qoffscreen\.|qjpeg\.)')) {
        throw "Invalid or dynamic Qt import list: $dlls"
    }
    if ($RequireStaticCrt -and ($dlls -match '^(?:MSVCP|VCRUNTIME|CONCRT)140(?:_\d+)?\.dll$')) {
        throw "Static CRT (/MT) build unexpectedly imports VC++ runtime DLL(s): $dlls"
    }
    $dlls
}

function Resolve-StaticQtTranslations([string] $QmakeExe) {
    $candidates = @()
    if ($env:RP_QT_TRANSLATIONS_DIR) { $candidates += $env:RP_QT_TRANSLATIONS_DIR }
    try {
        $qtTrans = & $QmakeExe -query QT_INSTALL_TRANSLATIONS
        if ($LASTEXITCODE -eq 0 -and $qtTrans) { $candidates += $qtTrans.Trim() }
    } catch {}
    $candidates += 'C:\Qt\6.12.1\msvc2022_64\translations'
    foreach ($dir in $candidates) {
        if ($dir -and (Test-Path -LiteralPath (Join-Path $dir 'qtbase_ko.qm') -PathType Leaf)) {
            return $dir
        }
    }
    return $null
}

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

function Test-PortableZip([string] $ZipPath, [string[]] $RequiredFiles, [switch] $StaticPackage) {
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
        $extraMd = @($exactNames | Where-Object { $_ -like '*.md' -and $_ -notin @('THIRD_PARTY.md', 'AI_API.md') })
        if ($extraMd.Count -gt 0) {
            throw "Portable ZIP contains unexpected Markdown: $($extraMd -join ', ')"
        }
        $dlls = @($entries | Where-Object { $_.FullName -like '*.dll' })
        if ($StaticPackage) {
            if ($dlls.Count -gt 0) {
                throw "Static Qt Portable ZIP must not contain DLL(s): $(($dlls | ForEach-Object { $_.FullName }) -join ', ')"
            }
            if ($names.Contains('qt.conf')) {
                throw 'Static Qt Portable ZIP must not contain qt.conf.'
            }
        } else {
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
        }
        Write-Host "Portable ZIP validated ($($entries.Count) files, $zipLen bytes compressed, $expanded bytes expanded, $($dlls.Count) DLLs)"
        Write-Host "DLL count $($dlls.Count)"
        $dlls | Sort-Object Length -Descending | Select-Object -First 10 | ForEach-Object {
            Write-Host ("  DLL {0}: {1} bytes (compressed {2} bytes)" -f $_.FullName, $_.Length, $_.CompressedLength)
        }
    } finally {
        $archive.Dispose()
    }
}

function New-ValidatedPortableZip([string] $Stage, [string] $ZipPath, [string[]] $RequiredFiles, [switch] $StaticPackage) {
    $tmp = "$ZipPath.tmp"
    try {
        Write-PortableZipFile $Stage $tmp
        Test-PortableZip $tmp $RequiredFiles -StaticPackage:$StaticPackage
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
    $stagedRows = @(Get-ChildItem -LiteralPath $Stage -Recurse -File | ForEach-Object {
        [pscustomobject]@{
            Rel = [IO.Path]::GetRelativePath($Stage, $_.FullName).Replace('\','/')
            File = $_
        }
    })
    [Array]::Sort($stagedRows, [Comparison[object]]{
        param($a, $b)
        [StringComparer]::Ordinal.Compare($a.Rel, $b.Rel)
    })
    $entries = foreach ($row in $stagedRows) {
        $digest = (Get-FileHash -Algorithm SHA256 -LiteralPath $row.File.FullName).Hash
        "$digest $($row.Rel)"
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

if ($CheckParser) {
    Assert-BuildOptions 'release' $false $true $false $false
    Assert-BuildOptions 'release' $false $true $false $true
    Assert-BuildOptions 'release' $false $true $true $true
    Assert-BuildOptions 'test' $true $false $false $false
    foreach ($badOpt in @(
        @('release', $true, $true, $false, $false),
        @('release', $false, $false, $true, $false),
        @('release', $false, $false, $false, $true),
        @('', $false, $true, $false, $false)
    )) {
        $rejected = $false
        try { Assert-BuildOptions $badOpt[0] $badOpt[1] $badOpt[2] $badOpt[3] $badOpt[4] } catch { $rejected = $true }
        if (!$rejected) { throw "Invalid build option combination accepted: $($badOpt -join ',')" }
    }
    if (!(Test-StaticQtConfig "QT_CONFIG += release \`n static # ok")) { throw 'Static qconfig.pri rejected.' }
    if (Test-StaticQtConfig "QT_CONFIG += static`nQT_CONFIG -= static`nQT_CONFIG += shared") { throw 'Shared qconfig.pri accepted.' }
    if (Test-StaticQtConfig "QT_CONFIG_EXTRA += static") { throw 'QT_CONFIG boundary check failed.' }
    if (!(Test-StaticRuntimeConfig "QT_CONFIG += static static_runtime")) { throw 'static_runtime qconfig.pri rejected.' }
    if (Test-StaticRuntimeConfig "QT_CONFIG += static`nQT_CONFIG -= static_runtime") { throw 'Removed static_runtime accepted.' }
    $sampleLibs = 'LIBS = /LIBPATH:"C:\Qt SDK\lib" "C:\Qt SDK\qwindows.lib" qoffscreen.lib qjpeg.lib Qt6Core.lib Qt6Gui.lib Qt6Widgets.lib Qt6OpenGL.lib Qt6OpenGLWidgets.lib user32.lib'
    if (@(Get-StaticLinkInputs $sampleLibs).Count -ne 10) { throw 'Static link input parsing failed.' }
    $badLibsOk = $false
    try { [void](Get-StaticLinkInputs $sampleLibs.Replace('qjpeg.lib', 'other.lib')) } catch { $badLibsOk = $true }
    if (!$badLibsOk) { throw 'Missing qjpeg.lib accepted.' }
    if ((Test-StaticImports @('    KERNEL32.dll', '  Summary')) -ne 'KERNEL32.dll') { throw 'Valid static import list rejected.' }
    if (@(Test-StaticImports @('    KERNEL32.dll', '    api-ms-win-crt-runtime-l1-1-0.dll', '  Summary') -RequireStaticCrt).Count -ne 2) { throw 'Valid /MT import list rejected.' }
    $badImpOk = $false
    try { [void](Test-StaticImports @('    Qt6Core.dll')) } catch { $badImpOk = $true }
    if (!$badImpOk) { throw 'Dynamic Qt6Core.dll import accepted.' }
    foreach ($badVc in '    VCRUNTIME140.dll', '    VCRUNTIME140_1.dll', '    MSVCP140.dll', '    MSVCP140_1.dll') {
        $vcRejected = $false
        try { [void](Test-StaticImports @('    KERNEL32.dll', $badVc) -RequireStaticCrt) } catch { $vcRejected = $true }
        if (!$vcRejected) { throw "VC++ runtime DLL accepted in /MT mode: $badVc" }
    }

    $tmpDir = Join-Path ([IO.Path]::GetTempPath()) ("rp-buildwin-" + [guid]::NewGuid().ToString('N'))
    $stageTmp = Join-Path $tmpDir 'stage'
    $zipTmp = Join-Path $tmpDir 'static.zip'
    New-Item -ItemType Directory -Path "$stageTmp/assets/licenses" -Force | Out-Null
    try {
        $reqStatic = @(
            'rusty-plumber.exe', 'LICENSE', 'THIRD_PARTY.md', 'AI_API.md',
            'assets/licenses/Pretendard-OFL.txt', 'assets/licenses/NerdFontsSymbolsOnly.txt',
            'assets/licenses/rust-notices.txt', 'assets/licenses/Qt-static.txt',
            'assets/licenses/Qt-static-thirdparty.txt'
        )
        foreach ($rel in $reqStatic) {
            Set-Content -LiteralPath (Join-Path $stageTmp $rel) -Value 'ok' -Encoding ascii
        }
        New-ValidatedPortableZip $stageTmp $zipTmp $reqStatic -StaticPackage
        Set-Content -LiteralPath (Join-Path $stageTmp 'USAGE.md') -Value 'unexpected' -Encoding ascii
        $extraMdRejected = $false
        try { New-ValidatedPortableZip $stageTmp $zipTmp $reqStatic -StaticPackage } catch { $extraMdRejected = $true }
        if (!$extraMdRejected) { throw 'Static Portable ZIP accepted unexpected Markdown (USAGE.md).' }
        Remove-Item -LiteralPath (Join-Path $stageTmp 'USAGE.md') -Force
        Set-Content -LiteralPath (Join-Path $stageTmp 'Qt6Core.dll') -Value 'dll' -Encoding ascii
        $dllRejected = $false
        try { New-ValidatedPortableZip $stageTmp $zipTmp $reqStatic -StaticPackage } catch { $dllRejected = $true }
        if (!$dllRejected) { throw 'Static Portable ZIP accepted DLL.' }
        Remove-Item -LiteralPath (Join-Path $stageTmp 'Qt6Core.dll') -Force
        Set-Content -LiteralPath (Join-Path $stageTmp 'qt.conf') -Value "[Paths]`nPrefix=." -Encoding ascii
        $confRejected = $false
        try { New-ValidatedPortableZip $stageTmp $zipTmp $reqStatic -StaticPackage } catch { $confRejected = $true }
        if (!$confRejected) { throw 'Static Portable ZIP accepted qt.conf.' }
    } finally {
        Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
    Write-Host 'PASS build-windows.ps1 static option, qconfig, link, import and 0-DLL ZIP checks'
    return
}

$root = Split-Path -Parent $PSScriptRoot
$oldPath = $env:PATH
$oldQmake = $env:QMAKE
$oldPlatform = $env:QT_QPA_PLATFORM
$oldPlugins = $env:QT_PLUGIN_PATH
$oldQpa = $env:QT_QPA_PLATFORM_PLUGIN_PATH
$oldOpt = $env:CARGO_PROFILE_RELEASE_OPT_LEVEL
$oldEncFlags = $env:CARGO_ENCODED_RUSTFLAGS
$oldRustFlags = $env:RUSTFLAGS
$oldTranslations = $env:RP_QT_TRANSLATIONS_DIR
$oldRequireI18n = $env:RP_REQUIRE_QT_I18N
$stage = $null
$probe = $null
Push-Location -LiteralPath $root
try {
    Assert-BuildOptions $Mode $SingleExe.IsPresent $StaticQt.IsPresent $AllowMissingQtTranslations.IsPresent $StaticCrt.IsPresent
    if (!$IsWindows) { throw 'Use the x64 Native Tools Command Prompt on Windows.' }
    $appVersion = Get-PackageVersion (Join-Path $root 'Cargo.toml')
    Test-UpdateChannelEnv
    if ($SingleExe) {
        $compiler = Join-Path $env:SystemRoot 'Microsoft.NET/Framework64/v4.0.30319/csc.exe'
        if (!(Test-Path -LiteralPath $compiler -PathType Leaf)) {
            throw 'Single EXE requires .NET Framework 4.8 x64 with csc.exe.'
        }
    }
    $reqTools = @('cl.exe', 'rc.exe', 'cargo.exe', 'rustc.exe')
    if ($StaticQt) { $reqTools += 'dumpbin.exe' }
    foreach ($tool in $reqTools) {
        Get-Command $tool -CommandType Application -ErrorAction Stop | Out-Null
    }
    if (!$Qmake) { $Qmake = 'qmake.exe' }
    $env:QMAKE = (Get-Command $Qmake -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
    $bin = Split-Path -Parent $env:QMAKE
    $env:PATH = "$bin;$oldPath"
    $qtVersion = Invoke-Checked $env:QMAKE @('-query', 'QT_VERSION')
    Write-Host "Qt version $qtVersion"
    if ($qtVersion -ne '6.12.1') { throw "Expected Qt 6.12.1, but qmake reports $qtVersion." }
    $target = 'x86_64-pc-windows-msvc'

    if ($StaticQt) {
        $archData = Invoke-Checked $env:QMAKE @('-query', 'QT_INSTALL_ARCHDATA')
        $qconfigPath = Join-Path $archData 'mkspecs\qconfig.pri'
        $qconfigText = if (Test-Path -LiteralPath $qconfigPath -PathType Leaf) {
            Get-Content -LiteralPath $qconfigPath -Raw
        } else { '' }
        if (!$qconfigText -or !(Test-StaticQtConfig $qconfigText)) {
            throw "Expected a static Qt 6.12.1 kit, but $qconfigPath is not configured as static."
        }
        $kitStaticRuntime = Test-StaticRuntimeConfig $qconfigText
        if ($StaticCrt -and !$kitStaticRuntime) {
            throw "Expected a /MT (-static-runtime) static Qt 6.12.1 kit, but $qconfigPath is configured for /MD."
        }
        if (!$StaticCrt -and $kitStaticRuntime) {
            throw "Static Qt kit at $qconfigPath is configured for /MT (-static-runtime); pass -StaticCrt or select an /MD kit."
        }
        $resolvedTrans = Resolve-StaticQtTranslations $env:QMAKE
        if ($resolvedTrans) {
            $env:RP_QT_TRANSLATIONS_DIR = $resolvedTrans
            Write-Host "Qt Korean translations: $resolvedTrans"
        } elseif ($Mode -eq 'release' -and !$AllowMissingQtTranslations) {
            throw 'Static release build requires qtbase_ko.qm (set RP_QT_TRANSLATIONS_DIR or pass -AllowMissingQtTranslations).'
        } else {
            Write-Warning 'Static Qt build: qtbase_ko.qm not found; Qt built-in dialogs may fall back to English.'
        }
        if ($Mode -eq 'release' -and !$AllowMissingQtTranslations) {
            $env:RP_REQUIRE_QT_I18N = '1'
        } else {
            $env:RP_REQUIRE_QT_I18N = $null
        }

        $outRel = if ($StaticCrt) { 'target\static-qt-pkg-mt' } else { 'target\static-qt-pkg' }
        $out = (New-Item -Force -ItemType Directory -Path (Join-Path $root $outRel)).FullName
        $probe = Join-Path $out ([guid]::NewGuid().ToString())
        New-Item -ItemType Directory -Path $probe | Out-Null
        Push-Location -LiteralPath $probe
        try {
            $crtCheck = if ($StaticCrt) {
                '!contains(QT_CONFIG, static_runtime):error(Expected static_runtime Qt (/MT))'
            } else {
                'contains(QT_CONFIG, static_runtime):error(Expected dynamic-runtime Qt (/MD))'
            }
            @"
TEMPLATE = app
CONFIG -= debug debug_and_release import_plugins
CONFIG += release console
!win32-msvc:error(Expected Windows MSVC)
!equals(QT_ARCH, x86_64):error(Expected x64)
!equals(QT_VERSION, 6.12.1):error(Expected Qt 6.12.1)
!qtConfig(static):error(Expected static Qt)
$crtCheck
QT = core gui widgets opengl openglwidgets
QTPLUGIN = qwindows qoffscreen qjpeg
"@ | Set-Content -Encoding ascii probe.pro
            Invoke-Checked $env:QMAKE @('-nocache', '-o', 'Makefile', 'probe.pro')
            $libs = @(Get-StaticLinkInputs (Get-Content -LiteralPath Makefile -Raw))
        } finally { Pop-Location }
        $linkFlags = @()
        if ($StaticCrt) { $linkFlags += '-C', 'target-feature=+crt-static' }
        $linkFlags += foreach ($lib in $libs) { '-C'; "link-arg=$lib" }
        $env:RUSTFLAGS = $null
        $env:CARGO_ENCODED_RUSTFLAGS = ($linkFlags -join [char]0x1f)
        if ($Mode -eq 'release' -and !$env:CARGO_PROFILE_RELEASE_OPT_LEVEL) {
            $env:CARGO_PROFILE_RELEASE_OPT_LEVEL = 'z'
        }

        $options = @('--locked', '--target', $target, '--target-dir', $out)
        $config = 'debug'
        if ($Mode -eq 'release') {
            $config = 'release'
            $options += '--release'
            Invoke-Checked 'cargo.exe' (@('build') + $options)
        } else {
            Report-ManifestInteropTools
            Invoke-Checked 'cargo.exe' (@('build', '--bins', '--tests') + $options)
            Invoke-Checked 'cargo.exe' (@('test') + $options)
        }

        $name = "rusty-plumber-windows-x64-static-$Mode"
        $stage = (New-Item -ItemType Directory -Path (Join-Path $out ([guid]::NewGuid().ToString()))).FullName
        $app = Join-Path $stage 'rusty-plumber.exe'
        Copy-Item -LiteralPath "$out/$target/$config/rusty-plumber.exe" -Destination $app
        $dump = Invoke-Checked 'dumpbin.exe' @('/nologo', '/dependents', $app)
        $imports = Test-StaticImports $dump -RequireStaticCrt:$StaticCrt
        Write-Host "Static Qt DLL imports ($(if ($StaticCrt) { '/MT' } else { '/MD' })): $($imports -join ', ')"

        $env:QT_PLUGIN_PATH = $null
        $env:QT_QPA_PLATFORM_PLUGIN_PATH = $null
        $env:QT_QPA_PLATFORM = 'offscreen'
        $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
        Invoke-PackagedSelfTest $app $stage
        $env:QT_QPA_PLATFORM = $oldPlatform
        Invoke-VerifyInstall $app $stage $appVersion
        Write-Host "Verify install passed (rusty-plumber $appVersion)"
        if ((Test-Path -LiteralPath "$stage/userdata") -or (Get-ChildItem -LiteralPath $stage -Filter '.update-*')) {
            throw 'Staged package directory was polluted with userdata or update metadata during self-test.'
        }
        $env:PATH = $oldPath

        foreach ($file in 'LICENSE', 'docs/AI_API.md') {
            Copy-Item -LiteralPath $file -Destination $stage
        }
        $thirdParty = (Get-Content -LiteralPath 'docs/THIRD_PARTY.md' -Raw).Replace('](../', '](')
        [IO.File]::WriteAllText((Join-Path $stage 'THIRD_PARTY.md'), $thirdParty, (New-Object Text.UTF8Encoding($false)))
        New-Item -ItemType Directory -Path "$stage/assets/licenses" -Force | Out-Null
        Copy-Item -Path 'assets/licenses/*.txt' -Destination "$stage/assets/licenses"
        $zip = Join-Path (Join-Path $root 'target') "$name.zip"
        $requiredStaticZipFiles = @(
            'rusty-plumber.exe',
            'LICENSE', 'THIRD_PARTY.md', 'AI_API.md',
            'assets/licenses/Pretendard-OFL.txt', 'assets/licenses/NerdFontsSymbolsOnly.txt',
            'assets/licenses/rust-notices.txt', 'assets/licenses/Qt-static.txt',
            'assets/licenses/Qt-static-thirdparty.txt'
        )
        New-ValidatedPortableZip $stage $zip $requiredStaticZipFiles -StaticPackage
        Write-Host "Created $zip"
    } else {
        $deploy = Join-Path $bin 'windeployqt.exe'
        $plugins = Invoke-Checked $env:QMAKE @('-query', 'QT_INSTALL_PLUGINS')
        if (!(Test-Path -LiteralPath $deploy) -or !(Test-Path -LiteralPath "$plugins/platforms/qwindows.dll")) {
            throw 'Select qmake.exe from a Qt 6 MSVC 2022 x64 desktop kit.'
        }
        $out = Join-Path $root 'target'
        $options = @('--locked', '--target', $target, '--target-dir', $out)
        $config = 'debug'
        if ($Mode -eq 'release') {
            $config = 'release'
            $options += '--release'
            Invoke-Checked 'cargo.exe' (@('build') + $options)
        } else {
            Report-ManifestInteropTools
            Invoke-Checked 'cargo.exe' (@('build', '--bins', '--tests') + $options)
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
        foreach ($dll in 'Qt6Core.dll', 'Qt6Gui.dll', 'Qt6Widgets.dll',
                         'Qt6OpenGL.dll', 'Qt6OpenGLWidgets.dll', 'platforms/qwindows.dll') {
            if (!(Test-Path -LiteralPath "$stage/$dll")) { throw "Missing deployed file $dll" }
        }
        Copy-Item -LiteralPath "$plugins/platforms/qoffscreen.dll" -Destination "$stage/platforms" -Force
        Set-Content -LiteralPath "$stage/qt.conf" -Value "[Paths]`nPrefix=." -Encoding ascii
        $translations = Invoke-Checked $env:QMAKE @('-query', 'QT_INSTALL_TRANSLATIONS')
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

        foreach ($file in 'LICENSE', 'docs/AI_API.md') {
            Copy-Item -LiteralPath $file -Destination $stage
        }
        $thirdParty = (Get-Content -LiteralPath 'docs/THIRD_PARTY.md' -Raw).Replace('](../', '](')
        [IO.File]::WriteAllText((Join-Path $stage 'THIRD_PARTY.md'), $thirdParty, (New-Object Text.UTF8Encoding($false)))
        New-Item -ItemType Directory -Path "$stage/assets/licenses" -Force | Out-Null
        Copy-Item -Path 'assets/licenses/*.txt' -Destination "$stage/assets/licenses"
        $zip = Join-Path $out "$name.zip"
        $requiredZipFiles = @(
            'rusty-plumber.exe', 'Qt6Core.dll', 'Qt6Gui.dll', 'Qt6Widgets.dll',
            'Qt6OpenGL.dll', 'Qt6OpenGLWidgets.dll',
            'platforms/qwindows.dll', 'qt.conf',
            'LICENSE', 'THIRD_PARTY.md', 'AI_API.md',
            'assets/licenses/Pretendard-OFL.txt', 'assets/licenses/NerdFontsSymbolsOnly.txt',
            'assets/licenses/rust-notices.txt'
        )
        New-ValidatedPortableZip $stage $zip $requiredZipFiles
        Write-Host "Created $zip"
        if ($SingleExe) { New-SingleExe $zip $stage $compiler $appVersion }
    }
} finally {
    $env:PATH = $oldPath
    $env:QMAKE = $oldQmake
    $env:QT_QPA_PLATFORM = $oldPlatform
    $env:QT_PLUGIN_PATH = $oldPlugins
    $env:QT_QPA_PLATFORM_PLUGIN_PATH = $oldQpa
    $env:CARGO_PROFILE_RELEASE_OPT_LEVEL = $oldOpt
    $env:CARGO_ENCODED_RUSTFLAGS = $oldEncFlags
    $env:RUSTFLAGS = $oldRustFlags
    $env:RP_QT_TRANSLATIONS_DIR = $oldTranslations
    $env:RP_REQUIRE_QT_I18N = $oldRequireI18n
    if ($stage) { Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue }
    if ($probe) { Remove-Item -LiteralPath $probe -Recurse -Force -ErrorAction SilentlyContinue }
    Pop-Location
}
