; Installs Snapich for the current user, without administrator rights.
; Usage: makensis -DVERSION=0.1.0 -DEXE=path\to\snapich.exe -DOUT=snapich-setup.exe snapich.nsi
Target amd64-unicode
!include MUI2.nsh
!include LogicLib.nsh

Name "Snapich"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\Snapich"
InstallDirRegKey HKCU "Software\Snapich" "InstallDir"
RequestExecutionLevel user
SetCompressor /SOLID lzma
ManifestDPIAware true

VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "Snapich"
VIAddVersionKey FileDescription "Snapich setup"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey LegalCopyright "MIT License"

!define UNINSTALL "Software\Microsoft\Windows\CurrentVersion\Uninstall\Snapich"
!define RUN "Software\Microsoft\Windows\CurrentVersion\Run"
!define MUI_ICON "..\assets\snapich.ico"
!define MUI_UNICON "..\assets\snapich.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\snapich.exe"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Asks a running Snapich to quit, which lets it finish saving, and waits up to fifteen seconds.
!macro CloseSnapich
  StrCpy $1 0
  ${Do}
    FindWindow $0 "SnapichWindow"
    ${If} $0 == 0
    ${OrIf} $1 >= 75
      ${ExitDo}
    ${EndIf}
    SendMessage $0 ${WM_CLOSE} 0 0 /TIMEOUT=1000
    Sleep 200
    IntOp $1 $1 + 1
  ${Loop}
  Sleep 300
!macroend

Section "Install"
  !insertmacro CloseSnapich
  SetOutPath "$INSTDIR"
  File "/oname=snapich.exe" "${EXE}"
  File "/oname=LICENSE.txt" "..\LICENSE"
  File "..\THIRD-PARTY.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\Snapich.lnk" "$INSTDIR\snapich.exe"
  WriteRegStr HKCU "Software\Snapich" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayName" "Snapich"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL}" "Publisher" "Snapich contributors"
  WriteRegStr HKCU "${UNINSTALL}" "DisplayIcon" "$INSTDIR\snapich.exe"
  WriteRegStr HKCU "${UNINSTALL}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  !insertmacro CloseSnapich
  Delete "$INSTDIR\snapich.exe"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\THIRD-PARTY.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\Snapich.lnk"
  ; Settings go. Captures are the user's files and always stay.
  Delete "$APPDATA\Snapich\settings.txt"
  RMDir "$APPDATA\Snapich"
  ; Leave the startup entry alone if it belongs to a portable copy somewhere else.
  ReadRegStr $0 HKCU "${RUN}" "Snapich"
  ${If} $0 == '"$INSTDIR\snapich.exe" --background'
    DeleteRegValue HKCU "${RUN}" "Snapich"
  ${EndIf}
  DeleteRegKey HKCU "${UNINSTALL}"
  DeleteRegKey HKCU "Software\Snapich"
SectionEnd
