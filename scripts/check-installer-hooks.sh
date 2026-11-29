#!/usr/bin/env bash
# Compiles the installer hooks + strings in a stand-in NSIS script that includes them in the same
# order as Tauri's template (hooks first, template defines after). NSIS only *warns* about a name used
# before it's defined ("warning 6000: unknown variable/constant"), and the real installer would then
# silently misbehave, so this fails on that warning. Needs: makensis (apt install nsis).
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
inst="$here/crates/app/installer"
work="$(mktemp -d)"; trap 'rm -rf "$work"' EXIT
cp "$inst"/*.bmp "$work/"
cat > "$work/harness.nsi" <<NSI
Unicode true
!include MUI2.nsh
!include LogicLib.nsh
!include FileFunc.nsh
!include WordFunc.nsh
Var UpdateMode
Var DeleteAppDataCheckboxState
Var ExistingVersionKind
Var Webview2DownloadResult
Var Webview2InstallExitCode
!macro CheckIfAppIsRunning path name
  DetailPrint "stub: \${name}"
!macroend
!define MUI_ICON "/usr/share/nsis/Contrib/Graphics/Icons/modern-install.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "sidebar.bmp"
!define MUI_HEADERIMAGE
!define MUI_HEADERIMAGE_BITMAP "header.bmp"
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "\$(createDesktop)"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION Noop
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION Noop
Function Noop
FunctionEnd
; hooks come BEFORE the template's own defines, exactly as in installer.nsi
!include "$inst/installer-hooks.nsh"
!define MAINBINARYNAME "brisk-app"
!define PRODUCTNAME "Brisk"
!define VERSION "0.0.0"
!define BUNDLEID "com.thedressoutlet.brisk"
!define UNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Brisk"
Name "Brisk"
OutFile "harness.exe"
InstallDir "\$TEMP\brisk-test"
RequestExecutionLevel user
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!include "$inst/English.nsh"
Section Install
  !insertmacro NSIS_HOOK_POSTINSTALL
  WriteUninstaller "\$INSTDIR\uninstall.exe"
SectionEnd
Section Uninstall
  !insertmacro NSIS_HOOK_PREUNINSTALL
  !insertmacro NSIS_HOOK_POSTUNINSTALL
SectionEnd
NSI
cd "$work"
out="$(makensis -V2 harness.nsi 2>&1)" || { echo "$out"; echo "FAIL: makensis could not compile the installer hooks"; exit 1; }
if echo "$out" | grep -q "warning 6000"; then
  echo "$out" | grep "6000"
  echo "FAIL: a name is used before it is defined (see above)"; exit 1
fi
echo "installer hooks compile cleanly"
