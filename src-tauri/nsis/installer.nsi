; Current-user installer. Reuse Tauri's WebView2, Restart Manager and shell
; helpers, but never invoke the Tauri uninstall wizard during an upgrade.
Target {{installer_target}}
Unicode {{unicode}}
ManifestDPIAware true
ManifestDPIAwareness PerMonitorV2
RequestExecutionLevel user
SetCompressor /SOLID "{{compression}}"
SetOverwrite on
AutoCloseWindow true
{{#if signed_plugins_path}}
!addplugindir "{{signed_plugins_path}}"
{{else}}
{{#each additional_plugins_paths}}
!addplugindir "{{this}}"
{{/each}}
{{/if}}
!include MUI2.nsh
!include FileFunc.nsh
!include x64.nsh
!include WordFunc.nsh
!include "Win\COM.nsh"
!include "Win\Propkey.nsh"
!include "Win\RestartManager.nsh"
!include "FileAssociation.nsh"

!define PRODUCTNAME "{{product_name}}"
!define VERSION "{{version}}"
!define MAINBINARYNAME "{{main_binary_name}}"
!define BUNDLEID "{{bundle_id}}"
!define ARCH "{{arch}}"
!define INSTALLMODE "{{install_mode}}"
!define INSTALLWEBVIEW2MODE "{{install_webview2_mode}}"
!define MINIMUMWEBVIEW2VERSION "{{minimum_webview2_version}}"
!define WEBVIEW2INSTALLERARGS "{{webview2_installer_args}}"
!define WEBVIEW2BOOTSTRAPPERPATH "{{webview2_bootstrapper_path}}"
!define WEBVIEW2INSTALLERPATH "{{webview2_installer_path}}"
!define MANUFACTURER "{{manufacturer}}"
!define INSTALLKEY "Software\${MANUFACTURER}\${PRODUCTNAME}"
!define UNINSTALLROOT "Software\Microsoft\Windows\CurrentVersion\Uninstall"
!define UNINSTKEY "${UNINSTALLROOT}\${PRODUCTNAME}"
!define SETUPKEY "Software\${BUNDLEID}\Setup"
; electron-builder UUIDv5 for local.codexauth.switch.
!define ELECTRONID "4e864453-a024-5deb-984d-79e3d6d5915e"

Name "${PRODUCTNAME}"
OutFile "{{out_file}}"
!define DEFAULT_DIR "placeholder\${PRODUCTNAME}"
InstallDir "${DEFAULT_DIR}"
VIProductVersion "{{version_with_build}}"
VIAddVersionKey "ProductName" "${PRODUCTNAME}"
VIAddVersionKey "FileDescription" "${PRODUCTNAME}"
VIAddVersionKey "LegalCopyright" "{{copyright}}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"
!define MUI_ICON "{{installer_icon}}"
!define MUI_UNICON "{{uninstaller_icon}}"
!define MUI_LANGDLL_REGISTRY_ROOT HKCU
!define MUI_LANGDLL_REGISTRY_KEY "${INSTALLKEY}"
!define MUI_LANGDLL_REGISTRY_VALUENAME "Installer Language"
!define MUI_LANGDLL_ALWAYSSHOW
!define MUI_LANGDLL_ALLLANGUAGES
!define MUI_LANGDLL_WINDOWTITLE "CodexAuth Switch"
!define MUI_LANGDLL_INFO "选择语言并安装 / Choose language and install"
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
{{#each languages}}
!insertmacro MUI_LANGUAGE "{{this}}"
{{/each}}
!insertmacro MUI_RESERVEFILE_LANGDLL

Var PassiveMode
Var UpdateMode
Var SelectedLanguage
Var LaunchApp
Var NoShortcutMode
Var LegacyDir
Var ExistingVersionKind
!include "console.nsh"
!include "context.nsh"
!include "process.nsh"
!include "shell.nsh"

Function .onInit
  !insertmacro SetContext
  ; The destination is restored from the same key as Tauri 0.2.0–0.2.4.
  ; /D= remains available for unattended deployment.
  ${If} $INSTDIR == "${DEFAULT_DIR}"
    ReadRegStr $INSTDIR HKCU "${INSTALLKEY}" ""
    ${If} $INSTDIR == ""
      StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}"
    ${EndIf}
  ${EndIf}
  ; Referenced by Tauri's shared NSIS language files.
  StrCpy $ExistingVersionKind ""
  ${GetParameters} $R0
  ${GetOptions} $R0 "/P" $0
  ${IfNot} ${Errors}
    StrCpy $PassiveMode 1
  ${EndIf}
  ${GetOptions} $R0 "/UPDATE" $0
  ${IfNot} ${Errors}
    StrCpy $UpdateMode 1
  ${EndIf}
  ${GetOptions} $R0 "/NS" $0
  ${IfNot} ${Errors}
    StrCpy $NoShortcutMode 1
  ${EndIf}
  ${GetOptions} $R0 "/R" $0
  ${IfNot} ${Errors}
    StrCpy $LaunchApp 1
  ${EndIf}
  ${GetOptions} $R0 "/LANG=" $0
  ${If} $0 == "zh-CN"
    StrCpy $LANGUAGE ${LANG_SIMPCHINESE}
    StrCpy $SelectedLanguage "zh-CN"
  ${ElseIf} $0 == "en"
    StrCpy $LANGUAGE ${LANG_ENGLISH}
    StrCpy $SelectedLanguage "en"
  ${EndIf}
  ${IfNot} ${Silent}
  ${AndIf} $PassiveMode != 1
  ${AndIf} $UpdateMode != 1
    StrCpy $LaunchApp 1
    ${If} $SelectedLanguage == ""
      !insertmacro MUI_LANGDLL_DISPLAY
      ${If} $LANGUAGE = ${LANG_SIMPCHINESE}
        StrCpy $SelectedLanguage "zh-CN"
      ${Else}
        StrCpy $SelectedLanguage "en"
      ${EndIf}
    ${EndIf}
  ${EndIf}
  ; Skip prompts from Restart Manager when replacing our own running app.
  StrCpy $PassiveMode 1
FunctionEnd

!include "webview2.nsh"
{{#each language_files}}
!include "{{this}}"
{{/each}}
LangString LegacyBusy ${LANG_ENGLISH} "Could not upgrade the previous CodexAuth Switch installation. Close it and try again. Your accounts are preserved."
LangString LegacyBusy ${LANG_SIMPCHINESE} "旧版 CodexAuth Switch 未能升级。请退出旧版后重试，账号数据已保留。"
LangString OpenWith ${LANG_ENGLISH} "Open with CodexAuth Switch"
LangString OpenWith ${LANG_SIMPCHINESE} "使用 CodexAuth Switch 打开"

Function UpgradeElectron
  ; electron-builder removes the entire program directory. Only accept the
  ; dedicated per-user installation, never a raw registry command or a store.
  ReadRegStr $LegacyDir HKCU "Software\${ELECTRONID}" "InstallLocation"
  ${If} $LegacyDir == ""
    Return
  ${EndIf}
  ReadRegStr $0 HKCU "${UNINSTALLROOT}\${ELECTRONID}" "UninstallString"
  ${If} $0 != '"$LegacyDir\Uninstall ${PRODUCTNAME}.exe" /currentuser'
    Return
  ${EndIf}
  ${GetFileName} "$LegacyDir" $0
  ${If} $0 != "${PRODUCTNAME}"
  ${OrIfNot} ${FileExists} "$LegacyDir\${PRODUCTNAME}.exe"
  ${OrIfNot} ${FileExists} "$LegacyDir\resources\app.asar"
  ${OrIfNot} ${FileExists} "$LegacyDir\Uninstall ${PRODUCTNAME}.exe"
  ${OrIf} ${FileExists} "$LegacyDir\accounts.json"
  ${OrIf} ${FileExists} "$LegacyDir\accounts\*.*"
  ${OrIf} ${FileExists} "$LegacyDir\*.codexauth"
  ${OrIf} ${FileExists} "$LegacyDir\${MAINBINARYNAME}.exe"
    Return
  ${EndIf}
  !insertmacro CheckIfAppIsRunning "$LegacyDir\${PRODUCTNAME}.exe" "${PRODUCTNAME}"
  InitPluginsDir
  ClearErrors
  CopyFiles /SILENT "$LegacyDir\Uninstall ${PRODUCTNAME}.exe" "$PLUGINSDIR\legacy.exe"
  IfErrors failed
  ExecWait '"$PLUGINSDIR\legacy.exe" /S /KEEP_APP_DATA /currentuser --updated _?=$LegacyDir' $0
  IfErrors failed
  ${If} $0 != 0
  ${OrIf} ${FileExists} "$LegacyDir\${PRODUCTNAME}.exe"
    failed:
    Abort "$(LegacyBusy)"
  ${EndIf}
FunctionEnd

Section Install
  Call UpgradeElectron
  SetOutPath "$INSTDIR"
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  File "{{main_binary_path}}"
  {{#each resources_dirs}}
  CreateDirectory "$INSTDIR\\{{this}}"
  {{/each}}
  {{#each resources}}
  File "/oname={{this.[1]}}" "{{no-escape @key}}"
  {{/each}}
  WriteUninstaller "$INSTDIR\uninstall.exe"
  WriteRegStr HKCU "${INSTALLKEY}" "" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTKEY}" "MainBinaryName" "${MAINBINARYNAME}.exe"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayName" "${PRODUCTNAME}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTKEY}" "Publisher" "${MANUFACTURER}"
  WriteRegStr HKCU "${UNINSTKEY}" "DisplayIcon" '"$INSTDIR\${MAINBINARYNAME}.exe"'
  WriteRegStr HKCU "${UNINSTKEY}" "InstallLocation" '"$INSTDIR"'
  WriteRegStr HKCU "${UNINSTKEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTKEY}" "EstimatedSize" {{estimated_size}}
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTKEY}" "NoRepair" 1
  ${If} $NoShortcutMode != 1
    CreateShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    !insertmacro SetLnkAppUserModelId "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    CreateShortcut "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    !insertmacro SetLnkAppUserModelId "$DESKTOP\${PRODUCTNAME}.lnk"
  ${EndIf}
  {{#each file_associations as |association|}}
  {{#each association.ext as |ext|}}
  ; Preserve the previous file association across repeated installations.
  ReadRegStr $0 HKCU "Software\Classes\.{{ext}}" ""
  ${If} $0 != "{{or association.name ext}}"
    !insertmacro APP_ASSOCIATE "{{ext}}" "{{or association.name ext}}" "{{association-description association.description ext}}" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0" "$(OpenWith)" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
  ${Else}
    !insertmacro APP_ASSOCIATE_ADDVERB "{{or association.name ext}}" "open" "$(OpenWith)" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
  ${EndIf}
  {{/each}}
  {{/each}}
  !insertmacro UPDATEFILEASSOC
  ${If} $SelectedLanguage != ""
    WriteRegStr HKCU "${SETUPKEY}" "PendingLanguage" "$SelectedLanguage"
  ${EndIf}
SectionEnd

Function .onInstSuccess
  ${If} $LaunchApp = 1
    ${GetOptions} $CMDLINE "/ARGS" $0
    IfErrors 0 +2
      StrCpy $0 ""
    nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" "$0"
  ${EndIf}
FunctionEnd

Function un.onInit
  !insertmacro SetContext
  !insertmacro MUI_UNGETLANGUAGE
FunctionEnd

!macro RemoveShortcut path
  !insertmacro IsShortcutTarget "${path}" "$INSTDIR\${MAINBINARYNAME}.exe"
  Pop $0
  ${If} $0 = 1
    !insertmacro UnpinShortcut "${path}"
    Delete "${path}"
  ${EndIf}
!macroend

Section Uninstall
  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  Delete "$INSTDIR\${MAINBINARYNAME}.exe"
  {{#each resources}}
  Delete "$INSTDIR\\{{this.[1]}}"
  {{/each}}
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  !insertmacro DeleteAppUserModelId
  !insertmacro RemoveShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  !insertmacro RemoveShortcut "$DESKTOP\${PRODUCTNAME}.lnk"
  {{#each file_associations as |association|}}
  {{#each association.ext as |ext|}}
  ReadRegStr $0 HKCU "Software\Classes\.{{ext}}" ""
  ${If} $0 == "{{or association.name ext}}"
    !insertmacro APP_UNASSOCIATE "{{ext}}" "{{or association.name ext}}"
  ${EndIf}
  {{/each}}
  {{/each}}
  !insertmacro UPDATEFILEASSOC
  DeleteRegKey HKCU "${UNINSTKEY}"
  DeleteRegKey HKCU "${SETUPKEY}"
  DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
SectionEnd
