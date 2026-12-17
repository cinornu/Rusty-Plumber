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
function Invoke-Checked([string] $Tool, [string[]] $Arguments) {
    & $Tool @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Tool failed ($LASTEXITCODE)" }
}

function New-SingleExe([string] $Package, [string] $Stage, [string] $Compiler) {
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
            $run = Start-Process -FilePath $launcher -ArgumentList '--self-test' -WorkingDirectory $work -Wait -PassThru
            if ($run.ExitCode -ne 0) { throw "Single EXE $pass failed ($($run.ExitCode))" }
            if ($pass -eq 'extract') {
                $stamp = [datetime]::UtcNow.Date.AddDays(-1)
                [IO.File]::SetLastWriteTimeUtc($cached, $stamp)
            } elseif ([IO.File]::GetLastWriteTimeUtc($cached) -ne $stamp) {
                throw 'Single EXE cache was not reused.'
            }
            Write-Host "Single EXE $pass passed"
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
        Invoke-Checked 'cargo.exe' (@('build','--bins','--tests') + $options)
        Invoke-Checked 'cargo.exe' (@('test') + $options)
    }

    $name = "rusty-plumber-windows-x64-$Mode"
    $stage = (New-Item -ItemType Directory -Path (Join-Path $out ([guid]::NewGuid().ToString()))).FullName
    $app = Join-Path $stage 'rusty-plumber.exe'
    Copy-Item -LiteralPath "$out/$target/$config/rusty-plumber.exe" -Destination $app
    Invoke-Checked $deploy @('--release','--no-compiler-runtime','--no-translations',$app)
    foreach ($dll in 'Qt6Core.dll','Qt6Gui.dll','Qt6Widgets.dll','platforms/qwindows.dll') {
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
    $check = Start-Process -FilePath $app -ArgumentList '--self-test' -WorkingDirectory $stage -PassThru -Wait
    if ($check.ExitCode -ne 0) { throw "Packaged Qt self-test failed ($($check.ExitCode))" }
    $env:PATH = $oldPath

    foreach ($file in 'LICENSE','USAGE.md','THIRD_PARTY.md',
                       'assets/D2Coding/OFL.txt','assets/licenses/*.txt') {
        $folder = Split-Path -Parent $file
        if ($folder) { New-Item -ItemType Directory -Path "$stage/$folder" -Force | Out-Null }
        Copy-Item -Path $file -Destination "$stage/$folder"
    }
    $zip = Join-Path $out "$name.zip"
    Compress-Archive -Path "$stage/*" -DestinationPath $zip -Force
    Write-Host "Created $zip"
    if ($SingleExe) { New-SingleExe $zip $stage $compiler }
} finally {
    $env:PATH = $oldPath
    $env:QMAKE = $oldQmake
    $env:QT_QPA_PLATFORM = $oldPlatform
    $env:QT_PLUGIN_PATH = $oldPlugins
    if ($stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    Pop-Location
}
