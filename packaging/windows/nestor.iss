; Copyright (C) 2026 Ilton Salvador
; SPDX-License-Identifier: GPL-3.0-or-later
;
; Instalador Windows (Inno Setup 6) para o Nestor — Editor de Dados Aninhados.
; Compilação via CLI:
;   iscc /DAppVersion=0.4.0 /DBinPath=target\x86_64-pc-windows-msvc\release\nestor.exe ^
;        /DIconPath=staging\icons\nestor.ico /DOutputDir=dist ^
;        /DOutputBaseFilename=nestor-v0.4.0-x86_64-windows-setup packaging\windows\nestor.iss

#ifndef AppVersion
  #define AppVersion "0.4.0"
#endif
#ifndef BinPath
  #define BinPath "..\..\target\x86_64-pc-windows-msvc\release\nestor.exe"
#endif
#ifndef IconPath
  #define IconPath "..\..\staging\icons\nestor.ico"
#endif
#ifndef OutputDir
  #define OutputDir "..\..\dist"
#endif
#ifndef OutputBaseFilename
  #define OutputBaseFilename "nestor-v0.4.0-x86_64-windows-setup"
#endif

[Setup]
AppId={{B3D92E7A-71A4-4E53-9B6A-54F98E6C3A01}
AppName=Nestor
AppVersion={#AppVersion}
AppVerName=Nestor {#AppVersion}
AppPublisher=Ilton Salvador
AppPublisherURL=https://github.com/iltonsalvador/nestor
AppSupportURL=https://github.com/iltonsalvador/nestor/issues
AppUpdatesURL=https://github.com/iltonsalvador/nestor/releases
DefaultDirName={autopf}\Nestor
DefaultGroupName=Nestor
DisableProgramGroupPage=yes
LicenseFile=..\..\LICENSE
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseFilename}
SetupIconFile={#IconPath}
UninstallDisplayIcon={app}\nestor.exe
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ChangesAssociations=yes

[Languages]
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "french"; MessagesFile: "compiler:Languages\French.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "associate_eda"; Description: "Associar arquivos .eda ao Nestor / Associate .eda files with Nestor"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#BinPath}"; DestDir: "{app}"; DestName: "nestor.exe"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Nestor"; Filename: "{app}\nestor.exe"
Name: "{autodesktop}\Nestor"; Filename: "{app}\nestor.exe"; Tasks: desktopicon

[Registry]
Root: HKA; Subkey: "Software\Classes\.eda"; ValueType: string; ValueName: ""; ValueData: "Nestor.EdaDocument"; Flags: uninsdeletevalue; Tasks: associate_eda
Root: HKA; Subkey: "Software\Classes\Nestor.EdaDocument"; ValueType: string; ValueName: ""; ValueData: "Nestor Nested Data Document"; Flags: uninsdeletekey; Tasks: associate_eda
Root: HKA; Subkey: "Software\Classes\Nestor.EdaDocument\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\nestor.exe,0"; Tasks: associate_eda
Root: HKA; Subkey: "Software\Classes\Nestor.EdaDocument\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\nestor.exe"" ""%1"""; Tasks: associate_eda

[Run]
Filename: "{app}\nestor.exe"; Description: "{cm:LaunchProgram,Nestor}"; Flags: nowait postinstall skipifsilent
