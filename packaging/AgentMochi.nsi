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

Var Mode
Var Before
Var Backup
Var Restore
Var Params
Var SetupLock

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
    MessageBox MB_OK|MB_ICONEXCLAMATION "$(${label})" /SD IDOK
    SetErrorLevel ${code}
    Quit
!macroend

!macro CheckFree file label
    ; Do not attempt to stop a process. A write handle also detects mapped executables.
    ; A just-exited process can still have its image mapped. Recheck for
    ; at most one second, without sharing, forcing release, or bypassing a lock.
    StrCpy $R8 10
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
    ${If} $Mode == "user"
        ReadRegStr $0 HKCU "${ARP}" "InstallLocation"
        ${If} $0 != ""
        ${AndIf} $0 != $INSTDIR
            Goto occupied
        ${EndIf}
    ${EndIf}
    IfFileExists "$INSTDIR\.mochi-new.exe" occupied
    IfFileExists "$INSTDIR\.mochi-old.exe" occupied
    IfFileExists "$INSTDIR\.mochi-new.ini" occupied
    IfFileExists "$INSTDIR\.mochi-next-un.exe" occupied
    IfFileExists "$INSTDIR\.mochi-old-un.exe" occupied
    IfFileExists "$INSTDIR\.mochi-old.ini" occupied
    IfFileExists "$INSTDIR\.mochi-previous.exe" occupied
    IfFileExists "$INSTDIR\${STATE}" existing
    IfFileExists "$INSTDIR\${APP}" occupied
    IfFileExists "$INSTDIR\${UN}" occupied
    IfFileExists "$INSTDIR\${OLD}" occupied
    Goto prepare
    existing:
        ReadINIStr $0 "$INSTDIR\${STATE}" "Install" "Id"
        StrCmp $0 "${OWNER}" 0 occupied
        ReadINIStr $0 "$INSTDIR\${STATE}" "Install" "Mode"
        StrCmp $0 $Mode 0 occupied
        ReadINIStr $Before "$INSTDIR\${STATE}" "Install" "Version"
        StrCmp $Before "" occupied
        ReadINIStr $Backup "$INSTDIR\${STATE}" "Install" "Previous"
        ${VersionCompare} "$Before" "${VERSION}" $0
        StrCmp $0 1 occupied
        !insertmacro CheckFree "$INSTDIR\${APP}" occupied
        !insertmacro CheckFree "$INSTDIR\${UN}" occupied
        ${If} $Backup != ""
            !insertmacro CheckFree "$INSTDIR\${OLD}" occupied
        ${Else}
            IfFileExists "$INSTDIR\${OLD}" occupied
        ${EndIf}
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
        SetErrorLevel 0
        Goto done
    undo_registration:
        ${If} $Before != ""
            WriteRegStr HKCU "${ARP}" "DisplayVersion" "$Before"
            ${If} $Before != "${VERSION}"
                !insertmacro MoveIfPresent "${OLD}" ".mochi-old.exe"
            ${EndIf}
        ${Else}
            DeleteRegKey HKCU "${ARP}"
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
    ReadINIStr $0 "$INSTDIR\${STATE}" "Install" "Id"
    StrCmp $0 "${OWNER}" 0 blocked
    ReadINIStr $Mode "$INSTDIR\${STATE}" "Install" "Mode"
    ${If} $Mode == "user"
        ReadRegStr $0 HKCU "${ARP}" "InstallLocation"
        StrCmp $0 "$INSTDIR" 0 blocked
    ${ElseIf} $Mode != "local"
        Goto blocked
    ${EndIf}
    !insertmacro CheckFree "$INSTDIR\${APP}" blocked
    ReadINIStr $Backup "$INSTDIR\${STATE}" "Install" "Previous"
    ${If} $Backup != ""
        !insertmacro CheckFree "$INSTDIR\${OLD}" blocked
    ${EndIf}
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
        Delete "$INSTDIR\.mochi-old.exe"
        Delete "$INSTDIR\.mochi-old.ini"
    ${Else}
        ; Keep application data, external artwork, and unrelated files.
        ClearErrors
        Delete "$INSTDIR\${APP}"
        IfErrors failed
        ${If} $Backup != ""
            Delete "$INSTDIR\${OLD}"
        ${EndIf}
        ${If} $Mode == "user"
            ReadRegStr $0 HKCU "${RUN}" "AgentMochi"
            StrCmpS $0 '"$INSTDIR\${APP}" tray' 0 +2
            DeleteRegValue HKCU "${RUN}" "AgentMochi"
            DeleteRegKey HKCU "${ARP}"
            Delete "$SMPROGRAMS\AgentMochi\AgentMochi.lnk"
            !insertmacro ClearBack
            RMDir "$SMPROGRAMS\AgentMochi"
        ${EndIf}
        Delete "$INSTDIR\${STATE}"
        Delete "$INSTDIR\${UN}"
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
    completed:
SectionEnd
