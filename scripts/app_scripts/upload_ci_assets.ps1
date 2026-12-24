<#
.SYNOPSIS
    Upload staged CI binary assets (release\ci-assets\*) to GitHub Release assets-v1.

.DESCRIPTION
    Companion upload script for scripts\app_scripts\pack_ci_assets.py.
    Verifies that release\ci-assets\ and SHA256SUMS.txt exist, checks GitHub CLI
    authentication, and uploads all staged bundles with --clobber.

.EXAMPLE
    .\scripts\app_scripts\upload_ci_assets.ps1
    .\scripts\app_scripts\upload_ci_assets.ps1 -DryRun
#>
[CmdletBinding()]
param(
    [string]$Tag = "assets-v1",
    [string]$AssetDir = "",
    [switch]$DryRun
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
if ([string]::IsNullOrWhiteSpace($AssetDir)) {
    $AssetDir = Join-Path $RepoRoot "release\ci-assets"
}

if (-not (Test-Path -LiteralPath $AssetDir -PathType Container)) {
    throw "FAIL: CI asset directory not found: $AssetDir. Run pack_ci_assets.py first."
}

$ShaFile = Join-Path $AssetDir "SHA256SUMS.txt"
if (-not (Test-Path -LiteralPath $ShaFile -PathType Leaf)) {
    throw "FAIL: SHA256SUMS.txt not found in $AssetDir. Run pack_ci_assets.py first."
}

$Files = Get-ChildItem -LiteralPath $AssetDir -File | Sort-Object Name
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
