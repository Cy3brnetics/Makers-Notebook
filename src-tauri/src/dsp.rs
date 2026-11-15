//! Phase 10: audio and I/Q signal inspector (`mn-dsp`). One recording is held
//! at a time; decoders run on it on demand.

use super::{AppState, CmdResult};
use mn_dsp::{afsk, cw, iq, spectro, tones, Audio};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tauri::State;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// The open recording as (sample rate, mono samples).
type Loaded = Arc<Mutex<Option<(f64, Vec<f32>)>>>;

#[derive(Default)]
pub struct DspState {
    audio: Loaded,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(err)?
}

const RAW_IQ: [&str; 6] = ["cu8", "ci8", "cs16", "ci16", "cf32", "iq"];

/// Open a recording. Audio: spectrogram + spectrum (decoders available).
/// I/Q (`.sigmf-meta/-data`, `.cu8/.cs16/.cf32`, or a stereo WAV with `as_iq`): spectrum, OBW, constellation.
#[tauri::command]
pub async fn signal_open(path: String, as_iq: bool, rate: Option<f64>, center_hz: Option<f64>, datatype: Option<String>, state: State<'_, AppState>, s: State<'_, DspState>) -> CmdResult<Value> {
    let root = state.root()?;
    let full = super::resolve(&root, &path)?;
    let store = s.audio.clone();
    blocking(move || {
        let lower = path.to_ascii_lowercase();
        let ext = lower.rsplit('.').next().unwrap_or("").to_string();
        let read = |p: &std::path::Path| -> CmdResult<Vec<u8>> {
            let len = std::fs::metadata(p).map_err(err)?.len();
            if len > 512 * 1024 * 1024 {
                return Err("file is larger than 512 MiB".into());
            }
            std::fs::read(p).map_err(err)
        };
        if lower.ends_with(".sigmf-meta") || lower.ends_with(".sigmf-data") {
            let base = lower.trim_end_matches(".sigmf-meta").trim_end_matches(".sigmf-data").len();
            let stem = &path[..base];
            let meta = std::fs::read_to_string(super::resolve(&root, &format!("{stem}.sigmf-meta"))?).map_err(err)?;
            let (dt, r, fc) = iq::sigmf_meta(&meta).map_err(err)?;
            let data = read(&super::resolve(&root, &format!("{stem}.sigmf-data"))?)?;
            let q = iq::from_raw(&data, &dt, r, fc).map_err(err)?;
            *store.lock().unwrap() = None;
            return Ok(json!({ "kind": "iq", "rate": r, "center_hz": fc, "datatype": dt, "iq": iq::analyse(&q, 4096) }));
        }
        if RAW_IQ.contains(&ext.as_str()) {
            let r = rate.ok_or("give the sample rate for a raw I/Q file")?;
            let dt = datatype.unwrap_or_else(|| match ext.as_str() { "cs16" | "ci16" => "ci16_le".into(), "cf32" | "iq" => "cf32_le".into(), e => e.into() });
            let q = iq::from_raw(&read(&full)?, &dt, r, center_hz.unwrap_or(0.0)).map_err(err)?;
            *store.lock().unwrap() = None;
            return Ok(json!({ "kind": "iq", "rate": r, "center_hz": q.center_hz, "datatype": dt, "iq": iq::analyse(&q, 4096) }));
        }
        let a: Audio = mn_dsp::load_audio(read(&full)?, &ext).map_err(err)?;
        if as_iq {
            let q = iq::from_stereo(&a, center_hz.unwrap_or(0.0)).map_err(err)?;
            *store.lock().unwrap() = None;
            return Ok(json!({ "kind": "iq", "rate": a.rate, "center_hz": q.center_hz, "datatype": "wav", "iq": iq::analyse(&q, 4096) }));
        }
        let mono = a.mono();
        let sg = spectro::spectrogram(&mono, a.rate, 1024, 900);
        let sp = spectro::spectrum(&mono, a.rate, 4096);
        let v = json!({ "kind": "audio", "rate": a.rate, "channels": a.channels.len(), "seconds": a.seconds(), "spectrogram": sg, "spectrum": sp });
        *store.lock().unwrap() = Some((a.rate, mono));
        Ok(v)
    })
    .await
}

#[tauri::command]
pub async fn signal_decode(decoder: String, s: State<'_, DspState>) -> CmdResult<Value> {
    let store = s.audio.clone();
    blocking(move || {
        let g = store.lock().unwrap();
        let (rate, x) = g.as_ref().ok_or("open an audio recording first")?;
        Ok(match decoder.as_str() {
            "dtmf" => json!(tones::dtmf(x, *rate)),
            "ctcss" => json!(tones::ctcss(x, *rate)),
            "cw" => json!(cw::decode(x, *rate)),
            "aprs" => json!(afsk::decode(x, *rate)),
            other => return Err(format!("unknown decoder {other}")),
        })
    })
    .await
}

/// Write a demo recording to `signals/demo-signals.wav`: DTMF "159#", CW "CQ DE MN", then an APRS packet.
#[tauri::command]
pub fn signal_demo(state: State<'_, AppState>) -> CmdResult<String> {
    let rate = 22050.0;
    let mut x: Vec<f32> = Vec::new();
    let tone = |f: &[f64], secs: f64| -> Vec<f32> { (0..(rate * secs) as usize).map(|i| f.iter().map(|ff| (2.0 * std::f64::consts::PI * ff * i as f64 / rate).sin() as f32 * 0.25).sum()).collect() };
    for (r, c) in [(697.0, 1209.0), (770.0, 1336.0), (852.0, 1477.0), (941.0, 1477.0)] {
        x.extend(tone(&[r, c], 0.12));
        x.extend(vec![0.0; (rate * 0.08) as usize]);
    }
    x.extend(vec![0.0; (rate * 0.3) as usize]);
    x.extend(cw::encode("CQ DE MN", rate, 700.0, 20.0));
    x.extend(vec![0.0; (rate * 0.3) as usize]);
    x.extend(afsk::modulate(&[afsk::ax25("N0CALL-7", "APMN01", &["WIDE1-1"], "!4903.50N/07201.75W>Maker's Notebook demo")], rate));
    let rel = "signals/demo-signals.wav".to_string();
    let full = super::resolve(&state.root()?, &rel)?;
    std::fs::create_dir_all(full.parent().unwrap()).map_err(err)?;
    std::fs::write(&full, mn_dsp::wav16(&x, rate as u32)).map_err(err)?;
    Ok(rel)
}
