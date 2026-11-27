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

# Bakal's installer places its Cargo-installed applications in this directory.
# Prefer the same Rust toolchain location when building Salin.
$KnownRustCargoBin = 'E:\dev\toolchains\Rust\cargo\bin'
if (Test-Path (Join-Path $KnownRustCargoBin 'cargo.exe')) {
    $env:PATH = $KnownRustCargoBin + ';' + $env:PATH
    Write-Host "Using the existing Rust toolchain: $KnownRustCargoBin" -ForegroundColor Green
}

$cargoCommand = Get-Command cargo.exe -ErrorAction SilentlyContinue
$rustcCommand = Get-Command rustc.exe -ErrorAction SilentlyContinue
if (-not $cargoCommand -or -not $rustcCommand) {
    throw "Rust was not found. Salin checked the existing Bakal toolchain at $KnownRustCargoBin and the current PATH. Make sure cargo.exe and rustc.exe are available."
}
Write-Host "Cargo: $($cargoCommand.Source)" -ForegroundColor Green
Write-Host "Rust:  $($rustcCommand.Source)" -ForegroundColor Green

$rustVersion = (& $rustcCommand.Source --version 2>&1 | Out-String).Trim()
if ($rustVersion -notmatch 'rustc 1\.(\d+)') {
    throw "Could not read the Rust version: $rustVersion"
}
if ([int]$Matches[1] -lt 85) {
    throw "Salin requires Rust 1.85 or newer because its Windows audio layer uses edition 2024. Current version: $rustVersion"
}

$vcVars = Find-VisualStudioVcVars
$clCommand = Get-Command cl.exe -ErrorAction SilentlyContinue
if (-not $clCommand -and -not $vcVars) {
    throw 'The existing Visual Studio C++ Build Tools could not be located. Salin checked cl.exe on PATH and Visual Studio through vswhere.exe.'
}
if ($vcVars) {
    Write-Host "Visual Studio C++ tools: $vcVars" -ForegroundColor Green
} elseif ($clCommand) {
    Write-Host "Visual Studio C++ compiler: $($clCommand.Source)" -ForegroundColor Green
}

$cmakeCommand = Get-Command cmake.exe -ErrorAction SilentlyContinue
if (-not $cmakeCommand -and $env:ProgramFiles) {
    $cmakePath = Join-Path $env:ProgramFiles 'CMake\bin\cmake.exe'
    if (Test-Path $cmakePath) {
        $env:PATH = (Split-Path $cmakePath) + ';' + $env:PATH
        $cmakeCommand = Get-Command cmake.exe -ErrorAction SilentlyContinue
    }
}

# Visual Studio may install its own CMake copy even when standalone CMake
# is not installed in Program Files or registered on PATH.
if (-not $cmakeCommand -and $vcVars) {
    $vsInstallRoot = (Get-Item $vcVars).Directory.Parent.Parent.Parent.FullName
    $vsCMakePath = Join-Path $vsInstallRoot 'Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe'
    if (Test-Path $vsCMakePath) {
        $env:PATH = (Split-Path $vsCMakePath) + ';' + $env:PATH
        $cmakeCommand = Get-Command cmake.exe -ErrorAction SilentlyContinue
    }
}

if (-not $cmakeCommand) {
    throw "CMake was not found. Salin checked PATH, $($env:ProgramFiles)\CMake\bin\cmake.exe, and the detected Visual Studio installation's bundled CMake."
}
Write-Host "CMake: $($cmakeCommand.Source)" -ForegroundColor Green

$cudaAvailable = $false
if ($env:CUDA_PATH -and (Test-Path (Join-Path $env:CUDA_PATH 'bin\nvcc.exe'))) {
    $cudaAvailable = $true
    Write-Host "CUDA Toolkit: $env:CUDA_PATH" -ForegroundColor Green
} else {
    $nvccCommand = Get-Command nvcc.exe -ErrorAction SilentlyContinue
    if ($nvccCommand) {
        $cudaAvailable = $true
        Write-Host "CUDA compiler: $($nvccCommand.Source)" -ForegroundColor Green
    }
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
Write-Host "`nSalin 0.1.1 built successfully: $exe" -ForegroundColor Green
Write-Host 'Run Salin.exe or use the Start Menu shortcut created by Install-Salin.ps1.'
