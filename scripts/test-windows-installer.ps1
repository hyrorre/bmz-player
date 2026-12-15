# Exercises production Setup and its cleanup helper with isolated fixtures.
param([string]$Iscc = "iscc.exe", [string]$UpdaterPath)
$ErrorActionPreference = "Stop"
if (!(Get-Command $Iscc -ErrorAction SilentlyContinue)) {
    $Iscc = @(${env:ProgramFiles(x86)}, $env:ProgramFiles) |
        Where-Object { $_ } |
        ForEach-Object { Join-Path $_ "Inno Setup 6\ISCC.exe" } |
        Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
        Select-Object -First 1
    if (!$Iscc) { throw "Install Inno Setup 6 or pass -Iscc <path>." }
}
$repo = Split-Path -Parent $PSScriptRoot
$testRoot = Join-Path $repo (".local\installer-test-" + [guid]::NewGuid().ToString("N"))
$source = Join-Path $testRoot "source"
$target = Join-Path $testRoot "installed 日本語"
$output = Join-Path $testRoot "output"
$testAppId = [guid]::NewGuid().ToString()
New-Item -ItemType Directory -Force $source, $output | Out-Null
if (!$UpdaterPath) {
    $helperBuild = Join-Path $testRoot 'helper-build'
    cargo build --manifest-path (Join-Path $repo 'Cargo.toml') --locked -p bmz-updater --target-dir $helperBuild
    if ($LASTEXITCODE -ne 0) { throw "Could not build the Setup cleanup helper" }
    $UpdaterPath = Join-Path $helperBuild 'debug\bmz-updater.exe'
}
$UpdaterPath = (Resolve-Path -LiteralPath $UpdaterPath).Path

function Write-Fixture([string]$Root, [string]$Relative, [string]$Content) {
    $path = Join-Path $Root $Relative
    New-Item -ItemType Directory -Force (Split-Path -Parent $path) | Out-Null
    Set-Content -LiteralPath $path -Value $Content -Encoding utf8NoBOM -NoNewline
}
function Assert-Content([string]$Relative, [string]$Expected) {
    $path = Join-Path $target $Relative
    if (!(Test-Path -LiteralPath $path -PathType Leaf) -or
        [IO.File]::ReadAllText($path) -cne $Expected) {
        throw "File changed or missing: $Relative"
    }
}
function Write-PackageManifest([string]$Version, [string]$Layout, [string]$DllLayout) {
    & node (Join-Path $repo 'scripts\generate-update-metadata.mjs') package `
        $source installer windows-x64 $Version $Layout $DllLayout
    if ($LASTEXITCODE -ne 0) { throw "Could not write installer package manifest" }
}
function Build-Setup([string]$Version, [switch]$Sxs) {
    $arguments = @('/DAppName=BMZ Installer Preservation Test', "/DAppId=$testAppId",
        "/DAppVersion=$Version", "/DSourceDir=$source", "/DOutputDir=$output",
        "/DIconFile=$(Join-Path $repo 'assets\app-icon\bmz-player.ico')")
    if ($Sxs) { $arguments += '/DSxsDllLayout=1' }
    & $Iscc @arguments (Join-Path $repo "installer\inno\bmz-player.iss")
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed: $LASTEXITCODE" }
    return Join-Path $output "bmz-player-$Version-windows-x64-setup.exe"
}
function Run-Installer([string]$Executable, [string]$Label) {
    $arguments = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART',
        "/DIR=`"$target`"", "/LOG=`"$(Join-Path $testRoot "$Label.log")`"")
    $process = Start-Process -FilePath $Executable -ArgumentList $arguments `
        -WindowStyle Hidden -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "$Label failed: $($process.ExitCode)" }
}

Write-Fixture $source "bmz-player.exe" "fixture only - never execute"
Write-Fixture $source "bmz-updater.exe" "updater fixture only"
Write-Fixture $source ".bmz-instance.lock" ""
Write-Fixture $source "vcruntime140.dll" "old VC runtime"
Write-Fixture $source "locked.dll" "old locked DLL"
Write-Fixture $source "modified.dll" "old packaged DLL"
Write-Fixture $source "resources\skins\default\play7.json" "old packaged skin"
Write-Fixture $source "resources\obsolete.txt" "old package only"
Write-PackageManifest '0.0.1' legacy flat
# Capture only the returned path; compiler output goes to the host.
$oldSetup = Build-Setup "0.0.1" | Select-Object -Last 1
Run-Installer $oldSetup "fresh"
$extensionKey = "HKCU:\Software\Classes\.bmzreplay-$testAppId"
$replayClass = "BMZPlayer.Replay.$testAppId"
$classKey = "HKCU:\Software\Classes\$replayClass"
if ((Get-Item -LiteralPath $extensionKey).GetValue('') -ne $replayClass -or
    (Get-Item -LiteralPath "$extensionKey\OpenWithProgids").GetValueNames() -notcontains $replayClass -or
    (Get-Item -LiteralPath "$classKey\shell\open\command").GetValue('') -ne ('"' + $target + '\bmz-player.exe" "%1"')) {
    throw 'Missing or invalid replay association'
}
# Simulate a different default chosen before an upgrade.
Set-Item -LiteralPath $extensionKey -Value "Other.$testAppId"
Assert-Content "resources\skins\default\play7.json" "old packaged skin"

$preserved = @{
    "resources\skins\custom\日本語 skin.lua" = "custom skin"
    "resources\skins\default\custom.wav" = "added inside bundled skin"
    "resources\fonts\custom.ttf" = "custom font"
    "data\skins\custom\play7.json" = "user skin"
    "data\config.toml" = "user configuration"
    "data\profiles\default\score.db" = "score fixture"
    "unknown.txt" = "unknown root file"
    "unknown.dll" = "unknown root DLL"
    "updater\job-old\backup\0" = "recovery backup"
    "updater\update.lock" = ""
}
foreach ($entry in $preserved.GetEnumerator()) { Write-Fixture $target $entry.Key $entry.Value }
Write-Fixture $target "resources\skins\default\play7.json" "edited packaged file"
Write-Fixture $target "modified.dll" "new patched DLL"
Write-Fixture $source "resources\skins\default\play7.json" "new packaged skin"
# Remove one exact test-source file to model a file discontinued by the new package.
Remove-Item -LiteralPath (Join-Path $source "resources\obsolete.txt")
$oldLayout = 'bmz-updater.exe', 'bmz-package.json', '.bmz-instance.lock', 'vcruntime140.dll', 'locked.dll', 'modified.dll'
foreach ($path in $oldLayout) { Remove-Item -LiteralPath (Join-Path $source $path) }
Write-Fixture $source "updater\instance.lock" ""
Copy-Item -LiteralPath $UpdaterPath -Destination (Join-Path $source 'updater\bmz-updater.exe')
Write-Fixture $source "dll\dll.manifest" "assembly manifest fixture only"
Write-Fixture $source "dll\vcruntime140.dll" "new VC runtime"
Write-Fixture $source "dll\ucrtbase.dll" "UCRT fixture"
Write-Fixture $source "dll\api-ms-win-crt-runtime-l1-1-0.dll" "API forwarder fixture"
Write-PackageManifest '0.0.2' grouped sxs

# Setup can complete after an invalid loader file was written. Keep the old DLLs in that case.
Write-Fixture $source "dll\ucrtbase.dll" "unexpected UCRT"
$brokenSetup = Build-Setup "0.0.2" -Sxs | Select-Object -Last 1
Run-Installer $brokenSetup 'unverified-runtime'
Assert-Content 'vcruntime140.dll' 'old VC runtime'
Assert-Content 'locked.dll' 'old locked DLL'
if (!(Select-String -LiteralPath (Join-Path $testRoot 'unverified-runtime.log') -Pattern 'installed SxS file did not verify: dll/ucrtbase.dll' -SimpleMatch -Quiet)) {
    throw 'Setup did not report why the old DLLs were kept'
}

Write-Fixture $source "dll\ucrtbase.dll" "UCRT fixture"
$newSetup = Build-Setup "0.0.2" -Sxs | Select-Object -Last 1
$lock = [IO.File]::Open((Join-Path $target 'locked.dll'), 'Open', 'Read', 'Read')
try {
    Run-Installer $newSetup 'locked-upgrade'
    Assert-Content 'locked.dll' 'old locked DLL'
    if (Test-Path -LiteralPath (Join-Path $target 'vcruntime140.dll')) {
        throw 'A locked DLL blocked retirement of other managed DLLs'
    }
} finally {
    $lock.Dispose()
}
foreach ($label in @("upgrade", "reinstall")) {
    Run-Installer $newSetup $label
    Assert-Content 'dll\vcruntime140.dll' 'new VC runtime'
    Assert-Content 'modified.dll' 'new patched DLL'
    Assert-Content "resources\skins\default\play7.json" "new packaged skin"
    Assert-Content "resources\obsolete.txt" "old package only"
    foreach ($entry in $preserved.GetEnumerator()) { Assert-Content $entry.Key $entry.Value }
    $backups = Join-Path $target 'updater\installer-dll-backup'
    foreach ($dll in @(@{name='vcruntime140.dll'; content='old VC runtime'}, @{name='locked.dll'; content='old locked DLL'})) {
        $backup = @(Get-ChildItem -LiteralPath $backups -Recurse -Filter $dll.name -File)
        if ((Test-Path -LiteralPath (Join-Path $target $dll.name)) -or $backup.Count -ne 1 -or
            [IO.File]::ReadAllText($backup[0].FullName) -cne $dll.content) {
            throw "Managed DLL was not retired exactly once: $($dll.name)"
        }
    }
}
Run-Installer (Join-Path $target "unins000.exe") "uninstall"
if ((Test-Path -LiteralPath $classKey) -or
    (Test-Path -LiteralPath "$extensionKey\OpenWithProgids") -or
    (Get-Item -LiteralPath $extensionKey).GetValue('') -ne "Other.$testAppId") {
    throw 'Setup did not preserve the other default or left replay registration behind'
}
Remove-Item -LiteralPath $extensionKey
foreach ($entry in $preserved.GetEnumerator()) { Assert-Content $entry.Key $entry.Value }
if (@(Get-ChildItem -LiteralPath $backups -Recurse -Filter '*.dll' -File).Count -ne 2) {
    throw 'Uninstaller removed the retired DLL backups'
}
if (Test-Path -LiteralPath (Join-Path $target "bmz-player.exe")) {
    throw "Uninstaller did not remove the packaged executable"
}
# Reinstall and verify /PURGEDATA removes only this installation's BMZ-managed data,
# keeps unknown files and custom resources, never touches shared legacy AppData,
# rejects junctions/reparse points, and reports locked/failed deletions with non-zero exit codes.
$testAppName = "BMZ Installer Preservation Test"
$legacyRoaming = Join-Path $env:APPDATA $testAppName
$legacyLocal = Join-Path $env:LOCALAPPDATA $testAppName
$externalSkinTarget = Join-Path $testRoot "external-skin-target"
$externalDataTarget = Join-Path $testRoot "external-data-target"

function Run-PurgeUninstall([string]$Label) {
    $log = Join-Path $testRoot "$Label.log"
    $status = Join-Path $testRoot "$Label.status"
    $proc = Start-Process -FilePath (Join-Path $target "unins000.exe") -ArgumentList @(
        "/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/PURGEDATA",
        "/LOG=`"$log`"", "/PURGESTATUS=`"$status`""
    ) -WindowStyle Hidden -PassThru -Wait
    $statusText = if (Test-Path -LiteralPath $status -PathType Leaf) {
        [IO.File]::ReadAllText($status).Trim()
    } else {
        ""
    }
    return @{ ExitCode = $proc.ExitCode; Log = $log; Status = $statusText }
}

function New-DirectoryJunction([string]$LinkPath, [string]$TargetPath) {
    New-Item -ItemType Directory -Force (Split-Path -Parent $LinkPath) | Out-Null
    & cmd /C mklink /J "`"$LinkPath`"" "`"$TargetPath`"" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "Failed to create directory junction $LinkPath -> $TargetPath" }
}

try {
    # Seed isolated legacy AppData fixtures for this test AppName to prove /PURGEDATA leaves shared legacy AppData intact.
    Write-Fixture $legacyRoaming "config.toml" "shared legacy roaming config"
    Write-Fixture $legacyLocal "cache\shared.bin" "shared legacy local cache"

    # 1. Clean /PURGEDATA run: status OK, removes managed data/updater, preserves unknown files, custom skin, and legacy AppData.
    New-Item -Path $extensionKey | Out-Null
    Set-Item -LiteralPath $extensionKey -Value ''
    Run-Installer $newSetup "reinstall-before-purge"
    if ((Get-Item -LiteralPath $extensionKey).GetValue('') -cne $replayClass) {
        throw 'Setup did not register the replay handler over an empty default'
    }
    Set-Item -LiteralPath $extensionKey -Value $replayClass.ToUpperInvariant()
    $cleanPurge = Run-PurgeUninstall "uninstall-purge-clean"
    if (Test-Path -LiteralPath $extensionKey) {
        throw 'Uninstaller did not recognize the replay ProgID with different casing'
    }
    if ($cleanPurge.ExitCode -ne 0 -or $cleanPurge.Status -cne "OK") {
        throw "uninstall-purge-clean failed (exit=$($cleanPurge.ExitCode), status='$($cleanPurge.Status)'). Log: $($cleanPurge.Log)"
    }
    if (!(Select-String -LiteralPath $cleanPurge.Log -Pattern 'BMZ_PURGE_STATUS=OK' -SimpleMatch -Quiet)) {
        throw "Clean purge log missing BMZ_PURGE_STATUS=OK: $($cleanPurge.Log)"
    }
    foreach ($removed in @("data\config.toml", "data\profiles\default\score.db", "data\skins\custom\play7.json", "updater\job-old", "updater\installer-dll-backup")) {
        if (Test-Path -LiteralPath (Join-Path $target $removed)) {
            throw "Purge uninstaller did not remove managed data: $removed"
        }
    }
    Assert-Content "resources\skins\custom\日本語 skin.lua" "custom skin"
    Assert-Content "unknown.dll" "unknown root DLL"
    Assert-Content "unknown.txt" "unknown root file"
    if ([IO.File]::ReadAllText((Join-Path $legacyRoaming "config.toml")) -cne "shared legacy roaming config" -or
        [IO.File]::ReadAllText((Join-Path $legacyLocal "cache\shared.bin")) -cne "shared legacy local cache") {
        throw "/PURGEDATA modified or removed shared legacy AppData"
    }

    # 2. Nested junction inside data\skins: external target stays untouched and failure is reported via /PURGESTATUS + log.
    New-Item -Path $extensionKey | Out-Null
    Set-Item -LiteralPath $extensionKey -Type DWord -Value 42
    Run-Installer $newSetup "reinstall-nested-junction"
    if ((Get-Item -LiteralPath $extensionKey).GetValue('') -ne 42) {
        throw 'Setup overwrote a non-string default'
    }
    Write-Fixture $target "data\config.toml" "user configuration"
    Write-Fixture $externalSkinTarget "sentinel.txt" "external skin sentinel"
    New-DirectoryJunction (Join-Path $target "data\skins\linked-skin") $externalSkinTarget
    $nestedPurge = Run-PurgeUninstall "uninstall-purge-nested-junction"
    if ((Get-Item -LiteralPath $extensionKey).GetValue('') -ne 42) {
        throw 'Uninstaller removed a non-string default'
    }
    Remove-Item -LiteralPath $extensionKey
    if ($nestedPurge.Status -cne "FAILED") {
        throw "Expected /PURGESTATUS=FAILED when nested junction blocked purge (got '$($nestedPurge.Status)'). Log: $($nestedPurge.Log)"
    }
    if ([IO.File]::ReadAllText((Join-Path $externalSkinTarget "sentinel.txt")) -cne "external skin sentinel") {
        throw "Purge followed nested junction and modified external target"
    }
    if (Test-Path -LiteralPath (Join-Path $target "data\config.toml")) {
        throw "Non-linked managed file should still have been removed alongside refused junction"
    }
    if (!(Select-String -LiteralPath $nestedPurge.Log -Pattern 'BMZ_PURGE_STATUS=FAILED' -SimpleMatch -Quiet) -or
        !(Select-String -LiteralPath $nestedPurge.Log -Pattern 'reparse point' -SimpleMatch -Quiet)) {
        throw "Purge log did not report refused nested junction: $($nestedPurge.Log)"
    }
    & cmd /C rmdir "`"$(Join-Path $target 'data\skins\linked-skin')`"" | Out-Null
    Remove-Item -LiteralPath (Join-Path $target "data") -Recurse -Force -ErrorAction SilentlyContinue

    # 3. Junction as data\ root itself: external config stays untouched and failure is reported.
    Run-Installer $newSetup "reinstall-root-junction"
    Write-Fixture $externalDataTarget "config.toml" "external data config"
    New-DirectoryJunction (Join-Path $target "data") $externalDataTarget
    $rootPurge = Run-PurgeUninstall "uninstall-purge-root-junction"
    if ($rootPurge.Status -cne "FAILED") {
        throw "Expected /PURGESTATUS=FAILED when data root junction blocked purge (got '$($rootPurge.Status)'). Log: $($rootPurge.Log)"
    }
    if ([IO.File]::ReadAllText((Join-Path $externalDataTarget "config.toml")) -cne "external data config") {
        throw "Purge followed data root junction and modified external target"
    }
    if (!(Select-String -LiteralPath $rootPurge.Log -Pattern 'BMZ_PURGE_STATUS=FAILED' -SimpleMatch -Quiet) -or
        !(Select-String -LiteralPath $rootPurge.Log -Pattern 'reparse point|symlink not allowed' -Quiet)) {
        throw "Purge log did not report refused data root junction: $($rootPurge.Log)"
    }
    & cmd /C rmdir "`"$(Join-Path $target 'data')`"" | Out-Null

    # 4. Locked managed file: status FAILED and exact failing path recorded in uninstall log.
    Run-Installer $newSetup "reinstall-locked-purge"
    Write-Fixture $target "data\config.toml" "locked config"
    $lockedCfg = [IO.File]::Open((Join-Path $target "data\config.toml"), 'Open', 'ReadWrite', 'None')
    try {
        $lockedPurge = Run-PurgeUninstall "uninstall-purge-locked"
    } finally {
        $lockedCfg.Dispose()
    }
    if ($lockedPurge.Status -cne "FAILED") {
        throw "Expected /PURGESTATUS=FAILED when locked managed file could not be deleted (got '$($lockedPurge.Status)'). Log: $($lockedPurge.Log)"
    }
    if (!(Select-String -LiteralPath $lockedPurge.Log -Pattern 'BMZ_PURGE_STATUS=FAILED' -SimpleMatch -Quiet) -or
        !(Select-String -LiteralPath $lockedPurge.Log -Pattern 'config.toml' -SimpleMatch -Quiet)) {
        throw "Purge log did not record failing locked file path: $($lockedPurge.Log)"
    }
} finally {
    if (Test-Path -LiteralPath $legacyRoaming) { Remove-Item -LiteralPath $legacyRoaming -Recurse -Force -ErrorAction SilentlyContinue }
    if (Test-Path -LiteralPath $legacyLocal) { Remove-Item -LiteralPath $legacyLocal -Recurse -Force -ErrorAction SilentlyContinue }
}
Write-Host "PASS: Setup safely retires known root DLLs, retries locked files, preserves user files on normal uninstall, purges only installation-owned managed data on /PURGEDATA, keeps shared legacy AppData intact, rejects junctions, and reports purge failures. Logs: $testRoot"
