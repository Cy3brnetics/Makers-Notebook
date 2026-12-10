//! Microphone and speech policy. The audio itself lives in `mn-voice`
//! (espeak-ng / Piper / Kitten / cloud TTS, `pw-record` capture, whisper.cpp
//! STT); the desktop shell checks this policy before it opens the mic or
//! speaks a line:
//!
//! * [`MicPolicy::may_listen`] before push-to-talk or a voice conversation
//!   opens the microphone (push-to-talk first; no always-on mic; the
//!   indicator must be visible; the assistant can never open it itself);
//! * [`MicPolicy::may_speak_for`] before a line is synthesised (spoken
//!   replies only when the user turned them on; silence in quiet hours).
//!
//! Recognised text goes through [`crate::intent::parse`] first; only
//! unmatched text goes to the model.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpeechError {
    #[error("microphone is not allowed right now: {0}")]
    MicNotAllowed(String),
    #[error("speaking is not allowed right now: {0}")]
    SpeakNotAllowed(String),
}

/// Microphone policy. Defaults: push-to-talk on, wake word off, indicator required.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MicPolicy {
    pub push_to_talk: bool,
    /// Always-listening wake word. Off by default; the user must enable it.
    pub wake_word_enabled: bool,
    /// Spoken replies.
    pub speak_replies: bool,
    /// Don't speak during quiet hours (text only).
    pub silent_in_quiet_hours: bool,
}

impl Default for MicPolicy {
    fn default() -> Self {
        Self {
            push_to_talk: true,
            wake_word_enabled: false,
            speak_replies: false,
            silent_in_quiet_hours: true,
        }
    }
}

/// Why the mic would open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MicTrigger {
    /// The talk button or the conversation key was pressed.
    PushToTalkHeld,
    WakeWord,
    /// Anything else (the assistant "wanting" to listen) — never allowed.
    Assistant,
}

/// What a spoken line is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeakPurpose {
    /// An answer to something the user asked in chat.
    Reply,
    /// A proactive alert (build failed, print done, …).
    Alert,
    /// A scheduled or asked-for briefing.
    Briefing,
    /// A voice conversation the user started (they are talking to it now).
    Conversation,
    /// The user pressed "Test" in the voice settings.
    Test,
}

impl SpeakPurpose {
    /// From the webview's line kind (`replies`, `alerts`, `briefings`,
    /// `conversation`, `test`). Anything unknown counts as a reply, the
    /// strictest case.
    pub fn from_kind(kind: &str) -> Self {
        match kind.trim().to_ascii_lowercase().as_str() {
            "alert" | "alerts" => SpeakPurpose::Alert,
            "briefing" | "briefings" => SpeakPurpose::Briefing,
            "conversation" => SpeakPurpose::Conversation,
            "test" => SpeakPurpose::Test,
            _ => SpeakPurpose::Reply,
        }
    }
}

impl MicPolicy {
    /// The indicator is not optional: if the UI can't show it, no mic.
    pub fn may_listen(
        &self,
        trigger: MicTrigger,
        indicator_visible: bool,
    ) -> Result<(), SpeechError> {
        if !indicator_visible {
            return Err(SpeechError::MicNotAllowed(
                "the mic indicator is not visible".into(),
            ));
        }
        match trigger {
            MicTrigger::PushToTalkHeld if self.push_to_talk => Ok(()),
            MicTrigger::PushToTalkHeld => Err(SpeechError::MicNotAllowed(
                "push-to-talk is off in the assistant's voice settings".into(),
            )),
            MicTrigger::WakeWord if self.wake_word_enabled => Ok(()),
            MicTrigger::WakeWord => Err(SpeechError::MicNotAllowed("wake word is off".into())),
            MicTrigger::Assistant => Err(SpeechError::MicNotAllowed(
                "the assistant can't open the mic on its own".into(),
            )),
        }
    }

    /// Spoken replies: on, and not silenced by quiet hours.
    pub fn may_speak(&self, in_quiet_hours: bool) -> bool {
        self.speak_replies && !(in_quiet_hours && self.silent_in_quiet_hours)
    }

    /// May a line for `purpose` be spoken now? A test line or a conversation
    /// the user is having right now is always allowed (the user is there and
    /// asked for sound). Replies need "speak replies"; replies, alerts and
    /// briefings are silent in quiet hours when the user asked for that.
    pub fn may_speak_for(
        &self,
        purpose: SpeakPurpose,
        in_quiet_hours: bool,
    ) -> Result<(), SpeechError> {
        match purpose {
            SpeakPurpose::Test | SpeakPurpose::Conversation => Ok(()),
            SpeakPurpose::Reply if !self.speak_replies => Err(SpeechError::SpeakNotAllowed(
                "spoken replies are off".into(),
            )),
            _ if in_quiet_hours && self.silent_in_quiet_hours => Err(
                SpeechError::SpeakNotAllowed("quiet hours; text only".into()),
            ),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mic_policy_defaults_are_push_to_talk_only() {
        let p = MicPolicy::default();
        assert!(p.may_listen(MicTrigger::PushToTalkHeld, true).is_ok());
        assert!(p.may_listen(MicTrigger::PushToTalkHeld, false).is_err());
        assert!(p.may_listen(MicTrigger::WakeWord, true).is_err());
        assert!(p.may_listen(MicTrigger::Assistant, true).is_err());
        let p = MicPolicy {
            wake_word_enabled: true,
            ..p
        };
        assert!(p.may_listen(MicTrigger::WakeWord, true).is_ok());
        assert!(p.may_listen(MicTrigger::Assistant, true).is_err());
        assert!(!MicPolicy::default().may_speak(false));
        assert!(serde_json::from_str::<MicPolicy>(r#"{"always_on":true}"#).is_err());
        let off = MicPolicy {
            push_to_talk: false,
            ..MicPolicy::default()
        };
        assert!(off.may_listen(MicTrigger::PushToTalkHeld, true).is_err());
    }

    #[test]
    fn speaking_follows_replies_and_quiet_hours() {
        let p = MicPolicy::default();
        // Replies are off by default; alerts and briefings speak outside quiet hours.
        assert!(p.may_speak_for(SpeakPurpose::Reply, false).is_err());
        assert!(p.may_speak_for(SpeakPurpose::Alert, false).is_ok());
        assert!(p.may_speak_for(SpeakPurpose::Briefing, true).is_err());
        // The user is present: a test line or a conversation always speaks.
        assert!(p.may_speak_for(SpeakPurpose::Test, true).is_ok());
        assert!(p.may_speak_for(SpeakPurpose::Conversation, true).is_ok());
        let on = MicPolicy {
            speak_replies: true,
            ..MicPolicy::default()
        };
        assert!(on.may_speak_for(SpeakPurpose::Reply, false).is_ok());
        assert!(on.may_speak_for(SpeakPurpose::Reply, true).is_err());
        let loud = MicPolicy {
            silent_in_quiet_hours: false,
            ..on
        };
        assert!(loud.may_speak_for(SpeakPurpose::Reply, true).is_ok());
        assert_eq!(SpeakPurpose::from_kind("alerts"), SpeakPurpose::Alert);
        assert_eq!(SpeakPurpose::from_kind("???"), SpeakPurpose::Reply);
    }
}
