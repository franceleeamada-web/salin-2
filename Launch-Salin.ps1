$ErrorActionPreference = 'Stop'
$exe = Join-Path $PSScriptRoot 'target\release\salin.exe'
if (-not (Test-Path $exe)) {
    throw 'Salin.exe is not built yet. Run Build-Salin.ps1 first.'
}
Start-Process -FilePath $exe -WorkingDirectory $PSScriptRoot
