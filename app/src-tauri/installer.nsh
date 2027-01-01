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

; The local AI ends a moment after Hukum. Until then its files cannot be
; replaced or deleted, and they stayed behind.
!macro HUKUM_WAIT_FOR_ENGINE
  ${For} $R1 1 40
    ClearErrors
    Delete "$INSTDIR\engine\llama-server.exe"
    ${IfNot} ${Errors}
      ${ExitFor}
    ${EndIf}
    Sleep 250
  ${Next}
  ClearErrors
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro HUKUM_MOVE_OLD_FILE
  !insertmacro HUKUM_WAIT_FOR_ENGINE
  ; Files of older versions that nothing uses any more.
  Delete "$INSTDIR\voice\encoder.onnx"
  Delete "$INSTDIR\voice\decoder.onnx"
  Delete "$INSTDIR\voice\joiner.onnx"
  Delete "$INSTDIR\voice\tokens.txt"
  Delete "$INSTDIR\voice\clean.onnx"
  Delete "$INSTDIR\voice\hindi.tzf"
  Delete "$INSTDIR\voice\telugu.tzf"
  Delete "$INSTDIR\voice\languages.bin"
  Delete "$INSTDIR\licenses\whisper.txt"
  Delete "$INSTDIR\licenses\gtcrn.txt"
  Delete "$INSTDIR\licenses\whisper.cpp.txt"
  Delete "$INSTDIR\licenses\whisper-model.txt"
  ClearErrors
!macroend

; Hukum opens while the installer is still there and gets its AI for this
; computer: which one depends on the memory and the graphics card. The download
; has a window with progress and Cancel, and goes on after a lost connection.
!macro NSIS_HOOK_POSTINSTALL
  Delete "$INSTDIR\${MAINBINARYNAME}.exe.old"
  ${IfNot} ${Silent}
  ${AndIf} $PassiveMode != 1
    DetailPrint "Hukum is getting its AI. You can finish the installation meanwhile."
    Exec '"$INSTDIR\${MAINBINARYNAME}.exe"'
  ${EndIf}
  ClearErrors
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  !insertmacro HUKUM_MOVE_OLD_FILE
  !insertmacro HUKUM_WAIT_FOR_ENGINE
  Delete "$INSTDIR\${MAINBINARYNAME}.exe.old"
!macroend
