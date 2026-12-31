; SPDX-License-Identifier: MIT OR Apache-2.0
; Inno Setup 6.7 스크립트입니다. build.ps1이 AppVersion, SourceExe, Notices, OutputDir을 넘깁니다.

#define AppName "ToposWeaver"
#define AppExe "topos-weaver-gpui.exe"
#define Repo ".."

[Setup]
; AppId가 같아야 새 버전이 이전 버전을 덮어씁니다. 바꾸지 마십시오.
AppId={{9759E4C8-2F31-4996-92FE-AAFE35F970A2}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=ToposWeaver
AppPublisherURL=https://github.com/blazepsyki/ToposWeaver
; 관리자 권한 없이 사용자 계정에 설치합니다.
PrivilegesRequired=lowest
DefaultDirName={autopf}\{#AppName}
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
SetupIconFile={#Repo}\assets\icons\ToposWeaver.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename=ToposWeaver-{#AppVersion}-windows-x64-setup

[Languages]
Name: "korean"; MessagesFile: "compiler:Languages\Korean.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; Flags: ignoreversion
; 앱은 이 파일이 있으면 설정과 세션을 사용자 폴더에 저장합니다(topos-core의 files.rs).
Source: "topos_weaver_installed.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Notices}"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{#Repo}\LICENSE-*"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{#Repo}\docs\license\LICENSE*"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{#Repo}\assets\fonts\OFL-1.1.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "{#Repo}\assets\fonts\D2Coding-LICENSE-NOTICE.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
; .rdp 파일의 "연결 프로그램" 목록에만 나오게 합니다. 기본 프로그램은 바꾸지 않습니다.
Root: HKCU; Subkey: "Software\Classes\Applications\{#AppExe}"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#AppName}"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Applications\{#AppExe}\SupportedTypes"; ValueType: string; ValueName: ".rdp"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\Applications\{#AppExe}\shell\open\command"; ValueType: string; ValueData: """{app}\{#AppExe}"" ""%1"""

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent
