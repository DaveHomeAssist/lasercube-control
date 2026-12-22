; Inno Setup 6 script: per-user installer for Laser Live (Windows x64).
;
; Built by scripts/package-windows.ps1, which passes:
;   /DAppVersion=1.6.0            display version (any string, e.g. 0.0.0-abc1234)
;   /DAppVersionNumeric=1.6.0.0   numeric file version (VersionInfoVersion)
;   /DSourceDir=<staged folder>   the same folder that goes into the portable zip
;   /DOutputDir=<dist>            where the setup .exe is written
;   /DOutputBaseName=<artifact>-setup
;
; Install model:
;   - Per user, no elevation (PrivilegesRequired=lowest), into
;     %LOCALAPPDATA%\Programs\Laser Live.
;   - Start Menu shortcut "Laser Live" -> Laser Live.exe (the
;     native window + tray shell; it starts the supervised engine in simulator
;     mode, DISARMED).
;   - Optional desktop shortcut, unchecked by default.
;   - No autostart: no Run key, no Startup folder entry, no scheduled task.
;   - Standard uninstaller (Settings > Apps).
;
; Runtime requirement: Microsoft Edge WebView2 Runtime (Evergreen). It ships
; with Windows 11 and current Windows 10 builds that have Microsoft Edge. If it
; is missing, Windows 10 users may need Microsoft's Evergreen bootstrapper.
; The [Code] section below only checks for it and shows an informational
; message; this installer never downloads anything.
;
; Code signing: the setup .exe and the app binaries are signed by
; package-windows.ps1 when WINDOWS_SIGN_CMD is set (unsigned by default). The
; generated uninstaller (unins000.exe) is not signed.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef AppVersionNumeric
  #define AppVersionNumeric "0.0.0.0"
#endif
#ifndef SourceDir
  #error SourceDir must be defined (/DSourceDir=path\to\staged\folder)
#endif
#ifndef OutputDir
  #define OutputDir "."
#endif
#ifndef OutputBaseName
  #define OutputBaseName "laser-live-windows-x64-setup"
#endif

#define AppName "Laser Live"
#define AppExeName "Laser Live.exe"

[Setup]
; Fixed AppId: never change it, or upgrades install side by side.
AppId={{8DDE673A-1910-4803-85E5-9B533D5388DE}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=DaveHomeAssist
AppPublisherURL=https://github.com/DaveHomeAssist/lasercube-control
VersionInfoVersion={#AppVersionNumeric}
VersionInfoProductName={#AppName}
VersionInfoDescription={#AppName} Setup
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
DisableDirPage=auto
UsePreviousAppDir=yes
ArchitecturesAllowed=x64
ArchitecturesInstallIn64BitMode=x64
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseName}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayName={#AppName}
UninstallDisplayIcon={app}\{#AppExeName}
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\*"; Excludes: "\PAUSE.json"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs
; An upgrade keeps the lock file already on this PC, whatever it says.
Source: "{#SourceDir}\PAUSE.json"; DestDir: "{app}"; Flags: onlyifdoesntexist

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; WorkingDir: "{app}"; Flags: nowait postinstall skipifsilent

[Code]
const
  WebView2ClientKey = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';

function HasWebView2Version(RootKey: Integer; SubKey: String): Boolean;
var
  Version: String;
begin
  Result := RegQueryStringValue(RootKey, SubKey, 'pv', Version) and
            (Version <> '') and (Version <> '0.0.0.0');
end;

function IsWebView2Installed: Boolean;
begin
  Result :=
    HasWebView2Version(HKLM, 'SOFTWARE\WOW6432Node\' + WebView2ClientKey) or
    HasWebView2Version(HKLM, 'SOFTWARE\' + WebView2ClientKey) or
    HasWebView2Version(HKCU, 'Software\' + WebView2ClientKey);
end;

function InitializeSetup: Boolean;
begin
  Result := True;
  if not IsWebView2Installed then
    SuppressibleMsgBox(
      'Laser Live uses the Microsoft Edge WebView2 Runtime to show its window, ' +
      'and it was not found on this PC.' + #13#10#13#10 +
      'Windows 11 includes it. On Windows 10, install the WebView2 Runtime ' +
      '(Evergreen) from Microsoft before starting Laser Live.' + #13#10#13#10 +
      'Setup will continue now. Nothing is downloaded.',
      mbInformation, MB_OK, IDOK);
end;
