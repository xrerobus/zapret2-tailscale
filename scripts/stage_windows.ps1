# Assemble a new staging directory, never reuse live application data.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Destination)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$out = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
if (Test-Path -LiteralPath $out) { throw "Choose a fresh package directory: $out" }
$release = Join-Path $root 'src-tauri\target\release'
$version = (Get-Content (Join-Path $root 'package.json') -Raw | ConvertFrom-Json).version
foreach ($name in 'zapret2-supervisor.exe','zapret2-svc.exe','zapret2-logon.exe') {
    $file = Get-Item -LiteralPath (Join-Path $release $name)
    if ($file.VersionInfo.ProductVersion -ne $version) { throw "Build release $version first: $name" }
}
& (Join-Path $root 'scripts\setup_tunnels.ps1')
[void](New-Item -ItemType Directory -Path $out)
Copy-Item -LiteralPath (Join-Path $release 'zapret2-supervisor.exe') -Destination (Join-Path $out 'zapret2.exe')
foreach ($name in 'zapret2-svc.exe','zapret2-logon.exe') {
    Copy-Item -LiteralPath (Join-Path $release $name) -Destination $out
}
foreach ($name in 'LICENSE','licenses','README.md','README_EN.md','CONFIG_GUIDE.md','SUPPORT.md','assets','strategies') {
    Copy-Item -LiteralPath (Join-Path $root $name) -Destination $out -Recurse
}
foreach ($name in 'bin','lists') {
    $base = Join-Path $root $name
    foreach ($file in Get-ChildItem -LiteralPath $base -Recurse -File) {
        $rel = $file.FullName.Substring($root.Length+1)
        if ($rel -match '\\(data|configs|logs|cache)\\' -or $file.Name -match '\.(json|log|tmp|zip|backup|conf|key|pem|bak)$|^list-auto\.txt$') { continue }
        $dest = Join-Path $out $rel
        [void][IO.Directory]::CreateDirectory((Split-Path $dest -Parent))
        if ($file.Name -like '*-user.txt') { [IO.File]::WriteAllText($dest,'') }
        else { Copy-Item -LiteralPath $file.FullName -Destination $dest }
    }
}
foreach ($name in 'WinDivert.dll','WinDivert64.sys','cygwin1.dll','winws2.exe') {
    Copy-Item -LiteralPath (Join-Path $out "bin\$name") -Destination $out
}
[void][IO.Directory]::CreateDirectory((Join-Path $out 'configs'))
[void][IO.Directory]::CreateDirectory((Join-Path $out 'docs'))
'Local settings and custom profiles are saved here.' | Set-Content (Join-Path $out 'configs\README.txt') -Encoding ascii
foreach ($name in 'WARP-VPN.md','SMART-BROWSER.md','TAILSCALE.md','THIRD_PARTY_NOTICES.md','TRANSPORTS.md','windows-installer.md') {
    Copy-Item -LiteralPath (Join-Path $root "docs\$name") -Destination (Join-Path $out 'docs')
}
