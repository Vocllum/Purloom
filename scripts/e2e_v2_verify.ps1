[CmdletBinding()]
param(
    [ValidateSet("Baseline", "Full")]
    [string]$Mode = "Baseline",
    [string]$ExePath = "",
    [string]$OutDir = "",
    [switch]$SkipRustTests
)

$ErrorActionPreference = "Stop"

# Pin process (and inherited children) to CCD1 (cores 16..31) on 32-thread host per R4
if ([Environment]::ProcessorCount -ge 32) {
    (Get-Process -Id $PID).ProcessorAffinity = [IntPtr]::new(0xFFFF0000L)
}
$env:CARGO_BUILD_JOBS = "16"
$env:RUST_TEST_THREADS = "16"
$env:PURLOOM_AUDIO = "null"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$WorkspaceParent = (Resolve-Path (Join-Path $RepoRoot "..")).Path

function Resolve-PurloomExe {
    param([string]$Explicit)
    if (-not [string]::IsNullOrWhiteSpace($Explicit)) {
        if (-not (Test-Path -LiteralPath $Explicit -PathType Leaf)) {
            throw "Explicit -ExePath not found: $Explicit"
        }
        return (Resolve-Path -LiteralPath $Explicit).Path
    }
    $candidates = @(
        (Join-Path $RepoRoot "target\release\purloom.exe"),
        (Join-Path $RepoRoot "target\debug\purloom.exe"),
        (Join-Path $WorkspaceParent "dist\purloom-studio-win64\purloom.exe")
    ) | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | ForEach-Object {
        Get-Item -LiteralPath $_
    } | Sort-Object LastWriteTimeUtc -Descending
    $ordered = @($candidates)
    if ($ordered.Count -gt 0) {
        return $ordered[0].FullName
    }
    throw "Could not find purloom.exe in target\release, target\debug, or dist\purloom-studio-win64."
}

function Invoke-Cli {
    param(
        [string]$Exe,
        [string[]]$ArgList,
        [int]$ExpectedExit = 0
    )
    $oldPref = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $output = & $Exe @ArgList 2>&1
    $code = $LASTEXITCODE
    $ErrorActionPreference = $oldPref
    if ($code -ne $ExpectedExit) {
        $text = ($output | Out-String).Trim()
        throw "CLI failed (expected exit $ExpectedExit, got $code): $Exe $($ArgList -join ' ')`n$text"
    }
    return ($output | Out-String)
}

Add-Type -AssemblyName System.Drawing

$script:PngCrcTable = $null
function Get-PngCrc32 {
    param([byte[]]$Buffer, [int]$Offset, [int]$Length)
    if ($null -eq $script:PngCrcTable) {
        $tbl = New-Object uint32[] 256
        [uint32]$poly = 3988292384 # 0xEDB88320
        for ($n = 0; $n -lt 256; $n++) {
            [uint32]$c = [uint32]$n
            for ($k = 0; $k -lt 8; $k++) {
                if (($c -band [uint32]1) -ne [uint32]0) {
                    $c = $poly -bxor ($c -shr 1)
                } else {
                    $c = $c -shr 1
                }
            }
            $tbl[$n] = $c
        }
        $script:PngCrcTable = $tbl
    }
    [uint32]$maskAll = 4294967295 # 0xFFFFFFFF
    [uint32]$crc = $maskAll
    $end = $Offset + $Length
    for ($i = $Offset; $i -lt $end; $i++) {
        $idx = [int](($crc -bxor [uint32]$Buffer[$i]) -band [uint32]255)
        $crc = $script:PngCrcTable[$idx] -bxor ($crc -shr 8)
    }
    return ($crc -bxor $maskAll)
}

function Assert-PngDimensions {
    param(
        [string]$Path,
        [int]$ExpectedW,
        [int]$ExpectedH
    )
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "Missing PNG: $Path"
    }
    $fullPath = (Resolve-Path -LiteralPath $Path).Path
    $bytes = [System.IO.File]::ReadAllBytes($fullPath)
    if ($bytes.Length -lt 33) {
        throw "PNG too small ($($bytes.Length) bytes): $Path"
    }
    $magic = [byte[]]@(0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)
    for ($i = 0; $i -lt 8; $i++) {
        if ($bytes[$i] -ne $magic[$i]) {
            throw "Invalid PNG magic header in $Path"
        }
    }
    $pos = 8
    $sawIhdr = $false
    $sawIdat = $false
    $sawIend = $false
    while ($pos + 12 -le $bytes.Length) {
        $chunkLen = ([uint32]$bytes[$pos] -shl 24) -bor ([uint32]$bytes[$pos + 1] -shl 16) -bor ([uint32]$bytes[$pos + 2] -shl 8) -bor [uint32]$bytes[$pos + 3]
        $chunkType = [System.Text.Encoding]::ASCII.GetString($bytes, $pos + 4, 4)
        $nextPos = [long]$pos + 12L + [long]$chunkLen
        if ($nextPos -gt $bytes.Length) {
            throw "Truncated PNG chunk '$chunkType' in $Path"
        }
        $crcOff = $pos + 8 + [int]$chunkLen
        $storedCrc = ([uint32]$bytes[$crcOff] -shl 24) -bor ([uint32]$bytes[$crcOff + 1] -shl 16) -bor ([uint32]$bytes[$crcOff + 2] -shl 8) -bor [uint32]$bytes[$crcOff + 3]
        $calcCrc = Get-PngCrc32 -Buffer $bytes -Offset ($pos + 4) -Length (4 + [int]$chunkLen)
        if ($calcCrc -ne $storedCrc) {
            throw "Corrupt PNG chunk '$chunkType' CRC mismatch in $Path (stored=0x$($storedCrc.ToString('X8')) calc=0x$($calcCrc.ToString('X8')))"
        }
        if ($chunkType -eq "IHDR") {
            if ($chunkLen -ne 13) { throw "Invalid IHDR length $chunkLen in $Path" }
            $sawIhdr = $true
        } elseif ($chunkType -eq "IDAT" -and $chunkLen -gt 0) {
            $sawIdat = $true
        } elseif ($chunkType -eq "IEND") {
            $sawIend = $true
            break
        }
        $pos = [int]$nextPos
    }
    if (-not ($sawIhdr -and $sawIdat -and $sawIend)) {
        throw "Missing required PNG chunks (IHDR=$sawIhdr IDAT=$sawIdat IEND=$sawIend) in $Path"
    }
    $w = ([uint32]$bytes[16] -shl 24) -bor ([uint32]$bytes[17] -shl 16) -bor ([uint32]$bytes[18] -shl 8) -bor [uint32]$bytes[19]
    $h = ([uint32]$bytes[20] -shl 24) -bor ([uint32]$bytes[21] -shl 16) -bor ([uint32]$bytes[22] -shl 8) -bor [uint32]$bytes[23]
    if ($w -ne $ExpectedW -or $h -ne $ExpectedH) {
        throw "PNG $Path header dimensions ${w}x${h} != expected ${ExpectedW}x${ExpectedH}"
    }
    $img = $null
    try {
        $img = [System.Drawing.Image]::FromFile($fullPath)
        if (-not $img.RawFormat.Equals([System.Drawing.Imaging.ImageFormat]::Png)) {
            throw "Decoded image format is not PNG: $Path"
        }
        if ($img.Width -ne $ExpectedW -or $img.Height -ne $ExpectedH) {
            throw "Decoded PNG $Path dimensions $($img.Width)x$($img.Height) != expected ${ExpectedW}x${ExpectedH}"
        }
        $bmp = [System.Drawing.Bitmap]$img
        $null = $bmp.GetPixel(0, 0)
        $null = $bmp.GetPixel($bmp.Width - 1, $bmp.Height - 1)
    } finally {
        if ($null -ne $img) {
            $img.Dispose()
        }
    }
}

function Assert-FrameCsv {
    param(
        [string]$CsvPath,
        [string]$Mode = "Baseline",
        [int]$MinRows = 20
    )
    $csvLines = @(Get-Content -LiteralPath $CsvPath | Where-Object { $_.Trim().Length -gt 0 })
    if ($csvLines.Count -lt 2) {
        throw "CSV missing data rows: $CsvPath"
    }
    if ($csvLines[0].Trim() -ne "frame,backend,compose_us,encode_us,submit_us,gpu_total_us,wall_us,draw_calls,sdf_instances,atlas_instances,path_vertices,blur_passes,atlas_uploads,static_hit") {
        throw "Unexpected PURLOOM_FRAME_CSV header: $($csvLines[0])"
    }
    $rows = @(Import-Csv -LiteralPath $CsvPath)
    if ($rows.Count -lt $MinRows) {
        throw "Expected >= $MinRows CSV frame rows, got $($rows.Count)"
    }
    foreach ($r in $rows) {
        if ($r.backend -ne "wgpu_v2") {
            throw "Frame $($r.frame) invalid backend '$($r.backend)' (expected 'wgpu_v2')"
        }
    }
    $skipCount = if ($rows.Count -ge 40) { 24 } else { 2 }
    $warmRows = @($rows | Select-Object -Skip $skipCount)
    $staticHits = 0
    foreach ($r in $warmRows) {
        if ([int]$r.atlas_uploads -ne 0) {
            throw "Frame $($r.frame) atlas_uploads=$($r.atlas_uploads) != 0"
        }
        if ([int]$r.static_hit -eq 1 -and [int]$r.draw_calls -le 4) {
            $staticHits++
        }
        if ($Mode -eq "Full") {
            if ([int]$r.compose_us -ge 1000 -or [int]$r.encode_us -ge 1000) {
                throw "Frame $($r.frame) exceeded 1ms budget: compose=$($r.compose_us)us encode=$($r.encode_us)us"
            }
        }
    }
    if ($staticHits * 10 -lt $warmRows.Count * 8) {
        throw "Steady-state static_hit rate too low: $staticHits / $($warmRows.Count)"
    }
    $tailHits = 0
    foreach ($r in ($rows | Select-Object -Last 4)) {
        if ([int]$r.static_hit -eq 1 -and [int]$r.draw_calls -le 4) {
            $tailHits++
        }
    }
    if ($tailHits -lt 3) {
        throw "Settled tail frames did not converge ($tailHits/4 static_hit=1 & draw_calls<=4)"
    }
    return $rows.Count
}

$Exe = Resolve-PurloomExe -Explicit $ExePath
Write-Host "[e2e_v2_verify] Mode=$Mode Exe=$Exe Affinity=0x$((Get-Process -Id $PID).ProcessorAffinity.ToInt64().ToString('X')) PURLOOM_AUDIO=$env:PURLOOM_AUDIO"

$KeepOut = -not [string]::IsNullOrWhiteSpace($OutDir)
$TempWork = Join-Path ([System.IO.Path]::GetTempPath()) ("purloom-e2e-verify-" + [System.Guid]::NewGuid().ToString("N").Substring(0, 8))
$SnapRoot = if ($KeepOut) { $OutDir } else { Join-Path $TempWork "snaps" }
New-Item -ItemType Directory -Force -Path $TempWork | Out-Null
New-Item -ItemType Directory -Force -Path $SnapRoot | Out-Null

$PrevCsvEnv = $env:PURLOOM_FRAME_CSV
try {
    # 1. --version & devices --json
    $ver = Invoke-Cli -Exe $Exe -ArgList @("--version")
    if ($ver -notmatch "Purloom Studio") {
        throw "Unexpected --version output: $ver"
    }
    $devJson = Invoke-Cli -Exe $Exe -ArgList @("devices", "--json")
    $null = $devJson | ConvertFrom-Json

    # 2. sample-project & inspect --json --compile
    $ProjDir = Join-Path $TempWork "sample_proj"
    $null = Invoke-Cli -Exe $Exe -ArgList @("sample-project", $ProjDir)
    $ProjFile = Join-Path $ProjDir "project.purloom"
    $inspJson = Invoke-Cli -Exe $Exe -ArgList @("inspect", $ProjFile, "--json", "--compile")
    $null = $inspJson | ConvertFrom-Json

    # 3. window --frames 48 --exit + PURLOOM_FRAME_CSV validation
    $CsvPath = Join-Path $TempWork "frames.csv"
    $env:PURLOOM_FRAME_CSV = $CsvPath
    $winOut = Invoke-Cli -Exe $Exe -ArgList @("window", $ProjDir, "--frames", "48", "--exit")
    if ($winOut -notmatch "frames rendered:\s*48") {
        throw "Expected 'frames rendered: 48', got: $winOut"
    }
    $rowCount = Assert-FrameCsv -CsvPath $CsvPath -Mode $Mode -MinRows 48
    Write-Host "[e2e_v2_verify] Frame CSV telemetry verified ($rowCount rows, backend=wgpu_v2, steady-state static_hit=1, draw_calls<=4, atlas_uploads=0)"

    # 4. GPU ui-snapshot matrix across 1280x720@1.5 (1920x1080) & 2560x1440@1.5 (3840x2160)
    $Themes = if ($Mode -eq "Full") { @("day", "night", "meadow", "tide", "aluminum") } else { @("day", "night", "meadow", "tide") }
    $Views = @("arrange", "mix", "edit", "comp")
    $Profiles = @(
        @{ Name = "1080p150"; W = "1280"; H = "720"; Scale = "1.5"; PhysW = 1920; PhysH = 1080 },
        @{ Name = "4k150";    W = "2560"; H = "1440"; Scale = "1.5"; PhysW = 3840; PhysH = 2160 }
    )
    $SnapCount = 0
    foreach ($prof in $Profiles) {
        $profDir = Join-Path $SnapRoot $prof.Name
        New-Item -ItemType Directory -Force -Path $profDir | Out-Null
        foreach ($v in $Views) {
            foreach ($t in $Themes) {
                $png = Join-Path $profDir "v2_${v}_${t}.png"
                $null = Invoke-Cli -Exe $Exe -ArgList @(
                    "ui-snapshot", $png,
                    "--project", $ProjDir,
                    "--gpu", "--v2",
                    "--theme", $t,
                    "--view", $v,
                    "--width", $prof.W,
                    "--height", $prof.H,
                    "--scale", $prof.Scale
                )
                Assert-PngDimensions -Path $png -ExpectedW $prof.PhysW -ExpectedH $prof.PhysH
                $SnapCount++
            }
        }
    }
    Write-Host "[e2e_v2_verify] Verified $SnapCount GPU PNG snapshots across $($Profiles.Count) DPI profiles x $($Views.Count) views x $($Themes.Count) themes"

    # 5. Export & Interchange roundtrips
    $WavOut = Join-Path $TempWork "mix.wav"
    $MidOut = Join-Path $TempWork "mix.mid"
    $DawOut = Join-Path $TempWork "mix.dawproject"
    $ReMidDir = Join-Path $TempWork "re_mid"
    $ReDawDir = Join-Path $TempWork "re_daw"
    $null = Invoke-Cli -Exe $Exe -ArgList @("export", $ProjFile, $WavOut)
    $null = Invoke-Cli -Exe $Exe -ArgList @("export-midi", $ProjFile, $MidOut)
    $null = Invoke-Cli -Exe $Exe -ArgList @("import-midi", $MidOut, $ReMidDir)
    $null = Invoke-Cli -Exe $Exe -ArgList @("export-dawproject", $ProjFile, $DawOut)
    $null = Invoke-Cli -Exe $Exe -ArgList @("import-dawproject", $DawOut, $ReDawDir)
    if ((Get-Item -LiteralPath $WavOut).Length -le 44) { throw "Exported WAV too small" }
    if (-not (Test-Path -LiteralPath (Join-Path $ReMidDir "project.purloom"))) { throw "import-midi failed" }
    if (-not (Test-Path -LiteralPath (Join-Path $ReDawDir "project.purloom"))) { throw "import-dawproject failed" }

    # 6. Invalid CLI error exit codes
    $null = Invoke-Cli -Exe $Exe -ArgList @("ui-snapshot") -ExpectedExit 2
    $null = Invoke-Cli -Exe $Exe -ArgList @("ui-snapshot", (Join-Path $TempWork "bad.png"), "--v2", "--theme", "invalid_xyz") -ExpectedExit 2
    $null = Invoke-Cli -Exe $Exe -ArgList @("window", "--exit") -ExpectedExit 2
    $null = Invoke-Cli -Exe $Exe -ArgList @("window", (Join-Path $TempWork "missing_proj"), "--frames", "2", "--exit") -ExpectedExit 1

    # 7. Cargo Rust E2E Suite
    if (-not $SkipRustTests) {
        Push-Location $RepoRoot
        try {
            $cargoArgs = @("test", "-p", "purloom-app", "--test", "e2e_v2_suite", "--")
            if ($Mode -eq "Full") {
                $cargoArgs += "--include-ignored"
            }
            $cargoArgs += "--test-threads=16"
            & cargo @cargoArgs
            if ($LASTEXITCODE -ne 0) {
                throw "cargo test e2e_v2_suite failed with exit $LASTEXITCODE"
            }
        }
        finally {
            Pop-Location
        }
    }

    Write-Host "[e2e_v2_verify] PASS ($Mode)"
}
finally {
    if ($null -eq $PrevCsvEnv) {
        Remove-Item Env:\PURLOOM_FRAME_CSV -ErrorAction SilentlyContinue
    } else {
        $env:PURLOOM_FRAME_CSV = $PrevCsvEnv
    }
    if (Test-Path -LiteralPath $TempWork) {
        Remove-Item -LiteralPath $TempWork -Recurse -Force -ErrorAction SilentlyContinue
    }
}
