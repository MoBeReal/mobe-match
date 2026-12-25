# Downloads the mpv video engine (libmpv-2.dll) that MoBe Match plays videos with, and puts
# it next to this script. Needed once. Run it again later to get a newer version.
#
# It comes from https://github.com/zhongfly/mpv-winbuild, which builds mpv for Windows every
# day. This is the LGPL version.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue' # downloads are much slower with the progress bar
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

# GitHub is sometimes busy for a moment, so a download is tried a few times.
function Retry([scriptblock]$download) {
    for ($try = 1; ; $try++) {
        try { return & $download } catch {
            if ($try -ge 5) { throw }
            Write-Host "GitHub didn't answer properly ($($_.Exception.Message)). Trying again..."
            Start-Sleep -Seconds (5 * $try)
        }
    }
}

$work = Join-Path ([IO.Path]::GetTempPath()) ('mobe-match-mpv-' + [Guid]::NewGuid())
$failed = $false
try {
    New-Item -ItemType Directory -Path $work | Out-Null
    $release = Retry { Invoke-RestMethod 'https://api.github.com/repos/zhongfly/mpv-winbuild/releases/latest' -Headers @{ 'User-Agent' = 'mobe-match' } }
    $asset = $release.assets | Where-Object { $_.name -match '^mpv-dev-lgpl-x86_64-\d.*\.7z$' } | Select-Object -First 1
    if (-not $asset) { throw 'The latest release has no file named mpv-dev-lgpl-x86_64-*.7z.' }

    Write-Host ('Downloading {0} ({1:N0} MB)...' -f $asset.name, ($asset.size / 1MB))
    $archive = Join-Path $work 'mpv.7z'
    Retry { Invoke-WebRequest $asset.browser_download_url -OutFile $archive -UseBasicParsing }

    # GitHub publishes a checksum of every file.
    if ($asset.digest -and $asset.digest.StartsWith('sha256:')) {
        $hash = (Get-FileHash $archive -Algorithm SHA256).Hash
        if ($hash -ne $asset.digest.Substring(7)) { throw 'The download is damaged. Please try again.' }
        Write-Host 'The checksum is correct.'
    }

    # 7-Zip if it is installed, otherwise the tar that comes with Windows 11.
    $sevenZip = "$env:ProgramFiles\7-Zip\7z.exe"
    if (Test-Path $sevenZip) {
        & $sevenZip x $archive "-o$work" -y | Out-Null
    } else {
        & "$env:SystemRoot\System32\tar.exe" -xf $archive -C $work
    }
    $dll = Get-ChildItem $work -Recurse -Filter 'libmpv-2.dll' | Select-Object -First 1
    if (-not $dll) { throw 'The archive could not be opened. Install 7-Zip (https://www.7-zip.org), then run this again.' }

    Copy-Item $dll.FullName (Join-Path $PSScriptRoot 'libmpv-2.dll') -Force
    Write-Host 'Done: libmpv-2.dll is in place. You can start MoBe Match now.'
} catch {
    $failed = $true
    Write-Host "That didn't work: $($_.Exception.Message)" -ForegroundColor Red
} finally {
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}
if (-not $env:CI) { Read-Host 'Press Enter to close' | Out-Null }
if ($failed) { exit 1 }
