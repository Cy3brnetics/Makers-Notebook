//! Minimal PCM WAV handling: parse (tolerating the "unknown length" headers
//! espeak-ng and pw-record write when streaming), re-encode with correct
//! sizes, and compute the RMS envelope the avatar pulses to.

use crate::{Result, VoiceError};

#[derive(Debug, Clone, PartialEq)]
pub struct Wav {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits: u16,
    /// Raw little-endian PCM frames.
    pub data: Vec<u8>,
}

impl Wav {
    pub fn parse(bytes: &[u8]) -> Result<Wav> {
        if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
            return Err(VoiceError::BadWav("not a RIFF/WAVE file".into()));
        }
        let mut pos = 12;
        let mut fmt: Option<(u16, u16, u32, u16)> = None;
        while pos + 8 <= bytes.len() {
            let id = &bytes[pos..pos + 4];
            let len = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
            let body = pos + 8;
            if id == b"fmt " {
                if body + 16 > bytes.len() {
                    return Err(VoiceError::BadWav("short fmt chunk".into()));
                }
                let b = &bytes[body..];
                let format = u16::from_le_bytes([b[0], b[1]]);
                let channels = u16::from_le_bytes([b[2], b[3]]);
                let rate = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
                let bits = u16::from_le_bytes([b[14], b[15]]);
                fmt = Some((format, channels, rate, bits));
            } else if id == b"data" {
                let (format, channels, sample_rate, bits) =
                    fmt.ok_or_else(|| VoiceError::BadWav("data before fmt".into()))?;
                if format != 1 && format != 0xFFFE {
                    return Err(VoiceError::BadWav(format!("unsupported format {format}")));
                }
                if bits != 16 && bits != 8 {
                    return Err(VoiceError::BadWav(format!("unsupported {bits}-bit samples")));
                }
                if channels == 0 || sample_rate == 0 {
                    return Err(VoiceError::BadWav("zero channels or rate".into()));
                }
                // Streaming writers put 0x7ffff000 or 0xffffffff here: clamp.
                let end = body.saturating_add(len).min(bytes.len());
                let frame = (channels as usize) * (bits as usize / 8);
                let usable = (end - body) / frame * frame;
                return Ok(Wav { sample_rate, channels, bits, data: bytes[body..body + usable].to_vec() });
            }
            pos = body.saturating_add(len + (len & 1));
        }
        Err(VoiceError::BadWav("no data chunk".into()))
    }

    pub fn from_pcm16_mono(sample_rate: u32, samples: &[i16]) -> Wav {
        Wav { sample_rate, channels: 1, bits: 16, data: samples.iter().flat_map(|s| s.to_le_bytes()).collect() }
    }

    fn frame_bytes(&self) -> usize {
        self.channels as usize * (self.bits as usize / 8)
    }

    pub fn frames(&self) -> usize {
        self.data.len() / self.frame_bytes().max(1)
    }

    pub fn duration_ms(&self) -> u64 {
        self.frames() as u64 * 1000 / self.sample_rate.max(1) as u64
    }

    /// Mono samples in -1..1 (channels averaged).
    pub fn mono(&self) -> Vec<f32> {
        let ch = self.channels as usize;
        let fb = self.frame_bytes();
        self.data
            .chunks_exact(fb)
            .map(|f| {
                let mut acc = 0.0f32;
                for c in 0..ch {
                    acc += if self.bits == 16 {
                        i16::from_le_bytes([f[c * 2], f[c * 2 + 1]]) as f32 / 32768.0
                    } else {
                        (f[c] as f32 - 128.0) / 128.0
                    };
                }
                acc / ch as f32
            })
            .collect()
    }

    /// A complete WAV file with correct RIFF and data sizes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(44 + self.data.len());
        let block = self.frame_bytes() as u16;
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&(36 + self.data.len() as u32).to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&self.channels.to_le_bytes());
        v.extend_from_slice(&self.sample_rate.to_le_bytes());
        v.extend_from_slice(&(self.sample_rate * block as u32).to_le_bytes());
        v.extend_from_slice(&block.to_le_bytes());
        v.extend_from_slice(&self.bits.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&(self.data.len() as u32).to_le_bytes());
        v.extend_from_slice(&self.data);
        v
    }
}

/// RMS per `frame_ms` window, 0..=1, rounded to three decimals (keeps the
/// JSON small). The last partial frame is included.
pub fn envelope(w: &Wav, frame_ms: u32) -> Vec<f32> {
    let n = (w.sample_rate as usize * frame_ms as usize / 1000).max(1);
    w.mono()
        .chunks(n)
        .map(|c| {
            let rms = (c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32).sqrt();
            (rms.min(1.0) * 1000.0).round() / 1000.0
        })
        .collect()
}

/// RMS of the last `frame_ms` of 16-bit mono PCM (mic level while
/// recording). `tail` is raw sample bytes.
pub fn level_pcm16(tail: &[u8]) -> f32 {
    let s: Vec<f32> = tail.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b) as f32 / 32768.0).collect();
    if s.is_empty() {
        return 0.0;
    }
    (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt().min(1.0)
}
