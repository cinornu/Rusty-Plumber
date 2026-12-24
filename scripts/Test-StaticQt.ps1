#requires -Version 7.0
[CmdletBinding()]
param([string] $Qmake = $env:QMAKE, [switch] $CheckParser)

$ErrorActionPreference = 'Stop'

function Get-LinkInputs([string] $Makefile) {
    $lines = [regex]::Matches($Makefile, '(?m)^LIBS\s*=\s*([^\r\n]+)')
    if ($lines.Count -ne 1) { throw 'Expected one qmake LIBS line.' }
    $libs = foreach ($token in [regex]::Matches($lines[0].Groups[1].Value, '(?:"[^"]*"|\S[^"\s]*)+')) {
        $arg = $token.Value.Replace('"','')
        if ($arg -notmatch '^(?:[-/]LIBPATH:.+|.+\.lib)$' -or $arg.Contains('$')) {
            throw "Unexpected qmake link input: $arg"
        }
        $arg
    }
    foreach ($name in 'qwindows','qoffscreen','Qt6Core','Qt6Gui','Qt6Widgets','Qt6OpenGL','Qt6OpenGLWidgets') {
        if (!($libs -match "(^|[\\/])$name\.lib$")) { throw "Missing static input: $name.lib" }
    }
    $libs
}

function Test-Imports([string[]] $Dump) {
    $dlls = @(@($Dump.Trim()) -match '^[^\s]+\.dll$')
    if (!$dlls.Count -or ($dlls -match '^(Qt\d|qwindows\.|qoffscreen\.)')) {
        throw "Invalid or dynamic Qt import list: $dlls"
    }
    $dlls
}

if ($CheckParser) {
    $sample = 'LIBS = /LIBPATH:"C:\Qt SDK\lib" "C:\Qt SDK\qwindows.lib" qoffscreen.lib Qt6Core.lib Qt6Gui.lib Qt6Widgets.lib Qt6OpenGL.lib Qt6OpenGLWidgets.lib user32.lib'
    $inputs = @(Get-LinkInputs $sample)
    if ($inputs.Count -ne 9 -or $inputs[0] -ne '/LIBPATH:C:\Qt SDK\lib' -or
        $inputs[1] -ne 'C:\Qt SDK\qwindows.lib') { throw 'Link input parsing failed.' }
    foreach ($bad in $sample.Replace('qwindows.lib','other.lib'), ($sample + ' $(MORE)')) {
        try { Get-LinkInputs $bad } catch { continue }
        throw 'Invalid link inputs accepted.'
    }
    if ((Test-Imports @('    KERNEL32.dll','  Summary')) -ne 'KERNEL32.dll') { throw 'Invalid imports.' }
    foreach ($bad in ' Qt6Core.dll','qwindows.dll','Summary') {
        try { Test-Imports @($bad) } catch { continue }
        throw 'Invalid imports accepted.'
    }
    Write-Host 'PASS qmake link inputs and dumpbin import checks'
    return
}

if (!$IsWindows -or $env:VSCMD_ARG_TGT_ARCH -ne 'x64') {
    throw 'Use the VS 2022 x64 Native Tools Command Prompt on Windows.'
}
if (!$Qmake) { throw 'Specify -Qmake from a static Qt 6.12.1 MSVC x64 installation.' }
$oldQmake = $env:QMAKE
$oldPath = $env:PATH
$oldPlatform = $env:QT_QPA_PLATFORM
$oldPlugins = $env:QT_PLUGIN_PATH
$oldQpa = $env:QT_QPA_PLATFORM_PLUGIN_PATH
Push-Location "$PSScriptRoot/.."
try {
    $env:QMAKE = (Get-Command $Qmake -CommandType Application).Source
    $env:PATH = "$(Split-Path $env:QMAKE);$oldPath"
    $target = 'x86_64-pc-windows-msvc'
    $out = (New-Item -Force -ItemType Directory -Path target/static-qt).FullName
    $probe = Join-Path $out ([guid]::NewGuid().ToString())
    New-Item -ItemType Directory -Path $probe | Out-Null
    Push-Location $probe
    try {
        @'
TEMPLATE = app
CONFIG -= debug debug_and_release import_plugins
CONFIG += release console
!win32-msvc:error(Expected Windows MSVC)
!equals(QT_ARCH, x86_64):error(Expected x64)
!equals(QT_VERSION, 6.12.1):error(Expected Qt 6.12.1)
!qtConfig(static):error(Expected static Qt)
QT = core gui widgets opengl openglwidgets
QTPLUGIN = qwindows qoffscreen
'@ | Set-Content -Encoding ascii probe.pro
        & $env:QMAKE -nocache -o Makefile probe.pro
        if ($LASTEXITCODE) { throw 'Static Qt configuration rejected.' }
        $libs = @(Get-LinkInputs (Get-Content -LiteralPath Makefile -Raw))
    } finally { Pop-Location }

    Write-Host "Qt link inputs: $libs"
    $flags = foreach ($lib in $libs) { '-C'; "link-arg=$lib" }
    & cargo rustc --locked --release --target $target --target-dir $out --bin rusty-plumber -- @flags
    if ($LASTEXITCODE) { throw 'CXX-Qt static link failed.' }

    $exe = Join-Path $probe 'rusty-plumber.exe'
    Copy-Item -LiteralPath "$out/$target/release/rusty-plumber.exe" -Destination $exe
    $dump = & dumpbin.exe /nologo /dependents $exe
    if ($LASTEXITCODE) { throw 'dumpbin failed.' }
    $imports = Test-Imports $dump
    Write-Host "DLL imports: $imports"
    $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
    $env:QT_PLUGIN_PATH = $null
    $env:QT_QPA_PLATFORM_PLUGIN_PATH = $null
    $env:QT_QPA_PLATFORM = 'offscreen'
    foreach ($option in '--verify-install','--self-test') {
        $run = Start-Process -FilePath $exe -ArgumentList $option -WorkingDirectory $probe -Wait -PassThru
        if ($run.ExitCode -ne 0) { throw "$option failed ($($run.ExitCode))" }
    }
    if (Test-Path -LiteralPath "$probe/userdata") { throw 'Unexpected userdata in probe.' }
    Write-Host "PASS static Qt probe: $exe ($((Get-Item $exe).Length) bytes)"
} finally {
    Pop-Location
    $env:QMAKE = $oldQmake
    $env:PATH = $oldPath
    $env:QT_QPA_PLATFORM = $oldPlatform
    $env:QT_PLUGIN_PATH = $oldPlugins
    $env:QT_QPA_PLATFORM_PLUGIN_PATH = $oldQpa
}
