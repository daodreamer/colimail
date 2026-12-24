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
  !insertmacro COLIMAIL_OFFER_MAIL
  ${If} $UpdateMode = 1
    !insertmacro COLIMAIL_CLAIM_SHORTCUT "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    !insertmacro COLIMAIL_CLAIM_SHORTCUT "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
    !insertmacro COLIMAIL_CLAIM_SHORTCUT "$DESKTOP\${PRODUCTNAME}.lnk"
  ${EndIf}
!macroend

; Lets the user choose Colimail for links to mail addresses in the settings of Windows. This does not
; make it the default. `--mail` keeps what a web page writes apart from the other arguments.
!macro COLIMAIL_OFFER_MAIL
  WriteRegStr HKCU "Software\Classes\Colimail.mailto" "" "URL:MailTo Protocol"
  WriteRegStr HKCU "Software\Classes\Colimail.mailto" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\Colimail.mailto\DefaultIcon" "" "$INSTDIR\${MAINBINARYNAME}.exe,0"
  WriteRegStr HKCU "Software\Classes\Colimail.mailto\shell\open\command" "" '"$INSTDIR\${MAINBINARYNAME}.exe" --mail "%1"'
  WriteRegStr HKCU "Software\Clients\Mail\Colimail" "" "Colimail"
  WriteRegStr HKCU "Software\Clients\Mail\Colimail\Capabilities" "ApplicationName" "Colimail"
  WriteRegStr HKCU "Software\Clients\Mail\Colimail\Capabilities" "ApplicationDescription" "Desktop email client"
  WriteRegStr HKCU "Software\Clients\Mail\Colimail\Capabilities" "ApplicationIcon" "$INSTDIR\${MAINBINARYNAME}.exe,0"
  WriteRegStr HKCU "Software\Clients\Mail\Colimail\Capabilities\URLAssociations" "mailto" "Colimail.mailto"
  WriteRegStr HKCU "Software\RegisteredApplications" "Colimail" "Software\Clients\Mail\Colimail\Capabilities"
  !insertmacro COLIMAIL_TELL_SHELL
!macroend

!macro COLIMAIL_TELL_SHELL
  ; SHCNE_ASSOCCHANGED
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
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

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\RegisteredApplications" "Colimail"
    DeleteRegKey HKCU "Software\Clients\Mail\Colimail"
    DeleteRegKey HKCU "Software\Classes\Colimail.mailto"
    !insertmacro COLIMAIL_TELL_SHELL
  ${EndIf}
!macroend
