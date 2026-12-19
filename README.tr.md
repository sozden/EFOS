# EFOS — Efsane OS

*[English](README.md)*

Telsiz odası için dokunmatik bir "işletim sistemi". **Waveshare ESP32-S3-Touch-LCD-4.3**
(800×480, 16 MB flash, 8 MB PSRAM) kartında çalışır. **QRP Labs QMX / QMX+** ile USB
üzerinden konuşur; yanına internet radyosu, propagasyon ve DX cluster ekranları, FT8
kütüğü, panadapter ve birkaç günlük araç ekler. Bilgisayar gerekmez.

Rust (esp-idf-svc) ile yazıldı. Yazan: TA4SO.

![Ana ekran](docs/screenshots/home-1.png)

## Uygulamalar

| | |
|---|---|
| **Panadapter** | QMX'in I/Q sesinden spektrum + şelale. LSB/USB/CW/AM/DIGI, bant belleği olan bant düğmeleri, ×1–×16 yakınlaştırma, dokunarak ya da sürükleyerek ayar, spektrum üstünde FT8 ve DX cluster etiketleri, CW çözücü, görüntü ayarları, alıcı sesi USB hoparlörden. |
| **Radio** | USB ses kartından internet radyosu (MP3/AAC/FLAC), 25 hazır istasyon, web sayfasından düzenlenir. |
| **Meters** | Frekans, mod, S-metre; QMX gönderirken güç ve SWR. |
| **Propagation** | Güneş akısı, leke sayısı, K/A indeksi, HF bant durumu (hamqsl.com). |
| **DX Cluster** | DXSpider düğümünden canlı spotlar, bant süzgeci, ülke bulma (cty.dat). |
| **FT8 Log** | QMX sesinden FT8'i kartın kendisinde çözer (ft8_lib). |
| **Clock** | Yerel saat ve UTC, çağrı işareti ve grid. |
| **CW Trainer** | Koch yöntemiyle Mors çalışması; hız, Farnsworth aralığı ve ton ayarlı. |
| **RF Calc** | LC rezonans, SWR, güç, anten ve koaks kaybı hesapları. |
| **Files** | SD kart gezgini, BMP görüntüleyici. |
| **Notes / Paint / Calculator / Music** | İkinci ana sayfa: ekran klavyeli notlar, SD'ye kaydedilen parmakla çizim, hesap makinesi, SD karttaki MP3/AAC/FLAC dosyaları için çalar. |
| **Settings / System** | Ağ, saat dilimi, istasyon, SD kart, yazılım ve bellek bilgisi. |

Diğer ekranlar: [docs/screenshots](docs/screenshots).

## Donanım

- Waveshare **ESP32-S3-Touch-LCD-4.3** ("QMXPan" kartı).
- Kartın USB girişine bir **USB 2.0 hub**; hub'a:
  - **QMX / QMX+** (tek kablo hem CAT hem I/Q ses taşır; QMX I/Q kipinde olmalı),
  - isteğe bağlı, hoparlörlü bir **USB ses kartı** (radyo, müzik ve alıcı sesi için).
- İsteğe bağlı **microSD kart** (FAT32, en çok 32 GB). Kart kapalıyken takın.

## Güvenlik

EFOS QMX'i yalnız *okur* ve alış ayarlarını gönderir (frekans `FA`, mod `MD`). Hiçbir
ekran telsizi göndermeye geçirmez. Web API'de güç ve SWR ölçmek için QMX'i 20 m'de en
çok 4 saniye gönderime geçiren bir tanı ucu (`/api/qmxtx`) vardır; yalnız anten ya da
yapay yük bağlıyken kullanın.

Web arayüzünde **parola yoktur**. Yerel ağdaki herkes ayarları değiştirebilir, dosya
yükleyebilir ve yazılım kurabilir. Kartı internete açmayın.

## Kurulum

### Tarayıcıdan (en kolayı)

Bilgisayarda Chrome, Edge ya da Opera ile **https://sozden.github.io/EFOS/** adresini açın,
kartın **UART** yazan USB-C girişini bağlayıp **Install EFOS** düğmesine basın. Bağlanmazsa
BOOT basılıyken RESET'e basın, BOOT'u bırakıp yeniden deneyin.

### Hazır yazılım

[Releases](../../releases) sayfasından `efos-<sürüm>.bin` dosyasını indirip 0 adresine
yazın (görüntü önyükleyiciyi, bölüm tablosunu ve uygulamayı içerir):

```
espflash write-bin --chip esp32s3 0x0 efos-<sürüm>.bin
```

ya da esptool ile: `esptool.py --chip esp32s3 write_flash 0x0 efos-<sürüm>.bin`.

Sonraki güncellemeler kartın web sayfasından Wi-Fi ile kurulabilir (`efos-<sürüm>-app.bin`).

### İlk açılış

1. Kayıtlı Wi-Fi yoksa EFOS **EFOS-Setup** adlı açık bir erişim noktası açar. Ona
   bağlanıp ekranda yazan adresi açın.
2. Ağınızı seçip parolayı girin. Kart yeniden başlar ve ağa bağlanır.
3. **http://efos.local** adresini (ya da ana ekranda yazan IP'yi) açıp çağrı işareti,
   grid ve saat dilimini girin. Karta sabit bir adres de buradan verilebilir.

## Kaynaktan derleme

Gerekenler: `esp` araç zinciriyle Rust ([espup](https://github.com/esp-rs/espup)),
`ldproxy`, `espflash`. ESP-IDF v5.4.2'yi derleme kendisi indirir.

1. Bir kez derleyin: `cargo build --release`.
2. ESP-IDF'e USB FIFO yamasını uygulayın (QMX sesi ile ses kartının aynı anda çalışması
   için gerekli), sonra IDF kısmını yeniden derleyin:
   ```
   powershell -ExecutionPolicy Bypass -File tools\patch-idf.ps1
   cargo clean -p esp-idf-sys --release
   cargo build --release
   ```
3. USB ile yükleme: `tools\flash.ps1 -Port COMx -DerlemeYok`, Wi-Fi ile:
   `tools\ota.ps1 -Kart <kart ip> -DerlemeYok`.

`.cargo/config.toml` derleme çıktısını `D:/efb` klasörüne koyar, çünkü ESP-IDF Windows'ta
kısa bir yol ister; `target-dir` değerini kendi bilgisayarınıza göre değiştirin.

## Üçüncü taraf bileşenler

- [ft8_lib](https://github.com/kgoba/ft8_lib), Karlis Goba — MIT (`components/ft8_lib`)
- Espressif `usb_host_cdc_acm` — Apache-2.0, bildirim ucu kapatılmış yerel kopya
  (`components/usb_host_cdc_acm`)
- Espressif `usb_host_uac`, `esp_audio_codec`, `mdns` — bileşen yöneticisi indirir
- Source Sans Pro yazı tipleri — SIL Open Font License 1.1
- `cty.dat` ülke dosyası, Jim Reisert AD1C ([country-files.com](https://www.country-files.com))
- Propagasyon verisi: [hamqsl.com](https://www.hamqsl.com) (N0NBH)

## Teşekkür

EFOS'taki panadapterin geldiği QMXPan projesini deneyen TA2GY Cem Karagöz ve
TA7MVL Mevlüt Zengin'e teşekkürler.

0.13.3'te düzeltilen Wi-Fi kurulum sorununu bildiren ve nedeninin bulunmasına yardım eden
TA3LEO Alper Bektaş'a teşekkürler.

## Lisans

GNU Genel Kamu Lisansı v3.0 ya da sonrası — [LICENSE](LICENSE) dosyasına bakın.
