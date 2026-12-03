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
; App logo in the page header instead of Inno's box (tools/make_icon.py).
WizardSmallImageFile=logo-55.bmp,logo-69.bmp,logo-83.bmp,logo-110.bmp,logo-138.bmp
WizardImageFile=side-164.bmp,side-246.bmp,side-328.bmp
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
ptbr.Configure=Configurar o fifine AmpliGame D6
ptbr.Upgrade=O Portfifine %1 já está instalado e será atualizado para a versão {#AppVersion}.%n%nSeus perfis, ícones, plugins e configurações ficam guardados e não são alterados. O Portfifine fecha durante a atualização.
en.AutoStart=Start Portfifine with Windows (recommended)
en.Options=Options:
en.LaunchNow=Open Portfifine now
en.Configure=Set up the fifine AmpliGame D6
en.Upgrade=Portfifine %1 is installed and will be updated to version {#AppVersion}.%n%nYour profiles, icons, plugins and settings are kept as they are. Portfifine closes during the update.
es.AutoStart=Iniciar Portfifine con Windows (recomendado)
es.Options=Opciones:
es.LaunchNow=Abrir Portfifine ahora
es.Configure=Configurar el fifine AmpliGame D6
es.Upgrade=Portfifine %1 está instalado y se actualizará a la versión {#AppVersion}.%n%nTus perfiles, iconos, plugins y ajustes se conservan tal como están. Portfifine se cierra durante la actualización.

[Messages]
; The finish page also reminds to close the fifine app (only one app can drive the deck).
ptbr.FinishedLabel=O instalador terminou de instalar o [name] no seu computador.%n%nImportante: feche o fifine Control Deck antes de usar o Portfifine — os dois não podem controlar o deck ao mesmo tempo.
en.FinishedLabel=Setup has finished installing [name] on your computer.%n%nImportant: close fifine Control Deck before using Portfifine — both cannot control the deck at the same time.
es.FinishedLabel=El instalador ha terminado de instalar [name] en su equipo.%n%nImportante: cierra fifine Control Deck antes de usar Portfifine — los dos no pueden controlar el deck al mismo tiempo.

[Tasks]
Name: "autostart"; Description: "{cm:AutoStart}"; GroupDescription: "{cm:Options}"; Check: not IsUpgrade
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
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "Portfifine"; ValueData: """{app}\portfifine.exe"" --background"; Tasks: autostart; Check: not IsUpgrade

[Run]
Filename: "{app}\portfifine-editor.exe"; Description: "{cm:LaunchNow}"; Flags: nowait postinstall skipifsilent
; Update started from the app (/UPDATE=1, silent): bring the deck and the editor back.
Filename: "{app}\portfifine.exe"; Parameters: "--background"; Flags: nowait; Check: IsAppUpdate
Filename: "{app}\portfifine-editor.exe"; Flags: nowait; Check: IsAppUpdate

[UninstallDelete]
; Plugin web cache (a regenerable cache, not user data). Older builds kept it in the app folder.
Type: filesandordirs; Name: "{localappdata}\Portfifine\WebView2"
Type: filesandordirs; Name: "{app}\portfifine-inspector.exe.WebView2"

[UninstallRun]
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM portfifine-editor.exe"; Flags: runhidden; RunOnceId: "StopEditor"
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM portfifine.exe"; Flags: runhidden; RunOnceId: "StopCore"

[Code]
const
  UninstallKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{6C0F7A52-3D4E-4B8E-9C61-2F5A8D7E4B19}_is1';

var
  Upgrading: Boolean;
  OldVersion: String;

// Settings and profiles live in %APPDATA%\Portfifine, outside the app folder: an update only
// replaces the program files.
function InitializeSetup(): Boolean;
begin
  Upgrading := RegQueryStringValue(HKCU, UninstallKey, 'DisplayVersion', OldVersion)
    or RegQueryStringValue(HKLM, UninstallKey, 'DisplayVersion', OldVersion);
  Result := True;
end;

function IsUpgrade(): Boolean;
begin
  Result := Upgrading;
end;

// Started by the app's "Atualizar" button.
function IsAppUpdate(): Boolean;
begin
  Result := ExpandConstant('{param:UPDATE|0}') = '1';
end;

procedure StopPortfifine();
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM portfifine-editor.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM portfifine.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
  // Plugin settings windows and HTML plugins run from the app folder too.
  Exec(ExpandConstant('{sys}\taskkill.exe'), '/F /IM portfifine-inspector.exe', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

// Close a running copy so its files can be replaced on update.
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  StopPortfifine();
  Result := '';
end;

// On an update the summary box starts by saying what happens to the user's data.
function UpdateReadyMemo(Space, NewLine, MemoUserInfoInfo, MemoDirInfo, MemoTypeInfo, MemoComponentsInfo, MemoGroupInfo, MemoTasksInfo: String): String;
begin
  Result := '';
  if Upgrading then
    Result := FmtMessage(CustomMessage('Upgrade'), [OldVersion]) + NewLine + NewLine;
  if MemoDirInfo <> '' then
    Result := Result + MemoDirInfo + NewLine + NewLine;
  if MemoTasksInfo <> '' then
    Result := Result + MemoTasksInfo;
end;

procedure InitializeWizard();
begin
  // The update note in the summary box is longer than one line.
  WizardForm.ReadyMemo.WordWrap := True;
  WizardForm.ReadyMemo.ScrollBars := ssVertical;
end;

// Remove the start-with-Windows entry even if it was turned on from inside the app.
// Settings and imported icons in %APPDATA%\Portfifine are kept.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'Portfifine');
end;
