param(
    [string]$InstallRoot = 'E:\dev\programs\Salin',
    [switch]$RemoveModel
)
$ErrorActionPreference = 'Stop'
$installRoot = [IO.Path]::GetFullPath($InstallRoot)
$startMenuShortcut = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Salin.lnk'
$desktopShortcut = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Salin.lnk'

foreach ($shortcut in @($startMenuShortcut, $desktopShortcut)) {
    if (Test-Path $shortcut) { Remove-Item $shortcut -Force }
}
if (Test-Path $installRoot) { Remove-Item $installRoot -Recurse -Force }

if ($RemoveModel) {
    $dataRoot = Join-Path $env:LOCALAPPDATA 'Salin'
    if (Test-Path $dataRoot) { Remove-Item $dataRoot -Recurse -Force }
    Write-Host 'Salin was removed, including its downloaded model and data.'
} else {
    Write-Host 'Salin was removed. Its downloaded model was kept in %LOCALAPPDATA%\Salin.'
    Write-Host 'To remove that model too, rerun this script with -RemoveModel.'
}
