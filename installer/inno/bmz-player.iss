#ifndef AppName
#define AppName "BMZ Player"
#endif
#define AppExeName "bmz-player.exe"
#define AppPublisher "hyrorre"
#ifndef AppId
#define AppId "D519C28F-4D6B-4E80-B38A-83DFBD0E7C15"
#define ReplayExtension ".bmzreplay"
#define ReplayClass "BMZPlayer.Replay"
#else
; Isolate test installers from the production association.
#define ReplayExtension ".bmzreplay-" + AppId
#define ReplayClass "BMZPlayer.Replay." + AppId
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
ChangesAssociations=yes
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

en.UninstallPurgePrompt=Do you also want to delete this installation's BMZ Player user data?%n%nTargets:%n- %1\data (settings, scores, replays, skins, cache, logs)%n- %1\updater (updater state and backups)%n%nExternal BMS folders, shared legacy AppData, and BMZ IR online scores will NOT be deleted.%nChoose "No" to keep your user data (recommended).
ja.UninstallPurgePrompt=このインストール先の BMZ Player ユーザーデータも削除しますか？%n%n削除対象:%n- %1\data（設定・スコア・リプレイ・スキン・キャッシュ・ログ）%n- %1\updater（更新状態・バックアップ）%n%n外部の BMS フォルダ、共有され得る旧 AppData、BMZ IR 上の記録は削除されません。%nデータを残す場合は「いいえ」を選んでください（推奨）。
ko.UninstallPurgePrompt=이 설치 경로의 BMZ Player 사용자 데이터도 삭제하시겠습니까?%n%n대상:%n- %1\data (설정, 스코어, 리플레이, 스킨, 캐시, 로그)%n- %1\updater (업데이터 상태 및 백업)%n%n외부 BMS 폴더, 공유될 수 있는 기존 AppData, BMZ IR 온라인 기록은 삭제되지 않습니다.%n데이터를 유지하려면 "아니요"를 선택하세요(권장).
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl")
zh_CN.UninstallPurgePrompt=是否同时删除此安装目录下的 BMZ Player 用户数据？%n%n目标:%n- %1\data（设置、成绩、回放、皮肤、缓存、日志）%n- %1\updater（更新状态与备份）%n%n外部 BMS 文件夹、可能被其他安装共享的旧 AppData 和 BMZ IR 在线成绩不会被删除。%n如需保留数据，请选择“否”（推荐）。
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseTraditional.isl")
zh_TW.UninstallPurgePrompt=是否同時刪除此安裝目錄下的 BMZ Player 使用者資料？%n%n目標:%n- %1\data（設定、成績、重播、外觀、快取、日誌）%n- %1\updater（更新狀態與備份）%n%n外部 BMS 資料夾、可能由其他安裝共用的舊 AppData 與 BMZ IR 線上成績不會被刪除。%n若要保留資料，請選擇「否」（建議）。
#endif

en.UninstallPurgeFinalConfirm=This will permanently delete BMZ Player managed user data under "%1" (data and updater). This action cannot be undone.%n%nAre you sure you want to delete this installation's managed user data?
ja.UninstallPurgeFinalConfirm=「%1」配下の BMZ Player 管理データ（data / updater）を完全に削除します。この操作は取り消せません。%n%n本当にこのインストール先の管理データを削除しますか？
ko.UninstallPurgeFinalConfirm="%1" 아래의 BMZ Player 관리 사용자 데이터(data 및 updater)가 영구적으로 삭제됩니다. 이 작업은 되돌릴 수 없습니다.%n%n정말로 이 설치 경로의 관리 데이터를 삭제하시겠습니까?
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl")
zh_CN.UninstallPurgeFinalConfirm=这将永久删除“%1”下由 BMZ Player 管理的全部用户数据（data 与 updater），且无法撤销。%n%n确定要删除此安装目录的受管用户数据吗？
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseTraditional.isl")
zh_TW.UninstallPurgeFinalConfirm=這將永久刪除「%1」下由 BMZ Player 管理的全部使用者資料（data 與 updater），且無法復原。%n%n確定要刪除此安裝目錄的受管使用者資料嗎？
#endif

en.UninstallLegacyAppDataPrompt=Legacy BMZ Player AppData folders were also found:%n- %1%n- %2%n%nOther BMZ Player installations may still share these folders. Deleting them could erase settings or scores used by another installation.%n%nDo you also want to delete managed files in these legacy AppData folders?%nChoose "No" to keep them (recommended).
ja.UninstallLegacyAppDataPrompt=旧 AppData の BMZ Player フォルダも見つかりました:%n- %1%n- %2%n%n別の BMZ Player インストールがこれらのフォルダを共有して使用している可能性があります。削除すると他のインストールの設定やスコアが失われる恐れがあります。%n%nこれらの旧 AppData 内の管理データも削除しますか？%n残す場合は「いいえ」を選んでください（推奨）。
ko.UninstallLegacyAppDataPrompt=기존 BMZ Player AppData 폴더도 발견되었습니다:%n- %1%n- %2%n%n다른 BMZ Player 설치가 이 폴더를 공유하고 있을 수 있습니다. 삭제하면 다른 설치의 설정이나 스코어가 사라질 수 있습니다.%n%n이 기존 AppData 폴더의 관리 파일도 삭제하시겠습니까?%n유지하려면 "아니요"를 선택하세요(권장).
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl")
zh_CN.UninstallLegacyAppDataPrompt=同时检测到旧版 BMZ Player AppData 文件夹:%n- %1%n- %2%n%n其他 BMZ Player 安装可能仍在共享这些文件夹。删除它们可能会导致其他安装的设置或成绩丢失。%n%n是否同时删除这些旧 AppData 中的受管文件？%n如需保留，请选择“否”（推荐）。
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseTraditional.isl")
zh_TW.UninstallLegacyAppDataPrompt=同時偵測到舊版 BMZ Player AppData 資料夾:%n- %1%n- %2%n%n其他 BMZ Player 安裝可能仍在共用這些資料夾。刪除它們可能會導致其他安裝的設定或成績遺失。%n%n是否同時刪除這些舊 AppData 中的受管檔案？%n若要保留，請選擇「否」（建議）。
#endif

en.UninstallLegacyAppDataFinalConfirm=This will permanently delete BMZ Player managed files in:%n- %1%n- %2%n%nThis cannot be undone and may affect other installations sharing AppData.%n%nAre you sure you want to delete legacy AppData?
ja.UninstallLegacyAppDataFinalConfirm=以下の旧 AppData 内の BMZ Player 管理データを完全に削除します:%n- %1%n- %2%n%nこの操作は取り消せず、AppData を共有する他のインストールにも影響する可能性があります。%n%n本当に旧 AppData を削除しますか？
ko.UninstallLegacyAppDataFinalConfirm=다음 기존 AppData 폴더의 BMZ Player 관리 파일이 영구적으로 삭제됩니다:%n- %1%n- %2%n%n이 작업은 되돌릴 수 없으며 AppData를 공유하는 다른 설치에도 영향을 줄 수 있습니다.%n%n정말로 기존 AppData를 삭제하시겠습니까?
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl")
zh_CN.UninstallLegacyAppDataFinalConfirm=这将永久删除以下旧 AppData 中的 BMZ Player 受管文件:%n- %1%n- %2%n%n此操作无法撤销，并可能影响共享 AppData 的其他安装。%n%n确定要删除旧 AppData 吗？
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseTraditional.isl")
zh_TW.UninstallLegacyAppDataFinalConfirm=這將永久刪除以下舊 AppData 中的 BMZ Player 受管檔案:%n- %1%n- %2%n%n此操作無法復原，並可能影響共用 AppData 的其他安裝。%n%n確定要刪除舊 AppData 嗎？
#endif

en.UninstallPurgeFailed=Some BMZ Player user data could not be deleted (files may be in use, access may be denied, or a symbolic link / junction was skipped for safety).%n%nPlease close any running BMZ Player processes and review the remaining files or uninstall log.
ja.UninstallPurgeFailed=一部の BMZ Player ユーザーデータを削除できませんでした（ファイルが使用中、権限不足、または安全のためシンボリックリンク／ジャンクションをスキップした可能性があります）。%n%n実行中の BMZ Player があれば終了し、残ったファイルまたはアンインストールログを確認してください。
ko.UninstallPurgeFailed=일부 BMZ Player 사용자 데이터를 삭제하지 못했습니다(파일이 사용 중이거나 권한이 부족하거나, 안전을 위해 심볼릭 링크/정션을 건너뛰었을 수 있습니다).%n%n실행 중인 BMZ Player를 종료한 뒤 남은 파일 또는 제거 로그를 확인해 주세요.
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseSimplified.isl")
zh_CN.UninstallPurgeFailed=部分 BMZ Player 用户数据未能删除（文件可能正在使用、权限不足，或出于安全原因跳过了符号链接/联接点）。%n%n请关闭正在运行的 BMZ Player 进程，并检查剩余文件或卸载日志。
#endif
#if FileExists(AddBackslash(CompilerPath) + "Languages\ChineseTraditional.isl")
zh_TW.UninstallPurgeFailed=部分 BMZ Player 使用者資料無法刪除（檔案可能正在使用、權限不足，或基於安全原因略過了符號連結／連接點）。%n%n請關閉正在執行的 BMZ Player 處理程序，並檢查剩餘檔案或解除安裝日誌。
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

[Registry]
Root: HKCU; Subkey: "Software\Classes\{#ReplayClass}"; ValueType: string; ValueData: "BMZ Replay File"
Root: HKCU; Subkey: "Software\Classes\{#ReplayClass}\DefaultIcon"; ValueType: string; ValueData: """{app}\{#AppExeName}"",0"
Root: HKCU; Subkey: "Software\Classes\{#ReplayClass}\shell\open\command"; ValueType: string; ValueData: """{app}\{#AppExeName}"" ""%1"""
Root: HKCU; Subkey: "Software\Classes\{#ReplayExtension}\OpenWithProgids"; ValueType: string; ValueName: "{#ReplayClass}"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\{#ReplayExtension}"; ValueType: string; ValueData: "{#ReplayClass}"; Check: NoReplayDefault

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; IconFilename: "{app}\resources\bmz-player.ico"
Name: "{userdesktop}\{#AppName}"; Filename: "{app}\{#AppExeName}"; WorkingDir: "{app}"; IconFilename: "{app}\resources\bmz-player.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExeName}"; Description: "{cm:LaunchProgram,{#AppName}}"; WorkingDir: "{app}"; Flags: nowait postinstall skipifsilent
Filename: "{cm:ManualUrl}"; Description: "{cm:OpenManual}"; Flags: shellexec nowait postinstall skipifsilent unchecked

[Code]
const
  BMZ_INVALID_FILE_ATTRIBUTES = $FFFFFFFF;
  BMZ_FILE_ATTRIBUTE_REPARSE_POINT = $0400;

var
  UninstallHelperPath: String;
  UninstallPurgeFailed: Boolean;

function GetFileAttributesW(lpFileName: String): DWORD;
  external 'GetFileAttributesW@kernel32.dll stdcall';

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

function IsPathReparsePoint(const Path: String): Boolean;
var
  Attrs: DWORD;
begin
  Attrs := GetFileAttributesW(Path);
  Result := (Attrs <> BMZ_INVALID_FILE_ATTRIBUTES) and ((Attrs and BMZ_FILE_ATTRIBUTE_REPARSE_POINT) <> 0);
end;

function IsPathChainSafe(const Path: String): Boolean;
var
  Current, Parent: String;
begin
  Result := True;
  Current := RemoveBackslashUnlessRoot(Path);
  while Current <> '' do
  begin
    if IsPathReparsePoint(Current) then
    begin
      Log('Refusing reparse point in path chain: ' + Current);
      Result := False;
      Exit;
    end;
    Parent := ExtractFileDir(Current);
    if (Parent = '') or (CompareText(Parent, Current) = 0) then
      Break;
    Current := RemoveBackslashUnlessRoot(Parent);
  end;
end;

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

procedure StageUninstallHelper();
var
  InstallDir, SourceHelper, DestHelper: String;
begin
  UninstallHelperPath := '';
  InstallDir := ExpandConstant('{app}');
  SourceHelper := InstallDir + '\updater\bmz-updater.exe';
  if not FileExists(SourceHelper) then
    SourceHelper := InstallDir + '\bmz-updater.exe';
  if not FileExists(SourceHelper) then
    Exit;
  if not IsPathChainSafe(SourceHelper) then
  begin
    Log('ERROR: Refusing to stage uninstall helper from unsafe path: ' + SourceHelper);
    Exit;
  end;
  DestHelper := ExpandConstant('{tmp}\bmz-updater-uninstall.exe');
  if CopyFile(SourceHelper, DestHelper, False) then
    UninstallHelperPath := DestHelper
  else
    Log('ERROR: Failed to stage uninstall helper to: ' + DestHelper);
end;

function RunUninstallPurge(const Arguments: String): Boolean;
var
  ExitCode: Integer;
begin
  Result := False;
  if (UninstallHelperPath = '') or (not FileExists(UninstallHelperPath)) then
  begin
    Log('ERROR: Safe uninstall purge helper is unavailable; skipping deletion for: ' + Arguments);
    UninstallPurgeFailed := True;
    Exit;
  end;
  try
    if ExecAndLogOutput(UninstallHelperPath, Arguments, ExpandConstant('{tmp}'),
      SW_HIDE, ewWaitUntilTerminated, ExitCode, nil) and (ExitCode = 0) then
      Result := True
    else
    begin
      Log('ERROR: User data purge helper failed (exit code ' + IntToStr(ExitCode) + '): ' + Arguments);
      UninstallPurgeFailed := True;
    end;
  except
    Log('ERROR: User data purge helper threw an exception: ' + GetExceptionMessage);
    UninstallPurgeFailed := True;
  end;
end;

procedure WritePurgeStatusFile(const StatusLine: String);
var
  StatusPath: String;
begin
  StatusPath := Trim(ExpandConstant('{param:PURGESTATUS|}'));
  if StatusPath = '' then
    Exit;
  if not IsPathChainSafe(StatusPath) then
  begin
    Log('ERROR: Refusing to write /PURGESTATUS through reparse point: ' + StatusPath);
    Exit;
  end;
  if not SaveStringToFile(StatusPath, StatusLine + #13#10, False) then
    Log('ERROR: Could not write /PURGESTATUS file: ' + StatusPath);
end;

function NoReplayDefault(): Boolean;
var
  Owner: String;
begin
  Result := not RegValueExists(HKCR, '{#ReplayExtension}', '');
  if not Result then
    Result := RegQueryStringValue(HKCR, '{#ReplayExtension}', '', Owner) and (Owner = '');
end;

procedure RemoveReplayAssociation();
var
  Command, Owner, ExtensionKey, ClassKey: String;
begin
  ExtensionKey := 'Software\Classes\{#ReplayExtension}';
  ClassKey := 'Software\Classes\{#ReplayClass}';
  if not RegQueryStringValue(HKCU, ClassKey + '\shell\open\command', '', Command) or
     (CompareText(Command, ExpandConstant('"{app}\{#AppExeName}" "%1"')) <> 0) then
    Exit;
  if RegQueryStringValue(HKCU, ExtensionKey, '', Owner) and (CompareText(Owner, '{#ReplayClass}') = 0) then
    RegDeleteValue(HKCU, ExtensionKey, '');
  RegDeleteValue(HKCU, ExtensionKey + '\OpenWithProgids', '{#ReplayClass}');
  RegDeleteKeyIfEmpty(HKCU, ExtensionKey + '\OpenWithProgids');
  RegDeleteKeyIfEmpty(HKCU, ExtensionKey);
  RegDeleteKeyIncludingSubkeys(HKCU, ClassKey);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  InstallDir, LegacyData, LegacyLocal: String;
  HasInstallData, HasLegacyData: Boolean;
  PurgeInstallData, PurgeLegacyAppData, RanPurge: Boolean;
begin
  if CurUninstallStep = usUninstall then
  begin
    UninstallPurgeFailed := False;
    StageUninstallHelper();
    Exit;
  end;

  if CurUninstallStep <> usPostUninstall then
    Exit;

  RemoveReplayAssociation();
  InstallDir := ExpandConstant('{app}');
  LegacyData := ExpandConstant('{userappdata}\{#AppName}');
  LegacyLocal := ExpandConstant('{localappdata}\{#AppName}');

  HasInstallData :=
    DirExists(InstallDir + '\data') or
    DirExists(InstallDir + '\updater') or
    IsPathReparsePoint(InstallDir + '\data') or
    IsPathReparsePoint(InstallDir + '\updater');
  HasLegacyData :=
    DirExists(LegacyData) or
    DirExists(LegacyLocal + '\cache') or
    DirExists(LegacyLocal + '\logs') or
    IsPathReparsePoint(LegacyData) or
    IsPathReparsePoint(LegacyLocal);

  PurgeInstallData := False;
  PurgeLegacyAppData := False;

  if HasPurgeDataSwitch() then
  begin
    // Silent /PURGEDATA only deletes data owned by this installation and never deletes shared legacy AppData.
    PurgeInstallData := HasInstallData;
    if HasLegacyData then
      Log('Skipping shared legacy AppData during /PURGEDATA: ' + LegacyData + ' ; ' + LegacyLocal);
  end
  else if not UninstallSilent then
  begin
    if HasInstallData then
    begin
      if MsgBox(FmtMessage(ExpandConstant('{cm:UninstallPurgePrompt}'), [InstallDir]),
        mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      begin
        if MsgBox(FmtMessage(ExpandConstant('{cm:UninstallPurgeFinalConfirm}'), [InstallDir]),
          mbCriticalError, MB_YESNO or MB_DEFBUTTON2) = IDYES then
          PurgeInstallData := True;
      end;
    end;

    if HasLegacyData then
    begin
      if MsgBox(FmtMessage(ExpandConstant('{cm:UninstallLegacyAppDataPrompt}'), [LegacyData, LegacyLocal]),
        mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      begin
        if MsgBox(FmtMessage(ExpandConstant('{cm:UninstallLegacyAppDataFinalConfirm}'), [LegacyData, LegacyLocal]),
          mbCriticalError, MB_YESNO or MB_DEFBUTTON2) = IDYES then
          PurgeLegacyAppData := True;
      end;
    end;
  end;

  RanPurge := PurgeInstallData or PurgeLegacyAppData;
  try
    if PurgeInstallData then
      RunUninstallPurge('--purge-installer-data ' + AddQuotes(InstallDir));
    if PurgeLegacyAppData then
      RunUninstallPurge('--purge-legacy-appdata ' + AddQuotes(LegacyData) + ' ' + AddQuotes(LegacyLocal));
  finally
    if (UninstallHelperPath <> '') and FileExists(UninstallHelperPath) then
      DeleteFile(UninstallHelperPath);
  end;

  if RanPurge then
  begin
    if UninstallPurgeFailed then
    begin
      Log('BMZ_PURGE_STATUS=FAILED');
      WritePurgeStatusFile('FAILED');
      if not UninstallSilent then
        MsgBox(ExpandConstant('{cm:UninstallPurgeFailed}'), mbError, MB_OK);
    end
    else
    begin
      Log('BMZ_PURGE_STATUS=OK');
      WritePurgeStatusFile('OK');
    end;
  end
  else if HasPurgeDataSwitch() then
  begin
    Log('BMZ_PURGE_STATUS=OK');
    WritePurgeStatusFile('OK');
  end;
end;
