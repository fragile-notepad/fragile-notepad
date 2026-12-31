; Start unelevated so a standard user can choose either installation scope.
Var FixedScope
Var MachineRadio
Var RequestedDir

Function RunElevatedSetup
  ; ExecShellWait does not expose the exit code. Keep the process handle
  ; from ShellExecuteExW and dispatch window messages while setup is open.
  StrCpy $1 "/AllUsers /DesktopSetup"
  ${If} $ShellChoice != ""
    StrCpy $1 "$1 /Shell=$ShellChoice"
  ${EndIf}
  ${If} $RequestedDir != ""
    StrCpy $1 "$1 /D=$RequestedDir"
  ${EndIf}
  StrCpy $0 "$EXEPATH"
  System::Call '*(&w6 "runas") p .r2'
  System::Call '*(&w${NSIS_MAX_STRLEN} r0) p .r3'
  System::Call '*(&w${NSIS_MAX_STRLEN} r1) p .r4'
  ; CPack uses the 32-bit SHELLEXECUTEINFOW layout. Request NOCLOSEPROCESS
  ; and NOASYNC so all three strings remain valid until the call returns.
  System::Call '*(i 60, i 0x140, p $HWNDPARENT, p r2, p r3, p r4, p 0, i 1, &v24, p 0) p .r5'
  System::Call 'shell32::ShellExecuteExW(p r5) i .r6 ?e'
  Pop $7
  System::Call '*$5(&v56, p .r8)'
  System::Free $5
  System::Free $4
  System::Free $3
  System::Free $2
  ${If} $6 == 0
    ${If} $7 != 1223
      MessageBox MB_ICONSTOP "$(ElevationFailed)"
    ${EndIf}
    ; A canceled prompt leaves the scope page available for a per-user install.
    Abort
  ${EndIf}
  HideWindow
  ${If} $8 != 0
    System::Call 'ole32::CoWaitForMultipleHandles(i 0x10, i -1, i 1, *p r8, *i .r0) i .r6'
    ${If} $6 == 0
      System::Call 'kernel32::GetExitCodeProcess(p r8, *i .r7) i .r6'
    ${Else}
      StrCpy $6 0
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r8)'
    ${If} $6 != 0
      SetErrorLevel $7
      ${If} $7 == 11
      ${OrIf} $7 == 12
        StrCpy $MenuResult $7
        Call FinishDesktopMenu
      ${EndIf}
      Quit
    ${EndIf}
  ${EndIf}
  MessageBox MB_ICONSTOP "$(WaitFailed)"
  SetErrorLevel 1
  Quit
FunctionEnd

!macro RequireAdmin operation
  UserInfo::GetAccountType
  Pop $0
  ${If} $0 != "Admin"
    ${If} ${Silent}
      SetErrorLevel 740
      Quit
    ${EndIf}
    !if "${operation}" == "install"
      Call RunElevatedSetup
    !else
      ClearErrors
      ExecShell "runas" "$INSTDIR\Uninstall.exe" ""
      ${If} ${Errors}
        Abort
      ${EndIf}
      Quit
    !endif
  ${EndIf}
!macroend

Function SetScope
  Pop $0
  ; Returning from later pages must preserve edits to the folder and components.
  ${If} $Scope == $0
    Return
  ${EndIf}
  ${If} $0 == "AllUsers"
    !insertmacro RequireAdmin install
    StrCpy $Scope "AllUsers"
    SetShellVarContext all
    StrCpy $INSTDIR "$PROGRAMFILES64\${APP}"
    StrCpy $MenuMode "classic-machine"
    ${If} ${AtLeastWin11}
    ${AndIfNot} ${IsServerOS}
      StrCpy $MenuMode "modern-machine"
    ${EndIf}
  ${Else}
    StrCpy $Scope "CurrentUser"
    SetShellVarContext current
    StrCpy $INSTDIR "$LOCALAPPDATA\Programs\${APP}"
    StrCpy $MenuMode "classic-user"
  ${EndIf}

  ReadRegStr $PreviousDir SHCTX "${APP_KEY}" ""
  ${If} $PreviousDir != ""
    ${If} $RequestedDir != ""
    ${AndIf} $PreviousDir != $RequestedDir
      StrCpy $Scope ""
      MessageBox MB_ICONSTOP "$(CannotMove)" /SD IDOK
      Abort
    ${EndIf}
    StrCpy $INSTDIR $PreviousDir
  ${ElseIf} $RequestedDir != ""
    StrCpy $INSTDIR $RequestedDir
  ${EndIf}
  ReadRegStr $StartMenuFolder SHCTX "${APP_KEY}" "Start Menu Folder"
  Call SelectMenu
FunctionEnd

Function .onInit
  ${IfNot} ${IsNativeAMD64}
    MessageBox MB_ICONSTOP "$(X64Only)" /SD IDOK
    Abort
  ${EndIf}
  StrCpy $RequestedDir "$INSTDIR"
  ; GetOptions accepts partial switches and stops at the first match. Treat
  ; machine trust as an explicit choice on just one complete argument.
  System::Call 'kernel32::GetCommandLineW() p .r3'
  System::Call 'shell32::CommandLineToArgvW(p r3, *i .r1) p .r0'
  ${If} $0 == 0
    SetErrorLevel 87
    Abort
  ${EndIf}
  StrCpy $2 $0
  ${DoWhile} $1 > 1
    IntOp $2 $2 + ${NSIS_PTR_SIZE}
    IntOp $1 $1 - 1
    System::Call '*$2(w .r3)'
    StrCpy $4 $3 3
    ${If} $4 == "/D="
      ; NSIS treats the entire remainder as an unquoted installation path.
      ${ExitDo}
    ${EndIf}
    StrCpy $4 $3 6
    ${If} $4 == "/Shell"
      ${If} $ShellChoice != ""
        Goto badShell
      ${EndIf}
      ${If} $3 == "/Shell=1"
        StrCpy $ShellChoice "1"
      ${ElseIf} $3 == "/Shell=0"
        StrCpy $ShellChoice "0"
      ${Else}
        Goto badShell
      ${EndIf}
    ${ElseIf} $3 == "/DesktopSetup"
      StrCpy $WaitingSetup 1
    ${ElseIf} $3 == "/CurrentUser"
    ${OrIf} $3 == "/AllUsers"
      ${If} $FixedScope != ""
        System::Call 'kernel32::LocalFree(p r0)'
        MessageBox MB_ICONSTOP "$(ScopeOptions)" /SD IDOK
        SetErrorLevel 87
        Abort
      ${EndIf}
      StrCpy $FixedScope $3 "" 1
    ${EndIf}
  ${Loop}
  System::Call 'kernel32::LocalFree(p r0)'
  ${If} $FixedScope == ""
  ${AndIf} ${Silent}
    StrCpy $FixedScope "CurrentUser"
  ${EndIf}
  ${If} $FixedScope != ""
    Push $FixedScope
    Call SetScope
  ${EndIf}
  Return
  badShell:
  System::Call 'kernel32::LocalFree(p r0)'
  MessageBox MB_ICONSTOP "$(ShellOptions)" /SD IDOK
  SetErrorLevel 87
  Abort
FunctionEnd

Function ShowScope
  ${If} $FixedScope != ""
    Abort
  ${EndIf}
  !insertmacro MUI_HEADER_TEXT "$(ScopeTitle)" "$(ScopeHelp)"
  nsDialogs::Create 1018
  Pop $0
  ${If} $0 == error
    Quit
  ${EndIf}
  ${NSD_CreateFirstRadioButton} 0 12u 100% 14u "$(ForMe)"
  Pop $0
  ReadRegStr $2 HKCU "${APP_KEY}" ""
  ${If} $2 == ""
    StrCpy $1 "$(ForMeHelp)"
  ${Else}
    StrCpy $1 "$(UpdateMe)"
  ${EndIf}
  ${NSD_CreateLabel} 12u 28u 90% 22u "$1"
  Pop $1
  ${NSD_CreateAdditionalRadioButton} 0 60u 100% 14u "$(ForAll)"
  Pop $MachineRadio
  ReadRegStr $3 HKLM "${APP_KEY}" ""
  ${If} $3 == ""
    StrCpy $1 "$(ForAllHelp)"
  ${Else}
    StrCpy $1 "$(UpdateAll)"
  ${EndIf}
  ${NSD_CreateLabel} 12u 76u 90% 22u "$1"
  Pop $1
  ${If} $Scope == ""
  ${AndIf} $2 != ""
  ${AndIf} $3 == ""
  ${OrIf} $Scope == "CurrentUser"
    ${NSD_Check} $0
  ${Else}
    ${NSD_Check} $MachineRadio
  ${EndIf}
  nsDialogs::Show
FunctionEnd

Function LeaveScope
  ${NSD_GetState} $MachineRadio $0
  ${If} $0 == ${BST_CHECKED}
    Push "AllUsers"
  ${Else}
    Push "CurrentUser"
  ${EndIf}
  Call SetScope
FunctionEnd

Function DirectoryPage
  ${If} $PreviousDir != ""
    Abort
  ${EndIf}
FunctionEnd

Function un.onInit
  ; Use the location registered for this copy, independent of who launched it.
  ReadRegStr $0 HKLM "${APP_KEY}" ""
  ${If} $0 == $INSTDIR
    StrCpy $Scope "AllUsers"
    !insertmacro RequireAdmin uninstall
    SetShellVarContext all
  ${Else}
    ReadRegStr $0 HKCU "${APP_KEY}" ""
    ${If} $0 != $INSTDIR
      MessageBox MB_ICONSTOP "$(NotRegistered)" /SD IDOK
      Abort
    ${EndIf}
    StrCpy $Scope "CurrentUser"
    SetShellVarContext current
  ${EndIf}
FunctionEnd
