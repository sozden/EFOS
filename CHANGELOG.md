# Changelog

## 0.13.0 — first public release

- Applications: Panadapter, Radio, Meters, Propagation, DX Cluster, FT8 Log, Clock,
  CW Trainer, RF Calc, Files, Settings, System; second home page with Notes, Paint,
  Calculator and Music.
- QMX / QMX+ over one USB cable: CAT, I/Q audio for the panadapter and FT8, receiver
  audio on a USB sound card at the same time as the radio.
- Memory: the radio screen shares the full-screen drawing buffer with the other
  applications (opening Radio with little free PSRAM used to restart the board);
  FT8 collects audio only in USB/DIGI mode.
- Fixed IP address is now optional (web page → Wi-Fi); the default is DHCP.
- `tools/patch-idf.ps1` applies the ESP-IDF USB FIFO change needed for building.
