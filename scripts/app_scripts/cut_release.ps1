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
      5. Packs CI assets (`pack_ci_assets.py`) and uploads to `assets-v1` only
         when `assets.sha256` differs from the remote release.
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
$PythonExe = if (Test-Path -LiteralPath $VenvPy) { $VenvPy } else { "python" }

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
    if ($DryRun) {
        Write-Host "[DRY RUN] Would run pack_ci_assets.py and upload to '$AssetsTag' if assets.sha256 changed."
        return
    }

    Write-Host ">> Packing CI assets via pack_ci_assets.py..."
    & $PythonExe (Join-Path $RepoRoot "scripts\app_scripts\pack_ci_assets.py") --tag $AssetsTag
    if ($LASTEXITCODE -ne 0) {
        throw "FAIL: pack_ci_assets.py exited with code $LASTEXITCODE."
    }

    $localSumsPath = Join-Path $RepoRoot "release\ci-assets\assets.sha256"
    $localSums = (Get-Content -Raw -LiteralPath $localSumsPath).Replace("`r`n", "`n").Trim()

    $tmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("wg-release-" + [System.Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Path $tmpDir -Force | Out-Null
    try {
        $remoteSums = ""
        if (Get-Command gh -ErrorAction SilentlyContinue) {
            & gh release download $AssetsTag --pattern "assets.sha256" --dir $tmpDir 2>$null
            $remoteSumsPath = Join-Path $tmpDir "assets.sha256"
            if ($LASTEXITCODE -eq 0 -and (Test-Path -LiteralPath $remoteSumsPath)) {
                $remoteSums = (Get-Content -Raw -LiteralPath $remoteSumsPath).Replace("`r`n", "`n").Trim()
            }
        }
        if (-not [string]::IsNullOrWhiteSpace($remoteSums) -and $remoteSums -eq $localSums) {
            Write-Host "CI assets already match '$AssetsTag' assets.sha256; skipping upload."
            return
        }
        Write-Host "CI assets changed vs '$AssetsTag'; uploading..."
        & (Join-Path $RepoRoot "scripts\app_scripts\upload_ci_assets.ps1") -Tag $AssetsTag
        if ($LASTEXITCODE -ne 0) {
            throw "FAIL: upload_ci_assets.ps1 exited with code $LASTEXITCODE."
        }
    } finally {
        Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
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
$nextVersion = (& $PythonExe -c "import sys; sys.path.insert(0, r'$RepoRoot\scripts\app_scripts'); import bump_version; print(bump_version.compute_next_version('$currentVersion', '$Target'))").Trim()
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
    & $PythonExe (Join-Path $RepoRoot "scripts\app_scripts\bump_version.py") $Target --dry-run
} else {
    & $PythonExe (Join-Path $RepoRoot "scripts\app_scripts\bump_version.py") $Target --commit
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
