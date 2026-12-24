# Install a signed Windows release, add the Start menu shortcut, or check a local package.
# Keep parameter binding and preferences local when run through irm | iex.
& {
    [CmdletBinding(DefaultParameterSetName = 'Install')]
    param(
        [Parameter(Mandatory, ParameterSetName = 'Check')][string] $CheckDirectory,
        [Parameter(Mandatory, ParameterSetName = 'Check')][string] $Version,
        [Parameter(Mandatory, ParameterSetName = 'Shortcut')][switch] $ShortcutOnly
    )
    $ErrorActionPreference = 'Stop'
    $repo = 'vojtech-homola/porter'
    $signer = 'porter ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFETZme25Xw3V5ymjx/SWsMlaVB2SsQmPjtqMF8qFmZI'
    $install = $PSCmdlet.ParameterSetName -eq 'Install'

    function New-PorterShortcut([string] $Executable) {
        $programs = [Environment]::GetFolderPath('Programs', 'Create')
        $path = Join-Path $programs 'Porter.lnk'
        $shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut($path)
        $shortcut.TargetPath = $Executable
        $shortcut.Arguments = ''
        $shortcut.WorkingDirectory = Split-Path -Parent $Executable
        $shortcut.IconLocation = "$Executable,0"
        $shortcut.Save()
    }

    function Confirm-PorterManifest {
        [IO.File]::WriteAllText("$work/signers", "$signer`n", [Text.Encoding]::ASCII)
        $arguments = "-Y verify -f `"$work/signers`" -I porter -n porter-release -s `"$assets/SHA256SUMS.ssh`""
        if ($PSVersionTable.PSEdition -eq 'Desktop') {
            # Windows PowerShell can prepend a BOM when writing to a pipe.
            $process = Start-Process -FilePath $keygen.Source -ArgumentList $arguments `
                -RedirectStandardInput "$assets/SHA256SUMS" -NoNewWindow -Wait -PassThru
        } else {
            # PowerShell can append a newline when redirecting a file. Send the exact signed bytes.
            $info = [Diagnostics.ProcessStartInfo]::new($keygen.Source, $arguments)
            $info.UseShellExecute = $false
            $info.RedirectStandardInput = $true
            $info.StandardInputEncoding = [Text.UTF8Encoding]::new($false)
            $bytes = [IO.File]::ReadAllBytes("$assets/SHA256SUMS")
            $process = [Diagnostics.Process]::Start($info)
            $process.StandardInput.BaseStream.Write($bytes, 0, $bytes.Length)
            $process.StandardInput.Close()
            $process.WaitForExit()
        }
        try {
            if ($process.ExitCode -ne 0) { throw 'Release signature verification failed.' }
        } finally { $process.Dispose() }
    }

    if ($env:OS -ne 'Windows_NT' -or ($env:PROCESSOR_ARCHITEW6432, $env:PROCESSOR_ARCHITECTURE -notcontains 'AMD64')) {
        throw 'Porter requires x64 Windows.'
    }
    $bin = Join-Path $env:USERPROFILE '.local\bin'
    $destination = Join-Path $bin 'porter.exe'
    if ($ShortcutOnly) {
        if (!(Test-Path -LiteralPath $destination -PathType Leaf)) { throw "Missing $destination." }
        New-PorterShortcut $destination
        return
    }
    $keygen = Get-Command ssh-keygen.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (!$keygen) { throw 'Install OpenSSH Client in Windows Optional Features and retry.' }
    if ($install) {
        $Version = (Invoke-RestMethod -Uri "https://api.github.com/repos/$repo/releases/latest").tag_name
    } else {
        $bin = (Resolve-Path -LiteralPath $CheckDirectory).Path
    }
    if ($Version -cnotmatch '^[0-9]+\.[0-9]+\.[0-9]+$') { throw 'Expected a stable release tag.' }
    $archive = "porter-$Version-windows-x64.zip"
    $work = Join-Path $bin ".porter-update-$([guid]::NewGuid())"
    New-Item -ItemType Directory -Path $work -Force | Out-Null
    try {
        $assets = $bin
        if ($install) {
            Write-Host "Downloading Porter $Version for Windows x64..."
            $assets = $work
            $ProgressPreference = 'SilentlyContinue'
            foreach ($name in @('SHA256SUMS', 'SHA256SUMS.ssh', $archive)) {
                Invoke-WebRequest -UseBasicParsing -Uri "https://github.com/$repo/releases/download/$Version/$name" -OutFile "$work/$name"
            }
        }
        Confirm-PorterManifest
        $hash = (Get-FileHash -LiteralPath "$assets/$archive" -Algorithm SHA256).Hash.ToLowerInvariant()
        if ([IO.File]::ReadAllLines("$assets/SHA256SUMS") -cnotcontains "$hash  $archive") {
            throw "Checksum mismatch for $archive."
        }

        Expand-Archive -LiteralPath "$assets/$archive" -DestinationPath $work
        $launcher = Join-Path $work 'porterupdate.cmd'
        if (!(Test-Path -LiteralPath $launcher -PathType Leaf)) { throw 'Missing porterupdate.cmd.' }
        $staged = Join-Path $work 'porter.exe'
        if ([Diagnostics.FileVersionInfo]::GetVersionInfo($staged).ProductVersion -cne $Version) {
            throw 'Unexpected executable version.'
        }
        # The PE machine field follows the four-byte signature at e_lfanew.
        $reader = [IO.BinaryReader]::new([IO.File]::OpenRead($staged))
        try {
            $reader.BaseStream.Position = 0x3c
            $reader.BaseStream.Position = $reader.ReadInt32() + 4
            if ($reader.ReadUInt16() -ne 0x8664) { throw 'Expected an x64 executable.' }
        } finally { $reader.Dispose() }
        if (!$install) { return }

        if (Test-Path -LiteralPath $destination) {
            $current = [Diagnostics.FileVersionInfo]::GetVersionInfo($destination).ProductVersion
            if (!$current) { throw "Cannot identify installed version at $destination." }
            if ([version]$current -gt [version]$Version) { throw "Keeping newer Porter $current (latest release is $Version)." }
            if (Get-Process -Name porter -ErrorAction SilentlyContinue | Where-Object Path -eq $destination) {
                throw 'Quit Porter through the tray menu and retry.'
            }
        }

        $helper = Join-Path $work 'porter-updater.exe'
        Copy-Item -LiteralPath $staged -Destination $helper
        # Wait only for the helper. Start-Process -Wait would also wait for the tray app.
        $process = Start-Process -FilePath $helper -ArgumentList '--install' -WorkingDirectory $bin -PassThru
        $process.WaitForExit()
        if ($process.ExitCode -ne 0) { throw 'Installation failed. Quit any running copy of Porter and retry.' }
        Copy-Item -LiteralPath $launcher -Destination $bin -Force
        New-PorterShortcut $destination
        if (($env:Path -split ';') -notcontains $bin) {
            Write-Host "Add $bin to your user PATH to run porterupdate from any directory."
        }
        Write-Host "Installed Porter $Version at $destination."
    } finally {
        if (Test-Path -LiteralPath "$work/previous") {
            Write-Warning "Previous installation preserved in $work\previous."
        } else {
            Remove-Item -LiteralPath $work -Recurse -Force
        }
    }
} @args
