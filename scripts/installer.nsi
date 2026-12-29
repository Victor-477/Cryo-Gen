; The Windows installer of the Cryo Engine (NSIS 3). scripts/package.sh calls it:
;
;   makensis -DVERSION=1.0.0 -DNUMBERS=1.0.0.0 -DFILES=folder -DOUT=setup.exe scripts/installer.nsi
;
; It installs for one person, without asking for an administrator, and can be run without
; questions: setup.exe /S (and /D=C:\some\folder, last and without quotes).

Unicode true
ManifestDPIAware true
!include "MUI2.nsh"
!include "FileFunc.nsh"

!define NAME "Cryo Engine"
!define KEY "Software\CryoEngine"
!define GONE "Software\Microsoft\Windows\CurrentVersion\Uninstall\CryoEngine"

Name "${NAME}"
OutFile "${OUT}"
SetCompressor /SOLID lzma
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\Cryo Engine"
InstallDirRegKey HKCU "${KEY}" "Folder"
BrandingText "${NAME} ${VERSION}"

VIProductVersion "${NUMBERS}"
VIAddVersionKey "ProductName" "${NAME}"
VIAddVersionKey "FileDescription" "${NAME} ${VERSION} setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "GPL-3.0"

!define MUI_ICON "${FILES}\cryo.ico"
!define MUI_UNICON "${FILES}\cryo.ico"
!define MUI_ABORTWARNING
!define MUI_WELCOMEFINISHPAGE_BITMAP "${FILES}\side.bmp"
!define MUI_FINISHPAGE_RUN "$INSTDIR\cryo.exe"
; (the second box of the last page, made for a "read me", is the shortcut)
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!define MUI_FINISHPAGE_SHOWREADME_TEXT "$(DESKTOP)"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION OnTheDesktop
!define MUI_LANGDLL_REGISTRY_ROOT HKCU
!define MUI_LANGDLL_REGISTRY_KEY "${KEY}"
!define MUI_LANGDLL_REGISTRY_VALUENAME "Language"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "PortugueseBR"
!insertmacro MUI_RESERVEFILE_LANGDLL

LangString DESKTOP ${LANG_ENGLISH} "Put a shortcut on the desktop"
LangString DESKTOP ${LANG_PORTUGUESEBR} "Pôr um atalho na área de trabalho"
LangString OPENED ${LANG_ENGLISH} "The Cryo Engine is open. Close it to go on."
LangString OPENED ${LANG_PORTUGUESEBR} "A Cryo Engine está aberta. Feche-a para continuar."
LangString KEPT ${LANG_ENGLISH} "Your projects (CryoProjects) and settings (.cryo-engine) stay where they are."
LangString KEPT ${LANG_PORTUGUESEBR} "Seus projetos (CryoProjects) e configurações (.cryo-engine) ficam onde estão."

; A program that is running cannot be written over.
!macro WAIT_TO_CLOSE UN
Function ${UN}WaitToClose
  again:
  IfFileExists "$INSTDIR\cryo.exe" 0 done
  ClearErrors
  FileOpen $0 "$INSTDIR\cryo.exe" a
  IfErrors opened
  FileClose $0
  Goto done
  opened:
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(OPENED)" /SD IDCANCEL IDRETRY again
  SetErrorLevel 2
  Quit
  done:
FunctionEnd
!macroend
!insertmacro WAIT_TO_CLOSE ""
!insertmacro WAIT_TO_CLOSE "un."

Function .onInit
  !insertmacro MUI_LANGDLL_DISPLAY
FunctionEnd

Function un.onInit
  !insertmacro MUI_UNGETLANGUAGE
FunctionEnd

Function OnTheDesktop
  CreateShortcut "$DESKTOP\${NAME}.lnk" "$INSTDIR\cryo.exe"
FunctionEnd

Section "${NAME}"
  Call WaitToClose
  SetOutPath "$INSTDIR"
  File "${FILES}\cryo.exe"
  File "${FILES}\README.txt"
  File "${FILES}\LICENSE.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\cryo.exe"

  WriteRegStr HKCU "${KEY}" "Folder" "$INSTDIR"
  WriteRegStr HKCU "${GONE}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${GONE}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${GONE}" "DisplayIcon" "$INSTDIR\cryo.exe"
  WriteRegStr HKCU "${GONE}" "Publisher" "${NAME}"
  WriteRegStr HKCU "${GONE}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${GONE}" "URLInfoAbout" "https://victor-477.github.io/Cryo-Gen/"
  WriteRegStr HKCU "${GONE}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${GONE}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${GONE}" "NoModify" 1
  WriteRegDWORD HKCU "${GONE}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  WriteRegDWORD HKCU "${GONE}" "EstimatedSize" $0
SectionEnd

Section "Uninstall"
  Call un.WaitToClose
  ; only what was installed: the folder may have files of somebody
  Delete "$INSTDIR\cryo.exe"
  Delete "$INSTDIR\README.txt"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  Delete "$DESKTOP\${NAME}.lnk"
  DeleteRegKey HKCU "${GONE}"
  DeleteRegKey HKCU "${KEY}"
  DetailPrint "$(KEPT)"
SectionEnd
