//! Espressif `esp_audio_codec` basit çözücüsü (MP3 / AAC / FLAC) için güvenli sarmalayıcı.

use std::sync::Once;

use anyhow::{bail, Result};
use esp_idf_svc::sys::codec as c;

use crate::radio::state::Codec;

static REGISTER: Once = Once::new();

pub struct Decoder {
    handle: c::esp_audio_simple_dec_handle_t,
    out: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub sample_rate: u32,
    pub channels: u8,
    pub bits: u8,
    pub bitrate: u32,
}

pub enum Step<'a> {
    /// `consumed` bayt kullanıldı, `pcm` 16 bit örnek verisi (boş olabilir)
    Ok { consumed: usize, pcm: &'a [u8] },
    /// Daha fazla girdi gerekli
    NeedMore,
}

impl Decoder {
    pub fn new(codec: Codec) -> Result<Self> {
        REGISTER.call_once(|| unsafe {
            c::esp_audio_dec_register_default();
            c::esp_audio_simple_dec_register_default();
        });
        let dec_type = match codec {
            Codec::Mp3 => c::esp_audio_simple_dec_type_t_ESP_AUDIO_SIMPLE_DEC_TYPE_MP3,
            Codec::Aac => c::esp_audio_simple_dec_type_t_ESP_AUDIO_SIMPLE_DEC_TYPE_AAC,
            Codec::Flac => c::esp_audio_simple_dec_type_t_ESP_AUDIO_SIMPLE_DEC_TYPE_FLAC,
            Codec::Unknown => bail!("unsupported format"),
        };
        let mut cfg: c::esp_audio_simple_dec_cfg_t = unsafe { core::mem::zeroed() };
        cfg.dec_type = dec_type;
        let mut handle: c::esp_audio_simple_dec_handle_t = core::ptr::null_mut();
        let r = unsafe { c::esp_audio_simple_dec_open(&mut cfg, &mut handle) };
        if r != c::esp_audio_err_t_ESP_AUDIO_ERR_OK || handle.is_null() {
            bail!("decoder could not be opened ({r})");
        }
        Ok(Self {
            handle,
            out: vec![0u8; 8192],
        })
    }

    /// Girdiden bir parça çözer.
    #[inline(never)]
    pub fn decode(&mut self, input: &[u8], eos: bool) -> Result<Step<'_>> {
        loop {
            let mut raw: c::esp_audio_simple_dec_raw_t = unsafe { core::mem::zeroed() };
            raw.buffer = input.as_ptr() as *mut u8;
            raw.len = input.len() as u32;
            raw.eos = eos;
            let mut frame: c::esp_audio_simple_dec_out_t = unsafe { core::mem::zeroed() };
            frame.buffer = self.out.as_mut_ptr();
            frame.len = self.out.len() as u32;

            let r = unsafe { c::esp_audio_simple_dec_process(self.handle, &mut raw, &mut frame) };
            if r == c::esp_audio_err_t_ESP_AUDIO_ERR_BUFF_NOT_ENOUGH {
                let need = (frame.needed_size as usize).max(self.out.len() * 2);
                if need > 256 * 1024 {
                    bail!("output buffer too large ({need})");
                }
                self.out.resize(need, 0);
                continue;
            }
            if r == c::esp_audio_err_t_ESP_AUDIO_ERR_DATA_LACK {
                return Ok(Step::NeedMore);
            }
            if r != c::esp_audio_err_t_ESP_AUDIO_ERR_OK {
                // Bozuk kare: girdiyi biraz atlayıp yeniden eşitlemeyi dene
                let skip = (raw.consumed as usize).max(1).min(input.len());
                return Ok(Step::Ok {
                    consumed: skip,
                    pcm: &[],
                });
            }
            let consumed = raw.consumed as usize;
            let n = frame.decoded_size as usize;
            if consumed == 0 && n == 0 {
                return Ok(Step::NeedMore);
            }
            return Ok(Step::Ok {
                consumed,
                pcm: &self.out[..n],
            });
        }
    }

    pub fn info(&self) -> Option<Info> {
        let mut info: c::esp_audio_simple_dec_info_t = unsafe { core::mem::zeroed() };
        let r = unsafe { c::esp_audio_simple_dec_get_info(self.handle, &mut info) };
        if r != c::esp_audio_err_t_ESP_AUDIO_ERR_OK || info.sample_rate == 0 {
            return None;
        }
        Some(Info {
            sample_rate: info.sample_rate,
            channels: info.channel,
            bits: info.bits_per_sample,
            bitrate: info.bitrate,
        })
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { c::esp_audio_simple_dec_close(self.handle) };
    }
}

// Tutamaç yalnızca tek bir görevden kullanılır.
unsafe impl Send for Decoder {}
