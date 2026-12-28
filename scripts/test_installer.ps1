# Run on a disposable Windows CI runner. Never launches the bypass engine.
[CmdletBinding()]
param([Parameter(Mandatory = $true)][string]$SetupPath)
$ErrorActionPreference = 'Stop'
if ($env:CI -ne 'true') { throw 'Installer smoke test requires a disposable CI runner (CI=true)' }
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
if (!([Security.Principal.WindowsPrincipal]::new($identity)).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    throw 'Installer smoke test requires an elevated CI runner'
}
$uninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{9286B3B0-2F67-4730-B075-DA9D6F43EBC9}_is1'
foreach ($hive in @('HKLM:', 'HKCU:')) {
    if (Test-Path "$hive\$uninstallKey") { throw 'An installed copy already exists; refusing to modify it' }
}
$setup = (Resolve-Path -LiteralPath $SetupPath).Path
$testRoot = Join-Path $env:RUNNER_TEMP ('zapret-setup-' + [guid]::NewGuid().ToString('N'))
$appDir = Join-Path $testRoot 'application with spaces'
[void][IO.Directory]::CreateDirectory($testRoot)
function Run-Setup([string]$Executable, [string[]]$Arguments) {
    $process = Start-Process -WindowStyle Hidden -FilePath $Executable -ArgumentList $Arguments -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "Setup failed with exit code $($process.ExitCode); logs: $testRoot" }
}
function Require-File([string]$Relative) {
    if (!(Test-Path -LiteralPath (Join-Path $appDir $Relative) -PathType Leaf)) { throw "Missing installed file: $Relative" }
}
$installArgs = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/SP-', '/NORESTART', '/NOICONS', '/TASKS=', ('/DIR="' + $appDir + '"'))
Run-Setup $setup ($installArgs + ('/LOG="' + (Join-Path $testRoot 'install.log') + '"'))
foreach ($file in @('zapret2.exe', 'zapret2-svc.exe', 'zapret2-logon.exe', 'bin\winws2.exe', 'bin\usque\usque.exe','bin\xray-masque\xray.exe','bin\xray-masque\wintun.dll','bin\tun2proxy\tun2proxy-bin.exe','bin\tun2proxy\wintun.dll', 'bin\sing-box\sing-box-1.14.11-lx.61-windows-amd64\sing-box.exe', 'bin\WinDivert64.sys', 'strategies\zapret-lib.lua', 'installed.txt', 'unins000.exe', 'unins000.dat')) {
    Require-File $file
}
if ((Get-Item (Join-Path $appDir 'zapret2.exe')).VersionInfo.ProductVersion -ne '1.7.3'){throw 'Incorrect version'}
# Exercise the GUI-subsystem binary with redirected handles and no TUN adapter.
$psi=[Diagnostics.ProcessStartInfo]::new((Join-Path $appDir 'zapret2.exe'),'--vpn-guard')
$psi.UseShellExecute=$false
$psi.RedirectStandardInput=$true
$psi.RedirectStandardOutput=$true
$psi.CreateNoWindow=$true
$p=[Diagnostics.Process]::Start($psi)
$p.StandardInput.BaseStream.Write([byte[]](192,0,2,100,1),0,5)
$p.StandardInput.BaseStream.Flush()
$p.StandardInput.Close()
if(!$p.WaitForExit(15000)){ $p.Kill(); throw 'Guard timeout' }
if($p.StandardOutput.ReadToEnd() -notmatch 'WFP=[1-9]'){ throw 'Guard did not report missing TUN' }
Write-Host 'Guard IPC verified'
# Existing profiles, personal lists and learned domains must survive reinstall
# and removal byte-for-byte. Include data absent from the release package.
$personal = @('data\warp\config.json','data\warp\prefs.json','data\vpn\profiles.json', 'configs\app_settings.json', 'configs\custom_profiles.json', 'configs\network_profiles.json',
    'bin\lists\list-general-user.txt', 'bin\lists\list-auto.txt', 'bin\lists\private-user.txt', 'lists\list-general-user.txt')
$expected = @{}
foreach ($file in $personal) {
    $target = Join-Path $appDir $file
    [void][IO.Directory]::CreateDirectory((Split-Path -Parent $target))
    [IO.File]::WriteAllText($target, "test data: $file`r`n", [Text.UTF8Encoding]::new($false))
    $expected[$file] = (Get-FileHash -LiteralPath $target -Algorithm SHA256).Hash
}
Run-Setup $setup ($installArgs + ('/LOG="' + (Join-Path $testRoot 'upgrade.log') + '"'))
$backup=Get-ChildItem (Join-Path $appDir 'backups') -Directory | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (!$backup) {throw 'No settings backup'}
foreach ($file in $personal) {
    if ($file.StartsWith('configs\') -and (Get-FileHash (Join-Path $backup.FullName (Split-Path -Leaf $file))).Hash -ne $expected[$file]) {throw 'Backup mismatch'}
    if ((Get-FileHash -LiteralPath (Join-Path $appDir $file) -Algorithm SHA256).Hash -ne $expected[$file]) { throw "Reinstall changed user data: $file" }
}
Run-Setup (Join-Path $appDir 'unins000.exe') @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', ('/LOG="' + (Join-Path $testRoot 'uninstall.log') + '"'))
foreach ($file in $personal) {
    if ((Get-FileHash -LiteralPath (Join-Path $appDir $file) -Algorithm SHA256).Hash -ne $expected[$file]) { throw "Uninstall changed user data: $file" }
}
foreach ($file in @('zapret2.exe', 'zapret2-svc.exe', 'bin\winws2.exe', 'installed.txt')) {
    if (Test-Path -LiteralPath (Join-Path $appDir $file)) { throw "Product file remained after uninstall: $file" }
}
if (Test-Path "HKLM:\$uninstallKey") { throw 'Uninstall registration remained' }
Write-Output "PASS installer: fresh install, reinstall, uninstall, user data preserved. Logs: $testRoot"
