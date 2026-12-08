# Confere que os arquivos indicados têm assinatura Authenticode válida, com carimbo de tempo,
# encadeada na raiz PCRemoto (marcas/certificado/PCRemoto-raiz-assinatura.cer). Arquivos de terceiros
# com assinatura válida própria (drivers, DLLs da Microsoft) também são aceitos.
#
#   pwsh marcas/conferir-assinatura.ps1 -Caminhos ./rustdesk, ./saida -Recursivo
#
# No runner, a raiz é instalada em LocalMachine\Root antes (o job roda como administrador).
param(
  [Parameter(Mandatory = $true)][string[]]$Caminhos,
  [switch]$Recursivo,
  [string]$Raiz = (Join-Path $PSScriptRoot 'certificado\PCRemoto-raiz-assinatura.cer')
)
$ErrorActionPreference = 'Stop'
$raizCert = New-Object Security.Cryptography.X509Certificates.X509Certificate2 $Raiz
$arquivos = foreach ($c in $Caminhos) {
  if (Test-Path $c -PathType Container) {
    Get-ChildItem $c -File -Recurse:$Recursivo | Where-Object { $_.Extension -in '.exe', '.dll', '.msi' }
  } elseif (Test-Path $c) { Get-Item $c }
}
$falhas = @(); $nossos = 0
foreach ($a in $arquivos) {
  $s = Get-AuthenticodeSignature $a.FullName
  if ($s.Status -ne 'Valid') { $falhas += "$($a.Name): $($s.Status)"; continue }
  $cadeia = New-Object Security.Cryptography.X509Certificates.X509Chain
  $cadeia.ChainPolicy.RevocationMode = 'NoCheck'
  [void]$cadeia.Build($s.SignerCertificate)
  $topo = $cadeia.ChainElements[$cadeia.ChainElements.Count - 1].Certificate
  if ($topo.Thumbprint -eq $raizCert.Thumbprint) {
    if (-not $s.TimeStamperCertificate) { $falhas += "$($a.Name): sem carimbo de tempo"; continue }
    $nossos++
  }
}
"conferidos: $(@($arquivos).Count) arquivo(s), $nossos com a assinatura PCRemoto"
if ($falhas.Count) { $falhas | ForEach-Object { "FALHA $_" }; throw "$($falhas.Count) arquivo(s) sem assinatura válida" }
if (-not $nossos) { throw 'nenhum arquivo com a assinatura PCRemoto' }
