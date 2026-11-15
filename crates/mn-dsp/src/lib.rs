//! Audio and baseband RF signal inspection (Phase 10, §3.14.13): load audio
//! (WAV, FLAC, OGG/Vorbis, MP3 via symphonia) and I/Q recordings (stereo I/Q
//! WAV, SigMF, raw cu8/cs16/cf32), draw spectrograms and spectra, and decode
//! DTMF, CTCSS tones, CW Morse and APRS (Bell 202 AFSK 1200, AX.25 UI frames).

#![allow(clippy::needless_range_loop)]

pub mod afsk;
pub mod cw;
pub mod iq;
pub mod sdr;
pub mod spectro;
pub mod tones;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

#[derive(Debug, thiserror::Error)]
pub enum DspError {
    #[error("{0}")]
    Format(String),
    #[error("decode: {0}")]
    Decode(#[from] SymError),
}

pub type Result<T> = std::result::Result<T, DspError>;

/// Longest audio accepted: 30 minutes at 48 kHz per channel.
pub const MAX_SAMPLES: usize = 48_000 * 60 * 30;

#[derive(Debug, Clone)]
pub struct Audio {
    pub rate: f64,
    /// One vector per channel, samples in −1…1.
    pub channels: Vec<Vec<f32>>,
}

impl Audio {
    /// Channel 0, or the average of all channels.
    pub fn mono(&self) -> Vec<f32> {
        if self.channels.len() == 1 {
            return self.channels[0].clone();
        }
        let n = self.channels.iter().map(Vec::len).min().unwrap_or(0);
        (0..n).map(|i| self.channels.iter().map(|c| c[i]).sum::<f32>() / self.channels.len() as f32).collect()
    }
    pub fn seconds(&self) -> f64 {
        self.channels.first().map_or(0.0, |c| c.len() as f64 / self.rate)
    }
}

/// Decode any audio file symphonia knows (by extension hint and probing).
pub fn load_audio(bytes: Vec<u8>, ext: &str) -> Result<Audio> {
    let mss = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes)), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(ext);
    let probed = symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())?;
    let mut format = probed.format;
    let track = format.default_track().ok_or_else(|| DspError::Format("no audio track".into()))?;
    let id = track.id;
    let rate = track.codec_params.sample_rate.ok_or_else(|| DspError::Format("unknown sample rate".into()))? as f64;
    let mut dec = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default())?;
    let mut channels: Vec<Vec<f32>> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(e.into()),
        };
        if packet.track_id() != id {
            continue;
        }
        let decoded = match dec.decode(&packet) {
            Ok(d) => d,
            Err(SymError::DecodeError(_)) => continue,
            Err(e) => return Err(e.into()),
        };
        let spec = *decoded.spec();
        let nch = spec.channels.count();
        if channels.is_empty() {
            channels = vec![Vec::new(); nch];
        }
        let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        buf.copy_interleaved_ref(decoded);
        for (i, s) in buf.samples().iter().enumerate() {
            channels[i % nch].push(*s);
        }
        if channels[0].len() > MAX_SAMPLES {
            return Err(DspError::Format("recording is longer than 30 minutes".into()));
        }
    }
    if channels.is_empty() || channels[0].is_empty() {
        return Err(DspError::Format("no samples decoded".into()));
    }
    Ok(Audio { rate, channels })
}

/// Write mono 16-bit PCM WAV (for tests and exports).
pub fn wav16(samples: &[f32], rate: u32) -> Vec<u8> {
    let data_len = samples.len() as u32 * 2;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&(rate * 2).to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_round_trip_through_symphonia() {
        let s: Vec<f32> = (0..8000).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
        let a = load_audio(wav16(&s, 8000), "wav").unwrap();
        assert_eq!(a.rate, 8000.0);
        assert_eq!(a.channels.len(), 1);
        assert_eq!(a.channels[0].len(), 8000);
        assert!((a.channels[0][100] - s[100]).abs() < 1e-3);
        assert!(load_audio(b"not audio".to_vec(), "wav").is_err());
    }
}
