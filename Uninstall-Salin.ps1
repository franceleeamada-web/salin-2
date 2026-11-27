param(
    [string]$InstallRoot = 'E:\dev\programs\Salin',
    [switch]$RemoveModel
)
$ErrorActionPreference = 'Stop'
$installRoot = [IO.Path]::GetFullPath($InstallRoot)
$modelRoot = Join-Path $installRoot 'models'
$startMenuShortcut = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Salin.lnk'
$desktopShortcut = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Salin.lnk'

foreach ($shortcut in @($startMenuShortcut, $desktopShortcut)) {
    if (Test-Path $shortcut) { Remove-Item $shortcut -Force }
}

if ($RemoveModel) {
    if (Test-Path $installRoot) { Remove-Item $installRoot -Recurse -Force }
    $legacyDataRoot = Join-Path $env:LOCALAPPDATA 'Salin'
    if (Test-Path $legacyDataRoot) { Remove-Item $legacyDataRoot -Recurse -Force }
    Write-Host 'Salin was removed, including its downloaded model.'
} else {
    if (Test-Path $installRoot) {
        Get-ChildItem -LiteralPath $installRoot -Force |
            Where-Object { $_.Name -ne 'models' } |
            Remove-Item -Recurse -Force
    }

    if (Test-Path $modelRoot) {
        Write-Host "Salin was removed. The Whisper model was kept at $modelRoot."
        Write-Host 'To remove the model too, rerun this script with -RemoveModel.'
    } else {
        Write-Host 'Salin was removed. No model folder was found to preserve.'
    }
}
