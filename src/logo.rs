//! EFOS logosu: kilim rozeti, altın kabartma. Kaynak assets/logo.html,
//! tools/logo.ps1 ile saydam görüntüye çevrilir.

/// Açılış ekranı için 160×160
pub static BIG: &[u8] = include_bytes!("../assets/logo_160.bin");
/// Durum şeridi için 28×28
pub static SMALL: &[u8] = include_bytes!("../assets/logo_28.bin");
