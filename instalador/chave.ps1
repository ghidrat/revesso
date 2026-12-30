# Cria a chave que assina as versões novas. Rode uma vez só.
#
#   powershell -ExecutionPolicy Bypass -File instalador\chave.ps1
#
# A parte privada fica em %USERPROFILE%\revesso-chave.pem, fora do projeto. Quem tiver esse
# arquivo pode publicar uma atualização em seu nome, e sem ele ninguém consegue atualizar.
$ErrorActionPreference = 'Stop'
$chave = Join-Path $env:USERPROFILE 'revesso-chave.pem'
if (Test-Path $chave) { throw "Já existe uma chave em $chave." }

$openssl = (Get-Command openssl -ErrorAction SilentlyContinue).Source
if (-not $openssl) { $openssl = Join-Path $env:ProgramFiles 'Git\usr\bin\openssl.exe' }
if (-not (Test-Path $openssl)) { throw 'Falta o openssl, que vem com o Git para Windows.' }

& $openssl genpkey -algorithm ed25519 -out $chave
if ($LASTEXITCODE -ne 0) { throw 'O openssl não criou a chave.' }
$texto = & $openssl pkey -in $chave -pubout
$bytes = [Convert]::FromBase64String(($texto | Where-Object { $_ -notmatch '-----' }) -join '')
# Os 32 últimos bytes são a chave; antes vem só o nome do algoritmo.
$publica = -join ($bytes[-32..-1] | ForEach-Object { $_.ToString('x2') })

"Chave privada: $chave"
'1. Guarde o conteúdo dela num gerenciador de senhas e no segredo do GitHub.'
'2. Confira as duas cópias e apague o arquivo: qualquer programa seu consegue ler.'
'Não rode este comando de novo. Uma chave nova não serve para quem já instalou.'
''
'Em crates\app\src\project.rs:'
"const UPDATE_KEY: &str = `"$publica`";"
