#requires -Version 7.0
[CmdletBinding(SupportsShouldProcess)]
param([switch] $Apply)

function Clear-PackageCache {
    [CmdletBinding(SupportsShouldProcess)]
    param([IO.DirectoryInfo] $Packages, [switch] $Apply)

    $ErrorActionPreference = 'Stop'
    if (!$Packages.Exists) { return }
    $link = [IO.FileAttributes]::ReparsePoint
    if (($Packages.Attributes -band $link) -or ($Packages.Parent.Attributes -band $link)) {
        throw '캐시 경로에 링크가 있어 중단합니다.'
    }
    $builds = $Packages.EnumerateDirectories() | Where-Object {
        $_.Name -cmatch '^[0-9A-F]{64}$' -and !($_.Attributes -band $link)
    } | Sort-Object CreationTimeUtc -Descending
    $keep = $null
    foreach ($build in $builds) {
        $key = $build.Name
        $lock = [IO.FileInfo]::new($build.FullName + '.lock')
        if (!$lock.Exists -or ($lock.Attributes -band $link) -or $lock.Length -ne 0) { continue }
        $handle = $null
        try {
            $handle = $lock.Open('Open', 'Read', 'None')
            $items = @(Get-ChildItem -LiteralPath $build.FullName -Recurse -Force)
            if (($items | Where-Object {
                ($_.Attributes -band $link) -or $_.Name -eq 'userdata' -or
                    (!$_.PSIsContainer -and $_.IsReadOnly)
            })) {
                continue
            }
            $fileRows = @($items | Where-Object { !$_.PSIsContainer } | ForEach-Object {
                [pscustomobject]@{
                    Rel = [IO.Path]::GetRelativePath($build.FullName, $_.FullName).Replace('\','/')
                    File = $_
                }
            })
            [Array]::Sort($fileRows, [Comparison[object]]{
                param($a, $b)
                [StringComparer]::Ordinal.Compare($a.Rel, $b.Rel)
            })
            $files = @($fileRows | ForEach-Object { $_.File })
            $exe = Join-Path $build.FullName 'rusty-plumber.exe'
            if ($files.FullName -notcontains $exe) { continue }
            $lines = foreach ($row in $fileRows) {
                $digest = (Get-FileHash -LiteralPath $row.File.FullName -Algorithm SHA256).Hash
                "$digest $($row.Rel)"
            }
            $bytes = [Text.Encoding]::UTF8.GetBytes(($lines -join "`r`n") + "`r`n")
            $stream = [IO.MemoryStream]::new($bytes)
            try { $hash = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash }
            finally { $stream.Dispose() }
            if ($hash -cne $key) { continue }

            if ($null -eq $keep) { $keep = $build.CreationTimeUtc }
            $size = ($files | Measure-Object Length -Sum).Sum
            $action = '보존'
            $removeLock = $false
            if ($build.CreationTimeUtc -lt $keep) {
                $action = '정리 후보'
                if ($Apply -and $PSCmdlet.ShouldProcess($build.FullName, '이전 실행 캐시 삭제')) {
                    foreach ($file in $files) {
                        $file.Open('Open', 'Read', 'None').Dispose()
                    }
                    # Atomically move out of active cache key first so a locked-file failure never
                    # leaves a half-deleted directory without rusty-plumber.exe (G2-M5).
                    $removing = $build.FullName + '.removing'
                    if ([IO.Directory]::Exists($removing)) {
                        [IO.Directory]::Delete($removing, $true)
                    }
                    [IO.Directory]::Move($build.FullName, $removing)
                    [IO.Directory]::Delete($removing, $true)
                    $removeLock = $true
                    $action = '정리 완료'
                }
            }
            if ($removeLock -and $handle) {
                $handle.Dispose()
                $handle = $null
                try {
                    if ($lock.Exists -and !($lock.Attributes -band $link)) {
                        $lock.Delete()
                    }
                } catch {}
            }
            [pscustomobject]@{ Action = $action; MiB = [math]::Round($size / 1MB, 2); Package = $key }
        } catch [IO.IOException], [UnauthorizedAccessException] {
            Write-Warning "잠금 또는 파일 접근 문제로 정리를 건너뛰거나 중단했습니다: $key"
        } finally {
            if ($handle) { $handle.Dispose() }
        }
    }
}

if ($MyInvocation.InvocationName -ne '.') {
    if (!$IsWindows) { throw 'Windows에서 실행하세요.' }
    if ($Apply -and (Get-Process -Name rusty-plumber -ErrorAction SilentlyContinue)) {
        throw '실행 중인 Rusty Plumber와 MCP를 모두 종료한 뒤 다시 시도하세요.'
    }
    $local = [Environment]::GetFolderPath('LocalApplicationData')
    if (!$local) { throw 'LocalAppData 경로를 확인할 수 없습니다.' }
    Clear-PackageCache -Packages (Join-Path $local 'RustyPlumber/packages') -Apply:$Apply
}
