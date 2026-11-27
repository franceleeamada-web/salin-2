# auto_build.ps1 - Salin's auto-builder, the same idea as Bakal's and Lalim's.
#   watch.bat  -> auto_build.ps1 -Watch  (stays open; builds on a trigger)
#   build.bat  -> auto_build.ps1         (one build now)
#
# A build starts only when one of these changes, never on each source edit:
#   target\.build_trigger   an AI touches it when its task is done (or to retry)
#   .git\ORIG_HEAD          changes when GitHub Desktop pulls
# Every build is logged to target\build.log. The build itself is
# Build-Salin.ps1 (Visual Studio tools, libclang, CUDA first, CPU fallback),
# so the result is target\release\salin.exe, which the shortcuts run.

param([switch]$Watch)
$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot

$targetDir = Join-Path $PSScriptRoot 'target'
$releaseDir = Join-Path $targetDir 'release'
$buildLog = Join-Path $targetDir 'build.log'
$trigger = Join-Path $targetDir '.build_trigger'
$origHead = Join-Path $PSScriptRoot '.git\ORIG_HEAD'

function Write-Log([string]$line) {
    New-Item -ItemType Directory -Path $targetDir -Force | Out-Null
    Add-Content -Path $buildLog -Value $line
    Write-Host $line
}

function Get-Stamp([string]$path) {
    if (Test-Path -LiteralPath $path) { return (Get-Item -LiteralPath $path -Force).LastWriteTimeUtc.Ticks }
    return 0
}

# Renames salin.exe / salin.pdb so the build can write new ones while Salin is
# open. Copies renamed by an earlier build are deleted first (one that is still
# running stays until the next build).
function Move-OldExecutables {
    $moved = @()
    foreach ($dir in @($releaseDir, (Join-Path $releaseDir 'deps'))) {
        if (-not (Test-Path $dir)) { continue }
        Get-ChildItem -LiteralPath $dir -Filter 'salin*.old.*' -File -ErrorAction SilentlyContinue | ForEach-Object {
            try { Remove-Item -LiteralPath $_.FullName -Force } catch { Write-Log "[BUILD] Could not delete old copy $($_.Name) (Salin may still be running it)." }
        }
        foreach ($name in @('salin.exe', 'salin.pdb')) {
            $file = Join-Path $dir $name
            if (Test-Path -LiteralPath $file) {
                $renamed = "$file.old.$(Get-Random)"
                Rename-Item -LiteralPath $file -NewName (Split-Path -Leaf $renamed)
                $moved += [pscustomobject]@{ Original = $file; Renamed = $renamed }
            }
        }
    }
    return $moved
}

# Desktop and Start Menu shortcuts to the built salin.exe, made when missing
# or pointing somewhere else.
function Update-Shortcuts([string]$exe) {
    $wsh = New-Object -ComObject WScript.Shell
    foreach ($shortcutPath in @(
        (Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Salin.lnk'),
        (Join-Path ([Environment]::GetFolderPath('Desktop')) 'Salin.lnk')
    )) {
        try {
            $shortcut = $wsh.CreateShortcut($shortcutPath)
            if ((Test-Path -LiteralPath $shortcutPath) -and $shortcut.TargetPath -eq $exe) { continue }
            $shortcut.TargetPath = $exe
            $shortcut.WorkingDirectory = $PSScriptRoot
            $shortcut.IconLocation = "$exe,0"
            $shortcut.Description = 'Live English subtitles for anything your PC plays'
            $shortcut.Save()
            Write-Log "[SHORTCUT] Created $shortcutPath"
        } catch {
            Write-Log "[SHORTCUT] Could not create $shortcutPath : $($_.Exception.Message)"
        }
    }
}

function Invoke-SalinBuild([string]$reason) {
    Write-Log ''
    Write-Log "==== $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss') build started ($reason)"
    $moved = @()
    try {
        $versionLines = & $env:ComSpec /d /c 'powershell -NoProfile -ExecutionPolicy Bypass -File sync_version.ps1 2>&1'
        foreach ($line in $versionLines) { Write-Log "$line" }
        $moved = Move-OldExecutables
        # stderr is merged inside cmd.exe so compiler messages are not
        # PowerShell errors; every line goes to the log too.
        & $env:ComSpec /d /c 'powershell -NoProfile -ExecutionPolicy Bypass -File Build-Salin.ps1 2>&1' |
            ForEach-Object { Add-Content -Path $buildLog -Value "$_"; Write-Host "$_" }
        $exitCode = $LASTEXITCODE
    } catch {
        Write-Log "[BUILD] $($_.Exception.Message)"
        $exitCode = 1
    }

    $exe = Join-Path $releaseDir 'salin.exe'
    if ($exitCode -eq 0 -and (Test-Path $exe)) {
        Write-Log "==== $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss') BUILD OK: $exe"
        Update-Shortcuts $exe
        return $true
    }
    # Put the previous working build back so the shortcuts still start Salin.
    foreach ($item in $moved) {
        if (-not (Test-Path -LiteralPath $item.Original) -and (Test-Path -LiteralPath $item.Renamed)) {
            Rename-Item -LiteralPath $item.Renamed -NewName (Split-Path -Leaf $item.Original)
        }
    }
    Write-Log "==== $(Get-Date -Format 'yyyy-MM-dd HH:mm:ss') BUILD FAILED (exit $exitCode). The previous salin.exe was kept. See $buildLog."
    return $false
}

if (-not $Watch) {
    if (Invoke-SalinBuild 'build.bat') { exit 0 } else { exit 1 }
}

$host.UI.RawUI.WindowTitle = 'Salin auto-builder'
Write-Host 'Salin auto-builder: watching target\.build_trigger and .git\ORIG_HEAD (GitHub Desktop pulls). Close this window to stop.'
$last = @{ Trigger = (Get-Stamp $trigger); Pull = (Get-Stamp $origHead) }
while ($true) {
    Start-Sleep -Seconds 2
    $now = @{ Trigger = (Get-Stamp $trigger); Pull = (Get-Stamp $origHead) }
    $reasons = @()
    if ($now.Trigger -ne $last.Trigger) { $reasons += 'build trigger' }
    if ($now.Pull -ne $last.Pull) { $reasons += 'GitHub pull' }
    if ($reasons.Count -eq 0) { continue }
    # Let a pull finish writing files before building.
    Start-Sleep -Seconds 3
    $last = @{ Trigger = (Get-Stamp $trigger); Pull = (Get-Stamp $origHead) }
    Invoke-SalinBuild ($reasons -join ', ') | Out-Null
    Write-Host 'Watching again.'
}
