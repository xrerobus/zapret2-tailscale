# Windows x64. Keep downloads independent of the existing engine installer.
$ErrorActionPreference = 'Stop'
$Root = Split-Path $PSScriptRoot -Parent
$Bin = Join-Path $Root 'bin'
function Install-TunnelCore {
    param([string]$Url, [string]$ArchiveDigest, [string]$Destination, [string]$Exe, [string]$ExeDigest)
    $Folder = Join-Path $Bin $Destination
    $Path = Join-Path $Folder $Exe
    if (Test-Path -LiteralPath $Path) {
        if ((Get-FileHash -LiteralPath $Path).Hash -ne $ExeDigest) {
            throw "Existing binary differs from pinned release. Preserved $Path"
        }
        Write-Output "Verified $Path"
        return
    }
    New-Item -ItemType Directory -Force -Path $Folder | Out-Null
    $Archive = Join-Path $Folder ("download-" + [guid]::NewGuid().ToString('N') + ".zip")
    try {
        Invoke-WebRequest -UseBasicParsing -Uri $Url -OutFile $Archive
        if ((Get-FileHash -LiteralPath $Archive).Hash -ne $ArchiveDigest) { throw 'Archive SHA256 mismatch' }
        if ($Destination -eq 'xray-masque') {
            Add-Type -AssemblyName System.IO.Compression.FileSystem
            $zip = [IO.Compression.ZipFile]::OpenRead($Archive)
            try {
                foreach ($name in 'LICENSE','README.md','xray.exe') {
                    [IO.Compression.ZipFileExtensions]::ExtractToFile($zip.GetEntry($name), (Join-Path $Folder $name))
                }
            } finally { $zip.Dispose() }
        } else {
            Expand-Archive -LiteralPath $Archive -DestinationPath $Folder
        }
        if ((Get-FileHash -LiteralPath $Path).Hash -ne $ExeDigest) { throw 'Executable SHA256 mismatch' }
    } finally {
        if (Test-Path -LiteralPath $Archive) { Remove-Item -LiteralPath $Archive }
    }
}
Install-TunnelCore 'https://github.com/Diniboy1123/usque/releases/download/v5.0.0/usque_5.0.0_windows_amd64.zip' '0d0f9d9083386a3e73922839d9ade8bcdd1347d12534a5b944e1850865484dd3' 'usque' 'usque.exe' 'E4E2DAD55DA5527B40A726D7BAA22684CEB389F25AD25A1987052B04703E59FF'
Install-TunnelCore 'https://github.com/Leadaxe/sing-box-lx/releases/download/v1.14.11-lx.61/sing-box-1.14.11-lx.61-windows-amd64.zip' 'eff58b39882f308be12e67ea882657d3ba2e63f998cbefc645fd047c10bedb9d' 'sing-box' 'sing-box-1.14.11-lx.61-windows-amd64\sing-box.exe' '8DFB8FDA72A86C2E3D3EEF1C0F15F28F440AABC349D26763FCAEBDC8C75AE39B'

Install-TunnelCore 'https://github.com/XTLS/Xray-core/releases/download/v26.12.22/Xray-windows-64.zip' '911102b2e68f91e38c44a54081657c25c586a1f4119a809b68e24c2e382a369d' 'xray-masque' 'xray.exe' 'AE822A90C80378365C4656B6606B3F226D36AA7CD4C1255C37FB8F031FCAB3EB'
Install-TunnelCore 'https://github.com/tun2proxy/tun2proxy/releases/download/v0.8.10/tun2proxy-x86_64-pc-windows-msvc.zip' '552e2057f1d7af6970fce0ffe83009ae691eae2bea80e6fca48bb45d07a6386e' 'tun2proxy' 'tun2proxy-bin.exe' '179B25CB9AD311329C19FF1DCA1799CD45A9E518EDFD9B513A197FF2BE6558C9'
if ((Get-FileHash -LiteralPath (Join-Path $Bin 'tun2proxy\wintun.dll')).Hash -ne 'E5DA8447DC2C320EDC0FC52FA01885C103DE8C118481F683643CACC3220DAFCE') { throw 'WinTun SHA256 mismatch' }
# Xray loads WinTun from its own application directory.
Copy-Item -LiteralPath (Join-Path $Bin 'tun2proxy\wintun.dll') -Destination (Join-Path $Bin 'xray-masque\wintun.dll') -Force
