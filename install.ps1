$ErrorActionPreference = 'Stop'

$Repo = if ($env:DRYRUN_REPO) { $env:DRYRUN_REPO } else { 'saswatdutta1310/Dryrun' }
$InstallDir = if ($env:DRYRUN_INSTALL_DIR) {
    $env:DRYRUN_INSTALL_DIR
} else {
    Join-Path $env:LOCALAPPDATA 'Programs\Dryrun\bin'
}

function Get-DryrunTarget {
    $arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture
    switch ($arch.ToString()) {
        'X64' { return 'x86_64-pc-windows-msvc' }
        default { throw "Unsupported Windows architecture '$arch'. Pre-built Windows binaries target x86_64 (X64)." }
    }
}

function Invoke-SafeDownload {
    param(
        [Parameter(Mandatory = $true)][string]$Uri,
        [Parameter(Mandatory = $true)][string]$Destination
    )
    $part = "$Destination.part"
    if (Test-Path $part) {
        Remove-Item -Force $part
    }
    $headers = @{ 'User-Agent' = 'dryrun-installer' }
    Invoke-WebRequest -UseBasicParsing -Headers $headers -Uri $Uri -OutFile $part
    Move-Item -Force $part $Destination
}

function Get-LatestTag {
    param([Parameter(Mandatory = $true)][string]$Repository)
    $apiUrl = "https://api.github.com/repos/$Repository/releases/latest"
    $headers = @{ 'User-Agent' = 'dryrun-installer' }
    $release = Invoke-RestMethod -Headers $headers -Uri $apiUrl
    if (-not $release.tag_name) {
        throw "Could not determine latest published release tag from $apiUrl"
    }
    return [string]$release.tag_name
}

$target = Get-DryrunTarget
$tempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("dryrun-install-" + [System.Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $tempDir | Out-Null

try {
    $tag = if ($env:DRYRUN_VERSION) { $env:DRYRUN_VERSION } else { Get-LatestTag -Repository $Repo }
    $archiveName = "dryrun-$tag-$target.zip"
    $baseUrl = "https://github.com/$Repo/releases/download/$tag"

    $archivePath = Join-Path $tempDir $archiveName
    $sumsPath = Join-Path $tempDir 'SHA256SUMS.txt'

    Write-Host "Downloading $archiveName ($tag)..."
    Invoke-SafeDownload -Uri "$baseUrl/$archiveName" -Destination $archivePath
    Invoke-SafeDownload -Uri "$baseUrl/SHA256SUMS.txt" -Destination $sumsPath

    $expectedLine = Get-Content $sumsPath | Where-Object {
        $_ -match "^\s*([0-9a-fA-F]{64})\s+\*?$([regex]::Escape($archiveName))\s*$"
    } | Select-Object -First 1

    if (-not $expectedLine) {
        throw "Checksum entry for '$archiveName' not found in SHA256SUMS.txt"
    }
    $expectedHash = ($expectedLine -split '\s+')[0].ToLowerInvariant()
    $actualHash = (Get-FileHash -Algorithm SHA256 -Path $archivePath).Hash.ToLowerInvariant()

    if ($actualHash -ne $expectedHash) {
        throw "Checksum mismatch for '$archiveName' (expected $expectedHash, got $actualHash)"
    }
    Write-Host 'Verified SHA-256 checksum.'

    $extractDir = Join-Path $tempDir 'extract'
    Expand-Archive -Path $archivePath -DestinationPath $extractDir -Force

    foreach ($bin in @('dryrun.exe', 'dryrun-mcp.exe')) {
        $src = Join-Path $extractDir $bin
        if (-not (Test-Path $src) -or ((Get-Item $src).Length -eq 0)) {
            throw "Expected binary '$bin' missing or empty in archive"
        }
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    foreach ($bin in @('dryrun.exe', 'dryrun-mcp.exe')) {
        $src = Join-Path $extractDir $bin
        $dst = Join-Path $InstallDir $bin
        $staged = "$dst.tmp"
        Copy-Item -Force $src $staged
        Move-Item -Force $staged $dst
    }

    Write-Host "Installed dryrun.exe and dryrun-mcp.exe to $InstallDir"

    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $pathEntries = if ($userPath) { $userPath -split ';' } else { @() }
    if ($pathEntries -contains $InstallDir) {
        Write-Host "User PATH already includes $InstallDir."
    } else {
        Write-Host ""
        Write-Host "Add $InstallDir to your user PATH with:"
        Write-Host "  [Environment]::SetEnvironmentVariable('Path', ((@('$InstallDir') + ([Environment]::GetEnvironmentVariable('Path', 'User') -split ';' | Where-Object { `$_ })) -join ';'), 'User')"
        Write-Host "Then open a new terminal."
    }

    Write-Host ""
    Write-Host "To uninstall later:"
    Write-Host "  Remove-Item `"$InstallDir\dryrun.exe`", `"$InstallDir\dryrun-mcp.exe`""
}
finally {
    if (Test-Path $tempDir) {
        Remove-Item -Recurse -Force $tempDir
    }
}
