; Portfifine installer (Inno Setup 6). Build with build-installer.ps1.
; Per-user install: no administrator rights needed.

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif

[Setup]
AppId={{6C0F7A52-3D4E-4B8E-9C61-2F5A8D7E4B19}
AppName=Portfifine
AppVersion={#AppVersion}
AppVerName=Portfifine {#AppVersion}
AppPublisher=WendrilXX
AppPublisherURL=https://github.com/WendrilXX/Portfifine-Deck
AppSupportURL=https://github.com/WendrilXX/Portfifine-Deck/issues
DefaultDirName={localappdata}\Programs\Portfifine
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=Portfifine-Setup-{#AppVersion}
SetupIconFile=..\assets\portfifine.ico
UninstallDisplayIcon={app}\portfifine-editor.exe
UninstallDisplayName=Portfifine
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=no

[Languages]
; The setup picks the Windows language; the app then follows it too (Sistema → Idioma).
Name: "ptbr"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"

[CustomMessages]
ptbr.AutoStart=Iniciar o Portfifine com o Windows (recomendado)
ptbr.Options=Opções:
ptbr.LaunchNow=Abrir o Portfifine agora
ptbr.FifineNote=Importante: feche o fifine Control Deck antes de usar o Portfifine — os dois não podem controlar o deck ao mesmo tempo.
ptbr.Configure=Configurar o fifine AmpliGame D6
en.AutoStart=Start Portfifine with Windows (recommended)
en.Options=Options:
en.LaunchNow=Open Portfifine now
en.FifineNote=Important: close fifine Control Deck before using Portfifine — both cannot control the deck at the same time.
en.Configure=Set up the fifine AmpliGame D6
es.AutoStart=Iniciar Portfifine con Windows (recomendado)
es.Options=Opciones:
es.LaunchNow=Abrir Portfifine ahora
es.FifineNote=Importante: cierra fifine Control Deck antes de usar Portfifine — los dos no pueden controlar el deck al mismo tiempo.
es.Configure=Configurar el fifine AmpliGame D6

[Tasks]
Name: "autostart"; Description: "{cm:AutoStart}"; GroupDescription: "{cm:Options}"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\portfifine.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\portfifine-editor.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\portfifine-inspector.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\third_party\libspotifyctl\libspotifyctl.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\third_party\libspotifyctl\LICENSE"; DestDir: "{app}"; DestName: "LICENSE-libspotifyctl.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Portfifine"; Filename: "{app}\portfifine-editor.exe"; Comment: "{cm:Configure}"
Name: "{autodesktop}\Portfifine"; Filename: "{app}\portfifine-editor.exe"; Tasks: desktopicon

[Registry]
; Same value the app's "Iniciar com o Windows" switch writes.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Portfifine"; ValueData: """{app}\portfifine.exe"" --background"; Tasks: autostart

[Run]
Filename: "{app}\portfifine-editor.exe"; Description: "{cm:LaunchNow}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
; Plugin web cache (a regenerable cache, not user data). Older builds kept it in the app folder.
Type: filesandordirs; Name: "{localappdata}\Portfifine\WebView2"
Type: filesandordirs; Name: "{app}\portfifine-inspector.exe.WebView2"

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM portfifine-editor.exe"; Flags: runhidden; RunOnceId: "StopEditor"
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM portfifine.exe"; Flags: runhidden; RunOnceId: "StopCore"

[Code]
procedure StopPortfifine();
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM portfifine-editor.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM portfifine.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

// Close a running copy so its files can be replaced on update.
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopPortfifine();
  Result := '';
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID = wpFinished then
    WizardForm.FinishedLabel.Caption := WizardForm.FinishedLabel.Caption + #13#10#13#10 + CustomMessage('FifineNote');
end;

// Remove the start-with-Windows entry even if it was turned on from inside the app.
// Settings and imported icons in %APPDATA%\Portfifine are kept.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Portfifine');
end;
