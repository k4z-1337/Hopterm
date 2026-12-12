; Compiled by windows_installer.py. Both variants share the exact file manifest.
Unicode True
RequestExecutionLevel user
ManifestDPIAware True
CRCCheck force
SetCompressor /SOLID lzma
AllowSkipFiles off
Name "HopTerm"
BrandingText "HopTerm ${VERSION}"
VIProductVersion "${NUMERIC_VERSION}"
VIAddVersionKey "ProductName" "HopTerm"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "HopTerm Setup"
VIAddVersionKey "LegalCopyright" "HopTerm contributors"

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "payload.nsh"

!ifdef SMOKE
  OutFile "test-setup.exe"
  !define DESTINATION "$EXEDIR\HopTerm Test"
!else
  OutFile "HopTerm-installer.exe"
  !define DESTINATION "$LOCALAPPDATA\Programs\HopTerm"
  !define REGKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\HopTerm"
!endif
InstallDir "${DESTINATION}"
!define MARKER "$INSTDIR\HopTerm.install"

!ifdef APP_ICON
  !define MUI_ICON "hopterm.ico"
  !define MUI_UNICON "hopterm.ico"
!endif
!define MUI_ABORTWARNING
!define MUI_WELCOMEPAGE_TITLE "Install HopTerm ${VERSION}"
!define MUI_WELCOMEPAGE_TEXT "Setup installs HopTerm and hopterm-mcp for your Windows account in:$\r$\n$\r$\n$INSTDIR$\r$\n$\r$\nExplorer gets an Open in HopTerm shortcut for the desktop and folders. You can remove it in Settings.$\r$\n$\r$\nClose both programs before continuing. Existing installations are updated in place. Saved sessions and settings are kept."
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

; Check both executables before touching either on upgrade or uninstall.
!macro CheckWritable NAME
  ${If} ${FileExists} "$INSTDIR\${NAME}"
    ClearErrors
    FileOpen $0 "$INSTDIR\${NAME}" a
    ${If} ${Errors}
      MessageBox MB_ICONSTOP|MB_OK "Close HopTerm and hopterm-mcp, then try again." /SD IDOK
      SetErrorLevel 2
      Abort
    ${EndIf}
    FileClose $0
  ${EndIf}
!macroend

Function .onInit
  ; This product has one fixed per-user location, even if /D was passed.
  StrCpy $INSTDIR "${DESTINATION}"
  ReadINIStr $0 "${MARKER}" "HopTerm" "Owner"
  ${If} $0 != "io.github.mclol0.hopterm"
    ${If} ${FileExists} "$INSTDIR\*.*"
      MessageBox MB_ICONSTOP|MB_OK "The HopTerm folder already contains an unrecognized installation. Move that folder aside, then try again." /SD IDOK
      SetErrorLevel 3
      Abort
    ${EndIf}
  ${EndIf}
  !insertmacro CheckWritable "hopterm.exe"
  !insertmacro CheckWritable "hopterm-mcp.exe"
FunctionEnd

Section "HopTerm"
  SetOverwrite on
  SetOutPath "$INSTDIR"
  ClearErrors
  WriteINIStr "${MARKER}" "HopTerm" "Owner" "io.github.mclol0.hopterm"
  IfErrors failed
  !insertmacro InstallPayload
  SetOutPath "$INSTDIR"
  ClearErrors
  WriteUninstaller "$INSTDIR\Uninstall.exe"
  WriteINIStr "${MARKER}" "HopTerm" "Version" "${VERSION}"
  IfErrors failed
  !ifndef SMOKE
    SetShellVarContext current
    SetRegView 64
    CreateShortCut "$SMPROGRAMS\HopTerm.lnk" "$INSTDIR\hopterm.exe"
    WriteRegStr HKCU "${REGKEY}" "DisplayName" "HopTerm"
    WriteRegStr HKCU "${REGKEY}" "DisplayVersion" "${VERSION}"
    WriteRegStr HKCU "${REGKEY}" "Publisher" "HopTerm contributors"
    WriteRegStr HKCU "${REGKEY}" "InstallLocation" "$INSTDIR"
    WriteRegStr HKCU "${REGKEY}" "DisplayIcon" "$INSTDIR\hopterm.exe"
    WriteRegStr HKCU "${REGKEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
    WriteRegStr HKCU "${REGKEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
    WriteRegDWORD HKCU "${REGKEY}" "NoModify" 1
    WriteRegDWORD HKCU "${REGKEY}" "NoRepair" 1
    IfErrors failed
    ; The app and portable Settings share one per-user registry transaction.
    ; Menu failure must not discard a working installation.
    ClearErrors
    StrCpy $1 1
    ExecWait '"$INSTDIR\hopterm.exe" --install-context-menu' $1
    ${If} ${Errors}
    ${OrIf} $1 != 0
      MessageBox MB_ICONEXCLAMATION|MB_OK "HopTerm installed, but Windows could not add Open in HopTerm. Check File Explorer in HopTerm Settings." /SD IDOK
    ${EndIf}
    ClearErrors
  !endif
  Goto done
failed:
  MessageBox MB_ICONSTOP|MB_OK "Setup could not finish. Check folder permissions and free disk space, then run setup again." /SD IDOK
  SetErrorLevel 4
  Abort
done:
SectionEnd

Function un.onInit
  !ifndef SMOKE
    StrCpy $INSTDIR "${DESTINATION}"
  !endif
  ReadINIStr $0 "${MARKER}" "HopTerm" "Owner"
  ${If} $0 != "io.github.mclol0.hopterm"
    MessageBox MB_ICONSTOP|MB_OK "The HopTerm installation could not be verified. No files were removed." /SD IDOK
    SetErrorLevel 3
    Abort
  ${EndIf}
  !insertmacro CheckWritable "hopterm.exe"
  !insertmacro CheckWritable "hopterm-mcp.exe"
FunctionEnd

Section "Uninstall"
  SetOutPath "$TEMP"
  !ifndef SMOKE
    ; Never remove verbs owned by a portable copy or a different application.
    ${If} ${FileExists} "$INSTDIR\hopterm.exe"
      ClearErrors
      StrCpy $1 1
      ExecWait '"$INSTDIR\hopterm.exe" --remove-context-menu' $1
      ${If} ${Errors}
      ${OrIf} $1 != 0
        MessageBox MB_ICONEXCLAMATION|MB_OK "Windows could not remove the Explorer shortcut. HopTerm will still be uninstalled. Reinstall HopTerm to repair the shortcut." /SD IDOK
      ${EndIf}
    ${EndIf}
  !endif
  ClearErrors
  !insertmacro RemovePayload
  ${If} ${Errors}
    MessageBox MB_ICONSTOP|MB_OK "Some HopTerm files are in use. Close HopTerm and hopterm-mcp, then try again." /SD IDOK
    SetErrorLevel 5
    Abort
  ${EndIf}
  !ifndef SMOKE
    SetShellVarContext current
    SetRegView 64
    Delete "$SMPROGRAMS\HopTerm.lnk"
    DeleteRegKey HKCU "${REGKEY}"
  !endif
  Delete "${MARKER}"
  Delete "$INSTDIR\Uninstall.exe"
  ; Non-empty directories belong to the user.
  RMDir "$INSTDIR\design"
  RMDir "$INSTDIR\docs"
  RMDir "$INSTDIR"
SectionEnd
