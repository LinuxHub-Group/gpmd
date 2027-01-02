; NSIS Installer Script for mdview
;
; Usage (from repo root):
;   makensis \
;     -DVERSION=0.3.1 \
;     -DVI_VERSION=0.3.1.0 \
;     -DAPP_EXE="C:\path\to\mdview.exe" \
;     -DOUTPUT_FILE="C:\path\to\mdview-windows-x86_64-setup.exe" \
;     packaging\windows\mdview.nsi

Unicode True
ManifestDPIAware true
SetCompressor /SOLID lzma

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"

; ------------------------------------------------------------------------------
; Build-time defines (overridable via -DNAME=value)
; ------------------------------------------------------------------------------
!ifndef APP_NAME
  !define APP_NAME "mdview"
!endif

!ifndef APP_PUBLISHER
  !define APP_PUBLISHER "Xakura"
!endif

!ifndef APP_URL
  !define APP_URL "https://github.com/LinuxHub-Group/gpmd"
!endif

!ifndef APP_DESCRIPTION
  !define APP_DESCRIPTION "Lightweight, read-only, Zed-styled Markdown viewer"
!endif

!ifndef VERSION
  !define VERSION "0.5.1"
!endif

; Windows PE version info requires strictly numeric X.X.X.X format.
!ifndef VI_VERSION
  !define VI_VERSION "0.5.1.0"
!endif

; Relative to packaging/windows/ when not overridden with absolute paths.
!ifndef REPO_ROOT
  !define REPO_ROOT "..\.."
!endif

!ifndef APP_EXE
  !define APP_EXE "${REPO_ROOT}\target\x86_64-pc-windows-msvc\release\mdview.exe"
!endif

!ifndef APP_ICON
  !define APP_ICON "${REPO_ROOT}\assets\icon.ico"
!endif

!ifndef APP_LICENSE
  !define APP_LICENSE "${REPO_ROOT}\LICENSE"
!endif

!ifndef APP_README
  !define APP_README "${REPO_ROOT}\README.md"
!endif

!ifndef OUTPUT_FILE
  !define OUTPUT_FILE "${REPO_ROOT}\dist\mdview-windows-x86_64-setup.exe"
!endif

!define REG_UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define PROGID "mdview.Markdown"
!define APP_REG_KEY "Software\Classes\Applications\mdview.exe"
!define CAPABILITIES_KEY "Software\${APP_NAME}\Capabilities"
!define BACKUP_EXT_KEY "Software\${APP_NAME}\BackupFileAssoc"
!define START_MENU_DIR "$SMPROGRAMS\${APP_NAME}"

; ------------------------------------------------------------------------------
; General installer configuration
; ------------------------------------------------------------------------------
Name "${APP_NAME} ${VERSION}"
OutFile "${OUTPUT_FILE}"
InstallDir "$PROGRAMFILES64\${APP_NAME}"
InstallDirRegKey HKLM "${REG_UNINSTALL_KEY}" "InstallLocation"
RequestExecutionLevel admin
ShowInstDetails show
ShowUnInstDetails show

BrandingText "${APP_NAME} ${VERSION}"

; File version metadata embedded in the setup executable.
VIProductVersion "${VI_VERSION}"
VIFileVersion "${VI_VERSION}"
VIAddVersionKey "ProductName" "${APP_NAME}"
VIAddVersionKey "CompanyName" "${APP_PUBLISHER}"
VIAddVersionKey "FileDescription" "${APP_NAME} Setup - ${APP_DESCRIPTION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Copyright (c) 2026 ${APP_PUBLISHER}"

; ------------------------------------------------------------------------------
; Modern UI configuration
; ------------------------------------------------------------------------------
!define MUI_ICON "${APP_ICON}"
!define MUI_UNICON "${APP_ICON}"
!define MUI_ABORTWARNING

!define MUI_WELCOMEPAGE_TITLE "Welcome to ${APP_NAME} ${VERSION} Setup"
!define MUI_WELCOMEPAGE_TEXT "This wizard will install ${APP_NAME} on your computer.$\r$\n$\r$\n${APP_DESCRIPTION}.$\r$\n$\r$\nClick Next to continue."

!define MUI_FINISHPAGE_RUN "$INSTDIR\mdview.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ${APP_NAME}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "${APP_LICENSE}"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

; ------------------------------------------------------------------------------
; Installer helper functions
; ------------------------------------------------------------------------------
Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP|MB_OK "${APP_NAME} requires a 64-bit version of Windows."
    Abort
  ${EndIf}
  SetRegView 64
  SetShellVarContext all
FunctionEnd

Function un.onInit
  SetRegView 64
  SetShellVarContext all
FunctionEnd

; ------------------------------------------------------------------------------
; Helper macros for file associations
; ------------------------------------------------------------------------------
!macro RegisterProgId
  WriteRegStr HKLM "Software\Classes\${PROGID}" "" "Markdown Document"
  WriteRegStr HKLM "Software\Classes\${PROGID}\DefaultIcon" "" "$INSTDIR\icon.ico,0"
  WriteRegStr HKLM "Software\Classes\${PROGID}\shell\open\command" "" "$\"$INSTDIR\mdview.exe$\" $\"%1$\""
!macroend

!macro RegisterOpenWithExt EXT
  WriteRegStr HKLM "Software\Classes\${EXT}\OpenWithProgids" "${PROGID}" ""
!macroend

!macro RegisterContextMenuExt EXT
  WriteRegStr HKLM "Software\Classes\SystemFileAssociations\${EXT}\shell\OpenWithMdview" "" "Open with ${APP_NAME}"
  WriteRegStr HKLM "Software\Classes\SystemFileAssociations\${EXT}\shell\OpenWithMdview" "Icon" "$INSTDIR\icon.ico"
  WriteRegStr HKLM "Software\Classes\SystemFileAssociations\${EXT}\shell\OpenWithMdview\command" "" "$\"$INSTDIR\mdview.exe$\" $\"%1$\""
!macroend

!macro UnregisterContextMenuExt EXT
  DeleteRegKey HKLM "Software\Classes\SystemFileAssociations\${EXT}\shell\OpenWithMdview"
  DeleteRegKey /ifempty HKLM "Software\Classes\SystemFileAssociations\${EXT}\shell"
  DeleteRegKey /ifempty HKLM "Software\Classes\SystemFileAssociations\${EXT}"
!macroend

!macro SetDefaultAssocExt EXT
  ReadRegStr $0 HKLM "Software\Classes\${EXT}" ""
  ${If} $0 != "${PROGID}"
    ${If} $0 != ""
      WriteRegStr HKLM "${BACKUP_EXT_KEY}" "${EXT}" "$0"
    ${Else}
      DeleteRegValue HKLM "${BACKUP_EXT_KEY}" "${EXT}"
    ${EndIf}
    WriteRegStr HKLM "Software\Classes\${EXT}" "" "${PROGID}"
  ${EndIf}
!macroend

!macro RestoreDefaultAssocExt EXT
  ReadRegStr $0 HKLM "Software\Classes\${EXT}" ""
  ${If} $0 == "${PROGID}"
    ReadRegStr $1 HKLM "${BACKUP_EXT_KEY}" "${EXT}"
    ${If} $1 != ""
      WriteRegStr HKLM "Software\Classes\${EXT}" "" "$1"
    ${Else}
      DeleteRegValue HKLM "Software\Classes\${EXT}" ""
    ${EndIf}
  ${EndIf}
  DeleteRegValue HKLM "${BACKUP_EXT_KEY}" "${EXT}"
!macroend

!macro RefreshShellAssociations
  ; SHCNE_ASSOCCHANGED = 0x08000000, SHCNF_IDLIST = 0
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

; ------------------------------------------------------------------------------
; Sections
; ------------------------------------------------------------------------------
Section "${APP_NAME} (required)" SecMain
  SectionIn RO

  SetOutPath "$INSTDIR"
  File "/oname=mdview.exe" "${APP_EXE}"
  File "/oname=icon.ico" "${APP_ICON}"
  File "/oname=LICENSE" "${APP_LICENSE}"
  File "/oname=README.md" "${APP_README}"

  ; Start Menu shortcut
  CreateDirectory "${START_MENU_DIR}"
  CreateShortcut "${START_MENU_DIR}\${APP_NAME}.lnk" "$INSTDIR\mdview.exe" "" "$INSTDIR\icon.ico" 0
  CreateShortcut "${START_MENU_DIR}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\uninstall.exe" "" "$INSTDIR\icon.ico" 0

  ; Write uninstaller
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; Add/Remove Programs registration
  WriteRegStr HKLM "${REG_UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKLM "${REG_UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKLM "${REG_UNINSTALL_KEY}" "Publisher" "${APP_PUBLISHER}"
  WriteRegStr HKLM "${REG_UNINSTALL_KEY}" "URLInfoAbout" "${APP_URL}"
  WriteRegStr HKLM "${REG_UNINSTALL_KEY}" "HelpLink" "${APP_URL}"
  WriteRegStr HKLM "${REG_UNINSTALL_KEY}" "Comments" "${APP_DESCRIPTION}"
  WriteRegStr HKLM "${REG_UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKLM "${REG_UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKLM "${REG_UNINSTALL_KEY}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
  WriteRegStr HKLM "${REG_UNINSTALL_KEY}" "QuietUninstallString" "$\"$INSTDIR\uninstall.exe$\" /S"
  WriteRegDWORD HKLM "${REG_UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKLM "${REG_UNINSTALL_KEY}" "NoRepair" 1

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKLM "${REG_UNINSTALL_KEY}" "EstimatedSize" "$0"
SectionEnd

Section /o "Desktop Shortcut" SecDesktop
  CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\mdview.exe" "" "$INSTDIR\icon.ico" 0
SectionEnd

Section "Add to 'Open with' menu for Markdown files" SecOpenWith
  !insertmacro RegisterProgId

  WriteRegStr HKLM "${APP_REG_KEY}" "FriendlyAppName" "${APP_NAME}"
  WriteRegStr HKLM "${APP_REG_KEY}\DefaultIcon" "" "$INSTDIR\icon.ico,0"
  WriteRegStr HKLM "${APP_REG_KEY}\shell\open\command" "" "$\"$INSTDIR\mdview.exe$\" $\"%1$\""
  WriteRegStr HKLM "${APP_REG_KEY}\SupportedTypes" ".md" ""
  WriteRegStr HKLM "${APP_REG_KEY}\SupportedTypes" ".markdown" ""
  WriteRegStr HKLM "${APP_REG_KEY}\SupportedTypes" ".mdown" ""
  WriteRegStr HKLM "${APP_REG_KEY}\SupportedTypes" ".mkd" ""

  !insertmacro RegisterOpenWithExt ".md"
  !insertmacro RegisterOpenWithExt ".markdown"
  !insertmacro RegisterOpenWithExt ".mdown"
  !insertmacro RegisterOpenWithExt ".mkd"

  ; Windows 10/11 Default Apps registration (Settings -> Default apps)
  WriteRegStr HKLM "${CAPABILITIES_KEY}" "ApplicationName" "${APP_NAME}"
  WriteRegStr HKLM "${CAPABILITIES_KEY}" "ApplicationDescription" "${APP_DESCRIPTION}"
  WriteRegStr HKLM "${CAPABILITIES_KEY}" "ApplicationIcon" "$INSTDIR\icon.ico,0"
  WriteRegStr HKLM "${CAPABILITIES_KEY}\FileAssociations" ".md" "${PROGID}"
  WriteRegStr HKLM "${CAPABILITIES_KEY}\FileAssociations" ".markdown" "${PROGID}"
  WriteRegStr HKLM "${CAPABILITIES_KEY}\FileAssociations" ".mdown" "${PROGID}"
  WriteRegStr HKLM "${CAPABILITIES_KEY}\FileAssociations" ".mkd" "${PROGID}"
  WriteRegStr HKLM "Software\RegisteredApplications" "${APP_NAME}" "${CAPABILITIES_KEY}"

  !insertmacro RefreshShellAssociations
SectionEnd

Section "Add 'Open with ${APP_NAME}' to context menu" SecContextMenu
  !insertmacro RegisterContextMenuExt ".md"
  !insertmacro RegisterContextMenuExt ".markdown"
  !insertmacro RegisterContextMenuExt ".mdown"
  !insertmacro RegisterContextMenuExt ".mkd"

  !insertmacro RefreshShellAssociations
SectionEnd

Section /o "Set as default viewer for .md and .markdown files" SecFileAssoc
  !insertmacro RegisterProgId
  !insertmacro SetDefaultAssocExt ".md"
  !insertmacro SetDefaultAssocExt ".markdown"
  !insertmacro RefreshShellAssociations
SectionEnd

; ------------------------------------------------------------------------------
; Component descriptions
; ------------------------------------------------------------------------------
!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecMain} "Install ${APP_NAME}, Start Menu shortcut, and uninstaller."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecDesktop} "Create a shortcut to ${APP_NAME} on the Desktop."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecOpenWith} "Register ${APP_NAME} in 'Open with' and Windows Settings -> Default apps for .md, .markdown, .mdown, and .mkd files without changing your default editor."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecContextMenu} "Add an 'Open with ${APP_NAME}' action directly to the Windows Explorer right-click menu for .md, .markdown, .mdown, and .mkd files."
  !insertmacro MUI_DESCRIPTION_TEXT ${SecFileAssoc} "Make ${APP_NAME} the default application for opening .md and .markdown files. Previous associations are restored on uninstall."
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; ------------------------------------------------------------------------------
; Uninstaller
; ------------------------------------------------------------------------------
Section "Uninstall"
  ; Remove shortcuts
  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "${START_MENU_DIR}\${APP_NAME}.lnk"
  Delete "${START_MENU_DIR}\Uninstall ${APP_NAME}.lnk"
  RMDir "${START_MENU_DIR}"

  ; Remove Windows 10/11 Default Apps registration
  DeleteRegValue HKLM "Software\RegisteredApplications" "${APP_NAME}"
  DeleteRegKey HKLM "${CAPABILITIES_KEY}"

  ; Restore previous default associations if mdview was set as default
  !insertmacro RestoreDefaultAssocExt ".md"
  !insertmacro RestoreDefaultAssocExt ".markdown"
  DeleteRegKey HKLM "${BACKUP_EXT_KEY}"
  DeleteRegKey /ifempty HKLM "Software\${APP_NAME}"

  ; Remove Windows Explorer right-click context menu entries
  !insertmacro UnregisterContextMenuExt ".md"
  !insertmacro UnregisterContextMenuExt ".markdown"
  !insertmacro UnregisterContextMenuExt ".mdown"
  !insertmacro UnregisterContextMenuExt ".mkd"

  ; Remove OpenWith and ProgID entries
  DeleteRegValue HKLM "Software\Classes\.md\OpenWithProgids" "${PROGID}"
  DeleteRegValue HKLM "Software\Classes\.markdown\OpenWithProgids" "${PROGID}"
  DeleteRegValue HKLM "Software\Classes\.mdown\OpenWithProgids" "${PROGID}"
  DeleteRegValue HKLM "Software\Classes\.mkd\OpenWithProgids" "${PROGID}"
  DeleteRegKey HKLM "${APP_REG_KEY}"
  DeleteRegKey HKLM "Software\Classes\${PROGID}"

  ; Remove Add/Remove Programs entry
  DeleteRegKey HKLM "${REG_UNINSTALL_KEY}"

  ; Remove installed files and directory
  SetOutPath "$TEMP"
  Delete "$INSTDIR\mdview.exe"
  Delete "$INSTDIR\icon.ico"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"

  !insertmacro RefreshShellAssociations
SectionEnd
