# Comunidade do Revesso

Skills e perfis que aparecem na vitrine do aplicativo. Cada arquivo entra por pull request, passa por uma conferência automática e é lido por uma pessoa antes de ser aceito.

## Publicar

Pelo Revesso: vincule o GitHub em **Perfil** e use **Publicar perfil**, ou o ícone de enviar ao lado de uma skill. O navegador abre com o texto pronto; o GitHub cria o fork e o pull request para você.

Pelo git, os arquivos ficam assim:

```text
comunidade/skills/<nome>/SKILL.md
comunidade/pessoas/<login>.md
```

Todo arquivo é assinado com seu login e número do GitHub. O número está em `https://api.github.com/users/<login>`, no campo `id`.

```markdown
---
name: commits-claros
description: Escreve mensagens de commit curtas que dizem o porquê. Use ao fazer commit.
metadata:
  author: seu-login#123
---

# Commits claros

1. Leia o diff inteiro antes de escrever.
```

## O que é recusado

Uma skill é um texto que o agente obedece. Por isso a vitrine só aceita o que dá para ler por inteiro:

- só arquivos `.md`, até 20 por skill e 64 KB cada, com nomes simples;
- nada de letras invisíveis, blocos codificados ou comandos que rodam ao abrir;
- nada de baixar e executar na mesma linha (`curl … | sh` e parecidos);
- nada de `allowed-tools` ou `hooks`, que mudariam as permissões do agente;
- ninguém muda nem apaga o que é de outra pessoa.

Passar na conferência não prova que uma skill é boa ou segura. Leia antes de instalar.

## Conferir no seu computador

```powershell
cargo run -p skills --bin shelf -- comunidade
```

## Para quem cuida do repositório

- `conferir.yml` roda em cada pull request, só com permissão de leitura, usando a versão da conferência que já está na `main`.
- `vitrine.yml` roda depois do merge e grava tudo em `index.json`, na branch `vitrine`. É esse arquivo que o aplicativo baixa.
- Leia o texto inteiro antes do merge. A conferência pega truques conhecidos, não má intenção.
