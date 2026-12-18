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

!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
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
  CreateShortCut "$SMPROGRAMS\Draftback\Uninstall Draftback.lnk" "$INSTDIR\Uninstall.exe"

  ; Add/Remove Programs registration
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "DisplayName" "Draftback"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "Publisher" "Draftback"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback" "NoRepair" 1

  ; Start background daemon after install/update.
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

  Delete "$SMPROGRAMS\Draftback\Draftback.lnk"
  Delete "$SMPROGRAMS\Draftback\Draftback Daemon.lnk"
  Delete "$SMPROGRAMS\Draftback\Uninstall Draftback.lnk"
  RMDir "$SMPROGRAMS\Draftback"

  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\Draftback"
SectionEnd
