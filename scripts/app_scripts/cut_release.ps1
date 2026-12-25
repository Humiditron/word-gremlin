<#
.SYNOPSIS
    Cut a Word Gremlin release: bump version on dev, push dev, merge into main,
    sync CI assets to assets-v1 if changed, tag main HEAD, and push main + tag.

.DESCRIPTION
    Automates the full release sequence from a clean `dev` branch:
      1. Preflight checks (clean working tree, on `dev`, tag does not exist).
      2. Runs `scripts\app_scripts\bump_version.py <Target> --commit` on `dev`.
      3. Pushes `dev` to `origin`.
      4. Checks out `main` and merges `dev` into `main` (leaving HEAD on `main`).
      5. Delegates CI asset packing and checksum-diff upload to
         `upload_ci_assets.ps1 -Pack -IfChanged`.
      6. Creates annotated tag `vX.Y.Z` on `main` HEAD and pushes `main` + tag
         (triggering `.github/workflows/release.yml`).

.EXAMPLE
    .\scripts\app_scripts\cut_release.ps1
    .\scripts\app_scripts\cut_release.ps1 -Target minor
    .\scripts\app_scripts\cut_release.ps1 -Target 0.2.0 -DryRun
#>
[CmdletBinding()]
param(
    [string]$Target = "patch",
    [string]$DevBranch = "dev",
    [string]$MainBranch = "main",
    [string]$Remote = "origin",
    [string]$AssetsTag = "assets-v1",
    [switch]$SkipAssetSync,
    [switch]$DryRun
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
$VenvPy = Join-Path $RepoRoot ".venv\Scripts\python.exe"
$PythonExe = if (Test-Path -LiteralPath $VenvPy -PathType Leaf) { $VenvPy } else { "python" }
$BumpScript = Join-Path $RepoRoot "scripts\app_scripts\bump_version.py"
$UploadScript = Join-Path $RepoRoot "scripts\app_scripts\upload_ci_assets.ps1"

function Invoke-Git {
    param([Parameter(Mandatory)][string[]]$ArgsList)
    $display = "git " + ($ArgsList -join " ")
    if ($DryRun) {
        Write-Host "[DRY RUN] $display"
        return
    }
    Write-Host ">> $display"
    & git -C $RepoRoot @ArgsList
    if ($LASTEXITCODE -ne 0) {
        throw "FAIL: '$display' exited with code $LASTEXITCODE."
    }
}

function Sync-CiAssetsIfChanged {
    if ($SkipAssetSync) {
        Write-Host "Skipping CI asset sync (-SkipAssetSync)."
        return
    }
    $uploadParams = @{
        Tag       = $AssetsTag
        Pack      = $true
        IfChanged = $true
        DryRun    = [bool]$DryRun
    }
    & $UploadScript @uploadParams
    if ($LASTEXITCODE -ne 0) {
        throw "FAIL: upload_ci_assets.ps1 exited with code $LASTEXITCODE."
    }
}

# 1. Preflight checks
$currentBranch = (& git -C $RepoRoot rev-parse --abbrev-ref HEAD).Trim()
if ($currentBranch -ne $DevBranch) {
    throw "FAIL: Must run from '$DevBranch' branch (currently on '$currentBranch')."
}

$dirty = & git -C $RepoRoot status --porcelain
if (-not [string]::IsNullOrWhiteSpace(($dirty -join ""))) {
    if ($DryRun) {
        Write-Warning "Working tree has uncommitted changes (allowed only in -DryRun)."
    } else {
        throw "FAIL: Working tree is not clean. Commit or stash changes on '$DevBranch' first."
    }
}

$pkgJson = Get-Content -Raw -LiteralPath (Join-Path $RepoRoot "package.json") | ConvertFrom-Json
$currentVersion = [string]$pkgJson.version
$nextVersion = (& $PythonExe $BumpScript $Target --print-next).Trim()
if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($nextVersion)) {
    throw "FAIL: Could not compute next version for target '$Target' from '$currentVersion'."
}
$tagName = "v$nextVersion"

& git -C $RepoRoot rev-parse -q --verify "refs/tags/$tagName" *> $null
if ($LASTEXITCODE -eq 0) {
    throw "FAIL: Tag '$tagName' already exists locally."
}

Write-Host "Release plan: $currentVersion -> $tagName ($DevBranch -> $MainBranch, assets: $AssetsTag)"

# 2. Bump version & commit on dev
if ($DryRun) {
    Write-Host "[DRY RUN] $PythonExe scripts\app_scripts\bump_version.py $Target --commit"
    & $PythonExe $BumpScript $Target --dry-run
} else {
    & $PythonExe $BumpScript $Target --commit
    if ($LASTEXITCODE -ne 0) {
        throw "FAIL: bump_version.py exited with code $LASTEXITCODE."
    }
}

# 3. Push dev
Invoke-Git @("push", $Remote, $DevBranch)

# 4. Checkout main and merge dev (leaves HEAD on main)
Invoke-Git @("checkout", $MainBranch)
Invoke-Git @("pull", "--ff-only", $Remote, $MainBranch)
Invoke-Git @("merge", $DevBranch, "--no-edit")

# 5. Sync CI assets to assets-v1 if changed
Sync-CiAssetsIfChanged

# 6. Tag main HEAD and push main + tag (skip duplicate pre-push asset sync)
Invoke-Git @("tag", "-a", $tagName, "-m", "Word Gremlin $tagName")
Invoke-Git @("push", $Remote, $MainBranch)

$prevSkip = $env:WG_SKIP_ASSET_SYNC
$env:WG_SKIP_ASSET_SYNC = "1"
try {
    Invoke-Git @("push", $Remote, $tagName)
} finally {
    if ($null -eq $prevSkip) {
        Remove-Item Env:WG_SKIP_ASSET_SYNC -ErrorAction SilentlyContinue
    } else {
        $env:WG_SKIP_ASSET_SYNC = $prevSkip
    }
}

Write-Host "PASS: Released $tagName on '$MainBranch' (HEAD is now on '$MainBranch')."
