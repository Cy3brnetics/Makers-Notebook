//! Incremental Server-Sent-Events parser and the shared stream driver.

use futures_util::stream::BoxStream;
use futures_util::StreamExt;
use tokio_util::sync::CancellationToken;

use crate::types::{FailureKind, StreamError, StreamEvent};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: String,
}

#[derive(Default)]
pub struct SseParser {
    buf: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
}

impl SseParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed raw bytes; returns completed events.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
            let mut line: Vec<u8> = self.buf.drain(..=pos).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            let line = String::from_utf8_lossy(&line).into_owned();
            if line.is_empty() {
                if !self.data.is_empty() || self.event.is_some() {
                    out.push(SseEvent { event: self.event.take(), data: self.data.join("\n") });
                    self.data.clear();
                }
            } else if line.starts_with(':') {
                // comment / keep-alive
            } else {
                let (field, value) = line.split_once(':').unwrap_or((&line, ""));
                let value = value.strip_prefix(' ').unwrap_or(value);
                match field {
                    "event" => self.event = Some(value.to_string()),
                    "data" => self.data.push(value.to_string()),
                    _ => {}
                }
            }
        }
        out
    }
}

/// Turns SSE events into normalized events (one impl per wire protocol).
pub trait Decoder: Send {
    fn feed(&mut self, ev: SseEvent) -> Vec<StreamEvent>;
    /// Called when the byte stream ends.
    fn finish(&mut self) -> Vec<StreamEvent>;
    fn is_done(&self) -> bool;
}

/// Drive an HTTP response body through a decoder into an event stream.
/// Honors `cancel` (emits `Error{Cancelled}`); dropping the stream aborts the task.
pub fn drive(
    resp: reqwest::Response,
    cancel: CancellationToken,
    mut decoder: Box<dyn Decoder>,
) -> BoxStream<'static, StreamEvent> {
    let (tx, rx) = tokio::sync::mpsc::channel::<StreamEvent>(64);
    tokio::spawn(async move {
        let mut body = resp.bytes_stream();
        let mut parser = SseParser::new();
        'outer: loop {
            let next = tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = tx.send(StreamEvent::Error { error: StreamError {
                        kind: FailureKind::Cancelled, message: "cancelled".into() } }).await;
                    return;
                }
                n = body.next() => n,
            };
            match next {
                Some(Ok(bytes)) => {
                    for sse in parser.push(&bytes) {
                        for ev in decoder.feed(sse) {
                            if tx.send(ev).await.is_err() {
                                return;
                            }
                        }
                        if decoder.is_done() {
                            break 'outer;
                        }
                    }
                }
                Some(Err(e)) => {
                    let _ = tx
                        .send(StreamEvent::Error {
                            error: StreamError { kind: FailureKind::Transport, message: e.to_string() },
                        })
                        .await;
                    return;
                }
                None => {
                    for ev in decoder.finish() {
                        if tx.send(ev).await.is_err() {
                            return;
                        }
                    }
                    return;
                }
            }
        }
    });
    tokio_stream_from(rx)
}

fn tokio_stream_from(rx: tokio::sync::mpsc::Receiver<StreamEvent>) -> BoxStream<'static, StreamEvent> {
    futures_util::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|e| (e, rx)) }).boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_split_chunks_and_crlf() {
        let mut p = SseParser::new();
        assert!(p.push(b"event: a\r\ndata: he").is_empty());
        let evs = p.push(b"llo\r\ndata: world\r\n\r\n: ping\n\ndata: x\n\n");
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0], SseEvent { event: Some("a".into()), data: "hello\nworld".into() });
        assert_eq!(evs[1].data, "x");
    }

    #[test]
    fn multibyte_split_across_chunks() {
        let mut p = SseParser::new();
        let s = "data: é\n\n".as_bytes();
        assert!(p.push(&s[..7]).is_empty());
        assert_eq!(p.push(&s[7..])[0].data, "é");
    }
}
