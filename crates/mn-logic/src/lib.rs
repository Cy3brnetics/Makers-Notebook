//! Logic analyzer (Phase 10): captures and native protocol decoders.
//!
//! A [`Capture`] is up to 32 digital channels sampled at a fixed rate, one
//! `u32` bit mask per sample. Captures come from VCD files, sigrok `.sr`
//! sessions, CSV, or from `sigrok-cli` run as a **separate process**
//! (roadmap §2.5 R9: libsigrok/libsigrokdecode are GPL and are never linked
//! into the app). The decoders here are our own implementations of the
//! public bus specifications.

pub mod decode;
pub mod import;
pub mod synth;

use serde::Serialize;

#[derive(Debug, thiserror::Error)]
pub enum LogicError {
    #[error("{0}")]
    Format(String),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("zip: {0}")]
    Zip(#[from] zip::result::ZipError),
}

pub type Result<T> = std::result::Result<T, LogicError>;

/// Largest capture accepted (samples), about 256 MiB of masks.
pub const MAX_SAMPLES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Capture {
    pub samplerate: f64,
    pub channels: Vec<String>,
    pub samples: Vec<u32>,
}

impl Capture {
    pub fn len(&self) -> usize {
        self.samples.len()
    }
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
    pub fn bit(&self, i: usize, ch: usize) -> bool {
        self.samples[i] >> ch & 1 == 1
    }

    /// Sample indices where `ch` changes, with the initial level. Capped at `max` edges.
    pub fn edges(&self, ch: usize, max: usize) -> (bool, Vec<u32>, bool) {
        let mut out = Vec::new();
        let first = self.samples.first().is_some_and(|s| s >> ch & 1 == 1);
        let mut last = first;
        for (i, s) in self.samples.iter().enumerate() {
            let b = s >> ch & 1 == 1;
            if b != last {
                if out.len() >= max {
                    return (first, out, true);
                }
                out.push(i as u32);
                last = b;
            }
        }
        (first, out, false)
    }
}

/// Edge lists for the viewer: everything it needs without the raw samples.
#[derive(Debug, Clone, Serialize)]
pub struct Overview {
    pub samplerate: f64,
    pub length: usize,
    pub channels: Vec<ChannelEdges>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChannelEdges {
    pub name: String,
    pub initial: bool,
    pub edges: Vec<u32>,
    pub truncated: bool,
}

pub fn overview(c: &Capture, max_edges: usize) -> Overview {
    Overview {
        samplerate: c.samplerate,
        length: c.len(),
        channels: c
            .channels
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let (initial, edges, truncated) = c.edges(i, max_edges);
                ChannelEdges { name: n.clone(), initial, edges, truncated }
            })
            .collect(),
    }
}
