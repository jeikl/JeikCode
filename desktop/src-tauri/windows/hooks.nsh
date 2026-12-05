; 用户 PATH 安全更新宏：通过临时 .ps1 + .NET Registry API 读写 HKCU\Environment\Path，
; 规避标准 NSIS 1024 字符上限截断（含长命令行截断）、空值覆写与 StrStr 子串误判，并保留 REG_EXPAND_SZ。
!macro UPDATE_USER_PATH MODE
  System::Call 'kernel32::SetEnvironmentVariable(t "JEIK_INSTDIR", t "$INSTDIR")'
  System::Call 'kernel32::SetEnvironmentVariable(t "JEIK_PATH_MODE", t "${MODE}")'
  InitPluginsDir
  ClearErrors
  FileOpen $R1 "$PLUGINSDIR\jeik-path.ps1" w
  ${IfNot} ${Errors}
    FileWrite $R1 "$$ErrorActionPreference = 'Stop'$\r$\n"
    FileWrite $R1 "if ([string]::IsNullOrWhiteSpace($$env:JEIK_INSTDIR)) { exit 1 }$\r$\n"
    FileWrite $R1 "$$d = [System.IO.Path]::GetFullPath($$env:JEIK_INSTDIR).TrimEnd([char]92, [char]47)$\r$\n"
    FileWrite $R1 "$$targets = @((Join-Path $$d 'resources'), $$d)$\r$\n"
    FileWrite $R1 "$$norm = { param([string]$$p) [Environment]::ExpandEnvironmentVariables($$p.Trim().Trim([char]34)).TrimEnd([char]92, [char]47) }$\r$\n"
    FileWrite $R1 "$$targetSet = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)$\r$\n"
    FileWrite $R1 "foreach ($$t in $$targets) { [void]$$targetSet.Add((& $$norm $$t)) }$\r$\n"
    FileWrite $R1 "$$key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $$true)$\r$\n"
    FileWrite $R1 "if (-not $$key) { exit 1 }$\r$\n"
    FileWrite $R1 "try {$\r$\n"
    FileWrite $R1 "  $$valName = ($$key.GetValueNames() | Where-Object { $$_ -ieq 'Path' } | Select-Object -First 1)$\r$\n"
    FileWrite $R1 "  $$hasVal = ($$null -ne $$valName)$\r$\n"
    FileWrite $R1 "  if (-not $$hasVal) { $$valName = 'Path' }$\r$\n"
    FileWrite $R1 "  $$raw = if ($$hasVal) { $$key.GetValue($$valName, '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames) } else { '' }$\r$\n"
    FileWrite $R1 "  if ($$null -eq $$raw) { $$raw = '' }$\r$\n"
    FileWrite $R1 "  if ($$raw -isnot [string]) { exit 1 }$\r$\n"
    FileWrite $R1 "  $$kind = if ($$hasVal) { $$key.GetValueKind($$valName) } else { [Microsoft.Win32.RegistryValueKind]::ExpandString }$\r$\n"
    FileWrite $R1 "  if ($$kind -notin @([Microsoft.Win32.RegistryValueKind]::String, [Microsoft.Win32.RegistryValueKind]::ExpandString)) { exit 1 }$\r$\n"
    FileWrite $R1 "  $$parts = @($$raw -split ';' | Where-Object { -not [string]::IsNullOrWhiteSpace($$_) })$\r$\n"
    FileWrite $R1 "  if ($$env:JEIK_PATH_MODE -eq 'add') {$\r$\n"
    FileWrite $R1 "    $$existing = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)$\r$\n"
    FileWrite $R1 "    foreach ($$p in $$parts) { [void]$$existing.Add((& $$norm $$p)) }$\r$\n"
    FileWrite $R1 "    $$toAdd = @()$\r$\n"
    FileWrite $R1 "    foreach ($$t in $$targets) { if ($$existing.Add((& $$norm $$t))) { $$toAdd += $$t } }$\r$\n"
    FileWrite $R1 "    if ($$toAdd.Count -gt 0) { $$key.SetValue($$valName, (($$toAdd + $$parts) -join ';'), $$kind); exit 2 }$\r$\n"
    FileWrite $R1 "    exit 0$\r$\n"
    FileWrite $R1 "  } elseif ($$env:JEIK_PATH_MODE -eq 'remove') {$\r$\n"
    FileWrite $R1 "    $$kept = @($$parts | Where-Object { -not $$targetSet.Contains((& $$norm $$_)) })$\r$\n"
    FileWrite $R1 "    if ($$kept.Count -ne $$parts.Count) { $$key.SetValue($$valName, ($$kept -join ';'), $$kind); exit 2 }$\r$\n"
    FileWrite $R1 "    exit 0$\r$\n"
    FileWrite $R1 "  }$\r$\n"
    FileWrite $R1 "  exit 1$\r$\n"
    FileWrite $R1 "} catch { exit 1 } finally { $$key.Dispose() }$\r$\n"
    FileClose $R1
    nsExec::Exec 'powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$PLUGINSDIR\jeik-path.ps1"'
    Pop $2 ; 2 = PATH 已修改, 0 = 无需变更, 1/error/timeout = 跳过未写入
    Delete "$PLUGINSDIR\jeik-path.ps1"
  ${Else}
    StrCpy $2 "1"
  ${EndIf}

  ; Broadcast WM_SETTINGCHANGE with SMTO_ABORTIFHUNG (0x0002) to skip hung windows immediately
  ; This prevents the installer from blocking 2-3 minutes at "Completed" waiting for hung processes.
  ${If} $2 == 2
    System::Call 'user32::SendMessageTimeoutW(p 0xFFFF, i 0x001A, p 0, w "Environment", i 0x0002, i 1000, *p 0)'
  ${EndIf}
!macroend

!macro KILL_INSTDIR_CHILDREN
  nsExec::Exec 'taskkill /F /IM "jeikcode-desktop.exe" /T'
  Pop $R0
  ; 仅精确终止从安装目录 $INSTDIR 启动的托管子进程，避免误杀外部终端的 CLI/TUI 会话
  System::Call 'kernel32::SetEnvironmentVariable(t "JEIK_INSTDIR", t "$INSTDIR")'
  nsExec::Exec "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command $\"$$d = [System.IO.Path]::GetFullPath($$env:JEIK_INSTDIR).TrimEnd([char]92); Get-CimInstance Win32_Process | Where-Object { $$_.Name -in @('jeikcode.exe','jeikcode-daemon.exe','cli-bin.exe') -and $$_.ExecutablePath -and $$_.ExecutablePath.StartsWith($$d, [System.StringComparison]::OrdinalIgnoreCase) } | ForEach-Object { Stop-Process -Id $$_.ProcessId -Force -ErrorAction SilentlyContinue }$\""
  Pop $R0
  Sleep 800
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro KILL_INSTDIR_CHILDREN

  ; 清理安装目录下可能被占用或由热更新残留的二进制及备份文件
  IfFileExists "$INSTDIR\resources\jeikcode.exe" 0 +2
    Delete "$INSTDIR\resources\jeikcode.exe"
  IfFileExists "$INSTDIR\resources\jeikcode.exe.bak" 0 +2
    Delete "$INSTDIR\resources\jeikcode.exe.bak"
  IfFileExists "$INSTDIR\resources\.jeikcode.rolling" 0 +2
    Delete "$INSTDIR\resources\.jeikcode.rolling"
  IfFileExists "$INSTDIR\resources\.jeikcode.download" 0 +2
    Delete "$INSTDIR\resources\.jeikcode.download"
  IfFileExists "$INSTDIR\resources\cli-bin" 0 +2
    Delete "$INSTDIR\resources\cli-bin"
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ; Only refresh an existing shortcut. The finish page creates the desktop
  ; shortcut when the user keeps its checkbox checked, so creating it here
  ; unconditionally would ignore that choice.
  ${If} ${FileExists} "$DESKTOP\${PRODUCTNAME}.lnk"
    CreateShortCut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe" "" "$INSTDIR\${MAINBINARYNAME}.exe" 0
    ; CreateShortCut rebuilds the .lnk and drops the AppUserModelID that the
    ; Tauri installer writes for taskbar pinning and notification identity.
    !insertmacro SetLnkAppUserModelId "$DESKTOP\${PRODUCTNAME}.lnk"
  ${EndIf}
  ; Refresh shell icon cache so existing cached placeholders/icons are cleared
  System::Call 'shell32.dll::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'

  ; Register $INSTDIR and $INSTDIR\resources into user PATH environment variable
  !insertmacro UPDATE_USER_PATH "add"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; 卸载前仅终止安装目录内的托管实例
  !insertmacro KILL_INSTDIR_CHILDREN
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; Tauri v2 仅调用 PREUNINSTALL/POSTUNINSTALL（不调用 NSIS_HOOK_UNINSTALL），
  ; 且其内置 Section Uninstall 已在 $UpdateMode <> 1 时清理 HKCU\...\Run\${PRODUCTNAME}。
  ; 这里跳过 /UPDATE 升级路径，避免覆盖安装期间误删用户 PATH、桌面快捷方式或启动项状态。
  ${If} $UpdateMode <> 1
    ; 仅精确移出 $INSTDIR 与 $INSTDIR\resources，不触碰其他用户 PATH 条目
    !insertmacro UPDATE_USER_PATH "remove"
    ; 清理旧版 auto-launch 0.6.0 或任务管理器留下的启动项覆盖记录
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "${PRODUCTNAME}"
    ClearErrors
    ; Clean up desktop shortcut
    Delete "$DESKTOP\${PRODUCTNAME}.lnk"
    ; Refresh shell icon cache
    System::Call 'shell32.dll::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
  ${EndIf}
!macroend
