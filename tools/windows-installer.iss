; Called by build-windows-package.ps1.
#ifndef Payload
  #error Payload must name the staged application folder.
#endif
#ifndef Version
  #error Version must contain the workspace package version.
#endif

[Setup]
AppId={{68288B5F-2355-4F89-8E9B-3FE5A9276781}
AppName=ThermoCoil Studio
AppVersion={#Version}
AppPublisher=Mohammad Ashraful Alam Shiplu
AppCopyright=Copyright 2026 Mohammad Ashraful Alam Shiplu
VersionInfoVersion={#Version}
SetupIconFile=..\crates\thermocoil-ui\assets\thermocoil-studio.ico
DefaultDirName={localappdata}\Programs\ThermoCoil Studio
DefaultGroupName=ThermoCoil Studio
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.19041
UninstallDisplayIcon={app}\thermocoil-studio.exe
OutputBaseFilename=ThermoCoil-Studio-{#Version}-x64-Setup
WizardStyle=modern
SolidCompression=yes
RestartApplications=no

; The documents are replaced as a whole, so renamed ones do not stay behind.
[InstallDelete]
Type: files; Name: "{app}\*.md"
Type: files; Name: "{app}\docs\*.md"

[Files]
Source: "{#Payload}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs

[Icons]
Name: "{group}\ThermoCoil Studio"; Filename: "{app}\thermocoil-studio.exe"; WorkingDir: "{app}"
Name: "{group}\ThermoCoil Studio (Compatibility)"; Filename: "{app}\thermocoil-studio.exe"; Parameters: "--glow"; WorkingDir: "{app}"

[Run]
Filename: "{app}\thermocoil-studio.exe"; Description: "Launch ThermoCoil Studio"; WorkingDir: "{app}"; Flags: nowait postinstall skipifsilent
