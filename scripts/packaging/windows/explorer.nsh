; Never execute code from the requested installation folder before checking it.
; The new helper is extracted into the protected Program Files directory.
!macro RunProtected command
  ClearErrors
  GetTempFileName $Deploy "$PROGRAMFILES64"
  ${If} ${Errors}
    StrCpy $MenuResult 1
  ${Else}
    File "/oname=$Deploy" "${DEPLOY_SOURCE}"
    nsExec::ExecToLog '"$Deploy" ${command}'
    Pop $MenuResult
    Delete "$Deploy"
  ${EndIf}
!macroend

; Setup can stop between writing the machine state, its file copy and ExplorerMenu.
; Only the deployment tool reads and checks the binary value.
!macro ReadPreviousMenu
  ReadRegStr $PreviousMenu SHCTX "${APP_KEY}" "ExplorerMenu"
  ${If} $Scope == "AllUsers"
  ${AndIf} $PreviousMenu != "modern-machine"
    ${If} ${FileExists} "$INSTDIR\shell-state.json"
      StrCpy $PreviousMenu "modern-machine"
    ${Else}
      ; KEY_QUERY_VALUE | KEY_WOW64_32KEY
      System::Call 'advapi32::RegOpenKeyExW(p ${HKEY_LOCAL_MACHINE}, w "${APP_KEY}", i 0, i 0x201, *p .r0) i .r1'
      ${If} $1 == 0
        System::Call 'advapi32::RegQueryValueExW(p r0, w "ExplorerIdentity", p 0, p 0, p 0, *i .r2) i .r1'
        System::Call 'advapi32::RegCloseKey(p r0)'
        ${If} $1 == 0
          StrCpy $PreviousMenu "modern-machine"
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

!macro RunWhenIdle command
  ${Do}
    !insertmacro RunProtected '${command}'
    ${If} $MenuResult != 32
      ${ExitDo}
    ${EndIf}
    !insertmacro Busy
  ${Loop}
!macroend

!macro RemoveClassic
  !insertmacro RunMenuCommand "/u" $PreviousMenu
  ${If} ${Errors}
    MessageBox MB_ICONSTOP "$(RemoveFailed)" /SD IDOK
    Abort
  ${EndIf}
  Delete "$INSTDIR\${SHELL_DLL}"
  ${If} ${Errors}
    MessageBox MB_ICONSTOP "$(BusyFiles)" /SD IDOK
    Abort
  ${EndIf}
  DeleteRegValue SHCTX "${APP_KEY}" "ExplorerMenu"
!macroend

Function SelectMenu
  !insertmacro ReadPreviousMenu
  StrCpy $WasSelected "0"
  ${If} $MenuMode == "modern-machine"
  ${AndIf} $PreviousMenu == "classic-machine"
    ; The DLL belongs to the classic installation. Remove it in a separate
    ; setup run before enabling the machine identity package.
    StrCpy $MenuMode "classic-machine"
  ${EndIf}
  ${If} $MenuMode == "modern-machine"
    SectionSetText ${Explorer} "$(ModernMenu)"
    StrCpy $MenuDescription "$(ModernHelp)"
    ${If} $PreviousMenu == "modern-machine"
      ${If} $PreviousDir != ""
      ${AndIfNot} ${FileExists} "$INSTDIR\*.*"
        ; The helper checks the directory permissions before reading machine state.
        CreateDirectory "$INSTDIR"
      ${EndIf}
      !insertmacro RunProtected "selected"
      ${If} $MenuResult == 0
        StrCpy $WasSelected "1"
      ${EndIf}
    ${EndIf}
  ${Else}
    SectionSetText ${Explorer} "$(ClassicMenu)"
    StrCpy $MenuDescription "$(ClassicHelp)"
    ${If} $PreviousMenu != ""
      StrCpy $WasSelected "1"
    ${EndIf}
  ${EndIf}

  ${If} $ShellChoice == ""
  ${AndIf} $WasSelected == "1"
  ${OrIf} $ShellChoice == "1"
    !insertmacro SelectSection ${Explorer}
  ${Else}
    !insertmacro UnselectSection ${Explorer}
  ${EndIf}
FunctionEnd

Function BeforeCopy
  StrCpy $MenuAction ""
  ${If} $MenuMode == "modern-machine"
    ${If} ${SectionIsSelected} ${Explorer}
      ${If} $ShellChoice == "1"
      ${AndIf} ${Silent}
        StrCpy $MenuAction "enable"
      ${Else}
        StrCpy $MenuAction "maintain"
      ${EndIf}
    ${ElseIf} $PreviousMenu == "modern-machine"
      ${If} $WasSelected == "1"
      ${OrIf} $ShellChoice == "0"
        StrCpy $MenuAction "disable"
      ${Else}
        ; A different user still needs the shared DLL.
        StrCpy $MenuAction "shared"
      ${EndIf}
    ${EndIf}
  ${EndIf}

  ${If} $MenuAction != ""
    CreateDirectory "$INSTDIR"
    ${If} $MenuAction == "disable"
      !insertmacro RunWhenIdle 'check-remove "$INSTDIR"'
    ${Else}
      !insertmacro RunWhenIdle 'check "$INSTDIR"'
    ${EndIf}
    ${If} $MenuResult == 0
      Return
    ${EndIf}
    StrCpy $MenuAction "skip"
  ${EndIf}

  !insertmacro CheckFile "fragile-notepad.exe"
  ${If} $PreviousMenu != ""
  ${AndIf} $PreviousMenu != "modern-machine"
    !insertmacro CheckFile "${SHELL_DLL}"
  ${EndIf}
FunctionEnd

Function ApplyMenu
  ${If} $MenuAction == ""
    Return
  ${EndIf}
  ${If} $MenuAction == "skip"
    ${If} $MenuResult == 5
      MessageBox MB_ICONEXCLAMATION "$(UnsafeFolder)" /SD IDOK
      SetErrorLevel 5
      Return
    ${EndIf}
    Goto menuFailed
  ${EndIf}

  SetOutPath "$INSTDIR"
  File /oname=${DEPLOY} "${DEPLOY_SOURCE}"
  nsExec::ExecToLog '"$INSTDIR\${DEPLOY}" $MenuAction'
  Pop $MenuResult
  ${If} $MenuResult == 1223
  ${AndIf} ${SectionIsSelected} ${Explorer}
    ; Only an explicit yes or silent /Shell=1 permits a new certificate.
    MessageBox MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION "$(TrustNotice)" /SD IDNO IDYES trust
    ${If} $PreviousMenu != "modern-machine"
      Delete "$INSTDIR\${DEPLOY}"
    ${EndIf}
    SetErrorLevel 1223
    Return
    trust:
    nsExec::ExecToLog '"$INSTDIR\${DEPLOY}" enable'
    Pop $MenuResult
  ${EndIf}

  ${If} $MenuResult == 0
  ${AndIf} $MenuAction == "disable"
    Delete "$INSTDIR\${DEPLOY}"
    DeleteRegValue SHCTX "${APP_KEY}" "ExplorerMenu"
    Return
  ${EndIf}
  ${If} $MenuResult == 11
  ${OrIf} $MenuResult == 12
    ${If} $WaitingSetup != 1
      MessageBox MB_ICONEXCLAMATION "$(DesktopFailed)" /SD IDOK
    ${EndIf}
    SetErrorLevel $MenuResult
  ${ElseIf} $MenuResult != 0
  ${AndIf} $MenuResult != 10
    ; Keep the tool if an interrupted transaction needs recovery.
    !insertmacro ReadPreviousMenu
    ${If} $PreviousMenu != "modern-machine"
      Delete "$INSTDIR\${DEPLOY}"
    ${EndIf}
    ${If} $MenuResult == 32
      MessageBox MB_ICONEXCLAMATION "$(BusyFiles)" /SD IDOK
      SetErrorLevel 32
      Return
    ${EndIf}
    Goto menuFailed
  ${EndIf}
  WriteRegStr SHCTX "${APP_KEY}" "ExplorerMenu" "modern-machine"
  Return

  menuFailed:
  MessageBox MB_ICONEXCLAMATION "$(MenuFailed)" /SD IDOK
  SetErrorLevel 1
FunctionEnd

; An alternate administrator can install the shared files, but only the
; original desktop process can change this user's package registration.
Function FinishDesktopMenu
  ${If} $MenuResult == 11
    StrCpy $MenuAction "register"
  ${Else}
    StrCpy $MenuAction "unregister"
  ${EndIf}
  SetRegView 32
  retry:
  ReadRegStr $INSTDIR HKLM "${APP_KEY}" ""
  ReadRegStr $0 HKLM "${APP_KEY}" "ExplorerMenu"
  ${If} $INSTDIR != ""
  ${AndIf} $0 == "modern-machine"
    nsExec::Exec '"$INSTDIR\${DEPLOY}" $MenuAction'
    Pop $0
    ${If} $0 == 0
      SetErrorLevel 0
      Return
    ${ElseIf} $0 == 32
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(BusyFiles)" IDRETRY retry
      SetErrorLevel 32
      Return
    ${EndIf}
  ${EndIf}
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(DesktopFailed)" IDRETRY retry
FunctionEnd
