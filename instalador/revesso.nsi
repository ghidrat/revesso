; O instalador do Revesso. Instala só para o usuário, sem pedir administrador, e serve também de
; atualização: a IDE o roda com /S. É montado por montar.ps1.
;
; Para montar à mão:
;   makensis /INPUTCHARSET UTF8 /DVERSAO=0.1.0 /DPROGRAMA=revesso.exe /DLICENCAS=x.txt /DSAIDA=x.exe revesso.nsi

Unicode true
ManifestDPIAware true
ManifestSupportedOS Win10
RequestExecutionLevel user
SetCompressor /SOLID lzma
CRCCheck force

!include LogicLib.nsh
!include nsDialogs.nsh
!include WinMessages.nsh
!include WinVer.nsh
!include x64.nsh
!include FileFunc.nsh
!include WordFunc.nsh

; Os testes trocam estes nomes para não mexer numa instalação de verdade.
!ifndef NOME
  !define NOME "Revesso"
!endif
!ifndef DADOS
  !define DADOS "$APPDATA\revesso"
!endif
!define CHAVE "Software\Microsoft\Windows\CurrentVersion\Uninstall\${NOME}"
!define NA_PASTA "Software\Classes\Directory\shell\${NOME}"
!define NO_FUNDO "Software\Classes\Directory\Background\shell\${NOME}"

!define FUNDO 0x0A0A0A
!define TINTA 0xFAFAFA
!define TINTA_FRACA 0xA3A3A3
!define REALCE 0x5E5E5E

Name "${NOME}"
Caption "${NOME}"
UninstallCaption "Remover ${NOME}"
BrandingText " "
Icon "..\crates\app\assets\revesso.ico"
UninstallIcon "..\crates\app\assets\revesso.ico"
OutFile "${SAIDA}"
InstallDir "$LOCALAPPDATA\Programs\${NOME}"
InstallDirRegKey HKCU "${CHAVE}" "InstallLocation"
SetFont "Segoe UI" 9
AutoCloseWindow true
XPStyle on
ShowInstDetails nevershow
ShowUninstDetails nevershow
InstProgressFlags smooth

LoadLanguageFile "${NSISDIR}\Contrib\Language files\PortugueseBR.nlf"
VIProductVersion "${VERSAO}.0"
VIAddVersionKey /LANG=1046 "ProductName" "${NOME}"
VIAddVersionKey /LANG=1046 "FileDescription" "Instalador do ${NOME}"
VIAddVersionKey /LANG=1046 "FileVersion" "${VERSAO}"
VIAddVersionKey /LANG=1046 "ProductVersion" "${VERSAO}"
VIAddVersionKey /LANG=1046 "LegalCopyright" ""

Var JaTinha
Var NaMesa
Var NoMenu
Var ApagarDados
Var Antigo
Var Caixa1
Var Caixa2
Var Texto1
Var Texto2
Var Focado
Var Local
Var FonteGrande
Var Icone

Page custom Inicio InicioSai
Page instfiles "" Progresso
Page custom Fim FimSai
UninstPage custom un.Inicio un.InicioSai
UninstPage instfiles "" un.Progresso
UninstPage custom un.Fim

; ---------------------------------------------------------------------------------- Aparência

; Os botões do Windows têm uma versão escura, que ele só usa quando o programa pede.
!macro ESCURO controle
  System::Call 'uxtheme::#133(p ${controle}, i 1)'
  System::Call 'uxtheme::SetWindowTheme(p ${controle}, w "DarkMode_Explorer", p 0)'
!macroend

; Põe um controle da janela num lugar dado em unidades de diálogo, que seguem a tela e a fonte.
!macro MOVER controle esquerda topo largura altura
  System::Call '*(i ${esquerda}, i ${topo}, i ${largura}, i ${altura}) p .r9'
  System::Call 'user32::MapDialogRect(p $HWNDPARENT, p r9)'
  System::Call '*$9(i .r5, i .r6, i .r7, i .r8)'
  System::Free $9
  System::Call 'user32::MoveWindow(p ${controle}, i r5, i r6, i r7, i r8, i 1)'
!macroend

!macro FUNCOES_DE_TELA un
  ; A janela com 290 por 188 unidades por dentro, no meio da tela.
  Function ${un}Redimensionar
    System::Call '*(i 0, i 0, i 290, i 188) p .r9'
    System::Call 'user32::MapDialogRect(p $HWNDPARENT, p r9)'
    System::Call 'user32::GetWindowLong(p $HWNDPARENT, i -16) i .r1'
    System::Call 'user32::AdjustWindowRect(p r9, i r1, i 0)'
    System::Call '*$9(i .r1, i .r2, i .r3, i .r4)'
    IntOp $3 $3 - $1
    IntOp $4 $4 - $2
    ; A área de trabalho, sem a barra de tarefas.
    System::Call 'user32::SystemParametersInfo(i 48, i 0, p r9, i 0)'
    System::Call '*$9(i .r5, i .r6, i .r7, i .r8)'
    System::Free $9
    IntOp $1 $5 + $7
    IntOp $1 $1 - $3
    IntOp $1 $1 / 2
    IntOp $2 $6 + $8
    IntOp $2 $2 - $4
    IntOp $2 $2 / 2
    System::Call 'user32::MoveWindow(p $HWNDPARENT, i r1, i r2, i r3, i r4, i 1)'
  FunctionEnd

  ; Fundo escuro na janela toda, sem as linhas e o cabeçalho de fábrica.
  Function ${un}Pintar
    System::Call 'uxtheme::#135(i 2)'
    System::Call 'uxtheme::#104()'
    System::Call 'dwmapi::DwmSetWindowAttribute(p $HWNDPARENT, i 20, *i 1, i 4)'
    SetCtlColors $HWNDPARENT ${TINTA} ${FUNDO}
    ; A linha de fábrica e a marca do NSIS.
    GetDlgItem $1 $HWNDPARENT -1
    ShowWindow $1 ${SW_HIDE}
    GetDlgItem $1 $HWNDPARENT 1028
    ShowWindow $1 ${SW_HIDE}
    Call ${un}Redimensionar
    GetDlgItem $1 $HWNDPARENT 1018
    !insertmacro MOVER $1 0 0 290 158
    GetDlgItem $1 $HWNDPARENT 1
    !insertmacro ESCURO $1
    !insertmacro MOVER $1 206 160 64 17
    GetDlgItem $1 $HWNDPARENT 2
    !insertmacro ESCURO $1
    !insertmacro MOVER $1 136 160 64 17
    CreateFont $FonteGrande "Segoe UI Semibold" 17 600
    !ifdef TESTE
      ; Fora do monitor principal e sem tomar o foco.
      System::Call 'user32::SetWindowLong(p $HWNDPARENT, i -20, i 0x08000000)'
      System::Call 'user32::SetWindowPos(p $HWNDPARENT, p 0, i 2300, i 200, i 0, i 0, i 0x15)'
    !endif
  FunctionEnd

  Function ${un}Tela
    ; Voltar não faz sentido em nenhuma das telas.
    GetDlgItem $1 $HWNDPARENT 3
    ShowWindow $1 ${SW_HIDE}
    nsDialogs::Create 1018
    Pop $0
    SetCtlColors $0 ${TINTA} ${FUNDO}
    ${NSD_CreateIcon} 20u 18u 24u 24u ""
    Pop $0
    SetCtlColors $0 ${TINTA} ${FUNDO}
    System::Call '*(i, i, i, i) p .r9'
    System::Call 'user32::GetClientRect(p $0, p r9)'
    System::Call '*$9(i, i, i .r2, i .r3)'
    System::Free $9
    System::Call 'kernel32::GetModuleHandle(p 0) p .r1'
    System::Call 'user32::LoadImage(p r1, p 103, i 1, i r2, i r3, i 0) p .s'
    Pop $Icone
    SendMessage $0 ${STM_SETICON} $Icone 0
  FunctionEnd

  ; A caixa não tem espaço para mostrar o foco do teclado, então quem mostra é o texto ao lado.
  Function ${un}Foco
    System::Call 'user32::GetFocus() p .r0'
    ${If} $0 = $Focado
      Return
    ${EndIf}
    StrCpy $Focado $0
    SetCtlColors $Texto1 ${TINTA} ${FUNDO}
    SetCtlColors $Texto2 ${TINTA} ${FUNDO}
    ${If} $0 = $Caixa1
      SetCtlColors $Texto1 ${TINTA} ${REALCE}
    ${ElseIf} $0 = $Caixa2
      SetCtlColors $Texto2 ${TINTA} ${REALCE}
    ${EndIf}
    System::Call 'user32::InvalidateRect(p $Texto1, p 0, i 1)'
    System::Call 'user32::InvalidateRect(p $Texto2, p 0, i 1)'
  FunctionEnd

  ; O clique no texto ao lado de uma caixa vale como o clique nela.
  Function ${un}Alternar
    Pop $0
    ${If} $0 = $Texto1
      SendMessage $Caixa1 ${BM_CLICK} 0 0
    ${Else}
      SendMessage $Caixa2 ${BM_CLICK} 0 0
    ${EndIf}
  FunctionEnd

  Function ${un}Progresso
    FindWindow $0 "#32770" "" $HWNDPARENT
    SetCtlColors $0 ${TINTA} ${FUNDO}
    GetDlgItem $1 $0 1006
    SetCtlColors $1 ${TINTA_FRACA} ${FUNDO}
    GetDlgItem $1 $0 1004
    System::Call 'uxtheme::SetWindowTheme(p $1, w " ", w " ")'
    SendMessage $1 ${PBM_SETBARCOLOR} 0 0xFAFAFA
    SendMessage $1 ${PBM_SETBKCOLOR} 0 0x262626
    GetDlgItem $1 $0 1016
    ShowWindow $1 ${SW_HIDE}
    GetDlgItem $1 $0 1027
    ShowWindow $1 ${SW_HIDE}
    ; Cancelar fica: o NSIS só o liga se a instalação parar, por disco cheio, por exemplo.
    ${ForEach} $2 1 3 + 2
      GetDlgItem $1 $HWNDPARENT $2
      ShowWindow $1 ${SW_HIDE}
    ${Next}
    GetDlgItem $1 $0 1006
    !insertmacro MOVER $1 20 62 250 10
    GetDlgItem $1 $0 1004
    !insertmacro MOVER $1 20 78 250 3
  FunctionEnd
!macroend

!insertmacro FUNCOES_DE_TELA ""
!insertmacro FUNCOES_DE_TELA "un."

!macro TITULO texto
  ${NSD_CreateLabel} 50u 20u -60u 20u "${texto}"
  Pop $0
  SendMessage $0 ${WM_SETFONT} $FonteGrande 1
  SetCtlColors $0 ${TINTA} ${FUNDO}
!macroend

!macro LINHA topo altura texto saida
  ${NSD_CreateLabel} 20u ${topo} -40u ${altura} "${texto}"
  Pop ${saida}
  SetCtlColors ${saida} ${TINTA_FRACA} ${FUNDO}
!macroend

; A caixa escura do Windows escreve em preto. O texto dela fica escondido, para quem usa leitor
; de tela, e o que se vê é o de um rótulo ao lado.
!macro CAIXA un numero topo texto marcada
  ${NSD_CreateCheckbox} 20u ${topo} 10u 10u "${texto}"
  Pop $Caixa${numero}
  !insertmacro ESCURO $Caixa${numero}
  SetCtlColors $Caixa${numero} ${TINTA} ${FUNDO}
  ${If} ${marcada} = 1
    ${NSD_Check} $Caixa${numero}
  ${EndIf}
  ${NSD_CreateLabel} 33u ${topo} -53u 10u "${texto}"
  Pop $Texto${numero}
  SetCtlColors $Texto${numero} ${TINTA} ${FUNDO}
  ${NSD_OnClick} $Texto${numero} ${un}Alternar
!macroend

!macro BOTAO numero texto
  GetDlgItem $0 $HWNDPARENT ${numero}
  SendMessage $0 ${WM_SETTEXT} 0 "STR:${texto}"
!macroend

; ----------------------------------------------------------------------------------- Instalar

Function .onInit
  SetShellVarContext current
  SetRegView 64
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastBuild} 17763
    MessageBox MB_ICONSTOP "O ${NOME} precisa do Windows 10 de 64 bits, versão 1809 ou mais nova." /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}

  ; Quem já tem fica com os atalhos que deixou. Quem não tem ganha todos.
  StrCpy $JaTinha 0
  StrCpy $NaMesa 1
  StrCpy $NoMenu 1
  ${If} ${FileExists} "$INSTDIR\revesso.exe"
    StrCpy $JaTinha 1
    ${IfNot} ${FileExists} "$DESKTOP\${NOME}.lnk"
      StrCpy $NaMesa 0
    ${EndIf}
    ReadRegStr $0 HKCU "${NA_PASTA}" ""
    ${If} $0 == ""
      StrCpy $NoMenu 0
    ${EndIf}
  ${EndIf}
FunctionEnd

Function .onGUIInit
  Call Pintar
FunctionEnd

Function MostrarLocal
  ${NSD_SetText} $Local "$INSTDIR"
FunctionEnd

Function MudarPasta
  Pop $0
  nsDialogs::SelectFolderDialog "Onde instalar o ${NOME}?" "$LOCALAPPDATA\Programs"
  Pop $0
  ${If} $0 != error
    ; A raiz de um disco vem com a barra no fim.
    StrCpy $1 $0 1 -1
    ${If} $1 == "\"
      StrCpy $0 $0 -1
    ${EndIf}
    ; Uma pasta própria, para nunca se misturar com arquivos seus.
    ${GetFileName} "$0" $1
    ${If} $1 == "${NOME}"
      StrCpy $INSTDIR "$0"
    ${Else}
      StrCpy $INSTDIR "$0\${NOME}"
    ${EndIf}
    Call MostrarLocal
  ${EndIf}
FunctionEnd

Function Inicio
  Call Tela
  !insertmacro TITULO "${NOME} ${VERSAO}"
  !insertmacro LINHA 50u 10u "Todo código de IA tem um avesso." $0
  !insertmacro CAIXA "" 1 70u "Atalho na área de trabalho" $NaMesa
  !insertmacro CAIXA "" 2 86u "“Abrir com ${NOME}” no menu das pastas" $NoMenu
  !insertmacro LINHA 108u 10u "Instala só para você, em:" $0
  !insertmacro LINHA 118u 10u "" $Local
  ; SS_PATHELLIPSIS: um caminho longo perde o meio, não o fim.
  ${NSD_AddStyle} $Local 0x8000
  Call MostrarLocal
  ${If} $JaTinha = 0
    ${NSD_CreateButton} 20u 134u 64u 17u "Mudar a pasta"
    Pop $0
    !insertmacro ESCURO $0
    ${NSD_OnClick} $0 MudarPasta
    !insertmacro BOTAO 1 "Instalar"
  ${Else}
    ReadRegStr $1 HKCU "${CHAVE}" "DisplayVersion"
    ${VersionCompare} "$1" "${VERSAO}" $2
    ${If} $2 = 1
      !insertmacro BOTAO 1 "Voltar versão"
    ${Else}
      !insertmacro BOTAO 1 "Atualizar"
    ${EndIf}
  ${EndIf}
  !insertmacro BOTAO 2 "Cancelar"
  ${NSD_CreateTimer} Foco 100
  nsDialogs::Show
  ${NSD_KillTimer} Foco
FunctionEnd

Function InicioSai
  ${NSD_GetState} $Caixa1 $NaMesa
  ${NSD_GetState} $Caixa2 $NoMenu
FunctionEnd

; O programa novo entra inteiro ao lado e só então troca de nome com o antigo. Um que esteja
; aberto continua, com outro nome no disco. Se algo falhar, o antigo volta para o lugar.
Function TrocarPrograma
  SetOverwrite try
  ClearErrors
  File "/oname=$INSTDIR\revesso.novo.exe" "${PROGRAMA}"
  ${If} ${Errors}
    Delete "$INSTDIR\revesso.novo.exe"
    SetErrors
    Return
  ${EndIf}

  StrCpy $Antigo ""
  ${If} ${FileExists} "$INSTDIR\revesso.exe"
    Delete "$INSTDIR\revesso.antigo*.exe"
    StrCpy $0 1
    ${While} ${FileExists} "$INSTDIR\revesso.antigo$0.exe"
      IntOp $0 $0 + 1
    ${EndWhile}
    StrCpy $Antigo "$INSTDIR\revesso.antigo$0.exe"
    ; Um antivírus pode segurar o arquivo por um instante.
    ${ForEach} $0 1 10 + 1
      ClearErrors
      Rename "$INSTDIR\revesso.exe" "$Antigo"
      ${IfNot} ${Errors}
        ${ExitFor}
      ${EndIf}
      Sleep 300
    ${Next}
    ${If} ${FileExists} "$INSTDIR\revesso.exe"
      Delete "$INSTDIR\revesso.novo.exe"
      SetErrors
      Return
    ${EndIf}
  ${EndIf}

  ${ForEach} $0 1 10 + 1
    ClearErrors
    Rename "$INSTDIR\revesso.novo.exe" "$INSTDIR\revesso.exe"
    ${IfNot} ${Errors}
      ${ExitFor}
    ${EndIf}
    Sleep 300
  ${Next}
  ${IfNot} ${FileExists} "$INSTDIR\revesso.exe"
    ${If} $Antigo != ""
      Rename "$Antigo" "$INSTDIR\revesso.exe"
    ${EndIf}
    Delete "$INSTDIR\revesso.novo.exe"
    SetErrors
    Return
  ${EndIf}
  Delete "$INSTDIR\revesso.antigo*.exe"
  ClearErrors
FunctionEnd

Function .onInstFailed
  Delete "$INSTDIR\revesso.novo.exe"
FunctionEnd

Section
  ; Só vira zero no fim: quem roda com /S descobre por aqui se deu certo.
  SetErrorLevel 2
  ClearErrors
  SetOutPath "$INSTDIR"
  Call TrocarPrograma
  ${If} ${Errors}
    MessageBox MB_ICONSTOP "Não foi possível gravar em $INSTDIR. Confira o espaço em disco e se a pasta aceita arquivos. Nada mudou." /SD IDOK
    SetOutPath "$TEMP"
    Quit
  ${EndIf}

  SetOverwrite on
  File "/oname=LICENCAS.txt" "${LICENCAS}"
  WriteUninstaller "$INSTDIR\desinstalar.exe"
  FileOpen $0 "$INSTDIR\versao.txt" w
  FileWrite $0 "${VERSAO}"
  FileClose $0

  WriteRegStr HKCU "${CHAVE}" "DisplayName" "${NOME}"
  WriteRegStr HKCU "${CHAVE}" "DisplayVersion" "${VERSAO}"
  WriteRegStr HKCU "${CHAVE}" "DisplayIcon" "$INSTDIR\revesso.exe"
  WriteRegStr HKCU "${CHAVE}" "Publisher" "${NOME}"
  WriteRegStr HKCU "${CHAVE}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${CHAVE}" "UninstallString" '"$INSTDIR\desinstalar.exe"'
  WriteRegStr HKCU "${CHAVE}" "QuietUninstallString" '"$INSTDIR\desinstalar.exe" /S'
  WriteRegDWORD HKCU "${CHAVE}" "NoModify" 1
  WriteRegDWORD HKCU "${CHAVE}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K /G=0" $0 $1 $2
  WriteRegDWORD HKCU "${CHAVE}" "EstimatedSize" $0

  ; Uma atualização não traz de volta um atalho que o usuário apagou.
  ${If} $JaTinha = 0
    CreateShortCut "$SMPROGRAMS\${NOME}.lnk" "$INSTDIR\revesso.exe"
  ${EndIf}
  ${If} $NaMesa = 1
    ; Um que já existe pode ter sido mudado pelo usuário.
    ${If} $JaTinha = 0
    ${OrIfNot} ${FileExists} "$DESKTOP\${NOME}.lnk"
      CreateShortCut "$DESKTOP\${NOME}.lnk" "$INSTDIR\revesso.exe"
    ${EndIf}
  ${Else}
    Delete "$DESKTOP\${NOME}.lnk"
  ${EndIf}
  ${If} $NoMenu = 1
    WriteRegStr HKCU "${NA_PASTA}" "" "Abrir com ${NOME}"
    WriteRegStr HKCU "${NA_PASTA}" "Icon" "$INSTDIR\revesso.exe"
    WriteRegStr HKCU "${NA_PASTA}\command" "" '"$INSTDIR\revesso.exe" "%V\."'
    WriteRegStr HKCU "${NO_FUNDO}" "" "Abrir com ${NOME}"
    WriteRegStr HKCU "${NO_FUNDO}" "Icon" "$INSTDIR\revesso.exe"
    WriteRegStr HKCU "${NO_FUNDO}\command" "" '"$INSTDIR\revesso.exe" "%V\."'
  ${Else}
    DeleteRegKey HKCU "${NA_PASTA}"
    DeleteRegKey HKCU "${NO_FUNDO}"
  ${EndIf}

  ; A pasta atual do instalador prenderia a do programa.
  SetOutPath "$TEMP"
  SetErrorLevel 0
SectionEnd

Function Fim
  Call Tela
  !insertmacro TITULO "Pronto"
  ${If} $JaTinha = 1
    !insertmacro LINHA 50u 30u "O ${NOME} ${VERSAO} está instalado. Se ele estiver aberto, a versão nova vale quando você abrir de novo." $0
  ${Else}
    !insertmacro LINHA 50u 30u "O ${NOME} ${VERSAO} está instalado e no menu Iniciar." $0
  ${EndIf}
  !insertmacro CAIXA "" 1 86u "Abrir agora" 1
  GetDlgItem $0 $HWNDPARENT 2
  ShowWindow $0 ${SW_HIDE}
  GetDlgItem $0 $HWNDPARENT 1
  ShowWindow $0 ${SW_SHOW}
  !insertmacro BOTAO 1 "Concluir"
  ${NSD_CreateTimer} Foco 100
  nsDialogs::Show
  ${NSD_KillTimer} Foco
FunctionEnd

Function FimSai
  ${NSD_GetState} $Caixa1 $0
  ${If} $0 = 1
    Exec '"$INSTDIR\revesso.exe"'
  ${EndIf}
FunctionEnd

; ------------------------------------------------------------------------------------ Remover

Function un.onInit
  SetShellVarContext current
  SetRegView 64
  StrCpy $ApagarDados 0
FunctionEnd

Function un.onGUIInit
  Call un.Pintar
FunctionEnd

Function un.Inicio
  Call un.Tela
  !insertmacro TITULO "Remover o ${NOME}?"
  !insertmacro LINHA 50u 20u "Seus projetos, agentes e skills ficam como estão." $0
  !insertmacro CAIXA "un." 1 74u "Apagar também a aparência, o perfil e as badges" 0
  !insertmacro BOTAO 1 "Remover"
  !insertmacro BOTAO 2 "Cancelar"
  ${NSD_CreateTimer} un.Foco 100
  nsDialogs::Show
  ${NSD_KillTimer} un.Foco
FunctionEnd

Function un.InicioSai
  ${NSD_GetState} $Caixa1 $ApagarDados
FunctionEnd

Function un.Fim
  Call un.Tela
  !insertmacro TITULO "Removido"
  !insertmacro LINHA 50u 20u "O ${NOME} saiu deste computador." $0
  GetDlgItem $0 $HWNDPARENT 2
  ShowWindow $0 ${SW_HIDE}
  GetDlgItem $0 $HWNDPARENT 1
  ShowWindow $0 ${SW_SHOW}
  !insertmacro BOTAO 1 "Concluir"
  nsDialogs::Show
FunctionEnd

Section Uninstall
  SetAutoClose true
  SetErrorLevel 2
  ; O programa sai primeiro: com ele aberto, nada mais é tocado. Depois de uma atualização, o
  ; que está aberto é um antigo, e o novo tem de ficar para quem desistir de remover.
  ${Do}
    Delete "$INSTDIR\revesso.antigo*.exe"
    ${IfNot} ${FileExists} "$INSTDIR\revesso.antigo*.exe"
      Delete "$INSTDIR\revesso.exe"
      ${IfNot} ${FileExists} "$INSTDIR\revesso.exe"
        ${ExitDo}
      ${EndIf}
    ${EndIf}
    MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "O ${NOME} está aberto. Feche todas as janelas dele e tente de novo." /SD IDCANCEL IDRETRY +2
    Quit
  ${Loop}

  Delete "$INSTDIR\revesso.novo.exe"
  Delete "$INSTDIR\LICENCAS.txt"
  Delete "$INSTDIR\versao.txt"
  Delete "$INSTDIR\desinstalar.exe"
  ; Sem /r: se houver algo seu na pasta, ela fica.
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NOME}.lnk"
  Delete "$DESKTOP\${NOME}.lnk"
  DeleteRegKey HKCU "${NA_PASTA}"
  DeleteRegKey HKCU "${NO_FUNDO}"
  DeleteRegKey HKCU "${CHAVE}"
  RMDir /r "$LOCALAPPDATA\revesso\atualizacao"
  RMDir "$LOCALAPPDATA\revesso"
  ${If} $ApagarDados = 1
    ; Sem /r: as cópias das skills removidas ficam ali, e ninguém pediu para apagar.
    Delete "${DADOS}\preferences.json"
    Delete "${DADOS}\vitrine.json"
    RMDir "${DADOS}"
  ${EndIf}
  SetErrorLevel 0
SectionEnd
