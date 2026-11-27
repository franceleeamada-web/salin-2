$ErrorActionPreference = 'Stop'
$ProjectRoot = $PSScriptRoot
$programFilesX86 = [Environment]::GetEnvironmentVariable('ProgramFiles(x86)')

function Find-VisualStudioVcVars {
    $vswhere = Join-Path $programFilesX86 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (-not (Test-Path $vswhere)) { return $null }

    $vsRoot = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if (-not $vsRoot) { return $null }

    $candidate = Join-Path $vsRoot 'VC\Auxiliary\Build\vcvars64.bat'
    if (Test-Path $candidate) { return $candidate }
    return $null
}

function Find-LibClang([string]$VisualStudioRoot) {
    $candidateFiles = @()

    # Prefer the Visual Studio x64 compiler library. Do not accidentally load
    # the ARM64 DLL on an x86_64 Rust target.
    if ($VisualStudioRoot) {
        foreach ($relativePath in @(
            'VC\Tools\Llvm\x64\bin',
            'VC\Tools\Llvm\bin'
        )) {
            $directory = Join-Path $VisualStudioRoot $relativePath
            $candidateFiles += (Join-Path $directory 'libclang.dll')
            $candidateFiles += (Join-Path $directory 'clang.dll')
        }
    }

    if ($env:LIBCLANG_PATH) {
        if (Test-Path -LiteralPath $env:LIBCLANG_PATH -PathType Leaf) {
            $candidateFiles += $env:LIBCLANG_PATH
        } else {
            $candidateFiles += (Join-Path $env:LIBCLANG_PATH 'libclang.dll')
            $candidateFiles += (Join-Path $env:LIBCLANG_PATH 'clang.dll')
        }
    }

    foreach ($programFilesRoot in @($env:ProgramFiles, $programFilesX86)) {
        if ($programFilesRoot) {
            $llvmBin = Join-Path $programFilesRoot 'LLVM\bin'
            $candidateFiles += (Join-Path $llvmBin 'libclang.dll')
            $candidateFiles += (Join-Path $llvmBin 'clang.dll')
        }
    }

    $clangCommand = Get-Command clang.exe -ErrorAction SilentlyContinue
    if ($clangCommand) {
        $clangBin = Split-Path -Parent $clangCommand.Source
        $candidateFiles += (Join-Path $clangBin 'libclang.dll')
        $candidateFiles += (Join-Path $clangBin 'clang.dll')
    }

    foreach ($candidate in $candidateFiles) {
        if (-not $candidate) { continue }
        if ($candidate -match '(?i)[\\/]ARM64[\\/]') { continue }
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return (Resolve-Path -LiteralPath $candidate).Path
        }
    }

    return $null
}
function Invoke-CargoBuild([string]$CargoArguments, [string]$VcVars) {
    Write-Host ''
    Write-Host "Building Salin: cargo $CargoArguments" -ForegroundColor Cyan

    $isCudaBuild = $CargoArguments -match '--features\s+cuda'
    $hadCudaFlags = Test-Path Env:CMAKE_CUDA_FLAGS
    $previousCudaFlags = $env:CMAKE_CUDA_FLAGS

    try {
        if ($isCudaBuild) {
            # whisper-rs-sys 0.15.0 adds GCC's -fPIC option unconditionally.
            # It is not a valid MSVC host-compiler flag on Windows.
            # CMake already receives GGML's position-independent-code setting.
            $env:CMAKE_CUDA_FLAGS = ''
            Write-Host 'Using Windows-compatible CUDA host flags (omitting the upstream GCC-only -fPIC flag).' -ForegroundColor Yellow
        }

        if ($VcVars) {
            $command = 'call "' + $VcVars + '" >nul && cargo ' + $CargoArguments
            & $env:ComSpec /d /c $command
        } else {
            $cargoArgs = $CargoArguments -split '\s+'
            & cargo @cargoArgs
        }

        return $LASTEXITCODE
    } finally {
        if ($hadCudaFlags) {
            $env:CMAKE_CUDA_FLAGS = $previousCudaFlags
        } else {
            Remove-Item Env:CMAKE_CUDA_FLAGS -ErrorAction SilentlyContinue
        }
    }
}

Set-Location $ProjectRoot

# The bundled whisper-rs-sys bindings are not safe to reuse for this MSVC
# target. Salin must generate bindings using the Windows libclang runtime.
if (Test-Path Env:WHISPER_DONT_GENERATE_BINDINGS) {
    throw 'WHISPER_DONT_GENERATE_BINDINGS is set. Remove it before building Salin; the bundled bindings are not compatible with this Windows/MSVC build.'
}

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

$vsInstallRoot = $null
if ($vcVars) {
    $vsInstallRoot = (Get-Item $vcVars).Directory.Parent.Parent.Parent.FullName
    Write-Host "Visual Studio C++ tools: $vcVars" -ForegroundColor Green
} elseif ($clCommand) {
    Write-Host "Visual Studio C++ compiler: $($clCommand.Source)" -ForegroundColor Green
}

$libClangFile = Find-LibClang $vsInstallRoot
if (-not $libClangFile) {
    throw @"
The whisper-rs dependency requires libclang.dll to generate Windows bindings, but Salin could not find libclang.dll or clang.dll.

Checked:
- LIBCLANG_PATH, when configured
- The detected Visual Studio Build Tools LLVM folders
- C:\Program Files\LLVM\bin
- C:\Program Files (x86)\LLVM\bin
- The folder containing clang.exe, when clang.exe is on PATH

Add the 'C++ Clang tools for Windows' optional component to the existing Visual Studio 2022 Build Tools installation, or point LIBCLANG_PATH to the folder containing libclang.dll. This is one missing Visual Studio component; Rust, MSVC, CMake, and CUDA do not need to be reinstalled.
"@
}
$env:LIBCLANG_PATH = Split-Path -Parent $libClangFile
Write-Host "Clang library: $libClangFile" -ForegroundColor Green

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
if (-not $cmakeCommand -and $vsInstallRoot) {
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
Write-Host ''
Write-Host "Salin 0.1.3 built successfully: $exe" -ForegroundColor Green
Write-Host 'Run Salin.exe or use the Start Menu shortcut created by Install-Salin.ps1.'
