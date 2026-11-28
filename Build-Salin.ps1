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
function Invoke-CargoBuild([string]$CargoArguments, [string]$VcVars, [string]$LogFile, [string]$Generator = '') {
    Write-Host ''
    Write-Host "Building Salin: cargo $CargoArguments" -ForegroundColor Cyan

    $isCudaBuild = $CargoArguments -match '--features\s+cuda'
    $hadCudaFlags = Test-Path Env:CMAKE_CUDA_FLAGS
    $previousCudaFlags = $env:CMAKE_CUDA_FLAGS
    if ($Generator) {
        $env:CMAKE_GENERATOR = $Generator
        Write-Host "CMake generator: $Generator" -ForegroundColor Yellow
    }

    try {
        if ($isCudaBuild) {
            # whisper-rs-sys 0.15.0 passes CMAKE_CUDA_FLAGS=-Xcompiler=-fPIC,
            # a GCC-only option that MSVC rejects. Its build script forwards
            # every CMAKE_* environment variable after its own defines, so a
            # non-empty value here replaces it. (Assigning '' would delete the
            # variable in PowerShell and leave -fPIC in place.)
            $env:CMAKE_CUDA_FLAGS = '-Xcompiler=/utf-8'
            Write-Host 'Using Windows-compatible CUDA host flags (replacing the upstream GCC-only -fPIC flag).' -ForegroundColor Yellow
        }

        # stderr is merged inside cmd.exe so PowerShell does not treat
        # compiler messages as errors; the full output is also kept in a log.
        $command = 'cargo ' + $CargoArguments + ' 2>&1'
        if ($VcVars) {
            $command = 'call "' + $VcVars + '" >nul && ' + $command
        }
        & $env:ComSpec /d /c $command | Tee-Object -FilePath $LogFile | Out-Host

        return $LASTEXITCODE
    } finally {
        Remove-Item Env:CMAKE_GENERATOR -ErrorAction SilentlyContinue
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
        # whisper-rs-sys reads CUDA_PATH to find the CUDA libraries and stops
        # with a panic when it is missing.
        $env:CUDA_PATH = Split-Path -Parent (Split-Path -Parent $nvccCommand.Source)
        Write-Host "CUDA compiler: $($nvccCommand.Source)" -ForegroundColor Green
        Write-Host "CUDA_PATH set to $env:CUDA_PATH" -ForegroundColor Green
    }
}
if (-not $cudaAvailable) {
    Write-Warning 'No CUDA Toolkit (nvcc.exe) was found. Salin will be built for the CPU only, which is too slow for live translation with Whisper Medium.'
}

# cmake-rs (used by whisper-rs-sys) replaces CMake's Release compiler flags
# with its own when it uses the Visual Studio generator, and strips /O2. The
# whisper/ggml C++ code was then built without optimisation, which makes
# CPU inference many times slower. whisper-rs-sys forwards CMAKE_*
# environment variables, and cmake-rs leaves variables that are already
# defined alone.
$env:CMAKE_C_FLAGS_RELEASE = '-nologo -MD -Brepro -W0 /O2 /Ob2 /DNDEBUG'
$env:CMAKE_CXX_FLAGS_RELEASE = '/utf-8 -nologo -MD -Brepro -W0 /O2 /Ob2 /DNDEBUG'
$flagsMarker = Join-Path $ProjectRoot 'target\salin-whisper-flags.txt'
$flagsValue = "$env:CMAKE_C_FLAGS_RELEASE|$env:CMAKE_CXX_FLAGS_RELEASE"
if (-not (Test-Path $flagsMarker) -or (Get-Content $flagsMarker -Raw).Trim() -ne $flagsValue) {
    # Cargo does not notice these variables changing, so rebuild whisper once.
    Write-Host 'Rebuilding the Whisper library with optimisation enabled (one time).' -ForegroundColor Yellow
    & $env:ComSpec /d /c 'cargo clean --release -p whisper-rs-sys 2>&1' | Out-Host
    New-Item -ItemType Directory -Path (Split-Path $flagsMarker) -Force | Out-Null
    Set-Content -Path $flagsMarker -Value $flagsValue
}

$cudaLog = Join-Path $ProjectRoot 'build-cuda.log'
$cpuLog = Join-Path $ProjectRoot 'build-cpu.log'
$builtWithCuda = $false

$buildExit = 1
function Clear-WhisperBuild {
    # CMake refuses to reuse a build folder made by a different generator.
    & $env:ComSpec /d /c 'cargo clean --release -p whisper-rs-sys 2>&1' | Out-Host
}

$ninjaDir = $null
if ($vsInstallRoot) {
    $candidate = Join-Path $vsInstallRoot 'Common7\IDE\CommonExtensions\Microsoft\CMake\Ninja'
    if (Test-Path (Join-Path $candidate 'ninja.exe')) { $ninjaDir = $candidate }
}
if (-not $ninjaDir) {
    $ninjaCommand = Get-Command ninja.exe -ErrorAction SilentlyContinue
    if ($ninjaCommand) { $ninjaDir = Split-Path -Parent $ninjaCommand.Source }
}

# [Claude] 1.0.1: remember which CMake generator built CUDA on this PC, so the
# next build goes straight to it and reuses the Whisper library it already
# compiled (about 7 minutes). Before, every build tried Visual Studio first,
# failed, and cleaned Whisper twice, so every build compiled it from scratch.
$generatorMarker = Join-Path $ProjectRoot 'target\salin-cuda-generator.txt'
$knownGenerator = ''
if (Test-Path -LiteralPath $generatorMarker) { $knownGenerator = (Get-Content -LiteralPath $generatorMarker -Raw).Trim() }
function Save-CudaGenerator([string]$name) {
    New-Item -ItemType Directory -Path (Split-Path $generatorMarker) -Force | Out-Null
    Set-Content -LiteralPath $generatorMarker -Value $name
}

if ($cudaAvailable) {
    Write-Host 'CUDA toolkit detected. Trying an NVIDIA CUDA build first.' -ForegroundColor Green
    $triedVisualStudio = $false
    if ($knownGenerator -eq 'Ninja' -and $ninjaDir) {
        # Ninja worked last time; its Whisper build is still in target, so
        # only what changed is compiled.
        Write-Host 'Using Ninja for CUDA (it worked on this PC last time).' -ForegroundColor Green
        $env:PATH = $ninjaDir + ';' + $env:PATH
        $buildExit = Invoke-CargoBuild 'build --release --features cuda' $vcVars $cudaLog 'Ninja'
        if ($buildExit -ne 0) {
            Write-Warning "The CUDA build with Ninja failed (log: $cudaLog). Starting over with the Visual Studio generator."
            Remove-Item -LiteralPath $generatorMarker -Force -ErrorAction SilentlyContinue
            Clear-WhisperBuild
        }
    }
    if ($buildExit -ne 0) {
        if ($knownGenerator -eq 'Ninja' -and -not $ninjaDir) {
            # Ninja is gone; the Whisper folder it made cannot be reused by Visual Studio.
            Clear-WhisperBuild
        }
        $triedVisualStudio = $true
        $buildExit = Invoke-CargoBuild 'build --release --features cuda' $vcVars $cudaLog
        if ($buildExit -eq 0) { Save-CudaGenerator 'Visual Studio' }
    }
    if ($buildExit -ne 0 -and $triedVisualStudio -and $ninjaDir) {
        # The Visual Studio generator needs CUDA's Visual Studio integration,
        # which is missing when CUDA was installed before the Build Tools.
        # Ninja calls nvcc directly and does not need it.
        Write-Warning "The CUDA build with the Visual Studio generator failed (log: $cudaLog). Retrying CUDA with Ninja."
        Copy-Item $cudaLog (Join-Path $ProjectRoot 'build-cuda-vs.log') -Force
        if ($env:PATH -notlike "$ninjaDir;*") { $env:PATH = $ninjaDir + ';' + $env:PATH }
        Clear-WhisperBuild
        $buildExit = Invoke-CargoBuild 'build --release --features cuda' $vcVars $cudaLog 'Ninja'
        if ($buildExit -eq 0) {
            # Keep the Ninja-built Whisper for the next build.
            Save-CudaGenerator 'Ninja'
        } else {
            # The CPU fallback below uses the Visual Studio generator.
            Remove-Item -LiteralPath $generatorMarker -Force -ErrorAction SilentlyContinue
            Clear-WhisperBuild
        }
    }
    if ($buildExit -ne 0) {
        Write-Host ''
        Write-Host '----- Last lines of the failed CUDA build -----' -ForegroundColor Red
        Get-Content $cudaLog -Tail 40 | Out-Host
        Write-Warning "The CUDA build failed (full log: $cudaLog). Retrying with the CPU backend."
    } else {
        $builtWithCuda = $true
    }
}

if (-not $cudaAvailable -or $buildExit -ne 0) {
    $buildExit = Invoke-CargoBuild 'build --release' $vcVars $cpuLog
}

if ($buildExit -ne 0) {
    throw "Salin build failed with exit code $buildExit. The source files remain installed in $ProjectRoot."
}

$exe = Join-Path $ProjectRoot 'target\release\salin.exe'
if (-not (Test-Path $exe)) {
    throw "Cargo reported success, but the executable was not found at $exe"
}
Write-Host ''
$salinVersion = ([regex]'(?m)^version\s*=\s*"([^"]+)"').Match((Get-Content (Join-Path $ProjectRoot 'Cargo.toml') -Raw)).Groups[1].Value
Write-Host "Salin $salinVersion built successfully: $exe" -ForegroundColor Green
if ($builtWithCuda) {
    Write-Host 'Backend: NVIDIA CUDA' -ForegroundColor Green
} else {
    Write-Warning "Backend: CPU only. Live translation will lag. If you have an NVIDIA GPU, send $cudaLog for diagnosis."
}
Write-Host 'Run Salin.exe or use the Start Menu shortcut created by Install-Salin.ps1.'
