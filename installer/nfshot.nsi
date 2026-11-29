; NFShot installer (NSIS). Build with build-installer.ps1, or:
;   makensis /DVERSION=0.2.0 /DEXE=<path\to\nfshot.exe> installer\nfshot.nsi
; Installs per-user into %LOCALAPPDATA%\NFShot, the same place as v0.1.0, and replaces
; it in place. Screenshots (Documents\NFShot) and settings are never touched.

Unicode true
!include "MUI2.nsh"

!ifndef VERSION
  !define VERSION "0.2.0"
!endif
!ifndef EXE
  !error "Pass /DEXE=<path to nfshot.exe>"
!endif
!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\NFShot"
!define RUN_KEY "Software\Microsoft\Windows\CurrentVersion\Run"

Name "NFShot"
OutFile "..\dist\NFShot_${VERSION}_x64-setup.exe"
InstallDir "$LOCALAPPDATA\NFShot"
RequestExecutionLevel user
SetCompressor /SOLID lzma
BrandingText "NFShot ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "NFShot"
VIAddVersionKey "FileDescription" "NFShot installer"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "NFShot"

!define MUI_ICON "..\assets\icon.ico"
!define MUI_UNICON "..\assets\icon.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\nfshot.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Start NFShot"

!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Section "Install"
  ; Close any running NFShot (v0.1.0 or newer) so its files can be replaced.
  nsExec::Exec 'taskkill /F /IM nfshot.exe'
  Sleep 800

  SetOutPath "$INSTDIR"
  File "/oname=nfshot.exe" "${EXE}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; Same shortcut names as v0.1.0, so they're updated rather than duplicated.
  CreateShortcut "$SMPROGRAMS\NFShot.lnk" "$INSTDIR\nfshot.exe" "" "$INSTDIR\nfshot.exe" 0
  IfFileExists "$DESKTOP\NFShot.lnk" 0 +2
    CreateShortcut "$DESKTOP\NFShot.lnk" "$INSTDIR\nfshot.exe" "" "$INSTDIR\nfshot.exe" 0

  ; Apps & features entry (same key as v0.1.0).
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayName" "NFShot"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINST_KEY}" "Publisher" "NFShot"
  WriteRegStr HKCU "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\nfshot.exe"
  WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINST_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "NoRepair" 1
  WriteRegDWORD HKCU "${UNINST_KEY}" "EstimatedSize" 6500

  ; If Start with Windows was on, point it at this copy.
  ReadRegStr $0 HKCU "${RUN_KEY}" "NFShot"
  StrCmp $0 "" +2
    WriteRegStr HKCU "${RUN_KEY}" "NFShot" '"$INSTDIR\nfshot.exe" --autostart'

  ; v0.1.0's WebView2 cache isn't used anymore.
  RMDir /r "$LOCALAPPDATA\com.nfshot.app\EBWebView"
SectionEnd

Section "Uninstall"
  nsExec::Exec 'taskkill /F /IM nfshot.exe'
  Sleep 800
  Delete "$INSTDIR\nfshot.exe"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\NFShot.lnk"
  Delete "$DESKTOP\NFShot.lnk"
  DeleteRegValue HKCU "${RUN_KEY}" "NFShot"
  DeleteRegKey HKCU "${UNINST_KEY}"
  ; Thumbnails and temporary files. Your screenshots (Documents\NFShot) and
  ; settings (%APPDATA%\com.nfshot.app) are kept.
  RMDir /r "$LOCALAPPDATA\com.nfshot.app"
SectionEnd
