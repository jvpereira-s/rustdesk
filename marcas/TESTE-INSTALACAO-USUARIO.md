# Teste manual: instalação por usuário do PCRemoto (Windows)

Roteiro para validar o primeiro uso do executável portátil e a instalação
"Deixar instalado neste computador", que instala só para o usuário do Windows,
sem UAC.

Abreviações: `<app>` é o nome do app no build (ex.: `PCRemoto`);
`<exe>` é o executável portátil.

## 1. Ambiente

### Opção A: Windows Sandbox (rápido, mas limitado)

O Sandbox abre logado como `WDAGUtilityAccount`, que é **administrador**.
Instalar como admin não prova que o fluxo dispensa UAC, então:

1. No Sandbox, abrir PowerShell e criar uma conta local padrão:
   ```powershell
   $s = Read-Host -AsSecureString "Senha"
   New-LocalUser -Name "teste" -Password $s -PasswordNeverExpires
   # SID do grupo Users (no Windows em português o nome é "Usuários")
   Add-LocalGroupMember -SID "S-1-5-32-545" -Member "teste"
   ```
2. Sem fechar o Sandbox (fechar apaga tudo), sair da sessão atual e entrar
   como `teste`. Todo o teste é feito nessa conta, e o logoff/login da
   seção 5 é repetido na **mesma instância**.
3. Se o Sandbox não oferecer entrada interativa em outra conta (é comum ele
   reabrir direto na conta padrão), **não** usar o Sandbox nas seções 5 a 7.
   Ir para a Opção B.

`runas /user:teste` sozinho **não serve** para validar o início automático:
ele não cria um logon interativo e não aciona o `HKCU\...\Run`.

### Opção B: VM Windows (teste real de logoff/login)

Hyper-V ou VirtualBox com Windows 10/11 limpo e conta local **padrão** (não
admin) `teste`. Tirar snapshot antes de começar para poder repetir o roteiro.

## 2. Primeiro uso, sem instalar

1. Copiar `<exe>` para `Downloads` da conta `teste` e abrir com dois cliques.
2. Conferir:
   - [ ] a janela principal abre, sem UAC;
   - [ ] ID e senha aparecem no painel esquerdo, com a dica em destaque acima;
   - [ ] a dica condiz com o modo de autorização configurado:
     - só senha: "Informe este ID e a senha a quem vai acessar.";
     - só aceite: "Informe este ID e aceite o pedido quando ele aparecer.";
     - senha e aceite: "Informe este ID e a senha, ou aceite o pedido quando ele aparecer.";
   - [ ] o botão secundário **Deixar instalado neste computador** aparece
     abaixo, no lugar do cartão grande de instalação;
   - [ ] avisos de serviço parado ou erro do sistema continuam aparecendo
     quando se aplicam;
   - [ ] em build só de saída (outgoing-only) não aparecem ID, senha nem dica.
3. Em build com instalação desabilitada, o botão **não** deve aparecer.
4. Anotar o ID e a senha mostrados, para comparar depois de instalar.

## 3. Instalar sem UAC

1. Clicar em **Deixar instalado neste computador**.
2. Na tela de instalação, conferir:
   - [ ] texto curto: fica só para este usuário, com atalhos e início
     minimizado ao entrar no Windows;
   - [ ] sem campo de pasta, sem opção de impressora e sem menção a admin;
   - [ ] botões Cancelar, Aceitar e Instalar e, quando aplicável,
     Executar sem instalar.
3. Clicar em **Aceitar e Instalar**:
   - [ ] nenhum prompt de UAC aparece;
   - [ ] aparece a mensagem de instalação concluída;
   - [ ] depois da mensagem, abrir o app pelo atalho da Área de Trabalho ou do
     Menu Iniciar: ele roda a partir da pasta instalada.
4. Se a instalação falhar, o app mostra um aviso e mantém a janela. Depois de
   uns 15 segundos os botões voltam a ficar ativos; tentar de novo deve
   funcionar.

## 4. Conferir o que foi instalado

No PowerShell, **na conta `teste`**:

```powershell
$app = "<app>"
Test-Path "$env:LOCALAPPDATA\Programs\$app\$app.exe"
Test-Path "$([Environment]::GetFolderPath('Desktop'))\$app.lnk"
Get-ChildItem "$env:APPDATA\Microsoft\Windows\Start Menu\Programs" -Recurse -Filter "$app*.lnk"
Get-ItemProperty "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run" | Select-Object $app
Get-ChildItem "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall" |
  Where-Object { (Get-ItemProperty $_.PSPath).DisplayName -like "*$app*" } |
  ForEach-Object { Get-ItemProperty $_.PSPath | Select-Object DisplayName, DisplayVersion, InstallLocation, UninstallString }
```

- [ ] exe em `%LOCALAPPDATA%\Programs\<app>`;
- [ ] atalho na Área de Trabalho e no Menu Iniciar do usuário;
- [ ] valor em `HKCU\...\Run` apontando para o exe instalado, em modo minimizado;
- [ ] entrada em `HKCU\...\Uninstall`;
- [ ] app listado em Configurações > Aplicativos > Aplicativos instalados;
- [ ] nada novo em `HKLM\...\Uninstall` nem em `C:\Program Files`;
- [ ] na home do app instalado, o botão de instalar **não** aparece e nenhum
  cartão de atualização oferece o caminho elevado.

## 5. Sair e entrar (início automático)

1. Deixar o app na bandeja e **sair** da conta `teste`.
2. Entrar de novo como `teste` (na mesma instância do Sandbox ou na VM).
3. Conferir:
   - [ ] o app inicia sozinho, minimizado ou só na bandeja, **sem** abrir a
     janela principal;
   - [ ] de outro computador, conectar no ID anotado: a conexão é recebida;
   - [ ] o ID é o mesmo de antes de instalar;
   - [ ] a política de senha/aceite é a mesma (a senha permanente continua
     valendo; com aceite, o pedido aparece na tela).
4. Abrir pelo atalho da Área de Trabalho:
   - [ ] a janela principal é restaurada, sem abrir uma segunda instância.

## 6. Caminho com espaços e perfis independentes

1. Repetir as seções 3 a 5 numa conta com espaço no nome (ex.: `teste dois`),
   para que `%LOCALAPPDATA%` tenha espaço:
   - [ ] instala, cria atalhos, grava o Run com aspas corretas e inicia no login.
2. Com o app instalado em `teste`, entrar numa segunda conta padrão:
   - [ ] o app **não** inicia nela e não há atalhos nela;
   - [ ] instalar nela também funciona, independente da primeira;
   - [ ] desinstalar numa conta não afeta a outra.

## 7. Desinstalar sem UAC

1. Configurações > Aplicativos > `<app>` > Desinstalar (ou rodar o
   `UninstallString` do registro):
   - [ ] nenhum prompt de UAC;
   - [ ] pasta `%LOCALAPPDATA%\Programs\<app>` removida;
     - Limitação conhecida: a desinstalação não encerra uma instância ativa do
       app nem agenda a remoção de arquivos em uso. Antes de desinstalar,
       fechar o app pelo ícone da bandeja. Se a pasta sobrar, anotar o que
       ficou nela, apagá-la à mão e registrar como pendência.
   - [ ] atalhos da Área de Trabalho e do Menu Iniciar removidos;
   - [ ] valores em `HKCU\...\Run` e `HKCU\...\Uninstall` removidos;
   - [ ] app some de Aplicativos instalados.
2. Sair e entrar de novo:
   - [ ] o app **não** inicia sozinho.
3. Reinstalar e rodar `<app>.exe --uninstall-user` a partir de uma cópia fora
   de `%LOCALAPPDATA%\Programs\<app>` (ex.: o executável baixado):
   - [ ] aparece um aviso de erro;
   - [ ] nada é removido e o app instalado continua como estava.

## 8. Regressão da instalação de máquina (validação posterior)

Numa VM separada (ou snapshot limpo), com conta **administradora**:

1. MSI silencioso:
   ```powershell
   msiexec /i "<app>.msi" /qn /l*v "$env:TEMP\msi.log"
   ```
   - [ ] instala em `C:\Program Files\<app>`, com serviço criado e rodando e
     entrada em `HKLM\...\Uninstall`;
   - [ ] a home **não** mostra "Deixar instalado neste computador";
   - [ ] a atualização continua usando o caminho de máquina.
2. EXE silencioso elevado (PowerShell como administrador):
   ```powershell
   & ".\<exe>" --silent-install
   ```
   - [ ] mesmo resultado da instalação de máquina (serviço, HKLM, Program Files).
3. Desinstalar os dois pelos caminhos normais e conferir que não sobrou nada.

## Resultado

| Seção | OK / Falha | Observações |
|---|---|---|
| 2 Primeiro uso | | |
| 3 Instalar | | |
| 4 Conferência | | |
| 5 Login | | |
| 6 Espaços/perfis | | |
| 7 Desinstalar | | |
| 8 Regressão máquina | | |
