; NSIS Installer Script for Draftback (Windows)
; Invoke via:
;   makensis.exe /DVERSION=0.1.0 /DARCH=arm64 /DSOURCE_DIR=dist\stage /DOUTFILE=dist\Draftback-v0.1.0-windows-arm64-setup.exe scripts\installer\draftback.nsi

Unicode True
!include "MUI2.nsh"

!ifndef VERSION
  !define VERSION "0.1.0"
!endif
!ifndef ARCH
  !define ARCH "x64"
!endif
!ifndef SOURCE_DIR
  !define SOURCE_DIR "..\..\dist\stage"
!endif
!ifndef OUTFILE
  !define OUTFILE "..\..\dist\Draftback-v${VERSION}-windows-${ARCH}-setup.exe"
!endif

Name "Draftback ${VERSION}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\Draftback"
InstallDirRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "InstallLocation"
RequestExecutionLevel user

; Branded Icons & Bitmaps
!define MUI_ICON "..\..\crates\app\icons\icon.ico"
!define MUI_UNICON "..\..\crates\app\icons\icon.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "welcome-sidebar.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "welcome-sidebar.bmp"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_RIGHT
!define MUI_HEADERIMAGE_BITMAP "header-banner.bmp"
!define MUI_HEADERIMAGE_UNBITMAP "header-banner.bmp"

!define MUI_ABORTWARNING

; Welcome Page copy
!define MUI_WELCOMEPAGE_TITLE "Welcome to Draftback ${VERSION}"
!define MUI_WELCOMEPAGE_TEXT "Offline-first, open-source draft recovery for Windows.$\r$\n$\r$\nEvery keystroke and text snapshot stays 100% encrypted on your device. Press Ctrl+Shift+D anytime to search and recover unsaved text.$\r$\n$\r$\nInstall location: %LOCALAPPDATA%\Programs\Draftback"

; Finish Page launch checkbox
!define MUI_FINISHPAGE_RUN "$INSTDIR\draftback-daemon.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Launch Draftback now (runs in System Tray)"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Section "Draftback" SecMain
  SectionIn RO

  ; Stop any running instances before replacing binaries.
  nsExec::ExecToLog 'taskkill /IM draftback-ui.exe /F'
  nsExec::ExecToLog 'taskkill /IM draftback-daemon.exe /F'
  Sleep 400

  SetOutPath "$INSTDIR"
  File "${SOURCE_DIR}\draftback-daemon.exe"
  File "${SOURCE_DIR}\draftback-ui.exe"
  File "${SOURCE_DIR}\draftback.exe"
  File "${SOURCE_DIR}\LICENSE"
  File "${SOURCE_DIR}\README.md"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Start Menu shortcuts
  CreateDirectory "$SMPROGRAMS\Draftback"
  CreateShortCut "$SMPROGRAMS\Draftback\Draftback.lnk" "$INSTDIR\draftback-ui.exe" "" "$INSTDIR\draftback-ui.exe" 0
  CreateShortCut "$SMPROGRAMS\Draftback\Draftback Daemon.lnk" "$INSTDIR\draftback-daemon.exe" "" "$INSTDIR\draftback-daemon.exe" 0
  CreateShortCut "$SMPROGRAMS\Draftback\Uninstall Draftback.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\Uninstall.exe" 0

  ; Add/Remove Programs registration
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "DisplayName" "Draftback"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "DisplayIcon" "$INSTDIR\draftback-ui.exe,0"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "Publisher" "Draftback"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "NoRepair" 1

  ; In silent /S installs/updates, Finish page is skipped so launch daemon here.
  IfSilent 0 +2
    Exec '"$INSTDIR\draftback-daemon.exe"'
SectionEnd

Section "Uninstall"
  nsExec::ExecToLog 'taskkill /IM draftback-ui.exe /F'
  nsExec::ExecToLog 'taskkill /IM draftback-daemon.exe /F'
  Sleep 400

  ; Remove startup entries & elevated Scheduled Task if present.
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Draftback"
  nsExec::ExecToLog 'schtasks /Delete /TN DraftbackDaemon /F'

  Delete "$INSTDIR\draftback-daemon.exe"
  Delete "$INSTDIR\draftback-ui.exe"
  Delete "$INSTDIR\draftback.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  ; Remove local encrypted vault & settings
  RMDir /r "$LOCALAPPDATA\com.draftback.draftback"

  Delete "$SMPROGRAMS\Draftback\Draftback.lnk"
  Delete "$SMPROGRAMS\Draftback\Draftback Daemon.lnk"
  Delete "$SMPROGRAMS\Draftback\Uninstall Draftback.lnk"
  RMDir "$SMPROGRAMS\Draftback"

  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback"
SectionEnd
