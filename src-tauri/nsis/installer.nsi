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
!define PREVIOUS "Coding Auth"
!define PREVIOUSKEY "Software\${PREVIOUS}\${PREVIOUS}"
!define PREVIOUSUNINST "${UNINSTALLROOT}\${PREVIOUS}"
!define RUNKEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define SETUPKEY "Software\${BUNDLEID}\Setup"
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
!define MUI_LANGDLL_WINDOWTITLE "${PRODUCTNAME}"
!define MUI_LANGDLL_INFO "选择语言并安装 / Choose language and install"
!define MUI_PAGE_CUSTOMFUNCTION_PRE DirectoryPre
!define MUI_WELCOMEPAGE_TITLE "$(UpgradeTitle)"
!define MUI_WELCOMEPAGE_TEXT "$(UpgradeText)"
!insertmacro MUI_PAGE_WELCOME
!define MUI_PAGE_CUSTOMFUNCTION_PRE DirectoryPre
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE DirectoryLeave
!define MUI_DIRECTORYPAGE_TEXT_TOP "$(ChooseLocation)"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
{{#each languages}}
!insertmacro MUI_LANGUAGE "{{this}}"
{{/each}}
!insertmacro MUI_RESERVEFILE_LANGDLL

Var SkipDirectory
Var PassiveMode
Var UpdateMode
Var SelectedLanguage
Var LaunchApp
Var NoShortcutMode
Var ExistingVersionKind
Var PreviousDir
!include "console.nsh"
!include "context.nsh"
!include "process.nsh"
!include "shell.nsh"

; The product key stores a bare path, while the uninstall entry quotes it.
Function UnquotePath
  StrCpy $1 $0 1
  StrCpy $2 $0 1 -1
  ${If} $1 == '"'
  ${AndIf} $2 == '"'
    StrCpy $0 $0 -1 1
  ${EndIf}
FunctionEnd

; Do not trust a stale value left behind by a previous uninstall.
Function CheckTauriDirectory
  Call UnquotePath
  ${If} $0 != ""
  ${AndIf} ${FileExists} "$0\${MAINBINARYNAME}.exe"
    StrCpy $INSTDIR "$0"
  ${EndIf}
FunctionEnd

; Accept only a registered copy of the previous product. Never run a registry
; command or point the upgrade at an unrelated installation.
Function FindPrevious
  StrCpy $PreviousDir ""
  ReadRegStr $0 HKCU "${PREVIOUSUNINST}" "DisplayName"
  ReadRegStr $1 HKCU "${PREVIOUSUNINST}" "MainBinaryName"
  ${If} $0 != "${PREVIOUS}"
  ${OrIf} $1 != "${PREVIOUS}.exe"
    Return
  ${EndIf}
  ReadRegStr $0 HKCU "${PREVIOUSUNINST}" "InstallLocation"
  Call UnquotePath
  ReadRegStr $1 HKCU "${PREVIOUSUNINST}" "UninstallString"
  ${If} $0 != ""
  ${AndIf} $1 == '"$0\uninstall.exe"'
  ${AndIf} ${FileExists} "$0\${PREVIOUS}.exe"
  ${AndIf} ${FileExists} "$0\uninstall.exe"
  ${AndIfNot} ${FileExists} "$0\codexauth-switch.exe"
  ${AndIfNot} ${FileExists} "$0\CodexAuth Switch.exe"
    StrCpy $PreviousDir "$0"
  ${EndIf}
FunctionEnd

Function DetectInstallDir
  Call FindPrevious
  ; NSIS applies an explicit /D= before .onInit. Keep that exact path.
  ${If} $INSTDIR != "${DEFAULT_DIR}"
    Return
  ${EndIf}
  ReadRegStr $0 HKCU "${INSTALLKEY}" ""
  Call CheckTauriDirectory
  ${If} $INSTDIR == "${DEFAULT_DIR}"
    ReadRegStr $0 HKCU "${UNINSTKEY}" "InstallLocation"
    Call CheckTauriDirectory
  ${EndIf}
  ${If} $INSTDIR == "${DEFAULT_DIR}"
    ; Only derive a path from the known entry, never execute it.
    ReadRegStr $0 HKCU "${UNINSTKEY}" "UninstallString"
    Call UnquotePath
    ${GetFileName} "$0" $1
    ${If} $1 == "uninstall.exe"
      ${GetParent} "$0" $0
      Call CheckTauriDirectory
    ${EndIf}
  ${EndIf}
  ${If} $INSTDIR == "${DEFAULT_DIR}"
    StrCpy $0 "$LOCALAPPDATA\Programs\${PRODUCTNAME}"
    Call CheckTauriDirectory
  ${EndIf}
  ${If} $INSTDIR == "${DEFAULT_DIR}"
    StrCpy $INSTDIR "$PreviousDir"
  ${EndIf}
FunctionEnd

Function DirectoryPre
  ${If} $SkipDirectory == 1
    Abort
  ${EndIf}
FunctionEnd

Function ValidateDirectory
  Call FindPrevious
  ${If} $INSTDIR == ""
  ${OrIf} ${FileExists} "$INSTDIR\codexauth-switch.exe"
  ${OrIf} ${FileExists} "$INSTDIR\CodexAuth Switch.exe"
    SetErrors
  ; Never replace another application's uninstaller in a shared folder.
  ${ElseIf} ${FileExists} "$INSTDIR\uninstall.exe"
  ${AndIfNot} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
  ${AndIf} $INSTDIR != $PreviousDir
    SetErrors
  ${ElseIf} ${FileExists} "$INSTDIR\${PREVIOUS}.exe"
  ${AndIf} $INSTDIR != $PreviousDir
    SetErrors
  ${Else}
    ClearErrors
  ${EndIf}
FunctionEnd

Function DirectoryLeave
  Call ValidateDirectory
  ${If} ${Errors}
    MessageBox MB_ICONEXCLAMATION|MB_OK "$(SeparateFolder)"
    Abort
  ${EndIf}
FunctionEnd

Function .onInit
  !insertmacro SetContext
  Call DetectInstallDir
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
    ${If} $INSTDIR == ""
      StrCpy $INSTDIR "$LOCALAPPDATA\Programs\${PRODUCTNAME}"
    ${EndIf}
    ${If} $SelectedLanguage == ""
      !insertmacro MUI_LANGDLL_DISPLAY
      ${If} $LANGUAGE = ${LANG_SIMPCHINESE}
        StrCpy $SelectedLanguage "zh-CN"
      ${Else}
        StrCpy $SelectedLanguage "en"
      ${EndIf}
    ${EndIf}
  ${EndIf}
  ${If} $PassiveMode = 1
  ${OrIf} $UpdateMode = 1
  ${OrIf} ${Silent}
    StrCpy $SkipDirectory 1
    ; Unattended upgrades require a known destination or an explicit /D.
    ${If} $INSTDIR == ""
      Abort "$(SeparateFolder)"
    ${EndIf}
  ${EndIf}
  ; Skip prompts from Restart Manager when replacing our own running app.
  StrCpy $PassiveMode 1
FunctionEnd

!include "webview2.nsh"
{{#each language_files}}
!include "{{this}}"
{{/each}}
LangString UpgradeTitle ${LANG_ENGLISH} "CodexAuth is now CapySwitch"
LangString UpgradeTitle ${LANG_SIMPCHINESE} "CodexAuth 全面升级为 CapySwitch"
LangString UpgradeText ${LANG_ENGLISH} "Manage Codex and Antigravity accounts and quotas in one place.$\r$\n$\r$\nUpgrading from CodexAuth? Quit it from the system tray first. Install CapySwitch in a separate folder and import your saved accounts on first launch. Your original account data stays intact."
LangString UpgradeText ${LANG_SIMPCHINESE} "全新水豚图标，新增 Antigravity 支持。在一个面板里管理 Codex 和 Antigravity 账号与额度。$\r$\n$\r$\n从 CodexAuth 升级？请先从系统托盘退出旧版。选择独立目录安装 CapySwitch，首次启动时一键导入账号。原有账号数据保留，有效凭证无需重新登录。"
LangString ChooseLocation ${LANG_ENGLISH} "Choose a folder for CapySwitch. If an installation is detected, its location appears below. Click Install to confirm."
LangString ChooseLocation ${LANG_SIMPCHINESE} "请选择 CapySwitch 的安装目录。检测到已有版本时会自动填入原位置。确认目录后点击「安装」。"
LangString SeparateFolder ${LANG_ENGLISH} "Choose a separate folder for CapySwitch."
LangString SeparateFolder ${LANG_SIMPCHINESE} "请为 CapySwitch 选择独立的安装目录。"
LangString OpenWith ${LANG_ENGLISH} "Open with ${PRODUCTNAME}"
LangString OpenWith ${LANG_SIMPCHINESE} "使用 ${PRODUCTNAME} 打开"

!macro MigrateShortcut folder
  !insertmacro IsShortcutTarget "${folder}\${PREVIOUS}.lnk" "$INSTDIR\${PREVIOUS}.exe"
  Pop $0
  ${If} $0 = 1
    ${If} $NoShortcutMode == 1
      CreateShortcut "${folder}\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
      !insertmacro SetLnkAppUserModelId "${folder}\${PRODUCTNAME}.lnk"
    ${EndIf}
    ${If} ${FileExists} "${folder}\${PRODUCTNAME}.lnk"
      !insertmacro UnpinShortcut "${folder}\${PREVIOUS}.lnk"
      Delete "${folder}\${PREVIOUS}.lnk"
    ${EndIf}
  ${EndIf}
!macroend

Function FinishRename
  !insertmacro MigrateShortcut "$SMPROGRAMS"
  !insertmacro MigrateShortcut "$DESKTOP"
  ReadRegStr $0 HKCU "${RUNKEY}" "${PREVIOUS}"
  ${If} $0 == '"$INSTDIR\${PREVIOUS}.exe" --coding-auth-startup'
  ${OrIf} $0 == '$INSTDIR\${PREVIOUS}.exe --coding-auth-startup'
    WriteRegStr HKCU "${RUNKEY}" "${PRODUCTNAME}" '"$INSTDIR\${MAINBINARYNAME}.exe" --capyswitch-startup'
    DeleteRegValue HKCU "${RUNKEY}" "${PREVIOUS}"
  ${EndIf}
  Delete "$INSTDIR\${PREVIOUS}.exe"
  DeleteRegKey HKCU "${PREVIOUSUNINST}"
  ReadRegStr $0 HKCU "${PREVIOUSKEY}" ""
  ${If} $0 == $INSTDIR
    DeleteRegValue HKCU "${PREVIOUSKEY}" ""
    DeleteRegValue HKCU "${PREVIOUSKEY}" "Installer Language"
    DeleteRegKey /ifempty HKCU "${PREVIOUSKEY}"
    DeleteRegKey /ifempty HKCU "Software\${PREVIOUS}"
  ${EndIf}
FunctionEnd

Section Install
  ; Protect the original app even when given a custom /D path.
  Call ValidateDirectory
  ${If} ${Errors}
    Abort "$(SeparateFolder)"
  ${EndIf}
  SetOutPath "$INSTDIR"
  ${If} $INSTDIR == $PreviousDir
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${PREVIOUS}.exe" "${PREVIOUS}"
  ${EndIf}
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
    WriteRegStr HKCU "Software\Classes\{{or association.name ext}}" "" "{{association-description association.description ext}}"
    WriteRegStr HKCU "Software\Classes\{{or association.name ext}}\DefaultIcon" "" '"$INSTDIR\${MAINBINARYNAME}.exe",0'
    !insertmacro APP_ASSOCIATE_ADDVERB "{{or association.name ext}}" "open" "$(OpenWith)" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
  ${EndIf}
  {{/each}}
  {{/each}}
  ${If} $INSTDIR == $PreviousDir
    Call FinishRename
  ${EndIf}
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
  DeleteRegValue HKCU "${RUNKEY}" "${PRODUCTNAME}"
SectionEnd
