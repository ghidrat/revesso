![Revesso: todo código de IA tem um avesso](marca/capa.png)

# Revesso

IDE nativa em Rust e GPUI, sem Electron, para trabalhar com agentes de IA sem perder o controle do código.

**Rever + avesso.** O avesso é o lado de trás do bordado, onde aparecem os nós e os atalhos, e era por ele que se julgava o trabalho. Aqui é igual: o agente mostra a frente, e o Revesso mostra o que ele fez de verdade. Revesso também é palavra antiga, para o que está virado ao contrário: o que não serve, volta.

Feito para Windows 10 e 11. Em desenvolvimento, para uso pessoal.

## O que tem

- **Revisão por trecho.** Tudo o que muda na pasta durante um turno aparece como diff, mesmo o que foi feito por comando. Dá para aceitar ou rejeitar por trecho, por arquivo ou tudo, e desfazer a última decisão.
- **Não citado.** O arquivo que o agente mudou sem contar ganha uma etiqueta.
- **Prova.** O teste do projeto roda pelo Revesso, não pela palavra do agente. O selo vale só para aqueles arquivos: qualquer mudança depois o deixa vazio.
- **Erros do agente à vista.** Quando o agente termina, o Revesso confere os arquivos que ele mudou e mostra quantos erros há em cada um, no chat e na revisão.
- **Duelo.** O mesmo pedido para dois agentes, cada um numa cópia da pasta. Um mapa mostra onde concordam e onde discordam, e você monta o resultado com o melhor de cada um.
- **Passar a conversa.** Acabou a cota de um agente? Outro continua com a conversa junto.
- **Skills.** Criar, importar, instalar e publicar, com conferência e leitura antes.
- **Perfil e badges.** Sua marca em ponto cruz, badges pelo jeito de trabalhar e um cartão em imagem para postar.
- **Aparência.** Fundo, destaque, cores do código, fonte, cantos e animações, com contraste garantido. Exporta e importa em um arquivo.
- **TypeScript, JavaScript e Python de verdade.** Erros enquanto você digita, sugestões com import automático, explicação ao passar o mouse, parâmetros da chamada, ir para a definição e uma lista de erros que vira pedido para o agente.
- Editor com destaque de sintaxe (Rust, TS, TSX, JS, Python, TOML, JSON), terminal PowerShell e git com commit dos arquivos marcados.

O editor abre texto UTF-8 de até 64 MB e, ao salvar, avisa se o arquivo mudou fora do Revesso.

## Agentes

Os agentes são os programas oficiais, ligados por ACP (Agent Client Protocol). O login é o deles: o Revesso nunca vê senha nem token e não usa chave de API.

| Agente | Como roda | Entrar | Custo, conferido em 29/12/2026 |
|---|---|---|---|
| OpenCode | `opencode acp` | `opencode auth login` | Grátis com modelo local; plano Go |
| GitHub Copilot | `copilot --acp --stdio` | `copilot login` | Plano grátis, sem cartão |
| Antigravity | `agy acp` | `agy login` | Plano grátis com limite semanal, 18 anos ou mais |
| Junie | `junie --acp true` | `/account` dentro dele | Junie Lite grátis; as páginas da JetBrains discordam se continua em 2027 |
| Codex | `codex-acp` | `codex login` | ChatGPT Plus ou maior |
| Kimi | `kimi acp` | `kimi login` | Assinatura |
| Claude Code | `claude`, num terminal dentro da janela | dentro dele | Assinatura |

O Claude Code fica no terminal porque a Anthropic não permite que outros apps ofereçam o login dela nem usem a assinatura por trás. A revisão funciona igual.

### De graça e sem limite de uso: modelo no seu computador

1. Instale o [Ollama](https://ollama.com) e o [OpenCode](https://opencode.ai).
2. Baixe um modelo que caiba na memória. Com 16 GB, `qwen3.5:9b` ou `granite4.2:8b`.
3. Aumente o contexto, que vem curto demais para código, e reinicie o Ollama:

```powershell
setx OLLAMA_CONTEXT_LENGTH 64000
```

No Revesso, escolha OpenCode e depois o modelo local na lista.

Os modelos grátis da própria OpenCode ficam de fora desta lista: a equipe [respondeu](https://github.com/anomalyco/opencode/issues/49144) que eles são só para os clientes dela.

## Erros e sugestões no código

Quem entende o código é um programa por linguagem, que precisa estar instalado no seu computador: o TypeScript, da Microsoft, e o ty, da Astral. Os dois são nativos e leves. Sem eles, o editor funciona normalmente e a barra de baixo oferece a instalação.

TypeScript e JavaScript, com o [TypeScript](https://www.typescriptlang.org) 7.1 ou mais novo (pede o Node):

```powershell
npm install -g typescript@latest
```

Python, com o [ty](https://docs.astral.sh/ty/) (pede o [uv](https://docs.astral.sh/uv/)):

```powershell
uv tool install ty@latest
```

- O TypeScript usado é o do seu computador, mesmo que o projeto tenha outro. Quando a versão principal é diferente, a barra de baixo avisa.
- No Python, vale o ambiente `.venv` do projeto, se houver.
- Clicar na versão, na barra de baixo, reinicia o programa.
- Um programa que ninguém usa é fechado depois de dois minutos.
- Arquivo acima de 4 MB abre no editor, mas sem erros nem sugestões.

## Instalar e atualizar

O instalador é só para o seu usuário e não pede administrador. Ele cria o atalho no menu Iniciar e, se você quiser, na área de trabalho e no menu das pastas ("Abrir com Revesso"). Para remover, use Aplicativos, nas Configurações do Windows. Suas preferências só saem se você marcar.

O Windows avisa que o editor é desconhecido quando o instalador vem da internet, porque ele ainda não tem um certificado pago. O Controle Inteligente de Aplicativos do Windows 11, onde estiver ligado, pode bloquear o Revesso pelo mesmo motivo.

O Revesso procura versões novas dez segundos depois de abrir e a cada seis horas. Quando acha, baixa, confere e instala enquanto você trabalha, sem fechar nada. A versão nova entra na próxima vez que ele abrir, ou na hora, pelo botão **Atualizar**. Em Aparência, Versão, dá para deixar só quando você pedir.

- Só entra uma versão mais nova, assinada com a chave do projeto e com o conteúdo exato que foi assinado. Quem invadir o endereço de download não consegue trocar o programa.
- O programa antigo só sai depois que o novo está inteiro no disco. Se algo falhar, nada muda.
- Se a sua rede usa proxy, ele precisa estar na variável `HTTPS_PROXY`.
- Uma cópia compilada por você, sem o instalador, não se atualiza.

## Publicar uma versão

Falta fazer uma vez:

1. Criar a chave que assina as versões. A parte privada sai em `%USERPROFILE%\revesso-chave.pem`. Guarde o conteúdo num gerenciador de senhas: sem ele, quem já instalou não recebe mais nada.

```powershell
powershell -ExecutionPolicy Bypass -File instalador\chave.ps1
```

2. Preencher `UPDATE_KEY` em `crates/app/src/project.rs` com a parte pública, que o comando mostra.
3. No GitHub, em Settings, Environments, criar o ambiente `lancamento`. Marcar você em **Required reviewers**, limitar a etiquetas `v*` e criar nele o segredo `CHAVE_DE_ATUALIZACAO` com o conteúdo do arquivo da chave.
4. Conferir a cópia do gerenciador de senhas e apagar `revesso-chave.pem`. Um agente ou outro programa seu consegue ler esse arquivo.
5. Em Settings, General, Releases, ligar **Enable release immutability**.
6. Em Settings, Rules, criar uma regra para etiquetas `v*` que só deixe você criar, mudar e apagar.

A cada versão:

1. Mudar `version` no `Cargo.toml` da raiz, compilar uma vez para acertar o `Cargo.lock` e enviar para a `main`.
2. Criar e enviar a etiqueta, com `v` na frente: `git tag v0.2.0` e `git push origin v0.2.0`.
3. Aprovar o fluxo **Lançar versão** na aba Actions quando ele pedir. Ele monta o instalador, assina e deixa um rascunho em Releases.
4. Baixar o instalador do rascunho, testar e publicar. Só então ele chega às pessoas.

Para montar o instalador neste computador, sem publicar (precisa do [NSIS](https://nsis.sourceforge.io) e do Python):

```powershell
powershell -ExecutionPolicy Bypass -File instalador\montar.ps1
```

## Rodar

Precisa do Rust e das ferramentas de C++ do Visual Studio. `CARGO_TARGET_DIR` deve ser um caminho curto se a pasta do projeto for longa, por causa do limite de 260 caracteres do linker.

```powershell
$env:CARGO_TARGET_DIR = "$env:USERPROFILE\revesso-target"
```

```powershell
cargo run --release -p revesso
```

Aceita uma pasta, arquivos ou os dois no fim: `cargo run --release -p revesso -- caminho\da\pasta`.

| Atalho | Ação |
|---|---|
| Ctrl+O | Abrir pasta |
| Ctrl+S | Salvar |
| Ctrl+W | Fechar aba |
| Ctrl+Tab | Próxima aba |
| Ctrl+` ou Ctrl+' | Terminal |
| F12 ou Ctrl+clique | Ir para a definição |
| Alt+← | Voltar para antes do salto |
| Ctrl+Espaço | Sugestões |
| Ctrl+Shift+Espaço | Parâmetros da chamada |
| Ctrl+K, Ctrl+I | Explicação do que está no cursor |
| Ctrl+Shift+C, Ctrl+V | Copiar e colar no terminal |

No terminal, Ctrl+S, Ctrl+W e Ctrl+O vão para o programa em execução.

As preferências ficam em `%APPDATA%\revesso`. O modo do agente não é lembrado, para que um modo sem aprovações nunca volte sozinho.

## Ligar a comunidade

A vitrine e os perfis públicos saem deste repositório. Falta fazer uma vez:

1. Criar um [OAuth App](https://github.com/settings/applications/new) e marcar **Enable Device Flow**. Não precisa gerar segredo. O endereço de callback é obrigatório no formulário, mas não é usado: ponha o do repositório.
2. Preencher `GITHUB_CLIENT` em `crates/app/src/project.rs`. O client id é público.
3. Rodar o fluxo **Publicar vitrine** na aba Actions.
4. Em Settings, Branches, exigir pull request e a conferência **conferir** para a `main`.

As regras estão em [comunidade/README.md](comunidade/README.md). Badges pelo jeito de trabalhar são contadas só no seu computador. As da comunidade saem da vitrine, onde qualquer um confere.

## Como a revisão funciona

Antes de cada turno o Revesso copia os arquivos da pasta para um arquivo temporário e, no fim do turno, compara. O `.git` do projeto não é tocado.

- Segue o `.gitignore`: arquivo ignorado (um `.env`, por exemplo) não entra na revisão nem pode ser desfeito.
- Arquivo acima de 8 MB aparece, mas não dá para rejeitar. Pasta com mais de 100 mil arquivos fica sem revisão, com aviso no chat. As cópias param em 1 GB.
- Mudança feita por outro programa durante o turno também aparece como do agente. O que você salva no Revesso, não.
- O que ficou sem decisão continua no disco. Fechar o Revesso encerra a revisão.
- Se o arquivo mudou depois de mostrado, aceitar e rejeitar são recusados até você ver a versão nova.

## Estrutura

- `crates/agents`: cliente ACP. `probe` testa qualquer agente pelo terminal:
  `cargo run --release -p agents --bin probe -- opencode "oi"`
- `crates/files`: ler, gravar, listar e vigiar o disco.
- `crates/review`: cópia da pasta antes de cada turno, diff, git, prova e duelo.
- `crates/skills`: achar, conferir e instalar skills; montar a vitrine.
- `crates/language`: cliente LSP, a conversa com os programas que entendem o código.
- `crates/programs`: acha os programas instalados no computador.
- `crates/releases`: confere uma versão publicada e põe no lugar da instalada.
- `crates/app`: a janela.
- `instalador`: o instalador, a lista de licenças e a assinatura das versões.
- `comunidade`: skills e perfis publicados.
- `marca`: logo, ícone e capa, gerados por `marca/gerar.py`.

## Segurança

- O Revesso força `ask` no OpenCode para editar arquivos e rodar comandos. Outras ferramentas seguem a configuração do usuário.
- "Always allow" no OpenCode fica salvo por ele e vale para todas as ações daquele tipo no projeto, para sempre, mesmo fora do Revesso.
- Abrir a revisão roda `git status`. O Revesso desliga o `fsmonitor` do repositório, mas filtros definidos no `.git/config` (como o do LFS) ainda rodam. Não abra a revisão em pasta com `.git` de origem duvidosa.
- ACP não é sandbox: o agente roda com as permissões do seu usuário e pode ler fora da pasta.
- Os outros agentes seguem o modo mostrado no chat, definido pelo próprio CLI.
- Os agentes e os programas que entendem o código são sempre os instalados no computador, nunca os que vêm dentro do projeto aberto. O TypeScript também não baixa tipos sozinho.
- Antigravity: os termos do Google só permitem o CLI oficial sem modificação. Não extraia o token nem passe opções extras ao `agy`.
- A feature `driver` permite controlar a janela por script e abre no segundo monitor, sem tomar o foco. Só para testes, nunca em versão distribuída.
- Uma skill é um texto que o agente obedece. O Revesso confere e mostra o texto inteiro antes de instalar, mas quem decide é você.
- O comando da prova roda no seu terminal, com as suas permissões. Ele fica nas preferências do Revesso, nunca no projeto, para que abrir a pasta de outra pessoa não traga um comando junto.
- Vincular o GitHub não pede nenhuma permissão. O token serve para uma pergunta, "de quem é esta conta?", e é descartado.
- O Revesso só usa a internet para falar com o GitHub: ao procurar versões novas e, depois de um clique, ao vincular a conta e ao buscar a vitrine. Ele não envia nada sobre você nem sobre seus projetos. Os agentes usam a deles.
- A chave que assina as versões não está no projeto. O fluxo que compila não a vê, e o que assina espera a sua aprovação.

## Medir

`IDE_METRICS=1` escreve tempos de abertura e de edição no stderr.

## Licença

O código do Revesso é livre, com a [licença MIT](LICENSE): use, mude e distribua, mantendo o aviso de autoria.

## Créditos

Fonte Inter, licença OFL em `crates/app/assets/Inter-LICENSE.txt`. Ícones Lucide, licença ISC. As licenças das bibliotecas vão com o instalador, em `LICENCAS.txt`. O código usa Cascadia Mono quando instalada, senão Consolas.
