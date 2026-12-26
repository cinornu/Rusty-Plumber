#requires -Version 7.0
<#
    pwsh -NoProfile -File .\scripts\Invoke-WindowsBuild.ps1
    pwsh -NoProfile -File .\scripts\Invoke-WindowsBuild.ps1 release -SingleExe
    pwsh -NoProfile -File .\scripts\Invoke-WindowsBuild.ps1 release -StaticQt
    pwsh -NoProfile -File .\scripts\Invoke-WindowsBuild.ps1 release -StaticQt -StaticCrt
    같은 폴더의 build-windows.ps1이 실제 빌드를 담당한다.
#>
[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [ValidateSet('test', 'release')]
    [string] $Mode = 'test',
    [string] $Qmake = 'C:\Qt\6.12.1\msvc2022_64\bin\qmake.exe',
    [switch] $SingleExe,
    [switch] $StaticQt,
    [switch] $StaticCrt,
    [switch] $AllowMissingQtTranslations
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
if ($StaticQt -and $SingleExe) {
    throw '-StaticQt와 -SingleExe는 함께 사용할 수 없습니다.'
}
if ($AllowMissingQtTranslations -and !$StaticQt) {
    throw '-AllowMissingQtTranslations는 -StaticQt와 함께 사용해야 합니다.'
}
if ($StaticCrt -and !$StaticQt) {
    throw '-StaticCrt는 -StaticQt와 함께 사용해야 합니다.'
}
if ($StaticQt -and !$PSBoundParameters.ContainsKey('Qmake')) {
    $Qmake = if ($StaticCrt) {
        'C:\Qt\rp-static-min-mt-msvc2022_64\bin\qmake.exe'
    } else {
        'C:\Qt\rp-static-min-msvc2022_64\bin\qmake.exe'
    }
}
$Mode = $Mode.ToLowerInvariant()
$root = Split-Path -Parent $PSScriptRoot
$report = Join-Path $root 'AGENTS/Windows-Build-Report.md'
$builder = Join-Path $PSScriptRoot 'build-windows.ps1'
$zipName = if ($StaticQt) { "rusty-plumber-windows-x64-static-$Mode.zip" } else { "rusty-plumber-windows-x64-$Mode.zip" }
$zip = Join-Path $root "target\$zipName"
$started = Get-Date -Format 'yyyy-MM-dd HH:mm:ss zzz'
$details = @()
$messages = [Collections.Generic.List[string]]::new()
$status = 1

Push-Location -LiteralPath $root
try {
    # Windows에서는 파일 이름의 대소문자가 달라도 같은 경로일 수 있다.
    # 잘못 복사된 자동화 스크립트는 개발자 셸 초기화 전에 중단한다.
    $stage = '빌드 스크립트 경로 확인'
    $action = 'scripts 폴더에서 Invoke-WindowsBuild.ps1과 원본 build-windows.ps1을 별도 파일로 유지한다.'
    if ($PSCommandPath -ieq $builder -or (Split-Path -Leaf $PSScriptRoot) -ine 'scripts') {
        throw '자동화 스크립트 위치 오류. scripts/Invoke-WindowsBuild.ps1에서 실행하세요.'
    }
    if (!(Test-Path -LiteralPath $builder -PathType Leaf)) { throw "빌드 파일 없음 $builder" }

    $stage = '개발자 셸 초기화'
    $action = 'Visual Studio 2022 C++ x64 빌드 도구와 Windows SDK를 확인한다.'
    if (!$IsWindows) { throw 'Windows에서 실행해야 합니다.' }
    if ($env:VSCMD_ARG_TGT_ARCH -ne 'x64') {
        $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
        $vs = & $vswhere -latest -products '*' -version '[17.0,18.0)' `
            -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if (!$vs) { throw 'Visual Studio 2022 C++ x64 도구를 찾지 못했습니다.' }
        & "$vs\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
    }
    $reqTools = @('cl.exe', 'rc.exe')
    if ($StaticQt) { $reqTools += 'dumpbin.exe' }
    foreach ($tool in $reqTools) {
        $details += (Get-Command $tool -CommandType Application | Select-Object -First 1).Source
    }

    $stage = 'Rust 및 Qt 확인'
    $action = 'Rust stable MSVC x64와 Qt 6.12.1 MSVC 2022 x64의 qmake 경로를 확인한다.'
    $env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-msvc'
    foreach ($tool in 'rustc.exe', 'cargo.exe') {
        $version = & $tool -V
        if ($LASTEXITCODE) { throw "$tool 버전 확인 실패" }
        $details += $version
    }
    $Qmake = (Get-Command $Qmake -CommandType Application | Select-Object -First 1).Source
    $qt = & $Qmake -query QT_VERSION
    $details += "Qt $qt ($Qmake)"
    if ($LASTEXITCODE -or $qt -ne '6.12.1') { throw "Qt 6.12.1 필요, 확인된 버전 $qt" }
    if ((Test-Path vendor) -and (Test-Path .cargo/config.toml)) {
        $env:CARGO_NET_OFFLINE = 'true'
    }

    $stage = '컴파일, 검사 및 패키징'
    $action = '아래 오류를 확인하고 소스나 의존성 수정이 필요하면 Linux 담당자에게 전달한다.'
    # 같은 PowerShell에서 원본을 한 번만 호출한다. 원본의 throw는 아래 catch로 전달된다.
    # Cargo 진행 출력과 Write-Host의 생성 기록을 한 줄씩 보관해 실패해도 로그를 남긴다.
    $PSNativeCommandUseErrorActionPreference = $false
    & $builder -Mode $Mode -Qmake $Qmake -SingleExe:$SingleExe -StaticQt:$StaticQt -StaticCrt:$StaticCrt -AllowMissingQtTranslations:$AllowMissingQtTranslations *>&1 |
        ForEach-Object {
            $line = [string]$_ -replace '\x1b\[[0-9;]*m', ''
            if ($_ -is [Management.Automation.WarningRecord]) { $line = "WARNING: $line" }
            Write-Host $line
            $messages.Add($line)
        }

    $stage = '결과물 검증'
    $action = '빌드 출력의 Created 경로와 패키지 필수 파일을 확인한다.'
    # 이전 실행에서 남은 파일을 이번 빌드 결과로 오인하지 않도록 한다.
    $files = @($zip)
    if ($SingleExe) { $files += [IO.Path]::ChangeExtension($zip, '.exe') }
    foreach ($file in $files) {
        if ($messages -notcontains "Created $file") { throw "생성 기록 없음 $file" }
    }
    $archive = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $names = $archive.Entries.FullName -replace '\\', '/'
        if ($StaticQt) {
            $requiredZipFiles = @(
                'rusty-plumber.exe', 'LICENSE',
                'USAGE.md', 'THIRD_PARTY.md', 'AI_API.md', 'assets/licenses/Pretendard-OFL.txt',
                'assets/licenses/NerdFontsSymbolsOnly.txt', 'assets/licenses/rust-notices.txt',
                'assets/licenses/Qt-static.txt', 'assets/licenses/Qt-static-thirdparty.txt'
            )
            foreach ($name in $requiredZipFiles) {
                if ($name -notin $names) { throw "정적 ZIP 필수 파일 누락 $name" }
            }
            $presentDlls = @($names | Where-Object { $_ -like '*.dll' })
            if ($presentDlls.Count -gt 0) {
                throw "정적 ZIP에 불필요한 DLL 포함: $($presentDlls -join ', ')"
            }
            if ($names -contains 'qt.conf') { throw '정적 ZIP에 qt.conf 포함됨' }
        } else {
            $requiredZipFiles = @(
                'rusty-plumber.exe', 'Qt6Core.dll', 'Qt6Gui.dll', 'Qt6Widgets.dll',
                'Qt6OpenGL.dll', 'Qt6OpenGLWidgets.dll',
                'platforms/qwindows.dll', 'qt.conf', 'LICENSE',
                'USAGE.md', 'THIRD_PARTY.md', 'AI_API.md', 'assets/licenses/Pretendard-OFL.txt',
                'assets/licenses/NerdFontsSymbolsOnly.txt', 'assets/licenses/rust-notices.txt'
            )
            foreach ($name in $requiredZipFiles) {
                if ($name -notin $names) { throw "ZIP 필수 파일 누락 $name" }
            }
            $forbiddenDlls = @(
                'opengl32sw.dll', 'dxcompiler.dll', 'dxil.dll', 'd3dcompiler_47.dll',
                'Qt6Network.dll', 'Qt6Svg.dll', 'Qt6Concurrent.dll', 'qoffscreen.dll'
            )
            $presentForbidden = @($names | Where-Object {
                $forbiddenDlls -contains (Split-Path -Leaf $_)
            })
            if ($presentForbidden.Count -gt 0) {
                throw "ZIP 제외 대상 DLL 포함: $($presentForbidden -join ', ')"
            }
        }
        $badPaths = @($archive.Entries.FullName | Where-Object {
            $_ -like '*\*' -or ($_ -split '/' | Where-Object { $_ -ieq 'userdata' -or $_ -ilike '.update-*' })
        })
        if ($badPaths.Count -gt 0) { throw "ZIP 허용되지 않은 경로 포함: $($badPaths -join ', ')" }
    } finally {
        $archive.Dispose()
    }
    if ($StaticQt) {
        $details += "Qt offscreen 자체 검사 및 --verify-install 통과, 정적 ZIP 필수 파일 $($requiredZipFiles.Count)개·DLL 0개 및 Portable 경로 규칙 확인"
    } else {
        $details += "Qt offscreen 자체 검사 및 --verify-install 통과, ZIP 필수 파일 $($requiredZipFiles.Count)개·제외 DLL $($forbiddenDlls.Count)종 미포함 및 Portable 경로 규칙 확인"
    }
    if ($Mode -eq 'release') { $details += 'Rust 기본 테스트 미실행 (release)' }
    foreach ($file in $files) {
        $details += "$file ($((Get-Item -LiteralPath $file).Length) bytes)"
        $details += "SHA-256 $((Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash)"
    }
    $status = 0
} catch {
    $details += "$stage 실패 — $($_.Exception.Message)"
    $details += "필요 조치 — $action"
    # 첫 오류 주변과 마지막 예외를 함께 남겨 실제 실패 원인을 추적한다.
    $first = $messages | Select-String '\berror(?:\[|:| [A-Z]+\d+:)|\.\.\. FAILED\s*$|^test result: FAILED\b|오류' | Select-Object -First 1
    if ($first) { $details += $messages | Select-Object -Skip ($first.LineNumber - 1) -First 8 }
    $details += $messages | Select-Object -Last 10
} finally {
    Pop-Location
}

$details += $messages -match 'test result:|\.\.\. ignored|warning|경고|Skipping |Manifest interop |Verify install passed|Portable ZIP validated|DLL count|  DLL |Single EXE .* passed|Static Qt DLL imports|Qt Korean translations|Update channel ' |
    Select-Object -Unique
$result = if ($status) { '실패' } else { '성공' }
$heading = "## $started Windows x64 $Mode $result"
if ($SingleExe) { $heading += ' (SingleExe)' }
if ($StaticQt) { $heading += if ($StaticCrt) { ' (StaticQt/MT)' } else { ' (StaticQt/MD)' } }
$entry = @('', $heading, '', '```text') + $details + @('```')
$entry | Write-Host
if (!(Test-Path -LiteralPath $report)) {
    [IO.Directory]::CreateDirectory((Split-Path -Parent $report)) | Out-Null
    Set-Content -LiteralPath $report -Value '# Rusty Plumber Windows x64 빌드 보고서' -Encoding utf8
}
Add-Content -LiteralPath $report -Value $entry -Encoding utf8
exit $status
