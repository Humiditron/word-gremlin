<#
.SYNOPSIS
    End-to-end Stage 1.5 SafeDecide-140M calibration pipeline runner (SPEC-WG-CALIB-001 / SPEC-WG-EVAL-001).

.DESCRIPTION
    Isolated inside calib_model_data/:
    1. (Optional) Submits an asynchronous File-API Batch job on gemini-3.5-flash-lite
       (thinkingLevel = MINIMAL, 50% off batch rates, 50 rows/call) using calib_model_data/gen_seed.json
       and the key stored strictly in calib_model_data/.env (never reads shell environment variables),
       polling live until completion and atomically committing validated seeds + .rejects.jsonl.
    2. Runs the live Rust export_calib_dataset binary (LexicalEngine + gate.rs + dict.db + INT8 SafeDecide-140M)
       to drop Stage 2 quick-break items, populate exact features/glosses, and cache raw ONNX logits.
       Auto-discovers onnxruntime.dll (>= 1.22.x) from calib_model_data\, .word-gremlin\backends\onnxruntime\,
       or $env:USERPROFILE\.word-gremlin\backends\onnxruntime\ so Windows System32 (1.17.1) is never loaded.
    3. Fits SAFEDECIDE_TEMP_CHOICE and Stage 4 FusionParams via calib_model_data/calibrate_safedecide.py.

.EXAMPLE
    .\calib_model_data\run_calib.ps1 -SeedPath .\calib_model_data\seeds_raw.jsonl

.EXAMPLE
    # Put GEMINI_API_KEY=... in calib_model_data\.env first (Scale 6.0 = 6,000 rows / 120 calls / ~$0.31)
    .\calib_model_data\run_calib.ps1 -GenerateSeeds -Scale 6.0
#>
[CmdletBinding()]
param(
    [string]$SeedPath = "",
    [switch]$GenerateSeeds,
    [double]$Scale = 1.0,
    [string]$EnvFile = "",
    [string]$OutDir = "",
    [string]$AssetsDir = "",
    [string]$ModelDir = "",
    [string]$OrtDll = "",
    [switch]$SkipOnnxScore,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"
$CalibDir = $PSScriptRoot
$RepoRoot = (Resolve-Path (Join-Path $CalibDir "..")).Path

if ([string]::IsNullOrWhiteSpace($EnvFile)) {
    $EnvFile = Join-Path $CalibDir ".env"
}
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $CalibDir "shards"
}
if ([string]::IsNullOrWhiteSpace($AssetsDir)) {
    $AssetsDir = Join-Path $RepoRoot "assets"
}
if ([string]::IsNullOrWhiteSpace($ModelDir)) {
    $ModelDir = Join-Path $RepoRoot "assets\decision_models\safedecide-140m"
}

Push-Location $RepoRoot
try {
    $Python = Join-Path $RepoRoot ".venv\Scripts\python.exe"
    if (-not (Test-Path $Python)) {
        throw "Python venv not found at $Python"
    }

    if ($GenerateSeeds) {
        if ([string]::IsNullOrWhiteSpace($SeedPath)) {
            $SeedPath = Join-Path $CalibDir "seeds_raw.jsonl"
        }
        $GenArgs = @(
            (Join-Path $CalibDir "gen_seeds_gemini.py"),
            "--config", (Join-Path $CalibDir "gen_seed.json"),
            "--env-file", $EnvFile,
            "--out", $SeedPath,
            "--scale", "$Scale"
        )
        if ($DryRun) { $GenArgs += "--dry-run" }
        Write-Host "==> Step 1: Generating 4-field seeds via Gemini 3.5 Flash-Lite Batch API (.env isolated)..." -ForegroundColor Cyan
        & $Python @GenArgs
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        if ($DryRun) { return }
    }

    if ([string]::IsNullOrWhiteSpace($SeedPath) -or -not (Test-Path $SeedPath)) {
        throw "Seed file not found: '$SeedPath'. Pass -SeedPath <file.json|jsonl> or -GenerateSeeds."
    }

    $ResolvedOrtDll = ""
    if (-not $SkipOnnxScore) {
        $OrtCandidates = @()
        if (-not [string]::IsNullOrWhiteSpace($OrtDll)) {
            $OrtCandidates += $OrtDll
        } else {
            $OrtCandidates += @(
                (Join-Path $CalibDir "onnxruntime.dll"),
                (Join-Path $RepoRoot ".word-gremlin\backends\onnxruntime\onnxruntime.dll"),
                (Join-Path $env:USERPROFILE ".word-gremlin\backends\onnxruntime\onnxruntime.dll"),
                (Join-Path $RepoRoot "target\release\onnxruntime.dll")
            )
        }
        foreach ($cand in $OrtCandidates) {
            if ($cand -and (Test-Path $cand)) {
                $ResolvedOrtDll = (Resolve-Path $cand).Path
                break
            }
        }
        if ([string]::IsNullOrWhiteSpace($ResolvedOrtDll)) {
            throw (
                "ONNX Runtime DLL (>= 1.22.x) not found. Windows System32 ships an incompatible 1.17.1 DLL.`n" +
                "Place onnxruntime.dll (>= 1.22.x) in one of:`n" +
                "  1. $(Join-Path $CalibDir 'onnxruntime.dll')`n" +
                "  2. $(Join-Path $RepoRoot '.word-gremlin\backends\onnxruntime\onnxruntime.dll')`n" +
                "  3. $(Join-Path $env:USERPROFILE '.word-gremlin\backends\onnxruntime\onnxruntime.dll')`n" +
                "Or pass -OrtDll <path\to\onnxruntime.dll> (or -SkipOnnxScore to skip ONNX scoring)."
            )
        }
        Write-Host "==> Using ONNX Runtime DLL: $ResolvedOrtDll" -ForegroundColor DarkCyan
    }

    Write-Host "==> Step 2: Running live Rust Stage 1/2 filter & export_calib_dataset..." -ForegroundColor Cyan
    $ExportArgs = @(
        "run", "--release", "-p", "word-gremlin", "--bin", "export_calib_dataset", "--",
        "--seeds", $SeedPath,
        "--assets-dir", $AssetsDir,
        "--out-dir", $OutDir
    )
    if (-not $SkipOnnxScore -and (Test-Path (Join-Path $ModelDir "model.onnx"))) {
        $ExportArgs += @("--score-onnx", $ModelDir, "--ort-dll", $ResolvedOrtDll)
    } elseif (-not $SkipOnnxScore) {
        Write-Warning "SafeDecide-140M model.onnx not found at $ModelDir; exporting shards without logits."
    }

    & cargo @ExportArgs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    if (-not $SkipOnnxScore -and (Test-Path (Join-Path $ModelDir "model.onnx"))) {
        Write-Host "==> Step 3: Fitting SAFEDECIDE_TEMP_CHOICE and FusionParams..." -ForegroundColor Cyan
        & $Python (Join-Path $CalibDir "calibrate_safedecide.py") --calib-dir $OutDir
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    } else {
        Write-Host "==> Done! Exported Stage 1.5 shards to $OutDir (skipped ONNX scoring)." -ForegroundColor Green
    }
}
finally {
    Pop-Location
}
