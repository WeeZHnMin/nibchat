!include "LogicLib.nsh"

; 安装前清理旧版本。
;
; 如果当前安装目录里已经有卸载器，说明是同版本的覆盖安装/升级，
; 交给 Tauri 自己的流程即可——不能在这里卸，否则会把安装器正要写入
; 的目录整个删掉（实测会导致安装失败、目录被清空）。
; 只有在旧版装在别处（比如以前 currentUser 装在 AppData、或 MSI 版）
; 时才扫描注册表把它卸掉。
!macro NibChatUninstallOld
  ; $INSTDIR\uninstall.exe 存在 = 同一份安装在覆盖，跳过。
  ${IfNot} ${FileExists} "$INSTDIR\uninstall.exe"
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
  ${EndIf}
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
  ; 先关掉旧版进程，否则文件被占用、卸载会失败。
  nsExec::Exec 'taskkill /F /IM nibchat.exe'
  Pop $0

  ; MSI 卸载串是 MsiExec.exe /X{GUID}，补 /qn 静默；NSIS 的卸载串自带引号，补 /S。
  StrCpy $R5 $R4 9
  ${If} $R5 == "MsiExec.e"
    ExecWait '$R4 /qn /norestart'
  ${Else}
    ExecWait '$R4 /S'
  ${EndIf}
FunctionEnd

!macro NSIS_HOOK_PREINSTALL
  !insertmacro NibChatUninstallOld
!macroend
