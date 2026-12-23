$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

cargo build --locked --release --bin porter
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$metadata = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$version = ($metadata.packages | Where-Object name -eq 'porter').version
$targetDirectory = $metadata.target_directory

$dist = Join-Path $targetDirectory 'dist'
New-Item -ItemType Directory -Force -Path $dist | Out-Null
$archive = Join-Path $dist "porter-$version-windows-x64.zip"

Compress-Archive -Force -DestinationPath $archive -LiteralPath @(
    (Join-Path $targetDirectory 'release/porter.exe'),
    'scripts/porterupdate.cmd',
    'LICENSE'
)
Write-Host "Created $archive"
