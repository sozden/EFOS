# EFOS: assets/logo.html dosyasını Edge ile saydam PNG'ye çizer ve kartın
# kullandığı ham biçime çevirir: [genişlik u16][yükseklik u16] + piksel başına
# RGB565 (küçük uçlu, 2 bayt) + alfa (1 bayt). Çıktılar assets/logo_<boy>.bin.
param([int[]]$Boylar = @(160, 28))
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
$kok = Split-Path $PSScriptRoot -Parent
$html = Join-Path $kok "assets\logo.html"
$edge = "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe"
$prof = Join-Path $env:TEMP "efos-logo-edge"

foreach ($n in $Boylar) {
    $png = Join-Path $kok "assets\logo_$n.png"
    $bin = Join-Path $kok "assets\logo_$n.bin"
    if (Test-Path $png) { Remove-Item $png }
    $url = "file:///" + ($html -replace '\\', '/') + "#$n"
    $p = Start-Process -FilePath $edge -PassThru -Wait -WindowStyle Hidden -ArgumentList @(
        "--headless=new", "--disable-gpu", "--hide-scrollbars", "--user-data-dir=$prof",
        "--default-background-color=00000000", "--force-device-scale-factor=1",
        "--window-size=$n,$n", "--screenshot=$png", $url)
    if (-not (Test-Path $png)) { throw "PNG üretilemedi: $png" }

    $bmp = [System.Drawing.Bitmap]::FromFile($png)
    $out = New-Object byte[] (4 + $bmp.Width * $bmp.Height * 3)
    $out[0] = $bmp.Width -band 0xFF; $out[1] = $bmp.Width -shr 8
    $out[2] = $bmp.Height -band 0xFF; $out[3] = $bmp.Height -shr 8
    $i = 4; $dolu = 0
    for ($y = 0; $y -lt $bmp.Height; $y++) {
        for ($x = 0; $x -lt $bmp.Width; $x++) {
            $c = $bmp.GetPixel($x, $y)
            # Bayt tipinde kaydırma taşar; önce tam sayıya çevir
            $v = (([int]$c.R -shr 3) -shl 11) -bor (([int]$c.G -shr 2) -shl 5) -bor ([int]$c.B -shr 3)
            $out[$i] = $v -band 0xFF; $out[$i + 1] = $v -shr 8; $out[$i + 2] = $c.A
            if ($c.A -gt 0) { $dolu++ }
            $i += 3
        }
    }
    $bmp.Dispose()
    [System.IO.File]::WriteAllBytes($bin, $out)
    "logo_$n : $($n)x$($n), $dolu dolu piksel, $($out.Length) bayt"
}
