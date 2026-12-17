# EFOS: derle, OTA imajını üret ve karta WiFi üzerinden yükle.
# Kullanım:  .\tools\ota.ps1 -Kart 192.168.1.60
#            .\tools\ota.ps1 -Kart 192.168.1.60 -DerlemeYok
param(
    [Parameter(Mandatory = $true)][string]$Kart,
    [switch]$DerlemeYok
)
$ErrorActionPreference = "Stop"
Set-Location (Split-Path $PSScriptRoot -Parent)
. "$env:USERPROFILE\export-esp.ps1"

$elf = "D:\efb\xtensa-esp32s3-espidf\release\efos"
$bin = "D:\efb\efos.bin"

if (-not $DerlemeYok) {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "Derleme başarısız" }
}
# espflash bilgi satırlarını stderr'e yazar; Stop modunda bunlar hata sayılıyor
$ErrorActionPreference = "Continue"
espflash save-image --skip-update-check --chip esp32s3 --flash-size 16mb --partition-table partitions.csv $elf $bin
if ($LASTEXITCODE -ne 0) { throw "İmaj üretilemedi" }

# İlk denemede kart 4 MB'lık OTA bölümünü silerken bağlantı bazen sıfırlanıyor;
# bölüm silindikten sonraki deneme geçiyor. Bu yüzden en çok 3 kez denenir.
$ok = $false
for ($i = 1; $i -le 3 -and -not $ok; $i++) {
    Write-Host "Yükleniyor ($i/3): $bin -> http://$Kart/api/ota"
    curl.exe --fail-with-body -sS -X POST --data-binary "@$bin" -H "Content-Type: application/octet-stream" "http://$Kart/api/ota"
    $ok = ($LASTEXITCODE -eq 0)
    if (-not $ok) { Start-Sleep -Seconds 3 }
}
if (-not $ok) { throw "Yükleme başarısız" }
Write-Host "`nTamam, kart yeniden başlıyor."
