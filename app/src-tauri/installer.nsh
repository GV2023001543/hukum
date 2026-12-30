; Tauri asks Windows which programs have Hukum.exe open, and stops if it may
; not close one of them. An antivirus keeps the file open for hours, so updates
; and removal failed although Hukum was not running. Here only Hukum itself is
; closed, and its old file is moved out of the way. If Hukum cannot be closed,
; the file stays and Tauri's own check shows its message.

!macro HUKUM_MOVE_OLD_FILE
  nsis_tauri_utils::FindProcessCurrentUser "${MAINBINARYNAME}.exe"
  Pop $R0
  ${If} $R0 = 0
    ${IfNot} ${Silent}
    ${AndIf} $PassiveMode != 1
      MessageBox MB_OKCANCEL|MB_ICONINFORMATION "Hukum is running. Click OK to close it and go on." IDOK +2
      Abort
    ${EndIf}
    nsis_tauri_utils::KillProcessCurrentUser "${MAINBINARYNAME}.exe"
    Pop $R0
    ; Wait up to 5 seconds until it has ended.
    ${For} $R1 1 20
      Sleep 250
      nsis_tauri_utils::FindProcessCurrentUser "${MAINBINARYNAME}.exe"
      Pop $R0
      ${If} $R0 <> 0
        ${ExitFor}
      ${EndIf}
    ${Next}
  ${EndIf}
  ${If} $R0 <> 0
    Delete "$INSTDIR\${MAINBINARYNAME}.exe.old"
    Rename "$INSTDIR\${MAINBINARYNAME}.exe" "$INSTDIR\${MAINBINARYNAME}.exe.old"
  ${EndIf}
  ClearErrors
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro HUKUM_MOVE_OLD_FILE
!macroend

!macro NSIS_HOOK_POSTINSTALL
  Delete "$INSTDIR\${MAINBINARYNAME}.exe.old"
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro HUKUM_MOVE_OLD_FILE
  Delete "$INSTDIR\${MAINBINARYNAME}.exe.old"
!macroend
