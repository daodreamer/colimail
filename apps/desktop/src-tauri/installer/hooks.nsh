; What the NSIS installer does besides the template of Tauri (DESIGN.md section 12).

; Lets a running application save everything and quit, instead of killing it, which the template does
; next if it is still there. v1 does not know `--quit` and would start.
!macro NSIS_HOOK_PREINSTALL
  ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
    ${GetFileVersion} "$INSTDIR\${MAINBINARYNAME}.exe" $R0
    ; 2 means that the version is lower.
    ${VersionCompare} "$R0" "2.0.0.0" $R1
    ${If} $R1 <> 2
      ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --quit'
    ${EndIf}
  ${EndIf}
!macroend

; Updates keep the shortcuts. Those of v1 have its AppUserModelID, so Windows would take the
; application and its notifications for two different ones.
!macro NSIS_HOOK_POSTINSTALL
  ; v1 had its OAuth credentials next to the program. Nothing else would ever delete them.
  Delete "$INSTDIR\oauth2_credentials.json"
  ${If} $UpdateMode = 1
    !insertmacro COLIMAIL_CLAIM_SHORTCUT "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    !insertmacro COLIMAIL_CLAIM_SHORTCUT "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
    !insertmacro COLIMAIL_CLAIM_SHORTCUT "$DESKTOP\${PRODUCTNAME}.lnk"
  ${EndIf}
!macroend

!macro COLIMAIL_CLAIM_SHORTCUT shortcut
  !insertmacro IsShortcutTarget "${shortcut}" "$INSTDIR\${MAINBINARYNAME}.exe"
  Pop $R0
  ${If} $R0 = 1
    !insertmacro SetLnkAppUserModelId "${shortcut}"
  ${EndIf}
!macroend

; Only the application knows what it has told the system about itself. The mail stays, unless the
; user has chosen to delete it.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode = 1
    ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --quit'
  ${Else}
    ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --uninstall'
  ${EndIf}
!macroend
