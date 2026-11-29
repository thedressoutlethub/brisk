; Brisk installer / uninstaller customisation (Tauri NSIS hooks).
;
; Goals: a short, friendly install, and an uninstall that leaves nothing of Brisk behind.
; Keep this file plain ASCII: NSIS reads it without a byte-order mark.
;
; What Brisk puts on a computer, and who removes it:
;   program files, shortcuts, Apps entry ........ the standard Tauri uninstaller
;   settings + cached messages + web profile .... the standard uninstaller, when "delete my data" is ticked
;   saved Slack sign-in (Credential Manager) .... brisk-app.exe --cleanup, then cmdkey as a fallback
;   start-with-Windows (Run key) ................ standard uninstaller + --cleanup
;   notification, tray, jump-list, start-up-notice,
;   app-name and crash-dump records that Windows
;   keeps about brisk-app.exe ................... removed below

!include LogicLib.nsh

; ---------- install-time copy ----------
!define MUI_WELCOMEPAGE_TITLE "Welcome to Brisk"
!define MUI_WELCOMEPAGE_TEXT "Brisk is a fast, light Slack client for Windows.$\r$\n$\r$\nThis installs it for your account only, so no administrator password is needed. It takes about ten seconds.$\r$\n$\r$\nClick Next to continue."
!define MUI_FINISHPAGE_TITLE "Brisk is ready"
!define MUI_FINISHPAGE_TEXT "Brisk is installed.$\r$\n$\r$\nWhen it opens, a short guide connects it to your Slack workspace. It takes about two minutes.$\r$\n$\r$\nTo remove Brisk later, use Windows Settings > Apps. Everything it stored goes with it."
!define MUI_FINISHPAGE_RUN_TEXT "Open Brisk and connect to Slack"
!define MUI_UNCONFIRMPAGE_TEXT_TOP "Brisk will be removed from this computer."

; ---------- install ----------
!macro NSIS_HOOK_POSTINSTALL
  ; "Uninstall" in Windows Settings > Apps runs UninstallString. Adding /DELETEAPPDATA makes the
  ; uninstaller's "delete my data" box ticked by default (the person can still untick it to keep
  ; their settings), and makes silent uninstalls (winget, scripts) remove everything too.
  ; Updates append /UPDATE, which always keeps data, so upgrading never signs anyone out.
  WriteRegStr SHCTX "${UNINSTKEY}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\" /DELETEAPPDATA"
  WriteRegStr SHCTX "${UNINSTKEY}" "QuietUninstallString" "$\"$INSTDIR\uninstall.exe$\" /S /DELETEAPPDATA"
!macroend

; ---------- uninstall ----------
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    ; Brisk lives in the tray, so it is usually running: close it first (asks, unless silent).
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
    Sleep 1500 ; let its web view helper processes finish exiting so their files can be deleted

    ${If} $DeleteAppDataCheckboxState = 1
      DetailPrint "Removing your saved Slack sign-in..."
      ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
        ; the app knows exactly which credentials and start-up entry it created
        ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --cleanup'
      ${EndIf}
      ; same credentials by name, in case the program file was damaged or missing
      nsExec::Exec 'cmdkey /delete:user.brisk'
      Pop $R9
      nsExec::Exec 'cmdkey /delete:app.brisk'
      Pop $R9
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DetailPrint "Removing records Windows kept about Brisk..."
    SetShellVarContext current

    ; Windows' per-app notification settings, created the first time Brisk showed a notification
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\${BUNDLEID}"
    DeleteRegKey HKCU "Software\Classes\AppUserModelId\${BUNDLEID}"
    ; bookkeeping Windows keeps for a program that shows a jump list / is set to start at sign-in
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Search\JumplistData" "${BUNDLEID}"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\RunNotification" "StartupTNoti${PRODUCTNAME}"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "${PRODUCTNAME}"

    ; Windows 11 remembers a "show this tray icon" preference per program, in
    ; HKCU\Control Panel\NotifyIconSettings\<number> with the program's path inside. Remove ours.
    ; (Inline rather than a Function: ${MAINBINARYNAME} only exists once the template has defined it.)
    StrLen $R3 "\${MAINBINARYNAME}.exe"
    StrCpy $R0 0
    ${Do}
      ClearErrors
      EnumRegKey $R1 HKCU "Control Panel\NotifyIconSettings" $R0
      ${If} ${Errors}
      ${OrIf} $R1 == ""
        ${Break}
      ${EndIf}
      ReadRegStr $R2 HKCU "Control Panel\NotifyIconSettings\$R1" "ExecutablePath"
      StrCpy $R4 $R2 "" -$R3
      ${If} $R4 == "\${MAINBINARYNAME}.exe"
        DeleteRegKey HKCU "Control Panel\NotifyIconSettings\$R1"
        ; later keys shift down by one, so look at the same index again
      ${Else}
        IntOp $R0 $R0 + 1
      ${EndIf}
    ${Loop}

    ; the name Windows cached for the program file
    DeleteRegValue HKCU "Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache" "$INSTDIR\${MAINBINARYNAME}.exe.FriendlyAppName"
    DeleteRegValue HKCU "Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache" "$INSTDIR\${MAINBINARYNAME}.exe.ApplicationCompany"
    DeleteRegValue HKCU "Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Compatibility Assistant\Store" "$INSTDIR\${MAINBINARYNAME}.exe"
    DeleteRegValue HKCU "Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Compatibility Assistant\Persisted" "$INSTDIR\${MAINBINARYNAME}.exe"
    ; crash dumps Windows Error Reporting may have saved for Brisk (only exist if something crashed)
    Delete "$LOCALAPPDATA\CrashDumps\${MAINBINARYNAME}.exe.*.dmp"

    ${If} $DeleteAppDataCheckboxState = 1
      DetailPrint "Removing Brisk settings and cached messages..."
      ; The standard uninstaller already tried. The web view can keep a file open for a moment after
      ; the app exits, so retry; whatever is still locked is removed at the next restart.
      StrCpy $R8 0
      ${While} $R8 < 8
        ${IfNot} ${FileExists} "$LOCALAPPDATA\${BUNDLEID}\*.*"
        ${AndIfNot} ${FileExists} "$APPDATA\${BUNDLEID}\*.*"
          ${Break}
        ${EndIf}
        Sleep 750
        RmDir /r "$LOCALAPPDATA\${BUNDLEID}"
        RmDir /r "$APPDATA\${BUNDLEID}"
        IntOp $R8 $R8 + 1
      ${EndWhile}
      ${If} ${FileExists} "$LOCALAPPDATA\${BUNDLEID}\*.*"
        RmDir /r /REBOOTOK "$LOCALAPPDATA\${BUNDLEID}"
      ${EndIf}
      ${If} ${FileExists} "$APPDATA\${BUNDLEID}\*.*"
        RmDir /r /REBOOTOK "$APPDATA\${BUNDLEID}"
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend
