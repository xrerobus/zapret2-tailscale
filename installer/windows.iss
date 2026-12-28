; Built from the same staged directory as the portable ZIP.
#ifndef PackageDir
  #error PackageDir is required
#endif
#ifndef AppVersion
  #error AppVersion is required
#endif
#ifndef WebViewSetup
  #error WebViewSetup is required
#endif
#ifndef OutputDir
  #error OutputDir is required
#endif
[Setup]
AppId={{9286B3B0-2F67-4730-B075-DA9D6F43EBC9}
AppName=zapret2-gui
AppVersion={#AppVersion}
#if Pos("-", AppVersion) == 0
VersionInfoVersion={#AppVersion}.0
#endif
VersionInfoDescription=zapret2-gui Windows x64 Setup
AppVerName=zapret2-gui {#AppVersion}
AppPublisher=xrerobus
AppPublisherURL=https://github.com/xrerobus/zapret2-tailscale
AppSupportURL=https://github.com/xrerobus/zapret2-tailscale/issues
AppCopyright=zapret2-gui Contributors (MIT), fork 2026 xrerobus. Tailscale is a trademark of Tailscale Inc.
DefaultDirName={autopf}\zapret2-gui
DefaultGroupName=zapret2-gui
DisableProgramGroupPage=yes
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupMutex=Global\zapret2-gui-setup
MinVersion=10.0
OutputBaseFilename=zapret2-v{#AppVersion}-windows-x64-setup
OutputDir={#OutputDir}
SetupIconFile=..\src-tauri\icons\icon.ico
UninstallDisplayIcon={app}\zapret2.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
AppMutex=Global\zapret2-gui-install-running,Global\zapret2-svc-single-instance
CloseApplications=no
RestartApplications=no
SetupLogging=yes
LicenseFile=..\LICENSE

[Languages]
Name: "russian"; MessagesFile: "compiler:Languages\Russian.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "ukrainian"; MessagesFile: "compiler:Languages\Ukrainian.isl"

[CustomMessages]
russian.DesktopShortcut=Создать ярлык на рабочем столе
english.DesktopShortcut=Create a desktop shortcut
ukrainian.DesktopShortcut=Створити ярлик на робочому столі
russian.WebViewError=Не удалось установить Microsoft WebView2. Подключись к интернету и повтори установку. Если проблема повторяется, установи WebView2 с сайта Microsoft.
english.WebViewError=Microsoft WebView2 could not be installed. Connect to the internet and retry, or install WebView2 from Microsoft.
ukrainian.WebViewError=Не вдалося встановити Microsoft WebView2. Підключись до інтернету та повтори спробу або встанови WebView2 із сайту Microsoft.
russian.UninstallNotice=Перед удалением отключи автозапуск и включённые изменения DNS/hosts в настройках программы, затем выйди через трей. Личные профили и списки останутся в папке программы. Продолжить удаление?
english.UninstallNotice=Before uninstalling, disable autostart and any DNS/hosts changes in the app, then quit from the tray. Personal profiles and lists will remain in the application folder. Continue?
ukrainian.UninstallNotice=Перед видаленням вимкни автозапуск і зміни DNS/hosts у програмі та вийди через трей. Особисті профілі й списки залишаться в папці програми. Продовжити?
russian.TailscaleError=Не удалось установить Tailscale. Установи его вручную с tailscale.com/download и повтори установку программы.
english.TailscaleError=Tailscale could not be installed. Install it manually from tailscale.com/download and run this setup again.
ukrainian.TailscaleError=Не вдалося встановити Tailscale. Встанови його вручну з tailscale.com/download і повтори встановлення програми.

[Tasks]
Name: "desktopicon"; Description: "{cm:DesktopShortcut}"; GroupDescription: "{cm:AdditionalIcons}"

[Dirs]
Name: "{app}\configs"; Flags: uninsneveruninstall
Name: "{app}\data"; Flags: uninsneveruninstall

[Files]
Source: "{#PackageDir}\*"; DestDir: "{app}"; Excludes: "\configs,\data,logs,\unins*,*-user.txt,list-auto.txt,*.tmp,*.backup,*.zip,\bin\usque\config.json,\bin\usque\pending.json"; Flags: ignoreversion recursesubdirs createallsubdirs
Source: "{#PackageDir}\configs\README.txt"; DestDir: "{app}\configs"; Flags: onlyifdoesntexist uninsneveruninstall skipifsourcedoesntexist
Source: "{#PackageDir}\*-user.txt"; DestDir: "{app}"; Flags: ignoreversion onlyifdoesntexist uninsneveruninstall recursesubdirs skipifsourcedoesntexist
Source: "{#PackageDir}\list-auto.txt"; DestDir: "{app}"; Flags: ignoreversion onlyifdoesntexist uninsneveruninstall recursesubdirs skipifsourcedoesntexist
Source: "{#WebViewSetup}"; DestName: "MicrosoftEdgeWebview2Setup.exe"; Flags: dontcopy
#ifdef TailscaleMsi
Source: "{#TailscaleMsi}"; DestName: "tailscale-setup.msi"; Flags: dontcopy
#endif

[Icons]
Name: "{autoprograms}\zapret2-gui"; Filename: "{app}\zapret2.exe"; WorkingDir: "{app}"
Name: "{autodesktop}\zapret2-gui"; Filename: "{app}\zapret2.exe"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\zapret2.exe"; Description: "{cm:LaunchProgram,zapret2-gui}"; Flags: nowait postinstall skipifsilent runasoriginaluser

[UninstallDelete]
Type: files; Name: "{app}\installed.txt"

[Code]
function ValidWebViewVersion(Root: Integer; Key: String): Boolean;
var
  Version: String;
begin
  Result := RegQueryStringValue(Root, Key, 'pv', Version) and
    (Version <> '') and (Version <> '0.0.0.0');
end;

function HasWebView2: Boolean;
var
  Key: String;
begin
  Key := 'Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';
  Result := ValidWebViewVersion(HKLM32, Key) or
    ValidWebViewVersion(HKLM64, Key) or ValidWebViewVersion(HKCU, Key);
end;

{ Returns the Tailscale executable, or an empty string when Tailscale is absent. }
function TailscaleExe: String;
var
  Root: String;
begin
  Result := '';
  Root := ExpandConstant('{commonpf}\Tailscale');
  if FileExists(Root + '\tailscale.exe') then
    Result := Root + '\tailscale.exe'
  else if FileExists(ExpandConstant('{commonpf32}\Tailscale\tailscale.exe')) then
    Result := ExpandConstant('{commonpf32}\Tailscale\tailscale.exe');
end;

function InstallTailscale: String;
var
  ExitCode: Integer;
begin
  Result := '';
  if TailscaleExe <> '' then Exit;
#ifdef TailscaleMsi
  { Reinstalling over the same version is harmless; msiexec returns 3010 when a
    reboot is suggested but the service is already restarted. }
  ExtractTemporaryFile('tailscale-setup.msi');
  if not Exec('msiexec.exe', '/qn /norestart /i "' + ExpandConstant('{tmp}\tailscale-setup.msi') + '"',
      '', SW_HIDE, ewWaitUntilTerminated, ExitCode) then
    Result := CustomMessage('TailscaleError')
  else if (ExitCode <> 0) and (ExitCode <> 3010) and (ExitCode <> 1638) then
    Result := CustomMessage('TailscaleError');
#endif

end;

function BackupSettings: Boolean;
var
  SourceDir, BackupDir: String;
  Item: TFindRec;
begin
  Result := True;
  SourceDir := ExpandConstant('{app}\configs\');
  BackupDir := ExpandConstant('{app}\backups\') + GetDateTimeString('yyyymmdd-hhnnss-zzz', '-', '-') + '\';
  if FindFirst(SourceDir + '*.json', Item) then begin
    try
      repeat
        if (Item.Attributes and FILE_ATTRIBUTE_DIRECTORY) = 0 then begin
          if not ForceDirectories(BackupDir) or not CopyFile(SourceDir + Item.Name, BackupDir + Item.Name, True) then begin
            Result := False;
            Exit;
          end;
        end;
      until not FindNext(Item);
    finally
      FindClose(Item);
    end;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ExitCode: Integer;
begin
  Result := '';
  ExitCode := -1;
  if not BackupSettings then begin
    Result := 'Settings backup failed'; Exit;
  end;
  if not HasWebView2 then begin
    ExtractTemporaryFile('MicrosoftEdgeWebview2Setup.exe');
    if not Exec(ExpandConstant('{tmp}\MicrosoftEdgeWebview2Setup.exe'),
        '/silent /install', '', SW_HIDE, ewWaitUntilTerminated, ExitCode) then
      Result := CustomMessage('WebViewError')
    else if ((ExitCode <> 0) and (ExitCode <> 3010)) or (not HasWebView2) then
      Result := CustomMessage('WebViewError');
    if ExitCode = 3010 then NeedsRestart := True;
  end;
  if Result = '' then Result := InstallTailscale;
end;

function InitializeUninstall: Boolean;
begin
  Result := UninstallSilent or (MsgBox(CustomMessage('UninstallNotice'), mbConfirmation, MB_YESNO) = IDYES);
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then begin
    SaveStringToFile(ExpandConstant('{app}\installed.txt'), 'zapret2-gui installer v1', False);

  end;
end;
