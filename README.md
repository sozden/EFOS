# EFOS — Efsane OS

*[Türkçe](README.tr.md)*

A touch-screen "operating system" for the radio shack, running on the
**Waveshare ESP32-S3-Touch-LCD-4.3** (800×480, 16 MB flash, 8 MB PSRAM).
It pairs with a **QRP Labs QMX / QMX+** over USB and adds an internet radio,
propagation and DX cluster screens, an FT8 log, a panadapter and a few
everyday tools, all on one small board with no PC needed.

*Efsane* means "legend" in Turkish. Written in Rust (esp-idf-svc) by TA4SO.

![Home screen](docs/screenshots/home-1.png)

## Applications

| | |
|---|---|
| **Panadapter** | Spectrum + waterfall from the QMX's I/Q audio. LSB/USB/CW/AM/DIGI, band buttons with per-band memory, zoom ×1–×16, tap or drag to tune, FT8 and DX-cluster labels on the spectrum, built-in CW decoder, display settings, and the receiver audio on the USB speaker. |
| **Radio** | Internet radio (MP3/AAC/FLAC) on a USB sound card, 25 preset stations, editable from the web page. |
| **Meters** | Frequency, mode, S-meter; power and SWR while the QMX transmits. |
| **Propagation** | Solar flux, sunspots, K/A index, HF band conditions (hamqsl.com). |
| **DX Cluster** | Live spots from a DXSpider node, band filter, country lookup (cty.dat). |
| **FT8 Log** | Decodes FT8 from the QMX audio on the board itself (ft8_lib). |
| **Clock** | Local time and UTC, station callsign and grid. |
| **CW Trainer** | Koch-style Morse practice with adjustable speed, Farnsworth spacing and tone. |
| **RF Calc** | LC resonance, SWR, power, antenna and coax loss calculators. |
| **Files** | SD card browser with BMP viewer. |
| **Notes / Paint / Calculator / Music** | Second home page: on-screen keyboard notes, finger painting saved to SD, calculator, MP3/AAC/FLAC player for files on the SD card. |
| **Settings / System** | Network, time zone, station, SD card, firmware and memory information. |

More screens: [docs/screenshots](docs/screenshots).

| Panadapter | Radio | DX Cluster |
|---|---|---|
| ![](docs/screenshots/panadapter.png) | ![](docs/screenshots/radio.png) | ![](docs/screenshots/dx-cluster.png) |

## Hardware

- Waveshare **ESP32-S3-Touch-LCD-4.3** (the "QMXPan" board).
- A **USB 2.0 hub** on the board's USB port, with:
  - the **QMX / QMX+** (one USB cable carries both CAT and I/Q audio; set the QMX to I/Q mode),
  - optionally a **USB sound card** with a speaker for the radio, music and receiver audio.
- Optional **microSD card** (FAT32, up to 32 GB). Insert it before powering on.

## Safety

EFOS only *reads* the QMX and sends receive-side settings (frequency `FA`, mode `MD`).
None of the screens makes the radio transmit. The web API has one diagnostic endpoint,
`/api/qmxtx`, that keys the QMX for at most 4 seconds on 20 m to measure power and SWR;
use it only with an antenna or dummy load connected.

The web interface has **no password**. Anyone on your local network can change settings,
upload files and install firmware. Do not expose the board to the internet.

## Installing

### From the browser (easiest)

Open **https://sozden.github.io/EFOS/** in Chrome, Edge or Opera on a computer, connect the
board's **UART** USB-C port and press **Install EFOS**. If it does not connect, hold BOOT,
press RESET, release BOOT and try again.

### Ready-made firmware

Download `efos-<version>.bin` from [Releases](../../releases) and write it at address 0
(the image contains the bootloader, partition table and application):

```
espflash write-bin --chip esp32s3 0x0 efos-<version>.bin
```

or with esptool: `esptool.py --chip esp32s3 write_flash 0x0 efos-<version>.bin`.

Later updates can be installed over Wi-Fi from the board's web page (`efos-<version>-app.bin`).

### First start

1. With no Wi-Fi saved, EFOS opens an open access point named **EFOS-Setup**.
   Join it and open the address shown on the screen.
2. Choose your network and enter the password. The board restarts and joins it.
3. Open **http://efos.local** (or the IP shown on the home screen) and set your callsign,
   grid and time zone. You can also give the board a fixed address there.

## Building from source

Requirements: Rust with the `esp` toolchain ([espup](https://github.com/esp-rs/espup)),
`ldproxy`, `espflash`. ESP-IDF v5.4.2 is downloaded by the build.

1. Build once: `cargo build --release`.
2. Apply the USB FIFO patch to ESP-IDF (needed for the QMX audio and the sound card to
   work at the same time), then rebuild the IDF part:
   ```
   powershell -ExecutionPolicy Bypass -File tools\patch-idf.ps1
   cargo clean -p esp-idf-sys --release
   cargo build --release
   ```
3. Flash over USB: `tools\flash.ps1 -Port COMx -DerlemeYok`, or over Wi-Fi:
   `tools\ota.ps1 -Kart <board ip> -DerlemeYok`.

`.cargo/config.toml` puts the build output in `D:/efb` because ESP-IDF on Windows needs
a short path; change `target-dir` for your machine.

## Third-party components

- [ft8_lib](https://github.com/kgoba/ft8_lib) by Karlis Goba — MIT (`components/ft8_lib`)
- Espressif `usb_host_cdc_acm` — Apache-2.0, local copy with the notification
  endpoint disabled (`components/usb_host_cdc_acm`)
- Espressif `usb_host_uac`, `esp_audio_codec`, `mdns` — fetched by the component manager
- Source Sans Pro fonts — SIL Open Font License 1.1
- `cty.dat` country file by Jim Reisert AD1C ([country-files.com](https://www.country-files.com))
- Propagation data: [hamqsl.com](https://www.hamqsl.com) (N0NBH)

## Thanks

To TA2GY Cem Karagöz and TA7MVL Mevlüt Zengin, who tested QMXPan, the project the
panadapter in EFOS comes from.

To TA3LEO Alper Bektaş, who reported the Wi-Fi setup problem fixed in 0.13.3 and helped
track it down.

## License

GNU General Public License v3.0 or later — see [LICENSE](LICENSE).
