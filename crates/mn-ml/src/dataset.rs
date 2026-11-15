//! Datasets on disk: `meta.json` + `<label>/<n>.csv`.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub channels: Vec<String>,
    /// Samples per second (estimated from the capture when unknown).
    pub rate: f64,
}

#[derive(Debug, Clone)]
pub struct Sample {
    pub label: String,
    pub file: String,
    /// rows × channels
    pub data: Vec<Vec<f32>>,
}

pub fn write_sample(dir: &Path, label: &str, channels: &[String], rows: &[Vec<f32>]) -> std::io::Result<String> {
    let clean: String = label.trim().chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let ldir = dir.join(&clean);
    std::fs::create_dir_all(&ldir)?;
    let n = (1..).find(|n| !ldir.join(format!("{n:04}.csv")).exists()).unwrap();
    let name = format!("{n:04}.csv");
    let mut text = channels.join(",") + "\n";
    for r in rows {
        text.push_str(&r.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(","));
        text.push('\n');
    }
    std::fs::write(ldir.join(&name), text)?;
    Ok(format!("{clean}/{name}"))
}

pub fn read_meta(dir: &Path) -> Option<Meta> {
    serde_json::from_str(&std::fs::read_to_string(dir.join("meta.json")).ok()?).ok()
}

pub fn write_meta(dir: &Path, m: &Meta) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("meta.json"), serde_json::to_string_pretty(m).unwrap())
}

fn parse_csv(text: &str, nch: usize) -> Vec<Vec<f32>> {
    text.lines()
        .filter_map(|l| {
            let v: Vec<f32> = l.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (v.len() >= nch && nch > 0).then(|| v[..nch].to_vec())
        })
        .collect()
}

/// All samples, sorted by label then file.
pub fn load(dir: &Path) -> Result<(Meta, Vec<Sample>), String> {
    let meta = read_meta(dir).ok_or("no meta.json in the dataset folder")?;
    let mut out = Vec::new();
    let mut labels: Vec<_> = std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().filter(|e| e.path().is_dir()).collect();
    labels.sort_by_key(|e| e.file_name());
    for l in labels {
        let label = l.file_name().to_string_lossy().into_owned();
        let mut files: Vec<_> = std::fs::read_dir(l.path()).map_err(|e| e.to_string())?.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "csv")).collect();
        files.sort_by_key(|e| e.file_name());
        for f in files {
            let data = parse_csv(&std::fs::read_to_string(f.path()).map_err(|e| e.to_string())?, meta.channels.len());
            if data.len() >= 4 {
                out.push(Sample { label: label.clone(), file: format!("{label}/{}", f.file_name().to_string_lossy()), data });
            }
        }
    }
    Ok((meta, out))
}
