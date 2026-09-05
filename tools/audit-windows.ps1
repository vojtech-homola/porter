param([string]$AuditExecutable = 'cargo-audit')
$ErrorActionPreference = 'Stop'
$repo = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
Push-Location $repo
try {
    # Cargo.lock contains dependencies of unsupported platforms too. Derive the actual
    # Windows graph with Cargo, including all features and dev/test dependencies.
    $before = (Get-FileHash Cargo.lock -Algorithm SHA256).Hash
    $json = & cargo metadata --locked --all-features --filter-platform x86_64-pc-windows-msvc --format-version 1
    if ($LASTEXITCODE -ne 0) { throw 'Cannot resolve Windows dependency graph' }
    $metadata = $json | ConvertFrom-Json
    if ((Get-FileHash Cargo.lock -Algorithm SHA256).Hash -ne $before) { throw 'Lockfile changed during audit' }
    $nodes = @{}
    foreach ($node in $metadata.resolve.nodes) { $nodes[$node.id] = $node }
    $seen = [Collections.Generic.HashSet[string]]::new()
    $queue = [Collections.Generic.Queue[string]]::new()
    foreach ($root in $metadata.workspace_members) { $queue.Enqueue($root) }
    while ($queue.Count -gt 0) {
        $id = $queue.Dequeue()
        if ($seen.Add($id)) {
            foreach ($dep in $nodes[$id].deps) { $queue.Enqueue($dep.pkg) }
        }
    }
    $lines = [Collections.Generic.List[string]]::new()
    $lines.Add('# Generated Windows audit input; source Cargo.lock SHA256: ' + $before)
    $lines.Add('version = 4')
    foreach ($package in ($metadata.packages | Where-Object { $seen.Contains($_.id) -and $_.source } | Sort-Object name,version)) {
        $lines.Add('[[package]]')
        $lines.Add('name = "' + $package.name + '"')
        $lines.Add('version = "' + $package.version + '"')
        $lines.Add('source = "' + $package.source + '"')
    }
    New-Item -ItemType Directory -Force target | Out-Null
    $lines | Set-Content -Encoding utf8 target/windows-audit.lock
    & $AuditExecutable audit --file target/windows-audit.lock
    if ($LASTEXITCODE -ne 0) { throw 'Windows dependency audit failed' }
} finally { Pop-Location }
