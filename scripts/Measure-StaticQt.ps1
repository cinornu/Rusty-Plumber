#requires -Version 7.0
[CmdletBinding()]
param(
    [string] $Exe,
    [string] $Map,
    [switch] $CheckParser,
    [switch] $AllowMapFallback
)

$ErrorActionPreference = 'Stop'

function Open-MeasurementInput([string] $Path, [string] $Kind) {
    try {
        $item = Get-Item -LiteralPath $Path -Force
        $unixMode = if (!$IsWindows) { $item.PSObject.Properties['UnixMode'] }
        if ($item -isnot [IO.FileInfo] -or
            ($item.Attributes -band ([IO.FileAttributes]::Device -bor [IO.FileAttributes]::ReparsePoint)) -or
            ($unixMode -and $unixMode.Value[0] -ne '-')) { throw 'Not a regular file.' }
        [IO.File]::OpenRead($item.FullName)
    } catch { throw "Could not open a regular $Kind file." }
}

function Read-PeFootprint([IO.Stream] $Stream) {
    $reader = [IO.BinaryReader]::new($Stream, [Text.Encoding]::ASCII, $true)
    try {
        $fileBytes = $Stream.Length
        if ($fileBytes -lt 64 -or $reader.ReadUInt16() -ne 0x5a4d) { throw 'Invalid PE DOS header.' }
        $Stream.Position = 0x3c
        $pe = [long] $reader.ReadUInt32()
        if ($pe -lt 64 -or $pe + 24 -gt $fileBytes) { throw 'PE header outside the file.' }
        $Stream.Position = $pe
        if ($reader.ReadUInt32() -ne 0x4550) { throw 'Invalid PE signature.' }
        $Stream.Position = $pe + 6
        $count = $reader.ReadUInt16()
        $Stream.Position = $pe + 20
        $optSize = $reader.ReadUInt16()
        $flags = $reader.ReadUInt16()
        $opt = $pe + 24
        $table = $opt + $optSize
        $tableEnd = $table + 40 * $count
        if ($count -lt 1 -or $count -gt 96 -or !($flags -band 2) -or
            $optSize -lt 96 -or $tableEnd -gt $fileBytes) { throw 'Invalid PE image or section table.' }
        $magic = $reader.ReadUInt16()
        if ($magic -eq 0x10b) {
            $Stream.Position = $opt + 28
            $imageBase = [uint64] $reader.ReadUInt32()
        } elseif ($magic -eq 0x20b -and $optSize -ge 112) {
            $Stream.Position = $opt + 24
            $imageBase = $reader.ReadUInt64()
        } else { throw 'Expected a PE32 or PE32+ image.' }
        $Stream.Position = $opt + 60
        $headers = [long] $reader.ReadUInt32()
        if ($headers -lt $tableEnd -or $headers -gt $fileBytes) { throw 'Invalid PE header size.' }
        $sections = @(for ($i = 0; $i -lt $count; $i++) {
            $Stream.Position = $table + 40 * $i
            $name = [Text.Encoding]::ASCII.GetString($reader.ReadBytes(8)).Split([char]0)[0] -replace '[^A-Za-z0-9._+-]', '_'
            $virtualSize = [long] $reader.ReadUInt32()
            $rva = [long] $reader.ReadUInt32()
            $rawSize = [long] $reader.ReadUInt32()
            $rawOffset = [long] $reader.ReadUInt32()
            if ($rawSize -and ($rawOffset -lt $headers -or $rawOffset + $rawSize -gt $fileBytes)) {
                throw 'PE raw section outside the file data.'
            }
            [pscustomobject]@{ Name = $name; RawBytes = $rawSize; RawOffset = $rawOffset; Rva = $rva
                MappedBytes = if ($virtualSize) { [Math]::Min($virtualSize, $rawSize) } else { $rawSize } }
        })
        $rawEnd = $headers
        $sectionBytes = [long] 0
        foreach ($sec in ($sections | Where-Object RawBytes -gt 0 | Sort-Object RawOffset)) {
            if ($sec.RawOffset -lt $rawEnd) { throw 'Overlapping PE raw sections.' }
            $rawEnd = $sec.RawOffset + $sec.RawBytes
            $sectionBytes += $sec.RawBytes
        }
        [pscustomobject]@{ FileBytes = $fileBytes; ImageBase = $imageBase; Sections = $sections; SectionBytes = $sectionBytes }
    } finally { $reader.Dispose() }
}

function Get-MapModule([string] $Origin) {
    $pieces = ($Origin.Trim() -replace '^(?:[fi][ \t]+)+', '') -split ':(?![\\/])'
    if ($pieces.Count -gt 2 -or $pieces[-1].Trim().Trim('"') -notmatch '\.(?:obj|o|dll|lib|rlib)$') { return '' }
    $safe = @(foreach ($piece in $pieces) {
        $leaf = ($piece.Trim().Trim('"') -split '[\\/]')[-1]
        if (!$leaf -or $leaf.Length -gt 120 -or $leaf -in '.', '..') { return '' }
        $leaf -replace '[^A-Za-z0-9._+@-]', '_'
    })
    $safe -join ':'
}

function Read-MapAttribution($Pe, [IO.TextReader] $Reader) {
    $segments = @{}
    $baseSeen = $false
    $addressRows = $groupRows = $matchingRows = 0
    $mode = ''
    while ($null -ne ($line = $Reader.ReadLine())) {
        if ($line.Length -gt 16384) { throw 'MAP line exceeds 16 Ki characters.' }
        if ($line -match '^[ \t]*Preferred load address is[ \t]+([a-f0-9]{1,16})[ \t]*$') {
            if ($baseSeen -or [Convert]::ToUInt64($Matches[1], 16) -ne $Pe.ImageBase) { throw 'MAP image base mismatch.' }
            $baseSeen = $true
        } elseif ($line -match '^[ \t]*Start[ \t]+Length[ \t]+Name[ \t]+Class[ \t]*$') {
            $mode = 'groups'
        } elseif ($line -match '^[ \t]*(?:Address[ \t]+Publics by Value[ \t]+Rva\+Base[ \t]+Lib:Object|Static symbols)[ \t]*$') {
            $mode = 'symbols'
        } elseif ($line -match '^[ \t]*entry point at\b') {
            $mode = ''
        } elseif ($mode -eq 'groups' -and $line -match '^[ \t]*([a-f0-9]{4}):([a-f0-9]{8})[ \t]+([a-f0-9]{1,8})H[ \t]+') {
            if (++$groupRows -gt 8192) { throw 'MAP group count exceeds 8192.' }
            $number = [Convert]::ToInt32($Matches[1], 16)
            $start = [Convert]::ToInt64($Matches[2], 16)
            $length = [Convert]::ToInt64($Matches[3], 16)
            if (!$length -or $number -lt 1 -or $number -gt $Pe.Sections.Count) { continue }
            if (!$segments.ContainsKey($number)) {
                $segments[$number] = @{
                    Groups = [Collections.Generic.List[object]]::new()
                    Points = [Collections.Generic.SortedDictionary[long,string]]::new()
                }
            }
            $segments[$number].Groups.Add([pscustomobject]@{ Start = $start; End = $start + $length })
        } elseif ($mode -eq 'symbols' -and
            $line -match '^[ \t]*([a-f0-9]{4}):([a-f0-9]{8})[ \t]+\S+[ \t]+([a-f0-9]{8,16})(?:[ \t]+(.*))?$') {
            if (++$addressRows -gt 400000) { throw 'MAP symbol row count exceeds 400000.' }
            $number = [Convert]::ToInt32($Matches[1], 16)
            if (!$segments.ContainsKey($number)) { continue }
            $sec = $Pe.Sections[$number - 1]
            $offset = [Convert]::ToInt64($Matches[2], 16)
            $va = [Convert]::ToUInt64($Matches[3], 16)
            if ($offset -ge $sec.MappedBytes -or $va -lt $Pe.ImageBase -or $va - $Pe.ImageBase -ne $sec.Rva + $offset) { continue }
            $matchingRows++
            $label = Get-MapModule $Matches[4]
            $points = $segments[$number].Points
            if (!$points.ContainsKey($offset)) { $points.Add($offset, $label) }
            elseif ($points[$offset] -ne $label) { $points[$offset] = '' }
        }
    }
    if (!$baseSeen -or !$matchingRows) { throw 'No matching MSVC MAP addresses for this PE image.' }

    $totals = @{}
    foreach ($number in $segments.Keys) {
        $segment = $segments[$number]
        $offsets = @($segment.Points.Keys)
        $limit = $Pe.Sections[$number - 1].MappedBytes
        $idx = 0
        $previousEnd = 0
        foreach ($group in ($segment.Groups | Sort-Object Start)) {
            if ($group.Start -lt $previousEnd) { throw 'Overlapping MSVC MAP groups.' }
            $previousEnd = $group.End
            $end = [Math]::Min($limit, $group.End)
            while ($idx -lt $offsets.Count -and $offsets[$idx] -lt $group.Start) { $idx++ }
            while ($idx -lt $offsets.Count -and $offsets[$idx] -lt $end) {
                $start = $offsets[$idx]
                $idx++
                $label = $segment.Points[$start]
                $next = if ($idx -lt $offsets.Count) { [Math]::Min($end, $offsets[$idx]) } else { $end }
                if ($label) { $totals[$label] += $next - $start }
            }
        }
    }
    foreach ($item in ($totals.GetEnumerator() | Sort-Object @{Expression='Value'; Descending=$true}, Key)) {
        [pscustomobject]@{ Module = $item.Key; EstimatedBytes = $item.Value }
    }
}

function Get-FootprintReport($Pe, [IO.TextReader] $MapReader) {
    $report = [ordered]@{
        FileBytes = $Pe.FileBytes
        SectionRawBytes = $Pe.SectionBytes
        NonSectionBytes = $Pe.FileBytes - $Pe.SectionBytes
        Sections = @($Pe.Sections | Select-Object Name, RawBytes)
    }
    if ($MapReader) {
        $modules = @(Read-MapAttribution $Pe $MapReader)
        $credited = [long] 0
        foreach ($module in $modules) { $credited += $module.EstimatedBytes }
        if ($credited -eq 0) { throw 'MAP attributes no bytes to modules.' }
        $report.ModuleEstimatedBytes = $credited
        $report.ResidualBytes = $Pe.FileBytes - $credited
        $report.Modules = $modules
        $report.MapNote = 'Estimates span the next symbol or linker group end, clipped to mapped raw bytes. Padding, folded code and unnamed symbols can distort attribution. Residual includes non-section bytes. Module basenames can collide. Use the MAP from the exact link.'
    }
    [pscustomobject] $report
}

if ($CheckParser) {
    $stream = [IO.MemoryStream]::new([byte[]]::new(0x3a0))
    $fixture = [IO.BinaryWriter]::new($stream)
    try {
        $fixture.Write([uint16] 0x5a4d)
        $stream.Position = 0x3c
        $fixture.Write([uint32] 0x80)
        $stream.Position = 0x80
        $fixture.Write([uint32] 0x4550)
        $stream.Position = 0x86
        $fixture.Write([uint16] 2)
        $stream.Position = 0x94
        $fixture.Write([uint16] 0xf0)
        $fixture.Write([uint16] 2)
        $fixture.Write([uint16] 0x20b)
        $stream.Position = 0xb0
        $fixture.Write([uint64] 0x140000000)
        $stream.Position = 0xd4
        $fixture.Write([uint32] 0x200)
        $stream.Position = 0x188
        $fixture.Write([Text.Encoding]::ASCII.GetBytes(".text" + [string]::new([char]0, 3)))
        foreach ($field in 0x80, 0x1000, 0x100, 0x200) { $fixture.Write([uint32] $field) }
        $stream.Position = 0x1b0
        $fixture.Write([Text.Encoding]::ASCII.GetBytes(".data" + [string]::new([char]0, 3)))
        foreach ($field in 0x100, 0x2000, 0x80, 0x300) { $fixture.Write([uint32] $field) }
        $stream.Position = 0
        $pe = Read-PeFootprint $stream
        $raw = Get-FootprintReport $pe
        if ($raw.Sections.Count -ne 2 -or $raw.SectionRawBytes -ne 0x180 -or $raw.PSObject.Properties['Modules']) {
            throw 'PE-only footprint check failed.'
        }
        $sample = @'
 Preferred load address is 0000000140000000
 Start         Length     Name                   Class
 0001:00000000 00000040H .text$A                 CODE
 0001:00000050 00000050H .text$B                 CODE
 0002:00000010 00000020H .data                   DATA
 Address         Publics by Value              Rva+Base       Lib:Object
 0001:00000000 secretA 0000000140001000 f   C:\Private Dir\Qt6Core.lib:C:\Private Dir\a.obj
 0001:00000010 secretB 0000000140001010 f   other.obj
 0001:00000020 secretC 0000000140001020     a.obj
 0001:00000040 secretD 0000000140001040     gap.obj
 0001:00000050 secretE 0000000140001050     rust.lib:piece.o
 0002:00000010 secretF 0000000140002010     data.obj
 0002:00000020 badRva  0000000140001020     wrong.obj
 entry point at         0001:00000000
 Static symbols
 0001:00000010 alias   0000000140001010     alias.obj
'@
        $mapFixture = [IO.StringReader]::new($sample)
        try { $result = Get-FootprintReport $pe $mapFixture } finally { $mapFixture.Dispose() }
        if ($result.FileBytes -ne 0x3a0 -or $result.SectionRawBytes -ne 0x180 -or $result.NonSectionBytes -ne 0x220 -or
            $result.Sections[0].Name -ne '.text' -or $result.Sections[0].RawBytes -ne 0x100 -or
            $result.Modules.Count -ne 4 -or $result.ModuleEstimatedBytes -ne 0x80 -or $result.ResidualBytes -ne 0x320 -or
            ($result.Modules | Where-Object Module -eq 'Qt6Core.lib:a.obj').EstimatedBytes -ne 0x10 -or
            ($result | ConvertTo-Json -Depth 5) -match 'Private|secret|alias\.obj|wrong\.obj|gap\.obj') {
            throw 'PE/MAP footprint, bounds or redaction check failed.'
        }

        $badMap = [IO.StringReader]::new($sample.Replace('load address is 0000000140000000', 'load address is 0000000150000000'))
        $rejected = $false
        try { $null = Get-FootprintReport $pe $badMap } catch { $rejected = $true } finally { $badMap.Dispose() }
        if (!$rejected) { throw 'Mismatched MAP image base accepted.' }

        $unattributed = [IO.StringReader]::new(@'
 Preferred load address is 0000000140000000
 Start         Length     Name                   Class
 0001:00000000 00000040H .text                   CODE
 Address         Publics by Value              Rva+Base       Lib:Object
 0001:00000000 unnamed 0000000140001000     <linker>
'@)
        $rejected = $false
        try { $null = Get-FootprintReport $pe $unattributed } catch {
            if ($_.Exception.Message -ne 'MAP attributes no bytes to modules.') { throw }
            $rejected = $true
        } finally { $unattributed.Dispose() }
        if (!$rejected) { throw 'Unattributed MAP accepted.' }

        $stream.Position = 0x1c4
        $fixture.Write([uint32] 0x280)
        $stream.Position = 0
        $rejected = $false
        try { $null = Read-PeFootprint $stream } catch { $rejected = $true }
        if (!$rejected) { throw 'Overlapping PE raw sections accepted.' }
    } finally { $fixture.Dispose() }
    Write-Host 'PASS PE raw footprint and MSVC MAP attribution checks'
    return
}

if (!$Exe) { throw 'Specify -Exe <file> and optionally -Map <file>, or use -CheckParser.' }
$stream = Open-MeasurementInput $Exe 'PE'
try { $pe = Read-PeFootprint $stream } finally { $stream.Dispose() }
if ($Map) {
    try {
        $stream = Open-MeasurementInput $Map 'MAP'
        try {
            if ($stream.Length -gt 64MB) { throw 'MAP exceeds the 64 MiB input limit.' }
            $reader = [IO.StreamReader]::new($stream)
            try { $report = Get-FootprintReport $pe $reader } finally { $reader.Dispose() }
        } finally { $stream.Dispose() }
        return $report
    } catch {
        if (!$AllowMapFallback) { throw }
    }
}
Get-FootprintReport $pe
