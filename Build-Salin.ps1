$ErrorActionPreference = 'Stop'
$ProjectRoot = $PSScriptRoot

function Find-VisualStudioVcVars {
    if (Get-Command cl.exe -ErrorAction SilentlyContinue) { return $null }

    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (-not (Test-Path $vswhere)) { return $null }

    $vsRoot = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (-not $vsRoot) { return $null }

    $candidate = Join-Path $vsRoot 'VC\Auxiliary\Build\vcvars64.bat'
    if (Test-Path $candidate) { return $candidate }
    return $null
}

function Invoke-CargoBuild([string]$CargoArguments, [string]$VcVars) {
    Write-Host "`nBuilding Salin: cargo $CargoArguments" -ForegroundColor Cyan
    if ($VcVars) {
        $command = 'call "' + $VcVars + '" >nul && cargo ' + $CargoArguments
        & $env:ComSpec /d /c $command
    } else {
        $cargoArgs = $CargoArguments -split '\s+'
        & cargo @cargoArgs
    }
    return $LASTEXITCODE
}

Set-Location $ProjectRoot

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'Rust/Cargo was not found. Install Rust from https://rustup.rs, reopen PowerShell, and run this script again.'
}
if (-not (Get-Command rustc -ErrorAction SilentlyContinue)) {
    throw 'rustc was not found. Reopen PowerShell after installing Rust, then run this script again.'
}

$rustVersion = (& rustc --version 2>&1 | Out-String).Trim()
if ($rustVersion -notmatch 'rustc 1\.(\d+)') {
    throw "Could not read the Rust version: $rustVersion"
}
if ([int]$Matches[1] -lt 85) {
    throw "Salin requires Rust 1.85 or newer because its Windows audio layer uses edition 2024. Current version: $rustVersion"
}

$vcVars = Find-VisualStudioVcVars
if (-not (Get-Command cl.exe -ErrorAction SilentlyContinue) -and -not $vcVars) {
    throw 'The Microsoft C++ build tools were not found. Install Visual Studio 2022 Build Tools with the Desktop development with C++ workload, then run this script again.'
}

$cmake = Get-Command cmake.exe -ErrorAction SilentlyContinue
if (-not $cmake -and $env:ProgramFiles) {
    $cmakePath = Join-Path $env:ProgramFiles 'CMake\bin\cmake.exe'
    if (Test-Path $cmakePath) { $env:PATH = (Split-Path $cmakePath) + ';' + $env:PATH }
}
if (-not (Get-Command cmake.exe -ErrorAction SilentlyContinue)) {
    throw 'CMake was not found. Install CMake for Windows, make sure cmake.exe is on PATH, and run this script again.'
}

$cudaAvailable = $false
if ($env:CUDA_PATH -and (Test-Path (Join-Path $env:CUDA_PATH 'bin\nvcc.exe'))) {
    $cudaAvailable = $true
} elseif (Get-Command nvcc.exe -ErrorAction SilentlyContinue) {
    $cudaAvailable = $true
}

$buildExit = 1
if ($cudaAvailable) {
    Write-Host 'CUDA toolkit detected. Trying an NVIDIA CUDA build first.' -ForegroundColor Green
    $buildExit = Invoke-CargoBuild 'build --release --features cuda' $vcVars
    if ($buildExit -ne 0) {
        Write-Warning 'The CUDA build did not complete. Retrying with the CPU backend.'
    }
}

if (-not $cudaAvailable -or $buildExit -ne 0) {
    $buildExit = Invoke-CargoBuild 'build --release' $vcVars
}

if ($buildExit -ne 0) {
    throw "Salin build failed with exit code $buildExit. The source files remain installed in $ProjectRoot."
}

$exe = Join-Path $ProjectRoot 'target\release\salin.exe'
if (-not (Test-Path $exe)) {
    throw "Cargo reported success, but the executable was not found at $exe"
}
Write-Host "`nSalin 0.1.0 built successfully: $exe" -ForegroundColor Green
Write-Host 'Run Salin.exe or use the Start Menu shortcut created by Install-Salin.ps1.'
