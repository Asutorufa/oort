//! Voice messages (#282): received ones are transcribed for the model, and answers can be
//! spoken, with the endpoints of Settings → Voice.

use std::collections::BTreeSet;
use std::sync::Mutex;

use oort_channels::adapter::{ChannelAdapter, ChannelTarget};
use oort_channels::files;
use oort_channels::rules::{ChatPolicy, VoiceReplies};
use oort_storage::notifications::ChannelRecord;

use super::delivery::{busy, send_media};
use super::media::Clip;
use crate::audio_api::{MAX_AUDIO_BYTES, synthesize_saved, transcribe_saved};
use crate::manager::SessionManager;
use crate::tts::MAX_TTS_CHARS;

/// `(session, channel)` whose running turn was asked for by voice.
#[derive(Default)]
pub struct Spoken(Mutex<BTreeSet<(String, String)>>);

impl Spoken {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeSet<(String, String)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether the latest message of the chat was spoken.
    pub fn set(&self, session: &str, channel: &str, spoken: bool) {
        let key = (session.into(), channel.into());
        match spoken {
            true => self.lock().insert(key),
            false => self.lock().remove(&key),
        };
    }

    fn take(&self, session: &str, channel: &str) -> bool {
        self.lock().remove(&(session.into(), channel.into()))
    }
}

/// `Voice message, 12 s`.
fn label(c: &Clip) -> String {
    match c.duration_secs {
        Some(d) => format!("Voice message, {} s", d.ceil() as u64),
        None => "Voice message".into(),
    }
}

/// What a received recording says, as the line the model reads. The recording itself stays
/// attached.
pub(super) async fn transcript(m: &SessionManager, c: &Clip) -> String {
    let a = &c.attachment;
    let text = if a.size_bytes > MAX_AUDIO_BYTES as u64 {
        Err("too long to transcribe".to_string())
    } else {
        match m.registry().attachments.read_attachment(a).await {
            Ok(bytes) => transcribe_saved(m, bytes, a.filename.clone(), a.mime_type.clone())
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        }
    };
    match text {
        Ok(t) if !t.is_empty() => format!("[{}] {t}", label(c)),
        Ok(_) => format!("[{}; no speech was recognized]", label(c)),
        Err(e) => {
            tracing::warn!(error = %e, "voice message not transcribed");
            format!("[{}; it could not be transcribed]", label(c))
        }
    }
}

/// An answer as it is read aloud: code left out, Markdown marks dropped, not too long.
fn speakable(text: &str) -> String {
    let mut out = String::new();
    let mut code = false;
    for line in text.lines() {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            code = !code;
            continue;
        }
        if code {
            continue;
        }
        let t = t.trim_start_matches(['#', '>', '-', '*', ' ']);
        out.extend(t.chars().filter(|c| !matches!(c, '*' | '`')));
        out.push('\n');
    }
    out.trim().chars().take(MAX_TTS_CHARS).collect()
}

/// Sends the answer as a voice message too, when the channel's policy asks for it.
pub(super) async fn reply(
    m: &SessionManager,
    ch: &ChannelRecord,
    adapter: &dyn ChannelAdapter,
    target: &ChannelTarget,
    session: &str,
    text: &str,
) {
    let asked = m.registry().channels.spoken.take(session, &ch.id);
    let wanted = match ChatPolicy::parse(&ch.chat_policy_json).voice_replies {
        VoiceReplies::Off => false,
        VoiceReplies::Voice => asked,
        VoiceReplies::Always => true,
    };
    let text = speakable(text);
    if !wanted || text.is_empty() || !adapter.capabilities().voice {
        return;
    }
    let Some(staging) = adapter.staging_dir() else {
        return;
    };
    busy(adapter, target, "record_voice").await;
    let bytes = match synthesize_saved(m, text).await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(channel = %ch.name, error = %e, "answer not spoken");
            return;
        }
    };
    match files::hand_over_speech(&staging, &bytes).await {
        Ok((a, _guard)) => {
            send_media(m, ch, adapter, target, vec![a], Some(session)).await;
        }
        Err(e) => tracing::warn!(channel = %ch.name, error = %e, "speech not written"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_and_marks_are_not_read_aloud() {
        let text = "# Done\n\n- **Fixed** `a.rs`\n```rust\nlet x = 1;\n```\nBye.";
        assert_eq!(speakable(text), "Done\n\nFixed a.rs\nBye.");
        assert_eq!(speakable("```\nx\n```"), "");
        assert_eq!(speakable(&"あ".repeat(9000)).chars().count(), MAX_TTS_CHARS);
    }
}
