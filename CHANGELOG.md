# Changelog

## 0.13.3 (unreleased)

- Wi-Fi setup: if the board cannot join your network, the Settings screen and the web page now show why.
- Wi-Fi setup: the page had two "Save and restart" buttons, and the second one discarded the typed Wi-Fi password. The fixed address now has its own section, hidden during setup.
- Wi-Fi: older routers that offer only WPA security are accepted; before, they were refused.
- Wi-Fi setup: hidden networks can be typed in, the password can be shown, and the page warns when no network or password was entered.

## 0.13.2

- Radio: a new installation now starts with the 25 preset stations; before, only 4 were built in.

## 0.13.1

- Wi-Fi updates no longer restart the board halfway: the display interrupt read the
  PSRAM frame buffer while the flash cache was briefly off (`LCD_RGB_ISR_IRAM_SAFE` off).
- DX Cluster: the screen redraws at most once a second, and country lookups use a
  sorted index instead of scanning cty.dat (CPU 0 was fully busy, watchdog warnings).
- Meters: redraws at most 5 times a second and only the card whose value changed.
- Full-screen redraws no longer copy the old screen first (calculator, CW Trainer,
  DX Cluster, FT8 Log, Propagation, RF Calc).
- Internal RAM: Wi-Fi/lwIP buffers may use PSRAM, only allocations up to 512 bytes
  are forced into internal RAM, smaller task stacks. Free internal RAM while the
  radio plays went from 4-9 KB to about 26-37 KB.
- Smaller firmware (3.85 MB → 3.38 MB): ESP-IDF built for size, LTO for Rust, the FT8
  self-test recording moved to the SD card (`/efos/ft8_test.wav`).
- `/api/diag`: free memory and per-task CPU and stack use.
- `/api/status`: `reset`, the reason for the last restart.

## 0.13.0 — first public release

- Applications: Panadapter, Radio, Meters, Propagation, DX Cluster, FT8 Log, Clock,
  CW Trainer, RF Calc, Files, Settings, System; second home page with Notes, Paint,
  Calculator and Music.
- QMX / QMX+ over one USB cable: CAT, I/Q audio for the panadapter and FT8, receiver
  audio on a USB sound card at the same time as the radio.
- Memory: the radio screen shares the full-screen drawing buffer with the other
  applications (opening Radio with little free PSRAM used to restart the board);
  FT8 collects audio only in USB/DIGI mode.
- Memory: the home screen image is cached in flash, so the home screen and the
  applications share one full-screen buffer (about 900 KB more free PSRAM).
- Radio: software AES for https streams (hardware AES needed internal RAM that was
  not always there) and no busy loop when a stream gives up.
- Fixed IP address is now optional (web page → Wi-Fi); the default is DHCP.
- `tools/patch-idf.ps1` applies the ESP-IDF USB FIFO change needed for building.
