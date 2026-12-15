; ============================================================================
; GitManager Standalone GPUI Windows Installer (NSIS 3.x / MUI2 + MultiUser)
; ============================================================================
; Supports both:
;   - Current User (default):
;       App : %LOCALAPPDATA%\kastrick's_software\software\gitmanager
;       CLI : %LOCALAPPDATA%\kastrick's_software\software\gitmanager-cli
;   - Machine-Wide (All Users, UAC elevated):
;       App : %ProgramFiles%\kastrick's_software\software\gitmanager
;       CLI : %ProgramFiles%\kastrick's_software\software\gitmanager-cli
;
; Invoked via tools/package_windows_nsis.py or directly with makensis:
;   makensis /DVERSION=0.1.0 /DSTAGING_DIR=... /DICON_PATH=... /DLICENSE_PATH=... /DOUTFILE=... installer/nsis/gitmanager.nsi
; ============================================================================

Unicode true
ManifestDPIAware true
ManifestDPIAwareness PerMonitorV2
SetCompressor /SOLID lzma

!ifndef PRODUCT_NAME
  !define PRODUCT_NAME "GitManager"
!endif
!ifndef PUBLISHER
  !define PUBLISHER "Kastrick's Software"
!endif
!ifndef VERSION
  !define VERSION "0.1.0"
!endif
!ifndef VERSION_QUAD
  !define VERSION_QUAD "${VERSION}.0"
!endif
!ifndef STAGING_DIR
  !define STAGING_DIR "..\..\target\release\bundle\nsis\staging"
!endif
!ifndef ICON_PATH
  !define ICON_PATH "..\..\src-tauri\icons\icon.ico"
!endif
!ifndef LICENSE_PATH
  !define LICENSE_PATH "..\..\LICENSE"
!endif
!ifndef OUTFILE
  !define OUTFILE "..\..\target\release\bundle\nsis\GitManager-Setup.exe"
!endif

!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCT_NAME}"
!define APP_REL_DIR "kastrick's_software\software\gitmanager"
!define CLI_REL_DIR "kastrick's_software\software\gitmanager-cli"

; --- MultiUser configuration (Current User + Machine-Wide) ---
!define MULTIUSER_EXECUTIONLEVEL Highest
!define MULTIUSER_MUI
!define MULTIUSER_INSTALLMODE_COMMANDLINE
!define MULTIUSER_INSTALLMODE_DEFAULT_CURRENTUSER
!define MULTIUSER_INSTALLMODE_FUNCTION ApplyGitManagerInstallPaths
!define MULTIUSER_INSTALLMODE_INSTDIR "${APP_REL_DIR}"
!define MULTIUSER_INSTALLMODE_INSTDIR_REGISTRY_KEY "${UNINST_KEY}"
!define MULTIUSER_INSTALLMODE_INSTDIR_REGISTRY_VALUE "InstallLocation"

!include "MultiUser.nsh"
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "WordFunc.nsh"
!include "x64.nsh"
!include "WinMessages.nsh"

Name "${PRODUCT_NAME} ${VERSION}"
BrandingText "${PUBLISHER}"
OutFile "${OUTFILE}"
ShowInstDetails show
ShowUnInstDetails show

VIProductVersion "${VERSION_QUAD}"
VIAddVersionKey "ProductName" "${PRODUCT_NAME}"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "FileDescription" "${PRODUCT_NAME} Installer"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

Var CliInstallDir

; --- MUI2 Appearance ---
!define MUI_ABORTWARNING
!define MUI_ICON "${ICON_PATH}"
!define MUI_UNICON "${ICON_PATH}"
!define MUI_FINISHPAGE_RUN "$INSTDIR\gitmanager.exe"
!define MUI_FINISHPAGE_RUN_PARAMETERS "--init"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ${PRODUCT_NAME} Setup"

; --- Installer Pages ---
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${LICENSE_PATH}"
!insertmacro MULTIUSER_PAGE_INSTALLMODE
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

; --- Uninstaller Pages ---
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

; ----------------------------------------------------------------------------
; Install Path & Scope Callback (Per-User vs Machine-Wide)
; ----------------------------------------------------------------------------
Function ApplyGitManagerInstallPaths
  ${If} $MultiUser.InstallMode == "AllUsers"
    ${If} ${RunningX64}
      StrCpy $INSTDIR "$PROGRAMFILES64\${APP_REL_DIR}"
      StrCpy $CliInstallDir "$PROGRAMFILES64\${CLI_REL_DIR}"
    ${Else}
      StrCpy $INSTDIR "$PROGRAMFILES\${APP_REL_DIR}"
      StrCpy $CliInstallDir "$PROGRAMFILES\${CLI_REL_DIR}"
    ${EndIf}
  ${Else}
    StrCpy $INSTDIR "$LOCALAPPDATA\${APP_REL_DIR}"
    StrCpy $CliInstallDir "$LOCALAPPDATA\${CLI_REL_DIR}"
  ${EndIf}
FunctionEnd

Function .onInit
  !insertmacro MULTIUSER_INIT
  Call ApplyGitManagerInstallPaths
FunctionEnd

Function un.onInit
  !insertmacro MULTIUSER_UNINIT
  Call un.ResolveCliDir
FunctionEnd

Function un.ResolveCliDir
  ReadRegStr $CliInstallDir SHCTX "${UNINST_KEY}" "CliInstallLocation"
  ${If} $CliInstallDir == ""
    ${If} $MultiUser.InstallMode == "AllUsers"
      ${If} ${RunningX64}
        StrCpy $CliInstallDir "$PROGRAMFILES64\${CLI_REL_DIR}"
      ${Else}
        StrCpy $CliInstallDir "$PROGRAMFILES\${CLI_REL_DIR}"
      ${EndIf}
    ${Else}
      StrCpy $CliInstallDir "$LOCALAPPDATA\${CLI_REL_DIR}"
    ${EndIf}
  ${EndIf}
FunctionEnd

; ----------------------------------------------------------------------------
; PATH Management Helpers (User HKCU or Machine HKLM depending on InstallMode)
; ----------------------------------------------------------------------------
Function AddCliDirToPath
  Exch $0 ; directory to add
  Push $1
  Push $2

  ${If} $MultiUser.InstallMode == "AllUsers"
    ReadRegStr $1 HKLM "SYSTEM\CurrentControlSet\Control\Session Manager\Environment" "Path"
  ${Else}
    ReadRegStr $1 HKCU "Environment" "Path"
  ${EndIf}

  ${WordFind} "$1" "$0" "E+1" $2
  IfErrors 0 +6
    ${If} $1 == ""
      StrCpy $1 "$0"
    ${Else}
      StrCpy $1 "$1;$0"
    ${EndIf}
    ${If} $MultiUser.InstallMode == "AllUsers"
      WriteRegExpandStr HKLM "SYSTEM\CurrentControlSet\Control\Session Manager\Environment" "Path" "$1"
    ${Else}
      WriteRegExpandStr HKCU "Environment" "Path" "$1"
    ${EndIf}
    SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=3000

  Pop $2
  Pop $1
  Pop $0
FunctionEnd

Function un.RemoveCliDirFromPath
  Exch $0 ; directory to remove
  Push $1
  Push $2

  ${If} $MultiUser.InstallMode == "AllUsers"
    ReadRegStr $1 HKLM "SYSTEM\CurrentControlSet\Control\Session Manager\Environment" "Path"
  ${Else}
    ReadRegStr $1 HKCU "Environment" "Path"
  ${EndIf}

  ${WordReplace} "$1" ";$0" "" "+" $2
  ${WordReplace} "$2" "$0;" "" "+" $2
  ${WordReplace} "$2" "$0" "" "+" $2

  ${If} $2 != $1
    ${If} $MultiUser.InstallMode == "AllUsers"
      WriteRegExpandStr HKLM "SYSTEM\CurrentControlSet\Control\Session Manager\Environment" "Path" "$2"
    ${Else}
      WriteRegExpandStr HKCU "Environment" "Path" "$2"
    ${EndIf}
    SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=3000
  ${EndIf}

  Pop $2
  Pop $1
  Pop $0
FunctionEnd

; ----------------------------------------------------------------------------
; Installer Sections
; ----------------------------------------------------------------------------
Section "!GitManager Desktop & Server" SecCore
  SectionIn RO

  ; Gracefully stop any running instances before overwriting binaries
  nsExec::ExecToLog 'taskkill /F /IM gitmanager.exe'
  nsExec::ExecToLog 'taskkill /F /IM gitmanager.server.exe'
  nsExec::ExecToLog 'taskkill /F /IM crash_helper.exe'

  SetOutPath "$INSTDIR"
  File "${STAGING_DIR}\gitmanager.exe"
  File "${STAGING_DIR}\gitmanager.server.exe"
  File "${STAGING_DIR}\core.exe"
  File "${STAGING_DIR}\crash_helper.exe"
  File /nonfatal "${STAGING_DIR}\icon.ico"

  ; Start Menu shortcut
  CreateDirectory "$SMPROGRAMS\${PRODUCT_NAME}"
  CreateShortcut "$SMPROGRAMS\${PRODUCT_NAME}\${PRODUCT_NAME}.lnk" "$INSTDIR\gitmanager.exe" "" "$INSTDIR\gitmanager.exe" 0
  CreateShortcut "$SMPROGRAMS\${PRODUCT_NAME}\Uninstall ${PRODUCT_NAME}.lnk" "$INSTDIR\Uninstall.exe"

  ; Write uninstaller & Add/Remove Programs metadata
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  WriteRegStr SHCTX "${UNINST_KEY}" "DisplayName" "${PRODUCT_NAME}"
  WriteRegStr SHCTX "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr SHCTX "${UNINST_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr SHCTX "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\gitmanager.exe,0"
  WriteRegStr SHCTX "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr SHCTX "${UNINST_KEY}" "CliInstallLocation" "$CliInstallDir"
  WriteRegStr SHCTX "${UNINST_KEY}" "InstallMode" "$MultiUser.InstallMode"
  WriteRegStr SHCTX "${UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe" /$MultiUser.InstallMode'
  WriteRegDWORD SHCTX "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD SHCTX "${UNINST_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD SHCTX "${UNINST_KEY}" "EstimatedSize" "$0"
SectionEnd

Section "GitM CLI (gitm.exe + PATH)" SecCli
  SetOutPath "$CliInstallDir"
  File "${STAGING_DIR}\gitm.exe"
  File "${STAGING_DIR}\core.exe"

  Push "$CliInstallDir"
  Call AddCliDirToPath
SectionEnd

Section "Desktop Shortcut" SecDesktop
  CreateShortcut "$DESKTOP\${PRODUCT_NAME}.lnk" "$INSTDIR\gitmanager.exe" "" "$INSTDIR\gitmanager.exe" 0
SectionEnd

Section "Start Background Server on Sign-In" SecAutoStart
  ${If} $MultiUser.InstallMode == "AllUsers"
    WriteRegStr HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "GitManagerServer" '"$INSTDIR\gitmanager.server.exe"'
  ${Else}
    nsExec::ExecToLog '"$INSTDIR\gitmanager.server.exe" --install-user-service'
  ${EndIf}
SectionEnd

; Component descriptions
!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} "Installs the GitManager GPUI desktop app, gitmanager.server.exe, core.exe, and crash_helper.exe."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCli} "Installs gitm.exe (CLI + TUI) into the gitmanager-cli folder and registers it on PATH."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "Creates a Desktop shortcut for GitManager."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAutoStart} "Starts gitmanager.server.exe automatically so repository indexing and watchers stay ready."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ----------------------------------------------------------------------------
; Uninstaller Section
; ----------------------------------------------------------------------------
Section "Uninstall"
  nsExec::ExecToLog 'taskkill /F /IM gitmanager.exe'
  nsExec::ExecToLog 'taskkill /F /IM gitmanager.server.exe'
  nsExec::ExecToLog 'taskkill /F /IM crash_helper.exe'

  ${If} $MultiUser.InstallMode == "AllUsers"
    DeleteRegValue HKLM "Software\Microsoft\Windows\CurrentVersion\Run" "GitManagerServer"
  ${Else}
    nsExec::ExecToLog '"$INSTDIR\gitmanager.server.exe" --uninstall-user-service'
  ${EndIf}

  ; Remove CLI directory from PATH and delete CLI binaries
  ${If} $CliInstallDir != ""
    Push "$CliInstallDir"
    Call un.RemoveCliDirFromPath
    Delete "$CliInstallDir\gitm.exe"
    Delete "$CliInstallDir\core.exe"
    RMDir "$CliInstallDir"
  ${EndIf}

  ; Remove desktop binaries & uninstaller
  Delete "$INSTDIR\gitmanager.exe"
  Delete "$INSTDIR\gitmanager.server.exe"
  Delete "$INSTDIR\core.exe"
  Delete "$INSTDIR\crash_helper.exe"
  Delete "$INSTDIR\icon.ico"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  ; Remove shortcuts
  Delete "$DESKTOP\${PRODUCT_NAME}.lnk"
  Delete "$SMPROGRAMS\${PRODUCT_NAME}\${PRODUCT_NAME}.lnk"
  Delete "$SMPROGRAMS\${PRODUCT_NAME}\Uninstall ${PRODUCT_NAME}.lnk"
  RMDir "$SMPROGRAMS\${PRODUCT_NAME}"

  ; Clean uninstall registry entry
  DeleteRegKey SHCTX "${UNINST_KEY}"
SectionEnd
