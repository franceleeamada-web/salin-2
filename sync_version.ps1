# sync_version.ps1 - keeps the version in Cargo.toml equal to the version Salin is on.
# watch.bat and build.bat run it before every build. You don't run it yourself.
# Same rule as Bakal's and Lalim's:
#   1. HEAD has a vX.Y.Z tag          -> X.Y.Z
#   2. On a numbered branch (0.1.5)   -> 0.1.5
#   3. On main                        -> left as it is (main is read-only; writing
#                                        it there would make a change to upload)
# Cargo.toml gets the plain number and is only written when the number changes.
# The app reads its version from Cargo.toml, so the title bar follows.

$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot

function Parse-Version([string]$name) {
    $n = $name -replace '^v', ''
    if ($n -match '^(\d+)\.(\d+)\.(\d+)$') {
        return [pscustomobject]@{ Text = $n; Key = [version]::new([int]$Matches[1], [int]$Matches[2], [int]$Matches[3]) }
    }
    return $null
}

function Run-Git([string[]]$a) {
    $out = & git @a 2>$null
    if ($LASTEXITCODE -ne 0) { return @() }
    return @($out | Where-Object { $_ -and $_.Trim() } | ForEach-Object { $_.Trim() })
}

$version = $null
foreach ($t in (Run-Git @('tag', '--points-at', 'HEAD'))) {
    $v = Parse-Version $t
    if ($v -and (-not $version -or $v.Key -gt $version.Key)) { $version = $v }
}

if (-not $version) {
    $branch = (Run-Git @('branch', '--show-current')) | Select-Object -First 1
    if ($branch -eq 'main') {
        Write-Host '[VERSION] On main; Cargo.toml left as it is.'
        exit 0
    }
    if ($branch) { $version = Parse-Version $branch }
}

if (-not $version) {
    Write-Host '[VERSION] Could not tell the version from Git (branch name is not a version number); Cargo.toml left as it is.'
    exit 0
}

$path = Join-Path $PSScriptRoot 'Cargo.toml'
$text = [IO.File]::ReadAllText($path)
$rx = [regex]'(?m)^(\[package\][^\[]*?^version\s*=\s*")([^"]*)(")'
$m = $rx.Match($text)
if (-not $m.Success) {
    Write-Host '[VERSION] No version line found under [package] in Cargo.toml; left as it is.'
    exit 0
}
$old = $m.Groups[2].Value
if ($old -eq $version.Text) {
    Write-Host "[VERSION] $($version.Text)"
    exit 0
}
$new = $text.Substring(0, $m.Groups[2].Index) + $version.Text + $text.Substring($m.Groups[2].Index + $m.Groups[2].Length)
[IO.File]::WriteAllText($path, $new, [Text.UTF8Encoding]::new($false))
Write-Host "[VERSION] Cargo.toml version changed from $old to $($version.Text)"
exit 0
