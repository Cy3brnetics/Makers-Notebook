//! What the channels without buttons share (Matrix, Signal, email).
//!
//! | Channel | Incoming | Outgoing | Buttons | Sender id |
//! |---|---|---|---|---|
//! | Matrix ([`crate::matrix`]) | `/sync` long poll (client-server API), unencrypted rooms | `m.room.message` | "reply ok 3f2a" lines | `@user:server` |
//! | Signal ([`crate::signal`]) | `signal-cli jsonRpc` notifications (fixed argv, no shell) | JSON-RPC `send` | "reply ok 3f2a" lines | phone number (E.164) |
//! | Email digest ([`crate::email`]) | none | SMTP, one digest per period | not offered (approve in the app or by phone) | – |
//!
//! Services without buttons render [`crate::Button`]s as lines such as
//! `Reply "ok 3f2a" to confirm` ([`button_as_text`]). [`TextButtons`]
//! remembers what it offered, so the matching reply comes back to the
//! router as a [`crate::Kind::Button`]; the router's confirm ids, expiry and
//! single use stay the same. There is no spinner to stop on a text channel,
//! so `ack_button` sends nothing (the router's own reply says what
//! happened); `clear_buttons` forgets the offered replies so a late one no
//! longer counts.

use crate::{Button, Incoming, Kind, Outgoing};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Mutex;

/// How a channel without buttons shows a confirm button.
pub fn button_as_text(b: &crate::Button) -> String {
    format!("Reply \"{}\" to {}", b.data.replace(':', " "), b.label.to_lowercase())
}

fn reply_form(data: &str) -> String {
    data.replace(':', " ").to_ascii_lowercase()
}

struct Offer {
    id: i64,
    chat: String,
    buttons: Vec<Button>,
}

/// Buttons as text replies, for one channel.
#[derive(Default)]
pub struct TextButtons {
    next: AtomicI64,
    open: Mutex<Vec<Offer>>,
}

/// At most this many messages with open buttons are remembered.
const MAX_OPEN: usize = 64;

impl TextButtons {
    /// The text to send for `msg` (buttons appended as reply lines) and a
    /// local message id for [`TextButtons::clear`].
    pub fn render(&self, msg: &Outgoing) -> (String, Option<i64>) {
        if msg.buttons.is_empty() {
            return (msg.text.clone(), None);
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        let lines: Vec<String> = msg.buttons.iter().map(button_as_text).collect();
        let mut g = self.open.lock().unwrap();
        g.push(Offer { id, chat: msg.chat.clone(), buttons: msg.buttons.clone() });
        let extra = g.len().saturating_sub(MAX_OPEN);
        g.drain(..extra);
        (format!("{}\n\n{}", msg.text, lines.join("\n")), Some(id))
    }

    /// A text reply that matches an offered button becomes a button press.
    pub fn resolve(&self, mut inc: Incoming) -> Incoming {
        let Kind::Text { text } = &inc.kind else { return inc };
        let said = text.trim().trim_matches('"').to_ascii_lowercase();
        let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
        let g = self.open.lock().unwrap();
        let hit = g.iter().rev().filter(|o| o.chat == inc.chat).find_map(|o| o.buttons.iter().find(|b| reply_form(&b.data) == said).map(|b| (o.id, b.data.clone())));
        drop(g);
        if let Some((id, data)) = hit {
            inc.kind = Kind::Button { callback_id: format!("text:{id}"), data, message_id: Some(id) };
        }
        inc
    }

    /// Forget the buttons of one message.
    pub fn clear(&self, message_id: i64) {
        self.open.lock().unwrap().retain(|o| o.id != message_id);
    }

    pub fn open_count(&self) -> usize {
        self.open.lock().unwrap().len()
    }
}

/// Percent-encode one URL path segment or query value.
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(chat: &str, t: &str) -> Incoming {
        Incoming { channel: "matrix".into(), sender: "@me:x".into(), sender_name: "me".into(), chat: chat.into(), private: true, kind: Kind::Text { text: t.into() } }
    }

    #[test]
    fn buttons_render_as_text_and_replies_come_back_as_presses() {
        assert_eq!(button_as_text(&crate::Button { label: "Confirm".into(), data: "ok:3f2a".into() }), "Reply \"ok 3f2a\" to confirm");
        let tb = TextButtons::default();
        let msg = Outgoing { chat: "!r".into(), text: "Approve item 3?".into(), buttons: vec![Button { label: "Confirm".into(), data: "ok:3f2a".into() }, Button { label: "Cancel".into(), data: "no:3f2a".into() }] };
        let (t, id) = tb.render(&msg);
        assert!(t.starts_with("Approve item 3?\n\n") && t.contains("Reply \"ok 3f2a\" to confirm") && t.contains("Reply \"no 3f2a\" to cancel"));
        let id = id.unwrap();
        assert!(matches!(tb.resolve(text("!r", " OK  3f2a ")).kind, Kind::Button { ref data, message_id: Some(m), .. } if data == "ok:3f2a" && m == id));
        assert!(matches!(tb.resolve(text("!other", "ok 3f2a")).kind, Kind::Text { .. }), "only in the chat it was offered in");
        assert!(matches!(tb.resolve(text("!r", "hello")).kind, Kind::Text { .. }));
        tb.clear(id);
        assert!(matches!(tb.resolve(text("!r", "ok 3f2a")).kind, Kind::Text { .. }), "cleared buttons no longer count");
        assert_eq!(tb.render(&Outgoing::text("!r", "plain")), ("plain".to_string(), None));
        assert_eq!(url_encode("!abc:matrix.org"), "%21abc%3Amatrix.org");
    }
}
