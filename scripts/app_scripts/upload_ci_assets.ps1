<#
.SYNOPSIS
    Pack (optional) and upload staged CI binary assets (release\ci-assets\*)
    to GitHub Release assets-v1.

.DESCRIPTION
    Turnkey companion script for scripts\app_scripts\pack_ci_assets.py.
    Supports optional on-demand packing (-Pack), optional decision-model sync
    (-SyncDecisionModels), and checksum-diff skipping (-IfChanged) so release
    scripts and git hooks share one single source of truth.

.EXAMPLE
    .\scripts\app_scripts\upload_ci_assets.ps1
    .\scripts\app_scripts\upload_ci_assets.ps1 -Pack -IfChanged
    .\scripts\app_scripts\upload_ci_assets.ps1 -Pack -SyncDecisionModels -IfChanged
    .\scripts\app_scripts\upload_ci_assets.ps1 -DryRun
#>
[CmdletBinding()]
param(
    [string]$Tag = "assets-v1",
    [string]$AssetDir = "",
    [switch]$Pack,
    [switch]$SyncDecisionModels,
    [switch]$IfChanged,
    [switch]$DryRun
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
if ([string]::IsNullOrWhiteSpace($AssetDir)) {
    $AssetDir = Join-Path $RepoRoot "release\ci-assets"
}

function Resolve-PythonExe {
    param([Parameter(Mandatory)][string]$Root)
    $venvPy = Join-Path $Root ".venv\Scripts\python.exe"
    if (Test-Path -LiteralPath $venvPy -PathType Leaf) {
        return $venvPy
    }
    return "python"
}

function Test-RemoteShaMatches {
    param(
        [Parameter(Mandatory)][string]$ReleaseTag,
        [Parameter(Mandatory)][string]$LocalShaFile
    )
    if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
        return $false
    }
    $localSums = (Get-Content -Raw -LiteralPath $LocalShaFile).Replace("`r`n", "`n").Trim()
    if ([string]::IsNullOrWhiteSpace($localSums)) {
        return $false
    }

    $tmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("wg-ci-assets-" + [System.Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path $tmpDir -Force | Out-Null
    try {
        & gh release download $ReleaseTag --pattern "assets.sha256" --dir $tmpDir 2>$null
        $remoteShaPath = Join-Path $tmpDir "assets.sha256"
        if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $remoteShaPath -PathType Leaf)) {
            return $false
        }
        $remoteSums = (Get-Content -Raw -LiteralPath $remoteShaPath).Replace("`r`n", "`n").Trim()
        return (-not [string]::IsNullOrWhiteSpace($remoteSums)) -and ($remoteSums -eq $localSums)
    } finally {
        Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

if ($Pack) {
    $pythonExe = Resolve-PythonExe -Root $RepoRoot
    $packArgs = @(
        (Join-Path $RepoRoot "scripts\app_scripts\pack_ci_assets.py"),
        "--tag", $Tag,
        "--out-dir", $AssetDir
    )
    if ($SyncDecisionModels) {
        $packArgs += "--sync-decision-models"
    }
    if ($DryRun) {
        Write-Host "[DRY RUN] $pythonExe $($packArgs -join ' ')"
    } else {
        Write-Host ">> Packing CI assets via pack_ci_assets.py..."
        & $pythonExe @packArgs
        if ($LASTEXITCODE -ne 0) {
            throw "FAIL: pack_ci_assets.py exited with code $LASTEXITCODE."
        }
    }
}

if ($DryRun -and -not (Test-Path -LiteralPath $AssetDir -PathType Container)) {
    Write-Host "DRY RUN: $AssetDir does not exist yet; skipping upload."
    exit 0
}

if (-not (Test-Path -LiteralPath $AssetDir -PathType Container)) {
    throw "FAIL: CI asset directory not found: $AssetDir. Run pack_ci_assets.py or pass -Pack."
}

$ShaFile = Join-Path $AssetDir "assets.sha256"
if (-not (Test-Path -LiteralPath $ShaFile -PathType Leaf)) {
    throw "FAIL: assets.sha256 not found in $AssetDir. Run pack_ci_assets.py or pass -Pack."
}

$Files = @(Get-ChildItem -LiteralPath $AssetDir -File | Sort-Object Name)
if ($Files.Count -eq 0) {
    throw "FAIL: No files found in $AssetDir."
}

Write-Host "Staged CI assets for release '$Tag' ($($Files.Count) files):"
foreach ($f in $Files) {
    $mb = [math]::Round($f.Length / 1MB, 2)
    Write-Host ("  - {0,-28} {1,8:N2} MiB" -f $f.Name, $mb)
}

if ($DryRun) {
    Write-Host "DRY RUN: Skipping gh release upload."
    exit 0
}

if (-not (Get-Command gh -ErrorAction SilentlyContinue)) {
    throw "FAIL: GitHub CLI ('gh') is not installed or not on PATH."
}

if ($IfChanged -and (Test-RemoteShaMatches -ReleaseTag $Tag -LocalShaFile $ShaFile)) {
    Write-Host "CI assets already match '$Tag' assets.sha256; skipping upload."
    exit 0
}

& gh auth status | Out-Null
if ($LASTEXITCODE -ne 0) {
    throw "FAIL: Not authenticated with GitHub CLI. Run 'gh auth login' first."
}

$UploadArgs = @("release", "upload", $Tag) + ($Files | ForEach-Object { $_.FullName }) + @("--clobber")
Write-Host "Uploading to GitHub Release '$Tag'..."
& gh @UploadArgs
if ($LASTEXITCODE -ne 0) {
    throw "FAIL: gh release upload exited with code $LASTEXITCODE."
}

Write-Host "PASS: Uploaded $($Files.Count) CI asset(s) to '$Tag'."
