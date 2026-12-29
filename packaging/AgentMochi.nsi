Unicode true
RequestExecutionLevel user
ManifestDPIAware true
CRCCheck force
SetCompressor /SOLID lzma
SetCompressorDictSize 16
SetDatablockOptimize on
!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "FileFunc.nsh"
!include "WordFunc.nsh"
!include "TextFunc.nsh"
!include "x64.nsh"
!include "WinVer.nsh"

!define ARP "Software\Microsoft\Windows\CurrentVersion\Uninstall\AgentMochi"
!define RUN "Software\Microsoft\Windows\CurrentVersion\Run"
!define OWNER "chukui2005.AgentMochi"
!define STATE "AgentMochi-install.ini"
!define APP "agentmochi.exe"
!define OLD "agentmochi.previous.exe"
!define UN "AgentMochi-uninstall.exe"
!define MUI_ICON "${ICON_PATH}"
!define MUI_UNICON "${ICON_PATH}"
!define MUI_ABORTWARNING
Name "AgentMochi"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\AgentMochi"
VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=1033 ProductName "AgentMochi"
VIAddVersionKey /LANG=1033 ProductVersion "${VERSION}"
VIAddVersionKey /LANG=1033 FileVersion "${VERSION}"
VIAddVersionKey /LANG=1033 FileDescription "AgentMochi Setup"
VIAddVersionKey /LANG=1033 LegalCopyright "AgentMochi contributors | Apache-2.0"
BrandingText "AgentMochi v${VERSION}"
ShowInstDetails nevershow
ShowUninstDetails nevershow
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

LangString Occupied ${LANG_SIMPCHINESE} "请先从托盘退出 AgentMochi。目标文件正被占用、目录已被其他程序使用或所选版本较旧。"
LangString Occupied ${LANG_ENGLISH} "Exit AgentMochi from the tray. The files are busy, this folder belongs to another product, or this version is older."
LangString Failed ${LANG_SIMPCHINESE} "安装失败。请检查目标目录空间和权限，再重试。"
LangString Failed ${LANG_ENGLISH} "Installation failed. Check the target folder and disk space, then try again."
LangString WrongOS ${LANG_SIMPCHINESE} "此版本需要 Windows 10 或更新版本的 64 位系统。"
LangString WrongOS ${LANG_ENGLISH} "Requires 64-bit Windows 10 or later."
LangString RemovePrompt ${LANG_SIMPCHINESE} "卸载 AgentMochi？账号、设置、凭据和历史数据会保留。"
LangString RemovePrompt ${LANG_ENGLISH} "Remove AgentMochi? Local accounts, settings, credentials and history will remain."
LangString BackPrompt ${LANG_SIMPCHINESE} "还原到上一安装版本？请先退出程序。原有配置会保留。"
LangString BackPrompt ${LANG_ENGLISH} "Restore the previous version? Exit the app first. Your configuration will be kept."
LangString BackName ${LANG_SIMPCHINESE} "还原上一版"
LangString BackName ${LANG_ENGLISH} "Restore previous version"
LangString RetryUpdate ${LANG_SIMPCHINESE} "未能完成更新。请重新打开 AgentMochi，退出其他实例后重试。"
LangString RetryUpdate ${LANG_ENGLISH} "Update failed. Reopen AgentMochi and retry after exiting other instances."
LangString StartManually ${LANG_SIMPCHINESE} "已安装更新。请从开始菜单打开 AgentMochi。"
LangString StartManually ${LANG_ENGLISH} "Update installed. Open AgentMochi from the Start menu."

Var Mode
Var Before
Var Backup
Var Restore
Var Params
Var SetupLock
Var UpdatePid
Var Updating

!macro TakeLock
    ; Held for the lifetime of the installer / uninstaller, including the reboot-free swap.
    System::Call 'kernel32::CreateMutexW(p 0, i 0, w "Local\AgentMochi.Setup.user.x64") p.r6 ?e'
    Pop $7
    StrCpy $SetupLock $6
    ${If} $SetupLock == 0
    ${OrIf} $7 == 183
        !insertmacro Fail 31 Occupied
    ${EndIf}
!macroend

!macro Fail code label
    ${If} $Updating == "1"
        ; The settings process has already handed off. Never fail silently.
        !ifdef TEST_AFTER_SWAP
            MessageBox MB_OK|MB_ICONEXCLAMATION "$(RetryUpdate)" /SD IDOK
        !else
            MessageBox MB_OK|MB_ICONEXCLAMATION "$(RetryUpdate)"
        !endif
    ${Else}
        MessageBox MB_OK|MB_ICONEXCLAMATION "$(${label})" /SD IDOK
    ${EndIf}
    SetErrorLevel ${code}
    Quit
!macroend

!macro CheckFree file label
    !insertmacro CheckFreeWithRetries "${file}" ${label} 10
!macroend

!macro CheckFreeWithRetries file label retries
    ; Do not attempt to stop a process. A write handle also detects mapped executables.
    ; Never follow a redirected product file, or begin a swap with a read-only file.
    System::Call 'kernel32::GetFileAttributesW(w "${file}") i.r5'
    IntOp $5 $5 & 0x411 ; FILE_ATTRIBUTE_REPARSE_POINT | DIRECTORY | READONLY
    StrCmp $5 0 0 ${label}
    ; A just-exited process can still have its image mapped.
    StrCpy $R8 ${retries}
    ${Do}
        System::Call 'kernel32::CreateFileW(w "${file}", i 0x40000000, i 0, p 0, i 3, i 128, p 0) p.r6 ?e'
        Pop $R9
        ${If} $6 != -1
            System::Call 'kernel32::CloseHandle(p r6)'
            ${ExitDo}
        ${EndIf}
        ${If} $R9 != 32
        ${AndIf} $R9 != 33
        ${AndIf} $R9 != 5
            Goto ${label}
        ${EndIf}
        StrCmp $R8 0 ${label}
        IntOp $R8 $R8 - 1
        Sleep 100
    ${Loop}
!macroend

; Verify the installed version without executing a file from the destination.
; The owner marker identifies the directory. Version resources distinguish
; another program substituted for one of the two managed executable names.
!macro CheckImage file version label
    ${GetFileVersion} "${file}" $0
    StrCmp $0 "${version}.0" 0 ${label}
    System::Call 'version::GetFileVersionInfoSizeW(w "${file}", p 0) i.r1'
    ${If} $1 <= 0
    ${OrIf} $1 > 1048576
        Goto ${label}
    ${EndIf}
    System::Alloc $1
    Pop $2
    StrCmp $2 0 ${label}
    StrCpy $0 ""
    System::Call 'version::GetFileVersionInfoW(w "${file}", i 0, i r1, p r2) i.r3'
    ${If} $3 != 0
        System::Call 'version::VerQueryValueW(p r2, w "\StringFileInfo\040904b0\ProductName", *p .r4, *i .r5) i.r3'
        ${If} $3 != 0
        ${AndIf} $5 == 11
            System::Call '*$4(&w11 .r0)'
        ${EndIf}
    ${EndIf}
    System::Free $2
    StrCmpS $0 "AgentMochi" 0 ${label}
!macroend

; A process can reopen the file after the preflight. Never silently report
; success while a product file remains. Only retry the exact managed path.
!macro RemoveProductFile file label
    StrCpy $R8 10
    ${Do}
        System::Call 'kernel32::DeleteFileW(w "${file}") i.r6 ?e'
        Pop $R9
        ${If} $6 != 0
        ${OrIf} $R9 == 2 ; ERROR_FILE_NOT_FOUND
            ${ExitDo}
        ${EndIf}
        StrCmp $R8 0 ${label}
        IntOp $R8 $R8 - 1
        Sleep 100
    ${Loop}
!macroend

; Never take over or remove another entry just because the folder matches.
!macro CheckRegistration label
    ReadRegStr $0 HKCU "${ARP}" "InstallLocation"
    StrCmp $0 "$INSTDIR" 0 ${label}
    ReadRegStr $0 HKCU "${ARP}" "DisplayName"
    StrCmpS $0 "AgentMochi" 0 ${label}
    ReadRegStr $0 HKCU "${ARP}" "Publisher"
    StrCmpS $0 "chukui2005" 0 ${label}
    ReadRegStr $0 HKCU "${ARP}" "UninstallString"
    StrCmp $0 '"$INSTDIR\${UN}"' 0 ${label}
    ReadRegStr $0 HKCU "${ARP}" "QuietUninstallString"
    StrCmp $0 '"$INSTDIR\${UN}" /S' 0 ${label}
!macroend

!macro Unregister
    DeleteRegValue HKCU "${ARP}" "DisplayName"
    DeleteRegValue HKCU "${ARP}" "DisplayVersion"
    DeleteRegValue HKCU "${ARP}" "Publisher"
    DeleteRegValue HKCU "${ARP}" "InstallLocation"
    DeleteRegValue HKCU "${ARP}" "DisplayIcon"
    DeleteRegValue HKCU "${ARP}" "UninstallString"
    DeleteRegValue HKCU "${ARP}" "QuietUninstallString"
    DeleteRegValue HKCU "${ARP}" "NoModify"
    DeleteRegValue HKCU "${ARP}" "NoRepair"
    DeleteRegKey /ifempty HKCU "${ARP}"
!macroend

!macro MoveIfPresent from to
    IfFileExists "$INSTDIR\${from}" 0 +2
    Rename "$INSTDIR\${from}" "$INSTDIR\${to}"
!macroend

!macro StageMove from to
    ClearErrors
    Rename "$INSTDIR\${from}" "$INSTDIR\${to}"
    IfErrors undo
!macroend

!macro Register version
    WriteRegStr HKCU "${ARP}" "DisplayName" "AgentMochi"
    WriteRegStr HKCU "${ARP}" "DisplayVersion" "${version}"
    WriteRegStr HKCU "${ARP}" "Publisher" "chukui2005"
    WriteRegStr HKCU "${ARP}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${ARP}" "DisplayIcon" '"$INSTDIR\${APP}",0'
    WriteRegStr HKCU "${ARP}" "UninstallString" '"$INSTDIR\${UN}"'
    WriteRegStr HKCU "${ARP}" "QuietUninstallString" '"$INSTDIR\${UN}" /S'
    WriteRegDWORD HKCU "${ARP}" "NoModify" 1
    WriteRegDWORD HKCU "${ARP}" "NoRepair" 1
    CreateDirectory "$SMPROGRAMS\AgentMochi"
    CreateShortcut "$SMPROGRAMS\AgentMochi\AgentMochi.lnk" "$INSTDIR\${APP}"
!macroend

!macro ClearBack
    Delete "$SMPROGRAMS\AgentMochi\Restore previous version.lnk"
    Delete "$SMPROGRAMS\AgentMochi\还原上一版.lnk"
!macroend

Function .onInit
    !insertmacro TakeLock
    SetShellVarContext current
    SetRegView 64
    ${IfNot} ${RunningX64}
    ${OrIfNot} ${AtLeastWin10}
        !insertmacro Fail 30 WrongOS
    ${EndIf}
    StrCpy $Mode "user"
    ${GetParameters} $Params
    ClearErrors
    ${GetOptions} "$Params" "/LOCAL" $0
    ${IfNot} ${Errors}
        StrCpy $Mode "local"
        ; A local sandbox install must not silently target the registered edition.
        StrCmp "$INSTDIR" "$LOCALAPPDATA\Programs\AgentMochi" 0 +2
        Goto local_blocked
        ReadRegStr $0 HKCU "${ARP}" "InstallLocation"
        StrCmp "$0" "$INSTDIR" local_blocked init_done
        local_blocked:
            !insertmacro Fail 31 Occupied
    ${Else}
        ReadRegStr $0 HKCU "${ARP}" "InstallLocation"
        ${If} $0 != ""
            StrCpy $INSTDIR "$0"
            ReadINIStr $1 "$INSTDIR\${STATE}" "Install" "Id"
            ${If} $1 != "${OWNER}"
                !insertmacro Fail 31 Occupied
            ${EndIf}
        ${Else}
            ReadRegStr $1 HKCU "${ARP}" "DisplayName"
            ${If} $1 != ""
                !insertmacro Fail 31 Occupied
            ${EndIf}
        ${EndIf}
    ${EndIf}
    init_done:
    ClearErrors
    ${GetOptions} "$Params" "/MOCHIUPDATE=" $UpdatePid
    ${If} ${Errors}
        StrCpy $UpdatePid ""
    ${Else}
        IfSilent +2
        Goto invalid_update
        StrCmp $Mode "user" 0 invalid_update
        IntFmt $0 "%u" $UpdatePid
        StrCmp $0 "0" invalid_update
        StrCmp $0 $UpdatePid 0 invalid_update
        IfFileExists "$INSTDIR\${STATE}" valid_update
        invalid_update:
            !insertmacro Fail 31 Occupied
        valid_update:
    ${EndIf}
FunctionEnd

; Pin the calling editor process before allowing it to request tray shutdown.
; A PID alone, another installation, or an ordinary /S install cannot opt in.
Function AwaitEditor
    StrCpy $0 $UpdatePid
    System::Call 'kernel32::OpenProcess(i 0x101000, i 0, i r0) p.r1'
    StrCmp $1 0 rejected
    System::Call 'kernel32::QueryFullProcessImageNameW(p r1, i 0, w .r2, *i ${NSIS_MAX_STRLEN}) i.r3'
    StrCmp $3 0 rejected
    StrCmp $2 "$INSTDIR\${APP}" 0 rejected
    System::Call 'kernel32::OpenEventW(i 2, i 0, w "Local\AgentMochi.Update.$UpdatePid") p.r2'
    StrCmp $2 0 rejected
    System::Call 'kernel32::OpenEventW(i 0x100000, i 0, w "Local\AgentMochi.Update.$UpdatePid.Accepted") p.r4'
    StrCmp $4 0 rejected
    System::Call 'kernel32::SetEvent(p r2) i.r3'
    System::Call 'kernel32::CloseHandle(p r2)'
    StrCmp $3 0 rejected
    ; Application exit alone cannot acknowledge readiness after a timeout.
    ; Prefer consent if both objects are signaled. Exit alone cancels immediately.
    System::Call '*(p r4, p r1) p.r5'
    StrCmp $5 0 rejected
    System::Call 'kernel32::WaitForMultipleObjects(i 2, p r5, i 0, i 15000) i.r3'
    System::Free $5
    System::Call 'kernel32::CloseHandle(p r4)'
    StrCmp $3 0 0 rejected
    StrCpy $Updating "1"
    System::Call 'kernel32::WaitForSingleObject(p r1, i 30000) i.r3'
    System::Call 'kernel32::CloseHandle(p r1)'
    StrCmp $3 0 0 rejected
    Return
    rejected:
        !insertmacro Fail 31 Occupied
FunctionEnd

Function VerifyCandidate
    ; Check both the exit code and exact version. No tray or account path is opened.
    Exch $1
    nsExec::ExecToStack /TIMEOUT=15000 '"$1" --version'
    Pop $2
    Pop $3
    ${TrimNewLines} "$3" $4
    Pop $1
    ClearErrors
    StrCmp $2 "0" 0 bad
    StrCmp $4 "AgentMochi ${VERSION}" done
    bad:
    SetErrors
    done:
FunctionEnd

Section "AgentMochi"
    SetShellVarContext current
    SetRegView 64
    StrCpy $Before ""
    StrCpy $Backup ""
    StrCpy $Restore ""
    ; The directory page can change the path after .onInit.
    ReadRegStr $0 HKCU "${ARP}" "InstallLocation"
    ${If} $Mode == "user"
        ${If} $0 != ""
            !insertmacro CheckRegistration occupied
            IfFileExists "$INSTDIR\${STATE}" 0 occupied
        ${Else}
            ; A fresh setup has no ownership of pre-existing menu items.
            IfFileExists "$SMPROGRAMS\AgentMochi\AgentMochi.lnk" occupied
            IfFileExists "$SMPROGRAMS\AgentMochi\Restore previous version.lnk" occupied
            IfFileExists "$SMPROGRAMS\AgentMochi\还原上一版.lnk" occupied
        ${EndIf}
    ${Else}
        StrCmp "$INSTDIR" "$LOCALAPPDATA\Programs\AgentMochi" occupied
        StrCmp "$0" "$INSTDIR" occupied
    ${EndIf}
    IfFileExists "$INSTDIR\.mochi-new.exe" occupied
    IfFileExists "$INSTDIR\.mochi-old.exe" occupied
    IfFileExists "$INSTDIR\.mochi-new.ini" occupied
    IfFileExists "$INSTDIR\.mochi-next-un.exe" occupied
    IfFileExists "$INSTDIR\.mochi-old-un.exe" occupied
    IfFileExists "$INSTDIR\.mochi-old.ini" occupied
    IfFileExists "$INSTDIR\.mochi-previous.exe" occupied
    IfFileExists "$INSTDIR\${STATE}" existing
    StrCmp $UpdatePid "" 0 occupied
    IfFileExists "$INSTDIR\${APP}" occupied
    IfFileExists "$INSTDIR\${UN}" occupied
    IfFileExists "$INSTDIR\${OLD}" occupied
    Goto prepare
    existing:
        !insertmacro CheckFree "$INSTDIR\${STATE}" occupied
        ReadINIStr $0 "$INSTDIR\${STATE}" "Install" "Id"
        StrCmp $0 "${OWNER}" 0 occupied
        ReadINIStr $0 "$INSTDIR\${STATE}" "Install" "Mode"
        StrCmp $0 $Mode 0 occupied
        ReadINIStr $Before "$INSTDIR\${STATE}" "Install" "Version"
        StrCmp $Before "" occupied
        ReadINIStr $Backup "$INSTDIR\${STATE}" "Install" "Previous"
        ${VersionCompare} "$Before" "${VERSION}" $0
        StrCmp $0 1 occupied
        ${If} $UpdatePid != ""
            StrCmp $0 2 0 occupied
        ${EndIf}
        !insertmacro CheckFree "$INSTDIR\${UN}" occupied
        ${If} $Backup != ""
            !insertmacro CheckFree "$INSTDIR\${OLD}" occupied
            !insertmacro CheckImage "$INSTDIR\${OLD}" "$Backup" occupied
        ${Else}
            IfFileExists "$INSTDIR\${OLD}" occupied
        ${EndIf}
        ${If} $UpdatePid != ""
            !insertmacro CheckImage "$INSTDIR\${APP}" "$Before" occupied
            Call AwaitEditor
            ${If} $Mode == "user"
                !insertmacro CheckRegistration occupied
            ${EndIf}
            ; The tray may still be stopping background workers.
            !insertmacro CheckFreeWithRetries "$INSTDIR\${APP}" occupied 150
        ${Else}
            !insertmacro CheckFree "$INSTDIR\${APP}" occupied
        ${EndIf}
        !insertmacro CheckImage "$INSTDIR\${APP}" "$Before" occupied
        StrCpy $Restore $Backup
        ${If} $Before != "${VERSION}"
            StrCpy $Restore $Before
        ${EndIf}
    prepare:
        ClearErrors
        SetOutPath "$INSTDIR"
        IfErrors fail
        SetOverwrite off
        File /oname=.mochi-new.exe "${BINARY}"
        IfErrors fail
        Push "$INSTDIR\.mochi-new.exe"
        Call VerifyCandidate
        IfErrors fail
        WriteUninstaller "$INSTDIR\.mochi-next-un.exe"
        IfErrors fail
        WriteINIStr "$INSTDIR\.mochi-new.ini" "Install" "Id" "${OWNER}"
        WriteINIStr "$INSTDIR\.mochi-new.ini" "Install" "Mode" "$Mode"
        WriteINIStr "$INSTDIR\.mochi-new.ini" "Install" "Version" "${VERSION}"
        WriteINIStr "$INSTDIR\.mochi-new.ini" "Install" "Previous" "$Restore"
        IfErrors fail
        ${If} $Before != ""
            !insertmacro StageMove "${STATE}" ".mochi-old.ini"
            !insertmacro StageMove "${UN}" ".mochi-old-un.exe"
            !insertmacro StageMove "${APP}" ".mochi-old.exe"
        ${EndIf}
        !insertmacro StageMove ".mochi-new.exe" "${APP}"
        !insertmacro StageMove ".mochi-next-un.exe" "${UN}"
        !insertmacro StageMove ".mochi-new.ini" "${STATE}"
        Push "$INSTDIR\${APP}"
        Call VerifyCandidate
        IfErrors undo
        !ifdef TEST_AFTER_SWAP
            Goto undo
        !endif
        ${If} $Before != ""
        ${AndIf} $Before != "${VERSION}"
            ${If} $Backup != ""
                !insertmacro StageMove "${OLD}" ".mochi-previous.exe"
            ${EndIf}
            !insertmacro StageMove ".mochi-old.exe" "${OLD}"
        ${EndIf}
        ${If} $Mode == "user"
            ClearErrors
            !insertmacro Register "${VERSION}"
            IfErrors undo_registration
            !insertmacro ClearBack
            ${If} $Restore != ""
                CreateShortcut "$SMPROGRAMS\AgentMochi\$(BackName).lnk" "$INSTDIR\${UN}" "/ROLLBACK"
            ${EndIf}
        ${EndIf}
        Delete "$INSTDIR\.mochi-old.exe"
        Delete "$INSTDIR\.mochi-old.ini"
        Delete "$INSTDIR\.mochi-old-un.exe"
        Delete "$INSTDIR\.mochi-previous.exe"
        ${If} $Updating == "1"
            ClearErrors
            Exec '"$INSTDIR\${APP}" tray'
            ${If} ${Errors}
                MessageBox MB_OK|MB_ICONEXCLAMATION "$(StartManually)"
            ${EndIf}
        ${EndIf}
        SetErrorLevel 0
        Goto done
    undo_registration:
        ${If} $Before != ""
            WriteRegStr HKCU "${ARP}" "DisplayVersion" "$Before"
            ${If} $Before != "${VERSION}"
                !insertmacro MoveIfPresent "${OLD}" ".mochi-old.exe"
            ${EndIf}
        ${Else}
            !insertmacro Unregister
            Delete "$SMPROGRAMS\AgentMochi\AgentMochi.lnk"
            RMDir "$SMPROGRAMS\AgentMochi"
        ${EndIf}
    undo:
        !insertmacro MoveIfPresent ".mochi-previous.exe" "${OLD}"
        ${If} $Before == ""
            Delete "$INSTDIR\${APP}"
            Delete "$INSTDIR\${UN}"
            Delete "$INSTDIR\${STATE}"
        ${Else}
            IfFileExists "$INSTDIR\.mochi-old.exe" 0 +3
            Delete "$INSTDIR\${APP}"
            Rename "$INSTDIR\.mochi-old.exe" "$INSTDIR\${APP}"
            IfFileExists "$INSTDIR\.mochi-old-un.exe" 0 +3
            Delete "$INSTDIR\${UN}"
            Rename "$INSTDIR\.mochi-old-un.exe" "$INSTDIR\${UN}"
            IfFileExists "$INSTDIR\.mochi-old.ini" 0 +3
            Delete "$INSTDIR\${STATE}"
            Rename "$INSTDIR\.mochi-old.ini" "$INSTDIR\${STATE}"
        ${EndIf}
    fail:
        Delete "$INSTDIR\.mochi-new.exe"
        Delete "$INSTDIR\.mochi-next-un.exe"
        Delete "$INSTDIR\.mochi-new.ini"
        !insertmacro Fail 32 Failed
    occupied:
        !insertmacro Fail 31 Occupied
    done:
SectionEnd

Function un.onInit
    !insertmacro TakeLock
    SetShellVarContext current
    SetRegView 64
    !insertmacro CheckFree "$INSTDIR\${STATE}" blocked
    ReadINIStr $0 "$INSTDIR\${STATE}" "Install" "Id"
    StrCmp $0 "${OWNER}" 0 blocked
    ReadINIStr $Mode "$INSTDIR\${STATE}" "Install" "Mode"
    ${If} $Mode == "user"
        !insertmacro CheckRegistration blocked
    ${ElseIf} $Mode == "local"
        ReadRegStr $0 HKCU "${ARP}" "InstallLocation"
        StrCmp $0 "$INSTDIR" blocked
    ${Else}
        Goto blocked
    ${EndIf}
    ReadINIStr $Before "$INSTDIR\${STATE}" "Install" "Version"
    StrCmp $Before "" blocked
    ReadINIStr $Backup "$INSTDIR\${STATE}" "Install" "Previous"
    ${GetParameters} $Params
    ClearErrors
    ${GetOptions} "$Params" "/ROLLBACK" $0
    ${IfNot} ${Errors}
        StrCpy $Restore "1"
        StrCmp $Backup "" blocked
        MessageBox MB_YESNO|MB_ICONQUESTION "$(BackPrompt)" /SD IDYES IDYES okay
    ${Else}
        StrCpy $Restore ""
        MessageBox MB_YESNO|MB_ICONQUESTION "$(RemovePrompt)" /SD IDYES IDYES okay
    ${EndIf}
    SetErrorLevel 1
    Quit
    blocked:
        !insertmacro Fail 31 Occupied
    okay:
FunctionEnd

Section "Uninstall"
    SetShellVarContext current
    SetRegView 64
    ; Check immediately before changing files, after any confirmation dialog.
    ${If} $Mode == "user"
        !insertmacro CheckRegistration occupied
    ${EndIf}
    !insertmacro CheckFree "$INSTDIR\${STATE}" occupied
    ${If} ${FileExists} "$INSTDIR\${APP}"
        !insertmacro CheckFree "$INSTDIR\${APP}" occupied
        !insertmacro CheckImage "$INSTDIR\${APP}" "$Before" occupied
    ${ElseIf} $Restore == "1"
        Goto occupied
    ${EndIf}
    ${If} $Backup != ""
        IfFileExists "$INSTDIR\${OLD}" 0 unknown_backup
        !insertmacro CheckFree "$INSTDIR\${OLD}" occupied
        !insertmacro CheckImage "$INSTDIR\${OLD}" "$Backup" unknown_backup
        Goto backup_checked
        unknown_backup:
            ; Missing or foreign files cannot be restored, replaced or deleted.
            StrCmp $Restore "1" occupied
            StrCpy $Backup ""
        backup_checked:
    ${EndIf}
    ${If} $Restore == "1"
        IfFileExists "$INSTDIR\.mochi-old.exe" failed
        IfFileExists "$INSTDIR\.mochi-old.ini" failed
        ClearErrors
        System::Call 'kernel32::CopyFileW(w "$INSTDIR\${STATE}", w "$INSTDIR\.mochi-old.ini", i 1) i.r0'
        StrCmp $0 0 failed
        ClearErrors
        Rename "$INSTDIR\${APP}" "$INSTDIR\.mochi-old.exe"
        IfErrors revert_ini
        Rename "$INSTDIR\${OLD}" "$INSTDIR\${APP}"
        IfErrors revert_app
        WriteINIStr "$INSTDIR\${STATE}" "Install" "Version" "$Backup"
        WriteINIStr "$INSTDIR\${STATE}" "Install" "Previous" ""
        IfErrors revert_previous
        ${If} $Mode == "user"
            WriteRegStr HKCU "${ARP}" "DisplayVersion" "$Backup"
            IfErrors revert_previous
            !insertmacro ClearBack
        ${EndIf}
        !insertmacro RemoveProductFile "$INSTDIR\.mochi-old.exe" failed
        !insertmacro RemoveProductFile "$INSTDIR\.mochi-old.ini" failed
    ${Else}
        ; Keep application data, external artwork, and unrelated files.
        ; _?= runs in-place. A normal uninstall runs from a temporary copy.
        ${If} $EXEPATH != "$INSTDIR\${UN}"
            !insertmacro CheckFree "$INSTDIR\${UN}" occupied
        ${EndIf}
        ClearErrors
        !insertmacro RemoveProductFile "$INSTDIR\${APP}" failed
        ${If} $Backup != ""
            !insertmacro RemoveProductFile "$INSTDIR\${OLD}" failed
        ${EndIf}
        ${If} $EXEPATH != "$INSTDIR\${UN}"
            !insertmacro RemoveProductFile "$INSTDIR\${UN}" failed
        ${EndIf}
        !insertmacro RemoveProductFile "$INSTDIR\${STATE}" failed
        ${If} $Mode == "user"
            ReadRegStr $0 HKCU "${RUN}" "AgentMochi"
            StrCmpS $0 '"$INSTDIR\${APP}" tray' 0 +2
            DeleteRegValue HKCU "${RUN}" "AgentMochi"
            !insertmacro Unregister
            Delete "$SMPROGRAMS\AgentMochi\AgentMochi.lnk"
            !insertmacro ClearBack
            RMDir "$SMPROGRAMS\AgentMochi"
        ${EndIf}
        SetOutPath "$TEMP"
        RMDir "$INSTDIR"
    ${EndIf}
    SetErrorLevel 0
    Goto completed
    revert_previous:
        Rename "$INSTDIR\${APP}" "$INSTDIR\${OLD}"
    revert_app:
        Rename "$INSTDIR\.mochi-old.exe" "$INSTDIR\${APP}"
    revert_ini:
        Delete "$INSTDIR\${STATE}"
        Rename "$INSTDIR\.mochi-old.ini" "$INSTDIR\${STATE}"
    failed:
        !insertmacro Fail 32 Failed
    occupied:
        !insertmacro Fail 31 Occupied
    completed:
SectionEnd
