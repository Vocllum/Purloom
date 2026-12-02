<#
.SYNOPSIS
    Builds, smoke-verifies, and packages the Purloom Studio Windows x64 Release portable bundle.

.DESCRIPTION
    Compiles the workspace Release binaries (`purloom`, `purloom-mcp`, `purloom-plugin-worker`)
    with `--locked --release`, stages a self-contained portable directory with `README-PORTABLE.txt`,
    `VERSION.txt`, and `SHA256SUMS.txt`, executes real end-to-end smoke checks directly against
    the staged Release executables, and creates a `.zip` archive alongside `-OutDir`.

.PARAMETER OutDir
    Destination folder for the staged portable distribution.
    Defaults to `$PSScriptRoot\..\dist\purloom-studio-win64`.

.PARAMETER SkipBuild
    Skip `cargo build --locked --release` and package already-built binaries from target/release.
#>
[CmdletBinding()]
param(
    [string]$OutDir = "$PSScriptRoot\..\dist\purloom-studio-win64",
    [switch]$SkipBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

function Write-Step {
    param([string]$Message)
    Write-Host "==> $Message" -ForegroundColor Cyan
}

function Assert-True {
    param(
        [bool]$Condition,
        [string]$Message
    )
    if (-not $Condition) {
        throw "Verification failed: $Message"
    }
}

function Test-FileLocked {
    param([Parameter(Mandatory = $true)][string]$Path)
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        return $false
    }
    try {
        $fs = [System.IO.File]::Open(
            $Path,
            [System.IO.FileMode]::Open,
            [System.IO.FileAccess]::ReadWrite,
            [System.IO.FileShare]::None
        )
        $fs.Dispose()
        return $false
    } catch [System.IO.IOException] {
        return $true
    } catch [System.UnauthorizedAccessException] {
        return $true
    }
}

function Assert-NoLockedReleaseFiles {
    param(
        [Parameter(Mandatory = $true)][string]$StageDir,
        [Parameter(Mandatory = $true)][string]$ArchivePath,
        [Parameter(Mandatory = $true)][hashtable[]]$BinarySpecs
    )

    $candidates = New-Object System.Collections.Generic.List[string]
    if (Test-Path -LiteralPath $StageDir -PathType Container) {
        foreach ($bin in $BinarySpecs) {
            $p = Join-Path $StageDir $bin.File
            if (Test-Path -LiteralPath $p -PathType Leaf) {
                $candidates.Add($p)
            }
        }
    }
    if (Test-Path -LiteralPath $ArchivePath -PathType Leaf) {
        $candidates.Add($ArchivePath)
    }

    $locked = New-Object System.Collections.Generic.List[string]
    foreach ($path in $candidates) {
        if (Test-FileLocked -Path $path) {
            $locked.Add($path)
        }
    }

    if ($locked.Count -gt 0) {
        $running = @()
        foreach ($bin in $BinarySpecs) {
            $procs = @(Get-Process -Name $bin.Name -ErrorAction SilentlyContinue)
            foreach ($p in $procs) {
                $running += "$($p.ProcessName) (PID $($p.Id))"
            }
        }
        $procHint = if ($running.Count -gt 0) {
            " Running Purloom processes: $($running -join ', ')."
        } else {
            ""
        }
        throw ("Release output path is locked by another process: $($locked -join '; ').$procHint Close running instances and retry.")
    }
}

function Set-Ccd1BuildAffinity {
    if ([Environment]::ProcessorCount -ge 32) {
        try {
            $proc = Get-Process -Id $PID
            $proc.ProcessorAffinity = [IntPtr]::new([long]0xFFFF0000)
            Write-Step "Pinned build process to CCD1 (mask 0xFFFF0000, logical CPUs 16-31)."
        } catch {
            Write-Warning "Could not pin build affinity to CCD1: $_"
        }
        if (-not $env:CARGO_BUILD_JOBS) {
            $env:CARGO_BUILD_JOBS = "16"
        }
        if (-not $env:RUST_TEST_THREADS) {
            $env:RUST_TEST_THREADS = "16"
        }
    }
}

function Invoke-ProcessCapture {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [string[]]$Arguments = @(),
        [string]$WorkingDirectory = "",
        [string]$StdinText = "",
        [switch]$RawStdoutBytes,
        [int]$TimeoutMs = 60000
    )

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $FilePath
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    if ($WorkingDirectory) {
        $psi.WorkingDirectory = $WorkingDirectory
    }
    if (-not $RawStdoutBytes) {
        $psi.StandardOutputEncoding = [System.Text.UTF8Encoding]::new($false)
    }
    $psi.StandardErrorEncoding = [System.Text.UTF8Encoding]::new($false)

    $escapedArgs = foreach ($arg in $Arguments) {
        if ($arg -match '[\s"]') {
            '"' + ($arg -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
        } else {
            $arg
        }
    }
    $psi.Arguments = ($escapedArgs -join " ")

    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    if (-not $proc.Start()) {
        throw "Failed to start process: $FilePath"
    }

    try {
        if ($StdinText.Length -gt 0) {
            $utf8NoBom = [System.Text.UTF8Encoding]::new($false)
            $bytes = $utf8NoBom.GetBytes($StdinText)
            $proc.StandardInput.BaseStream.Write($bytes, 0, $bytes.Length)
            $proc.StandardInput.BaseStream.Flush()
        }
        $proc.StandardInput.Close()

        $stderrTask = $proc.StandardError.ReadToEndAsync()
        $stdoutBytes = $null
        $stdoutText = ""

        if ($RawStdoutBytes) {
            $ms = New-Object System.IO.MemoryStream
            $copyTask = $proc.StandardOutput.BaseStream.CopyToAsync($ms)
            if (-not $proc.WaitForExit($TimeoutMs)) {
                try { $proc.Kill() } catch {}
                throw "Process timed out after ${TimeoutMs}ms: $FilePath $($psi.Arguments)"
            }
            $copyTask.Wait($TimeoutMs) | Out-Null
            $stdoutBytes = $ms.ToArray()
            $ms.Dispose()
        } else {
            $stdoutTask = $proc.StandardOutput.ReadToEndAsync()
            if (-not $proc.WaitForExit($TimeoutMs)) {
                try { $proc.Kill() } catch {}
                throw "Process timed out after ${TimeoutMs}ms: $FilePath $($psi.Arguments)"
            }
            $stdoutText = $stdoutTask.GetAwaiter().GetResult()
        }

        $stderrText = $stderrTask.GetAwaiter().GetResult()
        return [PSCustomObject]@{
            ExitCode    = $proc.ExitCode
            Stdout      = $stdoutText
            StdoutBytes = $stdoutBytes
            Stderr      = $stderrText
        }
    } finally {
        $proc.Dispose()
    }
}

function Invoke-McpSmoke {
    param(
        [Parameter(Mandatory = $true)][string]$McpExe,
        [Parameter(Mandatory = $true)][ValidateSet("R", "P")][string]$Mode,
        [Parameter(Mandatory = $true)][string]$ProjectRoot
    )

    $initReq = '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"purloom-release-smoke","version":"1.0.0"}}}'
    $initedNote = '{"jsonrpc":"2.0","method":"notifications/initialized","params":{}}'
    $listReq = '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}'
    $payload = "$initReq`n$initedNote`n$listReq`n"

    $res = Invoke-ProcessCapture `
        -FilePath $McpExe `
        -Arguments @("--mode", $Mode, "--project-root", $ProjectRoot) `
        -StdinText $payload `
        -TimeoutMs 30000

    Assert-True ($res.ExitCode -eq 0) "purloom-mcp --mode $Mode exited with $($res.ExitCode): $($res.Stderr)"

    $lines = @($res.Stdout -split "`r?`n" | Where-Object { $_.Trim().Length -gt 0 })
    Assert-True ($lines.Count -ge 2) "purloom-mcp --mode $Mode returned fewer than 2 JSON-RPC lines: $($res.Stdout)"

    $initResp = $lines[0] | ConvertFrom-Json
    Assert-True ($initResp.id -eq 1) "purloom-mcp --mode $Mode initialize response id != 1"
    Assert-True ($initResp.result.protocolVersion -eq "2025-11-25") "purloom-mcp --mode $Mode unexpected protocolVersion: $($initResp.result.protocolVersion)"
    Assert-True ($initResp.result.serverInfo.name -eq "purloom-mcp") "purloom-mcp --mode $Mode unexpected serverInfo.name: $($initResp.result.serverInfo.name)"

    $toolsResp = $lines[1] | ConvertFrom-Json
    Assert-True ($toolsResp.id -eq 2) "purloom-mcp --mode $Mode tools/list response id != 2"
    $toolNames = @($toolsResp.result.tools | ForEach-Object { $_.name })
    Assert-True ($toolNames -contains "inspect") "purloom-mcp --mode $Mode missing 'inspect' tool"
    Assert-True ($toolNames -contains "open_session") "purloom-mcp --mode $Mode missing 'open_session' tool"

    if ($Mode -eq "R") {
        Assert-True (-not ($toolNames -contains "propose_commands")) "purloom-mcp --mode R must NOT expose 'propose_commands'"
    } else {
        Assert-True ($toolNames -contains "propose_commands") "purloom-mcp --mode P must expose 'propose_commands'"
        Assert-True ($toolNames -contains "list_proposals") "purloom-mcp --mode P must expose 'list_proposals'"
    }

    Write-Host "    [PASS] purloom-mcp --mode $Mode handshake + tools/list ($($toolNames.Count) tools)" -ForegroundColor Green
}

# 1. Resolve repository root & ensure Cargo is on PATH.
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$CargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if (Test-Path $CargoBin) {
    $env:PATH = "$CargoBin;$env:PATH"
}

$CargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
Assert-True ($null -ne $CargoCmd) "cargo not found on PATH (checked $CargoBin)"
$RustcCmd = Get-Command rustc -ErrorAction SilentlyContinue
Assert-True ($null -ne $RustcCmd) "rustc not found on PATH (checked $CargoBin)"

$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $RepoRoot "target" }
$ReleaseDir = Join-Path $TargetDir "release"
$Binaries = @(
    @{ Name = "purloom"; File = "purloom.exe" },
    @{ Name = "purloom-mcp"; File = "purloom-mcp.exe" },
    @{ Name = "purloom-plugin-worker"; File = "purloom-plugin-worker.exe" }
)

# 1b. Pin heavy Release builds to CCD1 on >=32-thread CPUs and keep smoke checks strictly silent.
Set-Ccd1BuildAffinity
$env:PURLOOM_AUDIO = "null"

$CleanOutDir = $OutDir.TrimEnd('\', '/')
$ZipPath = "$CleanOutDir.zip"

# Check file locks up front before building or deleting staged output.
Assert-NoLockedReleaseFiles -StageDir $CleanOutDir -ArchivePath $ZipPath -BinarySpecs $Binaries

# 2. Build locked Release binaries.
if (-not $SkipBuild) {
    Write-Step "Building Windows x64 Release binaries (--locked --release)..."
    Push-Location $RepoRoot
    try {
        & cargo build --locked --release --bin purloom --bin purloom-mcp --bin purloom-plugin-worker
        Assert-True ($LASTEXITCODE -eq 0) "cargo build --locked --release failed with exit code $LASTEXITCODE"
    } finally {
        Pop-Location
    }
} else {
    Write-Step "Skipping cargo build (-SkipBuild specified); using $ReleaseDir"
}

foreach ($bin in $Binaries) {
    $srcPath = Join-Path $ReleaseDir $bin.File
    Assert-True (Test-Path -LiteralPath $srcPath -PathType Leaf) "Expected compiled binary not found: $srcPath"
}

# 3. Stage clean portable output directory.
Assert-NoLockedReleaseFiles -StageDir $CleanOutDir -ArchivePath $ZipPath -BinarySpecs $Binaries
Write-Step "Staging portable distribution in $CleanOutDir..."
if (Test-Path -LiteralPath $CleanOutDir) {
    Remove-Item -LiteralPath $CleanOutDir -Recurse -Force
}
New-Item -ItemType Directory -Path $CleanOutDir -Force | Out-Null

foreach ($bin in $Binaries) {
    Copy-Item -LiteralPath (Join-Path $ReleaseDir $bin.File) -Destination (Join-Path $CleanOutDir $bin.File) -Force
}

# Gather build metadata.
$GitCommitFull = "unknown"
$GitCommitShort = "unknown"
$GitBranch = "unknown"
Push-Location $RepoRoot
try {
    $gitRes = & git rev-parse HEAD 2>$null
    if ($LASTEXITCODE -eq 0 -and $gitRes) { $GitCommitFull = $gitRes.Trim() }
    $gitShortRes = & git rev-parse --short HEAD 2>$null
    if ($LASTEXITCODE -eq 0 -and $gitShortRes) { $GitCommitShort = $gitShortRes.Trim() }
    $gitBranchRes = & git rev-parse --abbrev-ref HEAD 2>$null
    if ($LASTEXITCODE -eq 0 -and $gitBranchRes) { $GitBranch = $gitBranchRes.Trim() }
} finally {
    Pop-Location
}

$BuildDateUtc = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")
$RustcVersion = (& rustc --version).Trim()
$CargoVersion = (& cargo --version).Trim()
$rustcHostLine = (& rustc -vV 2>$null | Select-String '^host:\s+(.+)$' | Select-Object -First 1)
$rustcHost = if ($rustcHostLine) { $rustcHostLine.Matches[0].Groups[1].Value.Trim() } else { "unknown" }
$AppVersionLine = (Invoke-ProcessCapture -FilePath (Join-Path $CleanOutDir "purloom.exe") -Arguments @("--version")).Stdout.Trim()

$VersionContent = @"
Product: Purloom Studio (Project. Lotus)
Version: $AppVersionLine
Target: $rustcHost
Git Commit: $GitCommitFull ($GitCommitShort)
Git Branch: $GitBranch
Built (UTC): $BuildDateUtc
Toolchain: $RustcVersion | $CargoVersion
"@
[System.IO.File]::WriteAllText((Join-Path $CleanOutDir "VERSION.txt"), $VersionContent, [System.Text.UTF8Encoding]::new($false))

$ReadmeContent = @"
Purloom Studio — Windows x64 Portable Release
=============================================

Included Executables
--------------------
1. purloom.exe
   Native desktop DAW shell & CLI.
   - Launch GUI window:
       .\purloom.exe
       .\purloom.exe <project-folder>
   - List audio output devices (JSON):
       .\purloom.exe devices --json
   - Create a self-contained sample project with audio media:
       .\purloom.exe sample-project <output-dir>
   - Inspect and compile-check a project:
       .\purloom.exe inspect <project.purloom> --json --compile
   - Offline audio export (WAV 16/24/f32):
       .\purloom.exe export <project.purloom> <out.wav> --rate 48000 --format 24 --json
   - Interchange export / import (DAWproject & MIDI SMF/UMP):
       .\purloom.exe export-dawproject <project.purloom> <out.dawproject> --json
       .\purloom.exe import-dawproject <in.dawproject> <out.purloom> --json
       .\purloom.exe export-midi <project.purloom> <out.mid> --json
       .\purloom.exe import-midi <in.mid> <out.purloom> --json
   - Headless UI snapshot:
       .\purloom.exe ui-snapshot <output-dir> [--project <project-folder>] [--v2 --theme day|night|meadow|tide|aluminum]

2. purloom-mcp.exe
   Model Context Protocol (MCP 2025-11-25) stdio server for inspection (Mode R)
   and non-destructive Loom Ghost Diff proposals (Mode P):
       .\purloom-mcp.exe --mode R --project-root <dir>
       .\purloom-mcp.exe --mode P --project-root <dir>

3. purloom-plugin-worker.exe
   Out-of-process isolated CLAP 1.2 plugin host and crash-quarantined scanner worker.
   Keep `purloom-plugin-worker.exe` alongside `purloom.exe` in the same folder.

Integrity
---------
Verify file checksums against `SHA256SUMS.txt` using PowerShell `Get-FileHash -Algorithm SHA256`.
"@
[System.IO.File]::WriteAllText((Join-Path $CleanOutDir "README-PORTABLE.txt"), $ReadmeContent, [System.Text.UTF8Encoding]::new($false))

# 4. Run REAL smoke verification against the staged Release binaries inside -OutDir.
Write-Step "Running real Release binary smoke verification against $CleanOutDir..."

$PurloomExe = Join-Path $CleanOutDir "purloom.exe"
$McpExe = Join-Path $CleanOutDir "purloom-mcp.exe"
$WorkerExe = Join-Path $CleanOutDir "purloom-plugin-worker.exe"

$SmokeRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("purloom-win64-release-smoke-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $SmokeRoot -Force | Out-Null

try {
    $SmokeProj = Join-Path $SmokeRoot "smoke-project"
    $SmokeProjFile = Join-Path $SmokeProj "project.purloom"

    # 4a. purloom.exe --version
    $verRes = Invoke-ProcessCapture -FilePath $PurloomExe -Arguments @("--version")
    Assert-True ($verRes.ExitCode -eq 0) "purloom --version failed ($($verRes.ExitCode)): $($verRes.Stderr)"
    Assert-True ($verRes.Stdout -match "Purloom Studio") "purloom --version output unexpected: $($verRes.Stdout)"
    Write-Host "    [PASS] purloom.exe --version -> $($verRes.Stdout.Trim())" -ForegroundColor Green

    # 4b. purloom.exe devices --json (real audio driver/device doctor check)
    $devRes = Invoke-ProcessCapture -FilePath $PurloomExe -Arguments @("devices", "--json")
    Assert-True ($devRes.ExitCode -eq 0) "purloom devices --json failed ($($devRes.ExitCode)): $($devRes.Stderr)"
    $devJson = $devRes.Stdout | ConvertFrom-Json
    Assert-True ($devJson.status -in @("ok", "unavailable", "not_built")) "unexpected devices status: $($devJson.status)"
    Write-Host "    [PASS] purloom.exe devices --json (status=$($devJson.status))" -ForegroundColor Green

    # 4c. purloom.exe sample-project <tmp-proj>
    $sampleRes = Invoke-ProcessCapture -FilePath $PurloomExe -Arguments @("sample-project", $SmokeProj)
    Assert-True ($sampleRes.ExitCode -eq 0) "purloom sample-project failed ($($sampleRes.ExitCode)): $($sampleRes.Stderr)"
    Assert-True (Test-Path -LiteralPath $SmokeProjFile -PathType Leaf) "sample-project did not create $SmokeProjFile"
    Write-Host "    [PASS] purloom.exe sample-project created project + audio media" -ForegroundColor Green

    # 4d. purloom.exe inspect <tmp-proj>\project.purloom --json --compile
    $inspectRes = Invoke-ProcessCapture -FilePath $PurloomExe -Arguments @("inspect", $SmokeProjFile, "--json", "--compile")
    Assert-True ($inspectRes.ExitCode -eq 0) "purloom inspect --compile failed ($($inspectRes.ExitCode)): $($inspectRes.Stderr)"
    $inspectJson = $inspectRes.Stdout | ConvertFrom-Json
    Assert-True ($inspectJson.status -eq "ok") "inspect status != ok: $($inspectRes.Stdout)"
    Assert-True ($inspectJson.index_check.ok -eq $true) "inspect index_check.ok != true"
    Assert-True ($inspectJson.topological_mix_order.ok -eq $true) "inspect topological_mix_order.ok != true"
    Assert-True ($inspectJson.compile.ok -eq $true) "inspect compile.ok != true"
    Assert-True ($inspectJson.compile.audible_errors -eq 0) "inspect audible_errors != 0"
    Write-Host "    [PASS] purloom.exe inspect --json --compile (tracks=$($inspectJson.counts.tracks), clips=$($inspectJson.counts.audio_clips))" -ForegroundColor Green

    # 4e. purloom.exe window <tmp-proj> --frames 5 --exit (real native Win32/softbuffer window smoke)
    $winRes = Invoke-ProcessCapture -FilePath $PurloomExe -Arguments @("window", $SmokeProj, "--frames", "5", "--exit") -TimeoutMs 60000
    Assert-True ($winRes.ExitCode -eq 0) "purloom window --frames 5 --exit failed ($($winRes.ExitCode)): $($winRes.Stderr)"
    Write-Host "    [PASS] purloom.exe window --frames 5 --exit (native GUI frame loop)" -ForegroundColor Green

    # 4f. purloom.exe export-dawproject
    $dawProjOut = Join-Path $SmokeRoot "smoke.dawproject"
    $dawRes = Invoke-ProcessCapture -FilePath $PurloomExe -Arguments @("export-dawproject", $SmokeProjFile, $dawProjOut, "--json")
    Assert-True ($dawRes.ExitCode -eq 0) "purloom export-dawproject failed ($($dawRes.ExitCode)): $($dawRes.Stderr)"
    $dawJson = $dawRes.Stdout | ConvertFrom-Json
    Assert-True ($dawJson.status -eq "ok") "export-dawproject status != ok"
    Assert-True ((Test-Path -LiteralPath $dawProjOut) -and ((Get-Item -LiteralPath $dawProjOut).Length -gt 64)) "exported .dawproject missing or empty"
    Write-Host "    [PASS] purloom.exe export-dawproject ($((Get-Item -LiteralPath $dawProjOut).Length) bytes)" -ForegroundColor Green

    # 4g. purloom.exe export-midi
    $midiOut = Join-Path $SmokeRoot "smoke.mid"
    $midiRes = Invoke-ProcessCapture -FilePath $PurloomExe -Arguments @("export-midi", $SmokeProjFile, $midiOut, "--json")
    Assert-True ($midiRes.ExitCode -eq 0) "purloom export-midi failed ($($midiRes.ExitCode)): $($midiRes.Stderr)"
    $midiJson = $midiRes.Stdout | ConvertFrom-Json
    Assert-True ($midiJson.status -eq "ok") "export-midi status != ok"
    $midiBytes = [System.IO.File]::ReadAllBytes($midiOut)
    Assert-True ($midiBytes.Length -ge 14 -and [System.Text.Encoding]::ASCII.GetString($midiBytes, 0, 4) -eq "MThd") "exported .mid lacks MThd header"
    Write-Host "    [PASS] purloom.exe export-midi ($($midiBytes.Length) bytes, valid MThd)" -ForegroundColor Green

    # 4h. purloom.exe export (offline 48 kHz 24-bit WAV render)
    $wavOut = Join-Path $SmokeRoot "smoke-render.wav"
    $wavRes = Invoke-ProcessCapture -FilePath $PurloomExe -Arguments @("export", $SmokeProjFile, $wavOut, "--rate", "48000", "--format", "24", "--json") -TimeoutMs 90000
    Assert-True ($wavRes.ExitCode -eq 0) "purloom export WAV failed ($($wavRes.ExitCode)): $($wavRes.Stderr)"
    $wavJson = $wavRes.Stdout | ConvertFrom-Json
    Assert-True ($wavJson.status -eq "ok") "export WAV status != ok: $($wavRes.Stdout)"
    Assert-True ($wavJson.summary.frames -gt 0) "export WAV rendered 0 frames"
    Assert-True ($wavJson.summary.audible_errors -eq 0) "export WAV had audible errors"
    $wavBytes = [System.IO.File]::ReadAllBytes($wavOut)
    Assert-True ($wavBytes.Length -gt 44 -and [System.Text.Encoding]::ASCII.GetString($wavBytes, 0, 4) -eq "RIFF") "exported WAV lacks RIFF header"
    Write-Host "    [PASS] purloom.exe export WAV ($($wavJson.summary.frames) frames, $($wavBytes.Length) bytes)" -ForegroundColor Green

    # 4i. purloom-mcp.exe JSON-RPC initialize + tools/list in both Mode R and Mode P
    Invoke-McpSmoke -McpExe $McpExe -Mode "R" -ProjectRoot $SmokeProj
    Invoke-McpSmoke -McpExe $McpExe -Mode "P" -ProjectRoot $SmokeProj

    # 4j. purloom-plugin-worker.exe clean EOF shutdown + --probe-clap wire frame verification
    $workerEof = Invoke-ProcessCapture -FilePath $WorkerExe -Arguments @() -StdinText "" -TimeoutMs 15000
    Assert-True ($workerEof.ExitCode -eq 0) "purloom-plugin-worker EOF exited with $($workerEof.ExitCode): $($workerEof.Stderr)"

    $dummyClap = Join-Path $SmokeRoot "nonexistent-smoke.clap"
    $workerProbe = Invoke-ProcessCapture -FilePath $WorkerExe -Arguments @("--probe-clap", $dummyClap) -RawStdoutBytes -TimeoutMs 15000
    Assert-True ($workerProbe.ExitCode -eq 0) "purloom-plugin-worker --probe-clap exited with $($workerProbe.ExitCode): $($workerProbe.Stderr)"
    $probeBytes = $workerProbe.StdoutBytes
    Assert-True ($null -ne $probeBytes -and $probeBytes.Length -ge 44) "purloom-plugin-worker --probe-clap returned truncated wire frame"
    $probeMagic = [System.Text.Encoding]::ASCII.GetString($probeBytes, 0, 7)
    Assert-True ($probeMagic -eq "PLPRB01" -and $probeBytes[7] -eq 0) "purloom-plugin-worker --probe-clap missing PLPRB01 magic header"
    Write-Host "    [PASS] purloom-plugin-worker.exe EOF + --probe-clap wire frame ($($probeBytes.Length) bytes)" -ForegroundColor Green
} finally {
    if (Test-Path -LiteralPath $SmokeRoot) {
        Remove-Item -LiteralPath $SmokeRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# 5. Compute SHA256SUMS.txt over all staged distribution files.
Write-Step "Generating SHA256SUMS.txt..."
$PackagedFiles = @(
    "purloom.exe",
    "purloom-mcp.exe",
    "purloom-plugin-worker.exe",
    "README-PORTABLE.txt",
    "VERSION.txt"
)
$ShaLines = foreach ($fileName in $PackagedFiles) {
    $full = Join-Path $CleanOutDir $fileName
    $hash = (Get-FileHash -LiteralPath $full -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $fileName"
}
[System.IO.File]::WriteAllText(
    (Join-Path $CleanOutDir "SHA256SUMS.txt"),
    ($ShaLines -join "`n") + "`n",
    [System.Text.UTF8Encoding]::new($false)
)

# 6. Create portable ZIP archive cleanly.
Write-Step "Creating portable ZIP archive at $ZipPath..."
$ZipParent = Split-Path -Path $ZipPath -Parent
if ($ZipParent -and -not (Test-Path -LiteralPath $ZipParent)) {
    New-Item -ItemType Directory -Path $ZipParent -Force | Out-Null
}
if (Test-Path -LiteralPath $ZipPath) {
    Remove-Item -LiteralPath $ZipPath -Force
}
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zipStream = [System.IO.File]::Open($ZipPath, [System.IO.FileMode]::Create, [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::None)
try {
    $archive = [System.IO.Compression.ZipArchive]::new($zipStream, [System.IO.Compression.ZipArchiveMode]::Create, $false)
    try {
        foreach ($item in (Get-ChildItem -LiteralPath $CleanOutDir -File | Sort-Object Name)) {
            $entry = $archive.CreateEntry($item.Name, [System.IO.Compression.CompressionLevel]::Optimal)
            $entryStream = $entry.Open()
            try {
                $srcStream = [System.IO.File]::Open($item.FullName, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
                try {
                    $srcStream.CopyTo($entryStream)
                } finally {
                    $srcStream.Dispose()
                }
            } finally {
                $entryStream.Dispose()
            }
        }
    } finally {
        $archive.Dispose()
    }
} finally {
    $zipStream.Dispose()
}
Assert-True (Test-Path -LiteralPath $ZipPath -PathType Leaf) "Zip packaging did not produce $ZipPath"

$ZipInfo = Get-Item -LiteralPath $ZipPath
$ZipSha = (Get-FileHash -LiteralPath $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()

Write-Host ""
Write-Host "Release bundle ready and verified:" -ForegroundColor Green
Write-Host "  Folder : $CleanOutDir"
Write-Host "  Archive: $ZipPath ($([Math]::Round($ZipInfo.Length / 1MB, 2)) MB)"
Write-Host "  SHA256 : $ZipSha"
exit 0
