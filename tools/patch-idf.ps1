# EFOS needs one small change in ESP-IDF v5.4.2 (components/hal/usb_dwc_hal.c):
# a larger USB RX FIFO, so the QMX's 300-byte isochronous IN packets and the
# USB sound card's isochronous OUT stream fit at the same time.
# The script is idempotent and keeps the original as usb_dwc_hal.c.orig.
#
# Usage:  powershell -ExecutionPolicy Bypass -File tools\patch-idf.ps1 [-Idf <path to esp-idf v5.4.2>]
param([string]$Idf = (Join-Path $env:USERPROFILE '.espressif\esp-idf\v5.4.2'))
$ErrorActionPreference = 'Stop'
$f = Join-Path $Idf 'components\hal\usb_dwc_hal.c'
if (-not (Test-Path $f)) { throw "Not found: $f (build once first so esp-idf-sys downloads ESP-IDF, or pass -Idf)" }
$s = [IO.File]::ReadAllText($f)
if ($s.Contains('EFOS patch')) { Write-Host 'Already patched.'; exit 0 }
$old = 'fifo_config.rx_fifo_lines   = otg_dfifo_depth / 8 + 2;'
$i = $s.IndexOf($old, $s.IndexOf('USB_HAL_FIFO_BIAS_PTX:'))
if ($i -lt 0) { throw 'Expected line not found; is this ESP-IDF v5.4.2?' }
$new = "// EFOS patch: bigger RX FIFO (FS 34 -> 80 lines) for 300 B ISO IN + ISO OUT together. Original: otg_dfifo_depth / 8 + 2`n            fifo_config.rx_fifo_lines   = otg_dfifo_depth * 5 / 16;"
Copy-Item $f "$f.orig" -Force
[IO.File]::WriteAllText($f, $s.Substring(0, $i) + $new + $s.Substring($i + $old.Length), (New-Object Text.UTF8Encoding $false))
Write-Host "Patched $f. Run: cargo clean -p esp-idf-sys --release, then build."
