param(
    [string]$InstallRoot = 'E:\dev\programs\Salin',
    [switch]$RemoveModel
)
$ErrorActionPreference = 'Stop'
$installRoot = [IO.Path]::GetFullPath($InstallRoot)
$modelRoot = Join-Path $installRoot 'models'
$settingsFile = Join-Path $installRoot 'settings.json'
$startMenuShortcut = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Salin.lnk'
$desktopShortcut = Join-Path ([Environment]::GetFolderPath('Desktop')) 'Salin.lnk'

# Never delete a folder that is not Salin's (a typo in -InstallRoot, a drive root).
if (Test-Path -LiteralPath $installRoot) {
    if ([IO.Path]::GetPathRoot($installRoot).TrimEnd('\') -eq $installRoot.TrimEnd('\')) {
        throw "Refusing to uninstall from a drive root: $installRoot"
    }
    $cargoToml = Join-Path $installRoot 'Cargo.toml'
    $looksLikeSalin = (Test-Path (Join-Path $installRoot 'target\release\salin.exe')) -or
        ((Test-Path $cargoToml) -and ((Get-Content $cargoToml -Raw) -match '(?m)^name\s*=\s*"salin"'))
    if (-not $looksLikeSalin) {
        throw "$installRoot does not look like a Salin folder (no Salin Cargo.toml or salin.exe). Nothing was removed."
    }
}

if (Get-Process -Name salin -ErrorAction SilentlyContinue) {
    throw 'Salin is running. Close it, then run Uninstall-Salin.ps1 again.'
}

foreach ($shortcut in @($startMenuShortcut, $desktopShortcut)) {
    if (Test-Path $shortcut) { Remove-Item $shortcut -Force }
}

if (-not (Test-Path -LiteralPath $installRoot)) {
    Write-Host "Shortcuts removed. $installRoot does not exist."
    exit 0
}

$isGitCheckout = Test-Path (Join-Path $installRoot '.git')
if ($isGitCheckout) {
    # The folder is also the Git repository (GitHub Desktop): keep the source
    # and .git, remove only what the build and the app created.
    $buildOutput = Join-Path $installRoot 'target'
    if (Test-Path $buildOutput) { Remove-Item $buildOutput -Recurse -Force }
    if ($RemoveModel) {
        if (Test-Path $modelRoot) { Remove-Item $modelRoot -Recurse -Force }
        if (Test-Path $settingsFile) { Remove-Item $settingsFile -Force }
        Write-Host "Salin's shortcuts, build output, model and settings were removed. The Git repository in $installRoot was left in place."
    } else {
        Write-Host "Salin's shortcuts and build output were removed. The Git repository in $installRoot was left in place, with the model and settings."
        Write-Host 'To remove the model and settings too, rerun this script with -RemoveModel.'
    }
    exit 0
}

if ($RemoveModel) {
    Remove-Item -LiteralPath $installRoot -Recurse -Force
    $legacyDataRoot = Join-Path $env:LOCALAPPDATA 'Salin'
    if (Test-Path $legacyDataRoot) { Remove-Item $legacyDataRoot -Recurse -Force }
    Write-Host 'Salin was removed, including its downloaded model and settings.'
} else {
    Get-ChildItem -LiteralPath $installRoot -Force |
        Where-Object { $_.Name -ne 'models' -and $_.Name -ne 'settings.json' } |
        Remove-Item -Recurse -Force
    Write-Host "Salin was removed. The Whisper model and settings were kept in $installRoot."
    Write-Host 'To remove them too, rerun this script with -RemoveModel.'
}
