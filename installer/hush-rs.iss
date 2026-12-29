#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

#ifndef OutputBaseName
  #define OutputBaseName "hush-rs-setup"
#endif

[Setup]
AppId={{B3F1E84A-7C9D-4F3B-9D82-2E7A6C4D1F09}
AppName=hush-rs
AppVersion={#AppVersion}
AppVerName=hush-rs {#AppVersion}
AppPublisher=jsoul-dev
AppPublisherURL=https://github.com/jsoul-dev/hush-rs
AppSupportURL=https://github.com/jsoul-dev/hush-rs/issues
AppUpdatesURL=https://github.com/jsoul-dev/hush-rs/releases
DefaultDirName={localappdata}\Programs\hush-rs
DefaultGroupName=hush-rs
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename={#OutputBaseName}
SetupIconFile=..\assets\logo\icons\hush-rs.ico
UninstallDisplayIcon={app}\hush-rs.exe
UninstallDisplayName=hush-rs
LicenseFile=..\LICENSE
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
CloseApplicationsFilter=hush-rs.exe
RestartApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked
Name: "autostart"; Description: "Start hush-rs automatically when Windows starts"; GroupDescription: "Startup:"; Flags: unchecked

[Files]
Source: "..\target\release\hush-rs.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\hush-rs"; Filename: "{app}\hush-rs.exe"
Name: "{autodesktop}\hush-rs"; Filename: "{app}\hush-rs.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "HushRs"; ValueData: """{app}\hush-rs.exe"""; Tasks: autostart; Flags: uninsdeletevalue

[Run]
Filename: "{app}\hush-rs.exe"; Description: "Launch hush-rs"; Flags: nowait postinstall skipifsilent

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
  begin
    // Remove autostart entry even if the user enabled it from the tray menu rather than setup.
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'HushRs');
  end;
end;
