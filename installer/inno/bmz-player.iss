#ifndef AppName
#define AppName "BMZ Player"
#endif
#define AppExeName "bmz-player.exe"
#define AppPublisher "hyrorre"
#ifndef AppId
#define AppId "D519C28F-4D6B-4E80-B38A-83DFBD0E7C15"
#endif

#ifndef AppVersion
#define AppVersion "0.5.5"
#endif

#ifndef AppArch
#define AppArch "x64"
#endif

#ifndef SourceDir
#define SourceDir "..\..\dist\windows\BMZ Player"
#endif

#ifndef OutputDir
#define OutputDir "..\..\dist\windows\installer"
#endif

#ifndef IconFile
#define IconFile "..\..\assets\app-icon\bmz-player.ico"
#endif

[Setup]
MinVersion=6.3
AppId={#AppId}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir={#OutputDir}
OutputBaseFilename=bmz-player-{#AppVersion}-windows-{#AppArch}-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\resources\bmz-player.ico
SetupIconFile={#IconFile}
CloseApplications=yes
RestartApplications=no
SetupLogging=yes
ShowLanguageDialog=auto

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"
Name: "ko"; MessagesFile: "compiler:Languages\Korean.isl"
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl")
Name: "zh_CN"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseTraditional.isl")
Name: "zh_TW"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"
#endif

[CustomMessages]
en.OpenManual=Open BMZ Player Manual
ja.OpenManual=BMZ Player マニュアルを開く
ko.OpenManual=BMZ Player 매뉴얼 열기
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl")
zh_CN.OpenManual=打开 BMZ Player 手册
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseTraditional.isl")
zh_TW.OpenManual=開啟 BMZ Player 手冊
#endif

en.ManualUrl=https://bmz-player.hyrorre.workers.dev/en/manual
ja.ManualUrl=https://bmz-player.hyrorre.workers.dev/manual
ko.ManualUrl=https://bmz-player.hyrorre.workers.dev/ko/manual
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl")
zh_CN.ManualUrl=https://bmz-player.hyrorre.workers.dev/zh-CN/manual
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseTraditional.isl")
zh_TW.ManualUrl=https://bmz-player.hyrorre.workers.dev/zh-TW/manual
#endif

en.UninstallPurgePrompt=Do you also want to delete BMZ Player user data (settings, scores, replays, skins, cache, and logs)?%n%nExternal BMS folders and BMZ IR online scores will NOT be deleted.%nChoose "No" to keep your user data (recommended).
ja.UninstallPurgePrompt=BMZ Player のユーザーデータ（設定・スコア・リプレイ・スキン・キャッシュ・ログ）も削除しますか？%n%n外部の BMS フォルダや BMZ IR 上の記録は削除されません。%nデータを残す場合は「いいえ」を選んでください（推奨）。
ko.UninstallPurgePrompt=BMZ Player 사용자 데이터(설정, 스코어, 리플레이, 스킨, 캐시, 로그)도 삭제하시겠습니까?%n%n외부 BMS 폴더와 BMZ IR 온라인 기록은 삭제되지 않습니다.%n데이터를 유지하려면 "아니요"를 선택하세요(권장).
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl")
zh_CN.UninstallPurgePrompt=是否同时删除 BMZ Player 用户数据（设置、成绩、回放、皮肤、缓存和日志）？%n%n外部 BMS 文件夹和 BMZ IR 在线成绩不会被删除。%n如需保留数据，请选择“否”（推荐）。
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseTraditional.isl")
zh_TW.UninstallPurgePrompt=是否同時刪除 BMZ Player 使用者資料（設定、成績、重播、外觀、快取與日誌）？%n%n外部 BMS 資料夾與 BMZ IR 線上成績不會被刪除。%n若要保留資料，請選擇「否」（建議）。
#endif

en.UninstallPurgeFinalConfirm=This will permanently delete BMZ Player settings, local scores, replays, skins, cache, and updater backups. This action cannot be undone.%n%nAre you sure you want to delete all managed user data?
ja.UninstallPurgeFinalConfirm=BMZ Player の設定・ローカルスコア・リプレイ・スキン・キャッシュ・更新バックアップを完全に削除します。この操作は取り消せません。%n%n本当に管理下のユーザーデータを削除しますか？
ko.UninstallPurgeFinalConfirm=BMZ Player 설정, 로컬 스코어, 리플레이, 스킨, 캐시 및 업데이트 백업이 영구적으로 삭제됩니다. 이 작업은 되돌릴 수 없습니다.%n%n정말로 관리되는 사용자 데이터를 모두 삭제하시겠습니까?
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl")
zh_CN.UninstallPurgeFinalConfirm=这将永久删除 BMZ Player 的设置、本地成绩、回放、皮肤、缓存和更新备份，且无法撤销。%n%n确定要删除所有受管用户数据吗？
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseTraditional.isl")
zh_TW.UninstallPurgeFinalConfirm=這將永久刪除 BMZ Player 的設定、本地成績、重播、外觀、快取與更新備份，且無法復原。%n%n確定要刪除所有受管使用者資料嗎？
#endif

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
#ifdef SxsDllLayout
Source: "{#SourceDir}\updater\bmz-updater.exe"; Flags: dontcopy
#endif
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

; Merge packaged files into an existing installation. Never recursively delete
; resources: it may also contain user skins, fonts and other unknown files.

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; IconFilename: "{app}\resources\bmz-player.ico"
Name: "{userdesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; IconFilename: "{app}\resources\bmz-player.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; WorkingDir: "{app}"; Flags: nowait postinstall skipifsilent
Filename: "{cm:ManualUrl}"; Description: "{cm:OpenManual}"; Flags: shellexec nowait postinstall skipifsilent unchecked

[Code]
#ifdef SxsDllLayout
procedure RunDllCleanup(const Arguments: String);
var
  ExitCode: Integer;
begin
  try
    if not ExecAndLogOutput(ExpandConstant('{tmp}\bmz-updater.exe'), Arguments,
      ExpandConstant('{tmp}'), SW_HIDE, ewWaitUntilTerminated, ExitCode, nil) or (ExitCode <> 0) then
      Log('Root DLL cleanup helper did not complete: ' + IntToStr(ExitCode));
  except
    Log('Root DLL cleanup helper could not run: ' + GetExceptionMessage);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  InstallDir: String;
begin
  InstallDir := AddQuotes(ExpandConstant('{app}'));
  if CurStep = ssInstall then
  begin
    try
      ExtractTemporaryFile('bmz-updater.exe');
      RunDllCleanup('--prepare-installer-dll-cleanup ' + InstallDir);
    except
      Log('Could not prepare root DLL cleanup: ' + GetExceptionMessage);
    end;
  end
  else if CurStep = ssPostInstall then
    RunDllCleanup('--retire-installer-dlls ' + InstallDir + ' {#AppVersion}');
end;
#endif

function HasPurgeDataSwitch(): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
  begin
    if CompareText(ParamStr(I), '/PURGEDATA') = 0 then
    begin
      Result := True;
      Exit;
    end;
  end;
end;

procedure DeleteManagedDataRoot(const DataRoot: String);
begin
  if not DirExists(DataRoot) then
    Exit;
  DeleteFile(DataRoot + '\config.toml');
  DeleteFile(DataRoot + '\library.db');
  DeleteFile(DataRoot + '\library.db-wal');
  DeleteFile(DataRoot + '\library.db-shm');
  DelTree(DataRoot + '\profiles', True, True, True);
  DelTree(DataRoot + '\cache', True, True, True);
  DelTree(DataRoot + '\logs', True, True, True);
  DelTree(DataRoot + '\skins', True, True, True);
  RemoveDir(DataRoot);
end;

procedure DeleteManagedUpdaterDir(const UpdaterDir: String);
var
  FindRec: TFindRec;
begin
  if not DirExists(UpdaterDir) then
    Exit;
  DeleteFile(UpdaterDir + '\bmz-package.json');
  DeleteFile(UpdaterDir + '\bmz-updater.exe');
  DeleteFile(UpdaterDir + '\instance.lock');
  DeleteFile(UpdaterDir + '\update.lock');
  DeleteFile(UpdaterDir + '\active.json');
  DelTree(UpdaterDir + '\installer-dll-backup', True, True, True);
  DelTree(UpdaterDir + '\legacy-backups', True, True, True);
  if FindFirst(UpdaterDir + '\job-*', FindRec) then
  begin
    try
      repeat
        if (FindRec.Attributes and FILE_ATTRIBUTE_DIRECTORY) <> 0 then
          DelTree(UpdaterDir + '\' + FindRec.Name, True, True, True);
      until not FindNext(FindRec);
    finally
      FindClose(FindRec);
    end;
  end;
  RemoveDir(UpdaterDir);
end;

function HasAnyManagedUserData(): Boolean;
var
  InstallDir, LegacyData, LegacyLocal: String;
begin
  InstallDir := ExpandConstant('{app}');
  LegacyData := ExpandConstant('{userappdata}\{#AppName}');
  LegacyLocal := ExpandConstant('{localappdata}\{#AppName}');
  Result :=
    DirExists(InstallDir + '\data') or
    DirExists(InstallDir + '\updater') or
    DirExists(LegacyData) or
    DirExists(LegacyLocal + '\cache') or
    DirExists(LegacyLocal + '\logs');
end;

procedure PurgeManagedUserData();
var
  InstallDir, LegacyData, LegacyLocal: String;
begin
  InstallDir := ExpandConstant('{app}');
  LegacyData := ExpandConstant('{userappdata}\{#AppName}');
  LegacyLocal := ExpandConstant('{localappdata}\{#AppName}');

  DeleteManagedDataRoot(InstallDir + '\data');
  DeleteManagedUpdaterDir(InstallDir + '\updater');
  DeleteManagedDataRoot(LegacyData);
  DelTree(LegacyLocal + '\cache', True, True, True);
  DelTree(LegacyLocal + '\logs', True, True, True);
  RemoveDir(LegacyLocal);
  RemoveDir(InstallDir);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  ShouldPurge: Boolean;
begin
  if CurUninstallStep <> usPostUninstall then
    Exit;
  if not HasAnyManagedUserData() then
    Exit;

  ShouldPurge := HasPurgeDataSwitch();
  if (not ShouldPurge) and (not UninstallSilent) then
  begin
    if MsgBox(ExpandConstant('{cm:UninstallPurgePrompt}'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
    begin
      if MsgBox(ExpandConstant('{cm:UninstallPurgeFinalConfirm}'), mbCriticalError, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        ShouldPurge := True;
    end;
  end;

  if ShouldPurge then
    PurgeManagedUserData();
end;
