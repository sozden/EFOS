# Web yükleyici (docs/) dosyalarını dist\efos-<sürüm>.bin birleşik görüntüsünden üretir.
# Kullanım: .\tools\web-installer.ps1 -Surum 0.13.1
# Görüntü dört parçaya bölünür; NVS (0x9000) yazılmaz, böylece güncellerken ayarlar kalır.
param([Parameter(Mandatory)][string]$Surum)
$ErrorActionPreference = "Stop"
$kok = Split-Path $PSScriptRoot -Parent
$img = [IO.File]::ReadAllBytes("$kok\dist\efos-$Surum.bin")
$dir = "$kok\docs\firmware"
New-Item -ItemType Directory -Force $dir | Out-Null
Get-ChildItem $dir -Filter *.bin | Remove-Item
function Save-Part($ad, [int]$bas, [int]$boy) {
    $b = New-Object byte[] $boy
    [Array]::Copy($img, $bas, $b, 0, $boy)
    [IO.File]::WriteAllBytes("$dir\$ad", $b)
}
Save-Part "bootloader.bin" 0 0x8000
Save-Part "partitions.bin" 0x8000 0x1000
# Boş otadata: her zaman ota_0'dan açılsın
[IO.File]::WriteAllBytes("$dir\otadata.bin", [byte[]](@(0xFF) * 0x2000))
Save-Part "efos-$Surum-app.bin" 0x20000 ($img.Length - 0x20000)
$json = [ordered]@{
    name = "EFOS"; version = $Surum; new_install_prompt_erase = $true
    builds = @(@{ chipFamily = "ESP32-S3"; parts = @(
        [ordered]@{ path = "firmware/bootloader.bin"; offset = 0 },
        [ordered]@{ path = "firmware/partitions.bin"; offset = 0x8000 },
        [ordered]@{ path = "firmware/otadata.bin"; offset = 0x19000 },
        [ordered]@{ path = "firmware/efos-$Surum-app.bin"; offset = 0x20000 }) })
} | ConvertTo-Json -Depth 6
[IO.File]::WriteAllText("$kok\docs\manifest.json", $json + "`n")
Write-Host "Tamam: docs\manifest.json, sürüm $Surum"
