# Assina com Authenticode (SHA-256 + carimbo de tempo) os arquivos indicados.
#
#   pwsh marcas/assinar.ps1 -Caminhos ./rustdesk -Recursivo     # exe/dll do app ainda sem assinatura
#   pwsh marcas/assinar.ps1 -Caminhos ./saida/MEDALRemoto.exe, ./saida/MEDALRemoto.msi
#
# Certificado: PFX em base64 na variável WIN_SIGN_PFX_B64 e senha em WIN_SIGN_PFX_SENHA
# (secrets do repositório). Arquivos que já têm assinatura válida de terceiros (drivers,
# DLLs da Microsoft) são mantidos como estão.
param(
  [Parameter(Mandatory = $true)][string[]]$Caminhos,
  [switch]$Recursivo
)
$ErrorActionPreference = 'Stop'
if (-not $env:WIN_SIGN_PFX_B64 -or -not $env:WIN_SIGN_PFX_SENHA) { throw 'WIN_SIGN_PFX_B64/WIN_SIGN_PFX_SENHA ausentes' }

$signtool = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\signtool.exe' |
  Sort-Object { [version]($_.Directory.Parent.Name) } | Select-Object -Last 1
if (-not $signtool) { throw 'signtool.exe não encontrado' }

$tmp = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { [IO.Path]::GetTempPath() }
$pfx = Join-Path $tmp ("assinatura-" + [guid]::NewGuid().ToString('N') + '.pfx')
[IO.File]::WriteAllBytes($pfx, [Convert]::FromBase64String($env:WIN_SIGN_PFX_B64))
try {
  $arquivos = foreach ($c in $Caminhos) {
    if (Test-Path $c -PathType Container) {
      Get-ChildItem $c -File -Recurse:$Recursivo | Where-Object { $_.Extension -in '.exe', '.dll' }
    } elseif (Test-Path $c) { Get-Item $c }
  }
  $assinar = @($arquivos | Where-Object { (Get-AuthenticodeSignature $_.FullName).Status -eq 'NotSigned' })
  if (-not $assinar.Count) { throw "nada para assinar em: $($Caminhos -join ', ')" }
  # Em lotes, para não estourar a linha de comando; três servidores de carimbo em sequência.
  $tsas = 'http://timestamp.digicert.com', 'http://timestamp.sectigo.com', 'http://timestamp.globalsign.com/tsa/r6advanced1'
  for ($i = 0; $i -lt $assinar.Count; $i += 20) {
    $lote = $assinar[$i..([Math]::Min($i + 19, $assinar.Count - 1))].FullName
    $ok = $false
    foreach ($tsa in $tsas) {
      & $signtool.FullName sign /fd sha256 /f $pfx /p $env:WIN_SIGN_PFX_SENHA /tr $tsa /td sha256 /q @lote
      if ($LASTEXITCODE -eq 0) { $ok = $true; break }
      Write-Warning "carimbo de tempo falhou em $tsa; tentando o próximo"
    }
    if (-not $ok) { throw 'assinatura falhou em todos os servidores de carimbo de tempo' }
  }
  "assinados: $($assinar.Count) arquivo(s)"
  $assinar | ForEach-Object { "  $($_.Name)" }
} finally {
  Remove-Item $pfx -Force -ErrorAction SilentlyContinue
}
