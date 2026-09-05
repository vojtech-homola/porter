param([string]$OutputDirectory = '', [string]$Toolchain = '')
$ErrorActionPreference = 'Stop'
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
Push-Location $repo
try {
    $cargoPrefix = @()
    if ($Toolchain) { $cargoPrefix = @("+$Toolchain") }
    $metadataText = & cargo @cargoPrefix metadata --locked --no-deps --format-version 1
    if ($LASTEXITCODE -ne 0) { throw 'Cargo metadata failed' }
    $metadata = $metadataText | ConvertFrom-Json
    $version = ($metadata.packages | Where-Object name -EQ 'porter').version
    & cargo @cargoPrefix build --locked --release --no-default-features --bin porter --target x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed' }
    if (-not $OutputDirectory) { $OutputDirectory = Join-Path $repo 'target/dist' }
    $OutputDirectory = [IO.Path]::GetFullPath($OutputDirectory)
    New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
    $name = "porter-$version-windows-x64"
    # Unique staging directory; never recursively delete a caller-controlled directory.
    $stage = Join-Path $repo ("target/package-" + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $stage | Out-Null
    Copy-Item -LiteralPath (Join-Path $metadata.target_directory 'x86_64-pc-windows-msvc/release/porter.exe') -Destination $stage
    Copy-Item -LiteralPath (Join-Path $repo 'README.md'), (Join-Path $repo 'LICENSE') -Destination $stage
    Get-ChildItem -LiteralPath $stage -File | Sort-Object Name | ForEach-Object {
        '{0}  {1}' -f (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant(), $_.Name
    } | Set-Content -Encoding ascii -LiteralPath (Join-Path $stage 'SHA256SUMS.txt')
    $archive = Join-Path $OutputDirectory "$name.zip"
    Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $archive -Force
    '{0}  {1}' -f (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant(), "$name.zip" |
        Set-Content -Encoding ascii -LiteralPath (Join-Path $OutputDirectory "$name.sha256")
    Write-Output $archive
} finally { Pop-Location }
