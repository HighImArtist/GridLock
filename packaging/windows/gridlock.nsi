; GridLock Setup: one .exe that installs GridLock into Program Files\GridLock
; (the only place the app accepts its helper and boot watchdog from), adds Start
; menu and desktop shortcuts, and an entry in Settings > Apps to remove it again.
; Does the same as install.ps1, without PowerShell.
;
; Build (NSIS 3):
;   makensis /DVERSION=1.2.1 /DSRC=<folder with the files> /DOUT=<GridLock-Setup.exe> gridlock.nsi
; Silent: GridLock-Setup.exe /S        Silent removal: "Uninstall GridLock.exe" /S
; GridLock's updater: GridLock-Setup.exe /S /RELAUNCH (starts GridLock again when done)

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma
RequestExecutionLevel admin

!include "MUI2.nsh"
!include "x64.nsh"
!include "LogicLib.nsh"
!include "StrFunc.nsh"
!include "FileFunc.nsh"
${StrStr}
${UnStrStr}

!ifndef VERSION
  !error "pass /DVERSION=x.y.z"
!endif
!ifndef SRC
  !error "pass /DSRC=<folder with gridlock.exe and the other files>"
!endif
!ifndef OUT
  !define OUT "GridLock-Setup-x86_64.exe"
!endif

!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\GridLock"
!define UNINSTALLER "Uninstall GridLock.exe"

Name "GridLock ${VERSION}"
OutFile "${OUT}"
InstallDir "$PROGRAMFILES64\GridLock"
BrandingText "GridLock ${VERSION}"
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "GridLock"
VIAddVersionKey "FileDescription" "GridLock Setup"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "CompanyName" "HighImArtist"
VIAddVersionKey "LegalCopyright" "MIT License"

!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "Start GridLock"
!define MUI_FINISHPAGE_RUN_FUNCTION StartGridLock
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${SRC}\LICENSE"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "GridLock needs 64-bit Windows 10 or 11."
    Abort
  ${EndIf}
  SetRegView 64
FunctionEnd

Function un.onInit
  SetRegView 64
FunctionEnd

; Opened by Explorer, so GridLock runs as the signed-in user and not with
; the installer's admin rights.
Function StartGridLock
  Exec '"$WINDIR\explorer.exe" "$INSTDIR\gridlock.exe"'
FunctionEnd

; /RELAUNCH (the updater, always with /S): start GridLock again, through
; Explorer so it runs as the signed-in user.
Function .onInstSuccess
  ${If} ${Silent}
    ${GetParameters} $0
    ClearErrors
    ${GetOptions} $0 "/RELAUNCH" $1
    ${IfNot} ${Errors}
      Exec '"$WINDIR\explorer.exe" "$INSTDIR\gridlock.exe"'
    ${EndIf}
  ${EndIf}
FunctionEnd

; A running GridLock keeps its files locked: ask to close it first.
!macro WaitForGridLockClosed UN
  check_${UN}:
    nsExec::ExecToStack '"$SYSDIR\tasklist.exe" /FI "IMAGENAME eq gridlock.exe" /NH'
    Pop $0
    Pop $1
    ${${UN}StrStr} $2 $1 "gridlock.exe"
    ${If} $2 != ""
      IfSilent 0 +3
        nsExec::Exec '"$SYSDIR\taskkill.exe" /F /IM gridlock.exe'
        Goto done_${UN}
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "GridLock is open. Close it, then click Retry." IDRETRY check_${UN}
      Abort
    ${EndIf}
  done_${UN}:
!macroend

Section "GridLock" Main
  SectionIn RO
  !insertmacro WaitForGridLockClosed ""
  ; A registered boot watchdog keeps its registration; only its file is replaced.
  nsExec::Exec '"$SYSDIR\sc.exe" stop GridLockSvc'
  Pop $0
  Sleep 1500

  SetOutPath "$INSTDIR"
  File "${SRC}\gridlock.exe"
  File "${SRC}\gridlock-helper.exe"
  File "${SRC}\gridlock-svc.exe"
  ; PresentMon (Intel, MIT) powers the before/after FPS proof.
  File "${SRC}\PresentMon-x64.exe"
  File "${SRC}\LICENSE"
  File "${SRC}\THIRD-PARTY-NOTICES.txt"
  WriteUninstaller "$INSTDIR\${UNINSTALLER}"

  SetShellVarContext all
  CreateShortCut "$SMPROGRAMS\GridLock.lnk" "$INSTDIR\gridlock.exe" "" "$INSTDIR\gridlock.exe" 0 SW_SHOWNORMAL "" "GridLock: system optimizer, security hardening and VPN manager"
  CreateShortCut "$DESKTOP\GridLock.lnk" "$INSTDIR\gridlock.exe" "" "$INSTDIR\gridlock.exe" 0 SW_SHOWNORMAL "" "GridLock: system optimizer, security hardening and VPN manager"

  WriteRegStr HKLM "${UNINST_KEY}" "DisplayName" "GridLock"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${UNINST_KEY}" "Publisher" "HighImArtist"
  WriteRegStr HKLM "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\gridlock.exe"
  WriteRegStr HKLM "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${UNINST_KEY}" "URLInfoAbout" "https://github.com/HighImArtist/GridLock"
  WriteRegStr HKLM "${UNINST_KEY}" "UninstallString" '"$INSTDIR\${UNINSTALLER}"'
  WriteRegStr HKLM "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\${UNINSTALLER}" /S'
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${UNINST_KEY}" "NoRepair" 1
  WriteRegDWORD HKLM "${UNINST_KEY}" "EstimatedSize" 30000
SectionEnd

; Keeps ProgramData\GridLock (restore points, tunnels): restore everything
; from inside GridLock before removing it if you want your old settings back.
Section "Uninstall"
  !insertmacro WaitForGridLockClosed "Un"
  nsExec::Exec '"$SYSDIR\sc.exe" stop GridLockSvc'
  Pop $0
  Sleep 1500
  IfFileExists "$INSTDIR\gridlock-svc.exe" 0 +3
    nsExec::Exec '"$INSTDIR\gridlock-svc.exe" uninstall'
    Pop $0

  Delete "$INSTDIR\gridlock.exe"
  Delete "$INSTDIR\gridlock-helper.exe"
  Delete "$INSTDIR\gridlock-svc.exe"
  Delete "$INSTDIR\PresentMon-x64.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD-PARTY-NOTICES.txt"
  Delete "$INSTDIR\${UNINSTALLER}"
  RMDir "$INSTDIR"

  SetShellVarContext all
  Delete "$SMPROGRAMS\GridLock.lnk"
  Delete "$DESKTOP\GridLock.lnk"
  DeleteRegKey HKLM "${UNINST_KEY}"
SectionEnd
