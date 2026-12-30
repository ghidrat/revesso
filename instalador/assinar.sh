#!/usr/bin/env bash
# Escreve o versao.json que a IDE procura: o que a versão é, assinado.
#
#   assinar.sh <instalador> <versão> <chave privada.pem> <UPDATE_KEY> > versao.json
set -euo pipefail
instalador=$1 versao=$2 chave=$3 publica=$4

hex() { od -An -v -tx1 | tr -d ' \n'; }
desiste() { echo "$1" >&2; exit 1; }

[[ $versao =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || desiste "Versão inválida: $versao"
# Com a chave errada ninguém conseguiria atualizar, nem para a versão que corrigisse isso.
par=$(openssl pkey -in "$chave" -pubout -outform DER | tail -c 32 | hex)
[[ $par == "$publica" ]] || desiste "A chave não é o par da UPDATE_KEY de crates/app/src/project.rs."

texto=$(mktemp)
printf '{"app":"revesso","target":"windows-x64","version":"%s","size":%s,"sha256":"%s"}' \
  "$versao" "$(stat -c %s "$instalador")" "$(sha256sum < "$instalador" | cut -d' ' -f1)" > "$texto"
assinatura=$(openssl pkeyutl -sign -rawin -inkey "$chave" -in "$texto" | hex)
[[ ${#assinatura} == 128 ]] || desiste "O openssl não assinou."
printf '{"release":"%s","signature":"%s"}\n' "$(sed 's/"/\\"/g' "$texto")" "$assinatura"
