!include "LogicLib.nsh"

; 安装前清理旧版本。
;
; Tauri 自带的 NSIS 模板在向导页里已经处理同一目录旧版的卸载，但静默/升级
; 场景下可能不卸；这里统一：先 taskkill 结束旧进程，再扫描 HKCU/HKLM 的
; Uninstall 注册表把旧版 NibChat（NSIS 或 MSI）静默卸载，然后才继续安装。
!macro NibChatUninstallOld
  ; 安装前先结束旧版进程，再卸载所有旧版本（当前目录或别处的 NSIS/MSI），
  ; 然后才继续安装——避免旧文件和旧卸载项残留。
  nsExec::Exec 'taskkill /F /IM nibchat.exe'
  Pop $0

  StrCpy $R0 0
  ${Do}
    EnumRegKey $R1 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall" $R0
    ${If} $R1 == ""
      ${ExitDo}
    ${EndIf}
    IntOp $R0 $R0 + 1
    Call NibChatTryUninstallHKCU
  ${Loop}

  StrCpy $R0 0
  ${Do}
    EnumRegKey $R1 HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall" $R0
    ${If} $R1 == ""
      ${ExitDo}
    ${EndIf}
    IntOp $R0 $R0 + 1
    Call NibChatTryUninstallHKLM
  ${Loop}

  ; 卸载完成后目录可能被删掉，确保安装目录存在。
  CreateDirectory "$INSTDIR"
!macroend

Function NibChatTryUninstallHKCU
  ReadRegStr $R2 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\$R1" "DisplayName"
  ReadRegStr $R3 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\$R1" "Publisher"
  ${If} $R2 == "NibChat"
  ${AndIf} $R3 == "nibchat"
    ReadRegStr $R4 HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\$R1" "UninstallString"
    ${If} $R4 != ""
      Call NibChatDoUninstall
    ${EndIf}
  ${EndIf}
FunctionEnd

Function NibChatTryUninstallHKLM
  ReadRegStr $R2 HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\$R1" "DisplayName"
  ReadRegStr $R3 HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\$R1" "Publisher"
  ${If} $R2 == "NibChat"
  ${AndIf} $R3 == "nibchat"
    ReadRegStr $R4 HKLM "Software\Microsoft\Windows\CurrentVersion\Uninstall\$R1" "UninstallString"
    ${If} $R4 != ""
      Call NibChatDoUninstall
    ${EndIf}
  ${EndIf}
FunctionEnd

Function NibChatDoUninstall
  ; MSI 卸载串是 MsiExec.exe /X{GUID}，补 /qn 静默；NSIS 的卸载串自带引号，补 /S。
  ; _?= 让卸载器原地运行（不把自己拷到临时目录），目录和卸载器随后由安装器重建。
  StrCpy $R5 $R4 9
  ${If} $R5 == "MsiExec.e"
    ExecWait '$R4 /qn /norestart'
  ${Else}
    ExecWait '$R4 /S _?=$INSTDIR'
  ${EndIf}
  Sleep 300
FunctionEnd

!macro NSIS_HOOK_PREINSTALL
  !insertmacro NibChatUninstallOld
!macroend
