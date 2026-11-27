param(
    [string]$InstallRoot = 'E:\dev\programs\Salin',
    [switch]$NoLaunch
)
$ErrorActionPreference = 'Stop'

$sourceRoot = $PSScriptRoot
$installRoot = [IO.Path]::GetFullPath($InstallRoot)
$startMenu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs'
$desktop = [Environment]::GetFolderPath('Desktop')

New-Item -ItemType Directory -Path $installRoot -Force | Out-Null
$sourceFull = [IO.Path]::GetFullPath($sourceRoot).TrimEnd('\')
$installFull = [IO.Path]::GetFullPath($installRoot).TrimEnd('\')

if ($sourceFull -ne $installFull) {
    & robocopy $sourceRoot $installRoot /E /XD target .git /XF '*.zip' | Out-Host
    $copyCode = $LASTEXITCODE
    if ($copyCode -gt 7) { throw "Could not copy Salin source files (robocopy exit code $copyCode)." }
}

New-Item -ItemType Directory -Path (Join-Path $installRoot 'models') -Force | Out-Null

$buildScript = Join-Path $installRoot 'Build-Salin.ps1'
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $buildScript
if ($LASTEXITCODE -ne 0) { throw 'Salin did not build. The source is installed; fix the build prerequisite reported above and run Build-Salin.ps1 again.' }

$exe = Join-Path $installRoot 'target\release\salin.exe'
if (-not (Test-Path $exe)) { throw "Salin.exe was not found: $exe" }

$wsh = New-Object -ComObject WScript.Shell
foreach ($shortcutPath in @(
    (Join-Path $startMenu 'Salin.lnk'),
    (Join-Path $desktop 'Salin.lnk')
)) {
    $shortcut = $wsh.CreateShortcut($shortcutPath)
    $shortcut.TargetPath = $exe
    $shortcut.WorkingDirectory = $installRoot
    $shortcut.Description = 'Local multilingual speech-to-English translation'
    $shortcut.Save()
}

$salinVersion = ([regex]'(?m)^version\s*=\s*"([^"]+)"').Match((Get-Content (Join-Path $installRoot 'Cargo.toml') -Raw)).Groups[1].Value
Write-Host "`nSalin $salinVersion installed to $installRoot" -ForegroundColor Green
Write-Host 'Start Menu and Desktop shortcuts were created.'
if (-not $NoLaunch) { Start-Process -FilePath $exe -WorkingDirectory $installRoot }
