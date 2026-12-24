$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')

$bin = Join-Path $env:USERPROFILE '.local\bin'
$destination = Join-Path $bin 'porter.exe'
if (Get-Process -Name porter -ErrorAction SilentlyContinue | Where-Object Path -eq $destination) {
    throw 'Quit Porter through the tray menu and deploy again.'
}

$exe = cargo build --locked --release --bin porter --message-format=json-render-diagnostics |
    ForEach-Object { $_ | ConvertFrom-Json } |
    Where-Object { $_.target.name -eq 'porter' -and $_.executable } |
    Select-Object -ExpandProperty executable
if ($LASTEXITCODE -ne 0 -or !$exe) { throw 'Porter build failed.' }

New-Item -ItemType Directory -Force -Path $bin | Out-Null
$staged = Join-Path $bin ".porter-deploy-$([guid]::NewGuid()).exe"
try {
    Copy-Item -LiteralPath $exe -Destination $staged
    if (Test-Path -LiteralPath $destination) {
        [IO.File]::Replace($staged, $destination, "$staged.previous")
        [IO.File]::Delete("$staged.previous")
    } else {
        [IO.File]::Move($staged, $destination)
    }
} finally {
    if (Test-Path -LiteralPath $staged) { Remove-Item -LiteralPath $staged }
}
Copy-Item -LiteralPath "$PSScriptRoot/porterupdate.cmd" -Destination $bin -Force
& "$PSScriptRoot/../install.ps1" -ShortcutOnly
Write-Host "Installed $destination, porterupdate.cmd and the Porter Start menu shortcut."
