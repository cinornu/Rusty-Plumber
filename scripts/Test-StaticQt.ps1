#requires -Version 7.0
[CmdletBinding()]
param(
    [string] $Qmake = $env:QMAKE,
    [switch] $CheckParser,
    [switch] $BuildQt,
    [switch] $MinimalQt,
    [switch] $StaticCrt,
    [switch] $BuildOnly,
    [switch] $AcceptQtLicense,
    [switch] $MeasureSize
)

$ErrorActionPreference = 'Stop'

function Add-ToolPathIfPresent {
    param([string[]] $Dirs)
    $current = ($env:PATH -split ';') | Where-Object { $_ }
    foreach ($dir in $Dirs) {
        if ($dir -and (Test-Path -LiteralPath $dir -PathType Container) -and ($current -notcontains $dir)) {
            $env:PATH = "$dir;$env:PATH"
            $current += $dir
        }
    }
}

function Get-LinkInputs([string] $Makefile) {
    $lines = [regex]::Matches($Makefile, '(?m)^LIBS\s*=\s*([^\r\n]+)')
    if ($lines.Count -ne 1) { throw 'Expected one qmake LIBS line.' }
    $libs = foreach ($token in [regex]::Matches($lines[0].Groups[1].Value, '(?:"[^"]*"|\S[^"\s]*)+')) {
        $arg = $token.Value.Replace('"','')
        if ($arg -notmatch '^(?:[-/]LIBPATH:.+|.+\.(?:lib|obj))$' -or $arg.Contains('$')) {
            throw "Unexpected qmake link input: $arg"
        }
        $arg
    }
    foreach ($name in 'qwindows','qoffscreen','qjpeg','Qt6Core','Qt6Gui','Qt6Widgets','Qt6OpenGL','Qt6OpenGLWidgets') {
        if (!($libs -match "(^|[\\/])$name\.lib$")) { throw "Missing static input: $name.lib" }
    }
    $libs
}

function Test-Imports([string[]] $Dump, [bool] $RequireStaticCrt = $false) {
    $dlls = @(@($Dump.Trim()) -match '^[^\s]+\.dll$')
    if (!$dlls.Count -or ($dlls -match '^(Qt\d|qwindows\.|qoffscreen\.|qjpeg\.)')) {
        throw "Invalid or dynamic Qt import list: $dlls"
    }
    if ($RequireStaticCrt -and ($dlls -match '^(?:MSVCP|VCRUNTIME|CONCRT)140(?:_\d+)?\.dll$')) {
        throw "Static CRT (/MT) build unexpectedly imports VC++ runtime DLL(s): $dlls"
    }
    $dlls
}

$qtFolderMark = '.rusty-plumber-qt-owner'
$qtVersionLine = '(?m)^[ \t]*set[ \t]*\([ \t]*QT_REPO_MODULE_VERSION[ \t]+"6\.12\.1"[ \t]*\)'

function Get-QtDisabledFeatures([string] $Profile) {
    if ($Profile -eq 'minimal') {
        return @('sql', 'printsupport', 'dbus', 'timezone')
    }
    if ($Profile -eq 'standard') {
        return @('sql', 'printsupport', 'dbus')
    }
    return @()
}

function Get-QtCrtTag([bool] $UseStaticCrt = $false) {
    if ($UseStaticCrt) { return 'MT' }
    return 'MD'
}

function Get-QtCrtName([bool] $UseStaticCrt = $false) {
    if ($UseStaticCrt) { return 'MultiThreaded' }
    return 'MultiThreadedDLL'
}

function Get-QtKitFingerprint([string] $Profile, [bool] $UseStaticCrt = $false) {
    $features = (Get-QtDisabledFeatures $Profile | ForEach-Object { "$_=off" }) -join ','
    $crtTag = Get-QtCrtTag $UseStaticCrt
    return "Rusty Plumber Qt 6.12.1 x64 MSVC /$crtTag profile=$Profile features=$features"
}

function Test-QtKitReady([string] $ReadyPath, [string] $Profile, [bool] $UseStaticCrt = $false) {
    $item = Get-Item -LiteralPath $ReadyPath -Force -ErrorAction SilentlyContinue
    if (!$item) { return $false }
    if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Not a regular Qt ready marker: $ReadyPath"
    }
    $raw = Get-Content -LiteralPath $ReadyPath -Raw
    $content = if ($null -eq $raw) { '' } else { $raw }
    $expected = Get-QtKitFingerprint $Profile $UseStaticCrt
    if ($content.Trim() -ceq $expected) { return $true }
    if ($content -eq '' -and $Profile -eq 'standard' -and !$UseStaticCrt) { return $true }
    throw "Incompatible Qt kit marker at ${ReadyPath}: expected '$expected', found '$($content.Trim())'. Move the kit directory aside and retry."
}

function Assert-QtCache([string] $Cache, [hashtable] $Expected) {
    foreach ($key in $Expected.Keys) {
        $entry = [regex]::Matches($Cache, '(?m)^{0}:[^=\r\n]+=([^\r\n]*)' -f $key)
        if ($entry.Count -ne 1 -or $entry[0].Groups[1].Value.Replace('\','/') -ne $Expected[$key].Replace('\','/')) {
            throw "Unsafe or incompatible Qt CMake cache: expected $key=$($Expected[$key]). Move the dedicated build directory aside and retry."
        }
    }
}

function Test-QtOwnedDirectory([string] $Directory, [string] $Role, [bool] $UseStaticCrt = $false) {
    $item = Get-Item -LiteralPath $Directory -Force -ErrorAction SilentlyContinue
    if (!$item) { return $false }
    if (!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Not a regular Qt $Role directory: $Directory"
    }
    $owner = Join-Path $Directory $qtFolderMark
    $crtTag = Get-QtCrtTag $UseStaticCrt
    if (!(Test-Path -LiteralPath $owner -PathType Leaf) -or
        ((Get-Item -LiteralPath $owner -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) -or
        (Get-Content -LiteralPath $owner -Raw) -cne "Rusty Plumber Qt 6.12.1 x64 MSVC /$crtTag $Role") {
        throw "Not a script-owned Qt $Role directory: $Directory. Move it aside or use -Qmake."
    }
    if (Get-ChildItem -LiteralPath $Directory -Force -Recurse -Attributes ReparsePoint | Select-Object -First 1) {
        throw "Refusing a link or junction inside the Qt $Role directory: $Directory"
    }
    return $true
}

function New-QtOwnedDirectory([string] $Directory, [string] $Role, [bool] $UseStaticCrt = $false) {
    New-Item -ItemType Directory -Path $Directory | Out-Null
    $crtTag = Get-QtCrtTag $UseStaticCrt
    Set-Content -LiteralPath (Join-Path $Directory $qtFolderMark) -NoNewline -Value "Rusty Plumber Qt 6.12.1 x64 MSVC /$crtTag $Role"
}

function Invoke-QtStep([string] $Step, [string] $Tool, [string[]] $Arguments) {
    $PSNativeCommandUseErrorActionPreference = $false
    & $Tool @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Step failed (exit $LASTEXITCODE)." }
}

function Build-StaticQt([string] $Source, [string] $Build, [string] $Prefix, [string] $Profile = 'standard', [bool] $UseStaticCrt = $false) {
    foreach ($directory in 'C:\Qt', $Source, "$Source\src", "$Source\src\corelib") {
        $item = Get-Item -LiteralPath $directory -Force
        if (!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Not a regular Qt source directory: $directory"
        }
    }
    foreach ($file in 'configure.bat', 'CMakeLists.txt', '.cmake.conf') {
        $item = Get-Item -LiteralPath "$Source\$file" -Force
        if ($item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw "Not a regular Qt source file: $item"
        }
    }
    if ((Get-Content -LiteralPath "$Source\.cmake.conf" -Raw) -cnotmatch $qtVersionLine) {
        throw "Expected official Qt 6.12.1 qtbase sources at $Source."
    }
    foreach ($inSource in 'CMakeCache.txt', 'CMakeFiles', 'build.ninja', 'config.opt') {
        if (Test-Path -LiteralPath "$Source\$inSource") { throw "Qt source contains build output: $Source\$inSource" }
    }
    if ($env:VSCMD_VER -notmatch '^17\.') { throw 'Expected the VS 2022 x64 Native Tools Command Prompt.' }
    foreach ($tool in 'cl.exe', 'link.exe', 'rc.exe', 'dumpbin.exe', 'cargo.exe') {
        Get-Command $tool -CommandType Application | Out-Null
    }
    $ownsPrefix = Test-QtOwnedDirectory $Prefix 'install' $UseStaticCrt
    $qmakeExe = "$Prefix\bin\qmake.exe"
    $ready = "$Prefix\.rp-qt-installed"
    $isReady = $ownsPrefix -and (Test-QtKitReady $ready $Profile $UseStaticCrt)
    if (!$isReady) {
        $ownsBuild = Test-QtOwnedDirectory $Build 'build' $UseStaticCrt
        if ($env:DESTDIR) { throw 'Unset DESTDIR before building and installing Qt.' }
        $cmake = (Get-Command cmake.exe -CommandType Application | Select-Object -First 1).Source
        $ninja = (Get-Command ninja.exe -CommandType Application | Select-Object -First 1).Source
        $pythonCmds = @(Get-Command python.exe -CommandType Application)
        $python = ($pythonCmds | Where-Object { $_.Source -notlike '*\Microsoft\WindowsApps\*' } | Select-Object -First 1).Source
        if (!$python) { $python = ($pythonCmds | Select-Object -First 1).Source }
        $minimum = [version]'3.22'
        if ((Get-Content -LiteralPath "$Source\CMakeLists.txt" -Raw) -match '(?i)cmake_minimum_required\(\s*VERSION\s+(\d+\.\d+(?:\.\d+)?)') {
            if ([version]$Matches[1] -gt $minimum) { $minimum = [version]$Matches[1] }
        }
        $cmakeVersion = (Invoke-QtStep 'CMake version check' $cmake @('--version')) -join ' '
        if ($cmakeVersion -notmatch '^cmake version (\d+\.\d+(?:\.\d+)?)' -or [version]$Matches[1] -lt $minimum) {
            throw "Expected CMake $minimum or newer: $cmakeVersion"
        }
        $ninjaVersion = (Invoke-QtStep 'Ninja version check' $ninja @('--version')) -join ' '
        if ($ninjaVersion -notmatch '^(\d+\.\d+(?:\.\d+)?)' -or [version]$Matches[1] -lt [version]'1.10') {
            throw "Expected Ninja 1.10 or newer: $ninjaVersion"
        }
        Invoke-QtStep 'Python 3 check' $python @('-c', 'import sys; sys.exit(sys.version_info.major != 3)')
        $crtName = Get-QtCrtName $UseStaticCrt
        $expected = @{
            CMAKE_HOME_DIRECTORY = $Source
            CMAKE_CACHEFILE_DIR = $Build
            CMAKE_INSTALL_PREFIX = $Prefix
            CMAKE_GENERATOR = 'Ninja'
            CMAKE_BUILD_TYPE = 'Release'
            BUILD_SHARED_LIBS = 'OFF'
            CMAKE_MSVC_RUNTIME_LIBRARY = $crtName
        }
        if ($UseStaticCrt) {
            $expected['FEATURE_static_runtime'] = 'ON'
        }
        foreach ($feat in Get-QtDisabledFeatures $Profile) {
            $expected["FEATURE_$feat"] = 'OFF'
        }
        if (!$ownsBuild) { New-QtOwnedDirectory $Build 'build' $UseStaticCrt }
        # A marked build may be resumed, but never trust a cache relocated from another tree.
        $cache = "$Build\CMakeCache.txt"
        if (Test-Path -LiteralPath $cache) { Assert-QtCache (Get-Content -LiteralPath $cache -Raw) $expected }
        if (!(Test-Path -LiteralPath "$Build\.rp-qt-configured" -PathType Leaf)) {
            $configure = @('-prefix', $Prefix, '-opensource', '-static', '-release', '-platform', 'win32-msvc',
                '-cmake-generator', 'Ninja', '-nomake', 'tests', '-nomake', 'examples')
            if ($UseStaticCrt) {
                $configure += '-static-runtime'
            }
            foreach ($feat in Get-QtDisabledFeatures $Profile) {
                $configure += "-no-feature-$feat"
            }
            if ($AcceptQtLicense) { $configure += '-confirm-license' }
            $configure += @('--', '-DCMAKE_C_COMPILER=cl.exe', '-DCMAKE_CXX_COMPILER=cl.exe',
                "-DCMAKE_MSVC_RUNTIME_LIBRARY=$crtName")
            Push-Location $Build
            try { Invoke-QtStep 'Qt configure' "$Source\configure.bat" $configure } finally { Pop-Location }
            Assert-QtCache (Get-Content -LiteralPath $cache -Raw) $expected
            New-Item -ItemType File -Path "$Build\.rp-qt-configured" | Out-Null
        } elseif (!(Test-Path -LiteralPath $cache -PathType Leaf)) {
            throw "Missing CMake cache in configured Qt build: $Build. Move it aside and retry."
        }
        Invoke-QtStep 'Qt build' $cmake @('--build', $Build, '--config', 'Release', '--parallel')
        if (!(Test-QtOwnedDirectory $Build 'build' $UseStaticCrt)) { throw "Qt build directory disappeared: $Build" }
        Assert-QtCache (Get-Content -LiteralPath $cache -Raw) $expected
        if (!$ownsPrefix) { New-QtOwnedDirectory $Prefix 'install' $UseStaticCrt }
        if (!(Test-QtOwnedDirectory $Prefix 'install' $UseStaticCrt)) { throw "Qt install directory disappeared: $Prefix" }
        Invoke-QtStep 'Qt install' $cmake @('--install', $Build, '--config', 'Release', '--prefix', $Prefix)
    } else {
        Write-Host "Reusing installed Qt kit: $Prefix"
    }

    if (!(Test-QtOwnedDirectory $Prefix 'install' $UseStaticCrt) -or !(Test-Path -LiteralPath $qmakeExe -PathType Leaf)) {
        throw "Qt install did not provide $qmakeExe."
    }
    $version = Invoke-QtStep 'Installed qmake version check' $qmakeExe @('-query', 'QT_VERSION')
    $location = Invoke-QtStep 'Installed qmake prefix check' $qmakeExe @('-query', 'QT_INSTALL_PREFIX')
    if ($version -ne '6.12.1' -or !$location -or $location.Replace('\','/') -ne $Prefix.Replace('\','/')) {
        throw "Unexpected installed qmake version or prefix: $version at $location."
    }
    $fingerprint = Get-QtKitFingerprint $Profile $UseStaticCrt
    Set-Content -LiteralPath $ready -NoNewline -Value $fingerprint
}

if ($CheckParser) {
    $sample = 'LIBS = /LIBPATH:"C:\Qt SDK\lib" "C:\Qt SDK\qwindows.lib" "C:\Qt SDK\lib\objects-Release\qrc_init.cpp.obj" qoffscreen.lib qjpeg.lib Qt6Core.lib Qt6Gui.lib Qt6Widgets.lib Qt6OpenGL.lib Qt6OpenGLWidgets.lib user32.lib'
    $inputs = @(Get-LinkInputs $sample)
    if ($inputs.Count -ne 11 -or $inputs[0] -ne '/LIBPATH:C:\Qt SDK\lib' -or
        $inputs[1] -ne 'C:\Qt SDK\qwindows.lib' -or
        $inputs[2] -ne 'C:\Qt SDK\lib\objects-Release\qrc_init.cpp.obj') { throw 'Link input parsing failed.' }
    foreach ($bad in $sample.Replace('qwindows.lib','other.lib'), $sample.Replace('qjpeg.lib','other.lib'), ($sample + ' $(MORE)')) {
        try { Get-LinkInputs $bad } catch { continue }
        throw 'Invalid link inputs accepted.'
    }
    if ((Test-Imports @('    KERNEL32.dll','  Summary')) -ne 'KERNEL32.dll') { throw 'Invalid imports.' }
    if ((Test-Imports @('    KERNEL32.dll','    api-ms-win-crt-runtime-l1-1-0.dll','  Summary') $true).Count -ne 2) { throw 'Valid /MT imports rejected.' }
    foreach ($bad in ' Qt6Core.dll','qwindows.dll','Summary') {
        try { Test-Imports @($bad) } catch { continue }
        throw 'Invalid imports accepted.'
    }
    foreach ($badMt in '    VCRUNTIME140.dll','    VCRUNTIME140_1.dll','    MSVCP140.dll','    MSVCP140_1.dll') {
        try { Test-Imports @('    KERNEL32.dll', $badMt) $true } catch { continue }
        throw "Dynamic VC++ runtime accepted in /MT mode: $badMt"
    }
    Write-Host 'PASS qmake link inputs and dumpbin import checks'

    if ('set(QT_REPO_MODULE_VERSION "6.12.1")' -cnotmatch $qtVersionLine -or
        'set(QT_REPO_MODULE_VERSION "6.12.10")' -cmatch $qtVersionLine) { throw 'Qt source version check failed.' }
    $expected = @{
        CMAKE_INSTALL_PREFIX = 'C:\Qt\kit'
        CMAKE_HOME_DIRECTORY = 'C:\Qt\source'
        BUILD_SHARED_LIBS = 'OFF'
        CMAKE_MSVC_RUNTIME_LIBRARY = 'MultiThreadedDLL'
        FEATURE_timezone = 'OFF'
    }
    $cache = @('CMAKE_INSTALL_PREFIX:PATH=C:/Qt/kit', 'CMAKE_HOME_DIRECTORY:INTERNAL=C:/Qt/source',
        'BUILD_SHARED_LIBS:BOOL=OFF', 'CMAKE_MSVC_RUNTIME_LIBRARY:UNINITIALIZED=MultiThreadedDLL',
        'FEATURE_timezone:BOOL=OFF') -join [Environment]::NewLine
    Assert-QtCache $cache $expected
    foreach ($bad in $cache.Replace('/kit','/other'), $cache.Replace('/source','/build'),
        $cache.Replace('BUILD_SHARED_LIBS:BOOL=OFF','BUILD_SHARED_LIBS:BOOL=ON'),
        $cache.Replace('FEATURE_timezone:BOOL=OFF','FEATURE_timezone:BOOL=ON'),
        $cache.Replace("FEATURE_timezone:BOOL=OFF",''),
        $cache.Replace('MultiThreadedDLL','MultiThreaded'),
        ($cache + [Environment]::NewLine + $cache), '') {
        try { Assert-QtCache $bad $expected } catch { continue }
        throw 'Unsafe Qt CMake cache accepted.'
    }
    $markerTmp = Join-Path ([IO.Path]::GetTempPath()) ("rp-qt-marker-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $markerTmp | Out-Null
    try {
        $marker = Join-Path $markerTmp '.rp-qt-installed'
        if (Test-QtKitReady $marker 'standard') { throw 'Absent ready marker accepted.' }
        Set-Content -LiteralPath $marker -NoNewline -Value ''
        if (!(Test-QtKitReady $marker 'standard')) { throw 'Legacy empty standard marker rejected.' }
        Set-Content -LiteralPath $marker -NoNewline -Value '   '
        $wsRejected = $false
        try { [void](Test-QtKitReady $marker 'standard') } catch { $wsRejected = $true }
        if (!$wsRejected) { throw 'Whitespace-only marker accepted for standard kit.' }
        Set-Content -LiteralPath $marker -NoNewline -Value ''
        $minimalRejected = $false
        try { [void](Test-QtKitReady $marker 'minimal') } catch { $minimalRejected = $true }
        if (!$minimalRejected) { throw 'Empty marker accepted for minimal kit.' }
        Set-Content -LiteralPath $marker -NoNewline -Value (Get-QtKitFingerprint 'minimal')
        if (!(Test-QtKitReady $marker 'minimal')) { throw 'Matching minimal marker rejected.' }
        $mtMismatchRejected = $false
        try { [void](Test-QtKitReady $marker 'minimal' $true) } catch { $mtMismatchRejected = $true }
        if (!$mtMismatchRejected) { throw '/MD marker accepted for /MT kit.' }
        Set-Content -LiteralPath $marker -NoNewline -Value (Get-QtKitFingerprint 'minimal' $true)
        if (!(Test-QtKitReady $marker 'minimal' $true)) { throw 'Matching /MT minimal marker rejected.' }
        $mdMismatchRejected = $false
        try { [void](Test-QtKitReady $marker 'minimal' $false) } catch { $mdMismatchRejected = $true }
        if (!$mdMismatchRejected) { throw '/MT marker accepted for /MD kit.' }
        $mismatchRejected = $false
        try { [void](Test-QtKitReady $marker 'standard') } catch { $mismatchRejected = $true }
        if (!$mismatchRejected) { throw 'Mismatched kit marker accepted.' }
        $dirMarker = Join-Path $markerTmp 'dir-marker'
        New-Item -ItemType Directory -Path $dirMarker | Out-Null
        $dirRejected = $false
        try { [void](Test-QtKitReady $dirMarker 'standard') } catch { $dirRejected = $true }
        if (!$dirRejected) { throw 'Directory ready marker accepted.' }
    } finally {
        Remove-Item -LiteralPath $markerTmp -Recurse -Force -ErrorAction SilentlyContinue
    }
    if (Test-QtOwnedDirectory (Join-Path $PSScriptRoot ([guid]::NewGuid().ToString())) 'build') {
        throw 'Absent Qt directory reported as owned.'
    }
    foreach ($bad in $PSScriptRoot, $PSCommandPath) {
        try { Test-QtOwnedDirectory $bad 'build' } catch { continue }
        throw 'Unowned Qt directory accepted.'
    }
    Write-Host 'PASS Qt source version, build cache, kit fingerprint and directory ownership checks'
    return
}

if (!$IsWindows) {
    throw 'Use the VS 2022 x64 Native Tools Command Prompt on Windows.'
}
if ($BuildQt -and $PSBoundParameters.ContainsKey('Qmake')) { throw 'Use either -BuildQt or -Qmake, not both.' }
if ($MinimalQt -and !$BuildQt) { throw '-MinimalQt requires -BuildQt.' }
if ($BuildOnly -and !$BuildQt) { throw '-BuildOnly requires -BuildQt.' }
if ($BuildOnly -and $MeasureSize) { throw '-BuildOnly cannot be combined with -MeasureSize.' }
if ($AcceptQtLicense -and !$BuildQt) { throw '-AcceptQtLicense requires -BuildQt.' }
if (!$BuildQt -and !$Qmake) { throw 'Specify -Qmake from a static Qt 6.12.1 MSVC x64 installation, or use -BuildQt.' }
$oldQmake = $env:QMAKE
$oldPath = $env:PATH
$oldPlatform = $env:QT_QPA_PLATFORM
$oldPlugins = $env:QT_PLUGIN_PATH
$oldQpa = $env:QT_QPA_PLATFORM_PLUGIN_PATH
$oldOpt = $env:CARGO_PROFILE_RELEASE_OPT_LEVEL
$oldTranslations = $env:RP_QT_TRANSLATIONS_DIR
$oldRustFlags = $env:RUSTFLAGS
$oldEncFlags = $env:CARGO_ENCODED_RUSTFLAGS
Push-Location "$PSScriptRoot/.."
try {
    if ($env:VSCMD_ARG_TGT_ARCH -ne 'x64') {
        $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
        $vs = if (Test-Path -LiteralPath $vswhere) {
            & $vswhere -latest -products '*' -version '[17.0,18.0)' `
                -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        }
        if (!$vs) { throw 'Use the VS 2022 x64 Native Tools Command Prompt on Windows.' }
        & "$vs\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
    }
    $vsRoot = if ($env:VSINSTALLDIR) { $env:VSINSTALLDIR.TrimEnd('\') } else { $null }
    $cargoBin = if ($env:CARGO_HOME) { Join-Path $env:CARGO_HOME 'bin' } else { Join-Path $env:USERPROFILE '.cargo\bin' }
    $toolDirs = @(
        $cargoBin,
        'C:\Qt\Tools\CMake_64\bin',
        'C:\Qt\Tools\Ninja',
        'C:\Program Files\CMake\bin',
        (Join-Path $env:LOCALAPPDATA 'Microsoft\WinGet\Links')
    )
    if ($vsRoot) {
        $toolDirs += @(
            (Join-Path $vsRoot 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin'),
            (Join-Path $vsRoot 'Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja')
        )
    }
    Add-ToolPathIfPresent $toolDirs
    $toolPath = $env:PATH

    $kitProfile = if ($BuildQt) { if ($MinimalQt) { 'minimal' } else { 'standard' } } else { 'external' }
    if ($BuildQt) {
        $env:QMAKE = $null
        $suffix = if ($MinimalQt) { 'min' } else { '' }
        $crtSuffix = if ($StaticCrt) { 'mt' } else { '' }
        $tagParts = @('rp-static')
        if ($suffix) { $tagParts += $suffix }
        if ($crtSuffix) { $tagParts += $crtSuffix }
        $tag = $tagParts -join '-'
        $buildDir = "C:\Qt\$tag-build"
        $prefix = "C:\Qt\$tag-msvc2022_64"
        $mutexName = "Global\RustyPlumber.StaticQt.$tag.6.12.1"
        $mutex = [Threading.Mutex]::new($false, $mutexName)
        try {
            try { $locked = $mutex.WaitOne(0) } catch [Threading.AbandonedMutexException] { $locked = $true }
            if (!$locked) { throw 'Another -BuildQt run is using the dedicated Qt directories.' }
            try { Build-StaticQt 'C:\Qt\rp-static-6.12.1' $buildDir $prefix $kitProfile $StaticCrt.IsPresent }
            finally { $mutex.ReleaseMutex() }
        } finally { $mutex.Dispose() }
        $Qmake = "$prefix\bin\qmake.exe"
        if ($BuildOnly) {
            Write-Host "Static Qt kit ready: $prefix ($kitProfile, $(Get-QtCrtName $StaticCrt.IsPresent))"
            return
        }
    }
    $env:QMAKE = (Get-Command $Qmake -CommandType Application | Select-Object -First 1).Source
    $env:PATH = "$(Split-Path $env:QMAKE);$toolPath"
    $qtPath = $env:PATH
    if (!$env:RP_QT_TRANSLATIONS_DIR) {
        $qtTrans = (& $env:QMAKE -query QT_INSTALL_TRANSLATIONS)
        if ($LASTEXITCODE -eq 0 -and $qtTrans -and (Test-Path -LiteralPath (Join-Path $qtTrans 'qtbase_ko.qm') -PathType Leaf)) {
            $env:RP_QT_TRANSLATIONS_DIR = $qtTrans
        }
    }
    $commitSha = ''
    try {
        $sha = (& git rev-parse HEAD 2>$null)
        if ($LASTEXITCODE -eq 0 -and $sha) {
            $commitSha = $sha.Trim()
            $dirty = (& git status --porcelain 2>$null)
            if ($LASTEXITCODE -eq 0 -and $dirty) { $commitSha += '-dirty' }
        }
    } catch {}
    $target = 'x86_64-pc-windows-msvc'
    $outRel = if ($MinimalQt -and $StaticCrt) { 'target/static-qt-min-mt' }
              elseif ($StaticCrt) { 'target/static-qt-mt' }
              elseif ($MinimalQt) { 'target/static-qt-min' }
              else { 'target/static-qt' }
    $out = (New-Item -Force -ItemType Directory -Path $outRel).FullName
    $probe = Join-Path $out ([guid]::NewGuid().ToString())
    New-Item -ItemType Directory -Path $probe | Out-Null
    Push-Location $probe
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
        & $env:QMAKE -nocache -o Makefile probe.pro
        if ($LASTEXITCODE) { throw 'Static Qt configuration rejected.' }
        $libs = @(Get-LinkInputs (Get-Content -LiteralPath Makefile -Raw))
    } finally { Pop-Location }

    Write-Host "Qt link inputs: $libs"
    $flags = @()
    if ($StaticCrt) { $flags += '-C', 'target-feature=+crt-static' }
    $flags += foreach ($lib in $libs) { '-C'; "link-arg=$lib" }
    $variants = if ($MeasureSize) { '3', 's', 'z' } else { 'default' }
    $buildPluginPath = $env:QT_PLUGIN_PATH
    $buildQpaPath = $env:QT_QPA_PLATFORM_PLUGIN_PATH
    $buildPlatform = $env:QT_QPA_PLATFORM
    foreach ($variant in $variants) {
        $buildOut = $out
        $appProbe = $probe
        $buildFlags = $flags
        if ($MeasureSize) {
            $env:PATH = $qtPath
            $env:QT_PLUGIN_PATH = $buildPluginPath
            $env:QT_QPA_PLATFORM_PLUGIN_PATH = $buildQpaPath
            $env:QT_QPA_PLATFORM = $buildPlatform
            $env:CARGO_PROFILE_RELEASE_OPT_LEVEL = $variant
            $appProbe = Join-Path $probe "opt-$variant"
            New-Item -ItemType Directory -Path $appProbe | Out-Null
            $buildOut = Join-Path $appProbe 'cargo'
            $map = Join-Path $appProbe 'rusty-plumber.map'
            $buildFlags += '-C', "link-arg=/MAP:$map"
            Write-Host "Measuring release opt-level $variant"
        }
        $env:RUSTFLAGS = $null
        $env:CARGO_ENCODED_RUSTFLAGS = ($buildFlags -join [char]0x1f)
        & cargo build --locked --release --target $target --target-dir $buildOut --bin rusty-plumber
        if ($LASTEXITCODE) { throw 'CXX-Qt static link failed.' }

        $exe = Join-Path $appProbe 'rusty-plumber.exe'
        Copy-Item -LiteralPath "$buildOut/$target/release/rusty-plumber.exe" -Destination $exe
        $dump = & dumpbin.exe /nologo /dependents $exe
        if ($LASTEXITCODE) { throw 'dumpbin failed.' }
        $imports = Test-Imports $dump $StaticCrt.IsPresent
        Write-Host "DLL imports: $imports"
        $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
        $env:QT_PLUGIN_PATH = $null
        $env:QT_QPA_PLATFORM_PLUGIN_PATH = $null
        $env:QT_QPA_PLATFORM = 'offscreen'
        foreach ($option in '--verify-install','--self-test') {
            $psi = [Diagnostics.ProcessStartInfo]::new($exe, $option)
            $psi.WorkingDirectory = $appProbe
            $psi.UseShellExecute = $false
            $psi.CreateNoWindow = $true
            $psi.RedirectStandardOutput = $true
            $psi.RedirectStandardError = $true
            $run = [Diagnostics.Process]::Start($psi)
            $outTask = $run.StandardOutput.ReadToEndAsync()
            $errTask = $run.StandardError.ReadToEndAsync()
            $run.WaitForExit()
            $stdout = $outTask.Result.Trim()
            $stderr = $errTask.Result.Trim()
            if ($run.ExitCode -ne 0) {
                if ($stdout) { Write-Host "[$option stdout]`n$stdout" }
                if ($stderr) { Write-Host "[$option stderr]`n$stderr" }
                throw "$option failed ($($run.ExitCode))"
            }
            if ($MeasureSize -and $option -eq '--self-test') {
                $bench = @(($stdout -split '\r?\n') + ($stderr -split '\r?\n') |
                    Where-Object { $_ -match '^BENCH\b' })
                $bench | Write-Host
            }
        }
        if (Test-Path -LiteralPath "$appProbe/userdata") { throw 'Unexpected userdata in probe.' }
        Write-Host "PASS static Qt probe: $exe ($((Get-Item $exe).Length) bytes)"
        if ($MeasureSize) {
            $report = & (Join-Path $PSScriptRoot 'Measure-StaticQt.ps1') -Exe $exe -Map $map -AllowMapFallback
            $mapStatus = if ($report.PSObject.Properties['ModuleEstimatedBytes']) { 'ok' } else { 'unavailable' }
            $disabledFeatures = @(Get-QtDisabledFeatures $kitProfile | ForEach-Object { "-no-feature-$_" })
            $crtLabel = if ($kitProfile -eq 'external') {
                if ($StaticCrt) { 'MultiThreaded' } else { 'MultiThreadedDLL' }
            } else { Get-QtCrtName $StaticCrt.IsPresent }
            $report | Add-Member -NotePropertyMembers @{
                OptLevel = $variant
                Bench = $bench
                MapStatus = $mapStatus
                KitProfile = $kitProfile
                QtFeatures = $disabledFeatures
                Crt = $crtLabel
                CommitSha = $commitSha
                DllImports = @($imports)
            }
            $reportPath = Join-Path $appProbe 'footprint.json'
            $report | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $reportPath
            Write-Host "Footprint opt-$variant ($($report.FileBytes) file bytes): $reportPath"
        }
    }
} finally {
    Pop-Location
    $env:QMAKE = $oldQmake
    $env:PATH = $oldPath
    $env:QT_QPA_PLATFORM = $oldPlatform
    $env:QT_PLUGIN_PATH = $oldPlugins
    $env:QT_QPA_PLATFORM_PLUGIN_PATH = $oldQpa
    $env:RP_QT_TRANSLATIONS_DIR = $oldTranslations
    $env:RUSTFLAGS = $oldRustFlags
    $env:CARGO_ENCODED_RUSTFLAGS = $oldEncFlags
    if ($MeasureSize) { $env:CARGO_PROFILE_RELEASE_OPT_LEVEL = $oldOpt }
}
