# Compila o Revesso e monta o instalador em instalador\saida.
#
#   powershell -ExecutionPolicy Bypass -File instalador\montar.ps1
#
# Precisa do Rust, do Python e do NSIS (https://nsis.sourceforge.io).
$ErrorActionPreference = 'Stop'
$raiz = Split-Path $PSScriptRoot

function Confere($passo) {
    if ($LASTEXITCODE -ne 0) { throw "$passo falhou (código $LASTEXITCODE)." }
}

$nsis = (Get-Command makensis -ErrorAction SilentlyContinue).Source
if (-not $nsis) { $nsis = Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe' }
if (-not (Test-Path $nsis)) { throw 'Falta o NSIS: https://nsis.sourceforge.io' }

$console = [Console]::OutputEncoding
Push-Location $raiz
try {
    # Sem a feature driver, que é só para testes.
    cargo build --release --locked -p revesso
    Confere 'A compilação'
    # O cargo escreve em UTF-8, e uma pasta com acento chegaria errada.
    [Console]::OutputEncoding = [Text.Encoding]::UTF8
    $dados = cargo metadata --locked --no-deps --format-version 1 | ConvertFrom-Json
    Confere 'A leitura do projeto'
    $versao = ($dados.packages | Where-Object name -eq 'revesso').version
    $programa = Join-Path $dados.target_directory 'release\revesso.exe'

    # Sem isto, o programa pediria o Visual C++ no computador de quem instala.
    if ([Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($programa)) -match 'VCRUNTIME140') {
        throw 'O programa depende do VCRUNTIME140.dll. Confira .cargo\config.toml.'
    }

    $saida = Join-Path $PSScriptRoot 'saida'
    New-Item -ItemType Directory -Force $saida | Out-Null
    $licencas = Join-Path $saida 'LICENCAS.txt'
    python instalador\licencas.py $licencas
    Confere 'A lista de licenças'

    $instalador = Join-Path $saida "Revesso-$versao-x64.exe"
    & $nsis /V2 /INPUTCHARSET UTF8 "/DVERSAO=$versao" "/DPROGRAMA=$programa" "/DLICENCAS=$licencas" "/DSAIDA=$instalador" instalador\revesso.nsi
    Confere 'O instalador'
    $instalador
} finally {
    [Console]::OutputEncoding = $console
    Pop-Location
}
