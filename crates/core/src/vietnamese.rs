//! Offline Vietnamese Telex/VNI decoder and hardware keystroke buffer.

use crate::{AppContext, CaptureEvent};

/// Display/decoding mode for captured raw hardware keystrokes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeMode {
    Raw,
    Telex,
    Vni,
}

impl DecodeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Raw => "raw",
            Self::Telex => "telex",
            Self::Vni => "vni",
        }
    }
}

/// Logical key input produced by a platform hardware keystroke tap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyInput {
    Char(char),
    Backspace,
    Enter,
    Tab,
}

/// Decodes raw ASCII keystrokes into Vietnamese text using the requested mode.
pub fn decode_vietnamese(raw: &str, mode: DecodeMode) -> String {
    if mode == DecodeMode::Raw || raw.is_empty() {
        return raw.to_string();
    }

    let definition = match mode {
        DecodeMode::Telex => &vi::TELEX,
        DecodeMode::Vni => &vi::VNI,
        DecodeMode::Raw => unreachable!(),
    };

    let mut out = String::with_capacity(raw.len());
    let mut word = String::new();

    for ch in raw.chars() {
        if ch.is_alphanumeric() {
            word.push(ch);
        } else {
            if !word.is_empty() {
                vi::transform_buffer(definition, word.chars(), &mut out);
                word.clear();
            }
            out.push(ch);
        }
    }

    if !word.is_empty() {
        vi::transform_buffer(definition, word.chars(), &mut out);
    }

    out
}

/// Accumulates hardware keystrokes for fallback apps and flushes on idle or context switch.
#[derive(Debug, Clone)]
pub struct KeystrokeBuffer {
    debounce_ms: u64,
    max_bytes: usize,
    context: Option<AppContext>,
    text: String,
    last_key_ms: u64,
}

impl KeystrokeBuffer {
    pub fn new(debounce_ms: u64, max_bytes: usize) -> Self {
        Self {
            debounce_ms,
            max_bytes,
            context: None,
            text: String::new(),
            last_key_ms: 0,
        }
    }

    /// Pushes a keystroke for `context`, returning a flushed event only when the
    /// active application (`app_name` / `bundle_id`) changes. Dynamic `window_title`
    /// updates within the same app update the tracked title in place.
    pub fn push_key(
        &mut self,
        context: AppContext,
        key: KeyInput,
        now_ms: u64,
    ) -> Option<CaptureEvent> {
        let mut flushed = None;
        if let Some(prev) = self.context.as_mut() {
            if prev.app_name != context.app_name || prev.bundle_id != context.bundle_id {
                flushed = self.flush_now(now_ms);
                self.context = Some(context);
            } else if prev.window_title != context.window_title {
                prev.window_title = context.window_title;
            }
        } else {
            self.context = Some(context);
        }

        match key {
            KeyInput::Char(c) => {
                self.text.push(c);
                trim_leading_to_max_bytes(&mut self.text, self.max_bytes);
            }
            KeyInput::Backspace => {
                self.text.pop();
            }
            KeyInput::Enter => {
                self.text.push('\n');
                trim_leading_to_max_bytes(&mut self.text, self.max_bytes);
            }
            KeyInput::Tab => {
                self.text.push('\t');
                trim_leading_to_max_bytes(&mut self.text, self.max_bytes);
            }
        }

        self.last_key_ms = now_ms;
        flushed
    }

    /// Flushes buffered keystrokes immediately if the active app (`app_name` / `bundle_id`)
    /// changed since the previous keystroke, even before any new key is typed.
    pub fn flush_if_app_changed(
        &mut self,
        context: &AppContext,
        now_ms: u64,
    ) -> Option<CaptureEvent> {
        let prev = self.context.as_mut()?;
        if prev.app_name != context.app_name || prev.bundle_id != context.bundle_id {
            let flushed = self.flush_now(now_ms);
            self.context = Some(context.clone());
            flushed
        } else {
            if prev.window_title != context.window_title {
                prev.window_title = context.window_title.clone();
            }
            None
        }
    }

    /// Flushes the buffer if `debounce_ms` has elapsed since the last keystroke.
    pub fn flush_due(&mut self, now_ms: u64) -> Option<CaptureEvent> {
        if !self.text.is_empty() && now_ms.saturating_sub(self.last_key_ms) >= self.debounce_ms {
            self.flush_now(now_ms)
        } else {
            None
        }
    }

    /// Immediately flushes any non-whitespace buffered keystrokes.
    pub fn flush_now(&mut self, now_ms: u64) -> Option<CaptureEvent> {
        if self.text.trim().is_empty() {
            self.text.clear();
            return None;
        }
        let context = self.context.clone()?;
        let text = std::mem::take(&mut self.text);
        Some(CaptureEvent::TextSnapshot {
            context,
            text,
            timestamp_ms: now_ms,
        })
    }
}

/// Reconstructs a submitted draft from hardware keystrokes when an AX field was
/// typed into and cleared by `Enter` between two AX polls.
pub fn rescue_fast_submit_keys(
    context: AppContext,
    keys: &[KeyInput],
    now_ms: u64,
) -> Option<CaptureEvent> {
    if !keys.contains(&KeyInput::Enter) {
        return None;
    }
    let mut buf = KeystrokeBuffer::new(0, crate::DEFAULT_MAX_SNAPSHOT_BYTES);
    for &key in keys {
        let _ = buf.push_key(context.clone(), key, now_ms);
    }
    buf.flush_now(now_ms)
}

fn trim_leading_to_max_bytes(text: &mut String, max_bytes: usize) {
    if max_bytes == 0 {
        text.clear();
        return;
    }
    if text.len() <= max_bytes {
        return;
    }
    let excess = text.len() - max_bytes;
    let mut cut = excess;
    while cut < text.len() && !text.is_char_boundary(cut) {
        cut += 1;
    }
    text.drain(..cut);
}

#[cfg(test)]
mod tests {
    use super::{
        DecodeMode, KeyInput, KeystrokeBuffer, decode_vietnamese, rescue_fast_submit_keys,
    };
    use crate::{AppContext, CaptureEvent};

    fn ctx(app: &str) -> AppContext {
        AppContext {
            app_name: app.to_string(),
            bundle_id: Some(format!("com.example.{app}")),
            window_title: None,
        }
    }

    #[test]
    fn decodes_telex_and_preserves_punctuation() {
        assert_eq!(
            decode_vietnamese("xin chaof, vieetj nam!", DecodeMode::Telex),
            "xin chào, việt nam!"
        );
    }

    #[test]
    fn decodes_vni_and_preserves_numbers() {
        assert_eq!(
            decode_vietnamese("xin chao2, viet65 nam 2026!", DecodeMode::Vni),
            "xin chào, việt nam 2026!"
        );
    }

    #[test]
    fn raw_mode_returns_input_unchanged() {
        assert_eq!(decode_vietnamese("xin chaof", DecodeMode::Raw), "xin chaof");
    }

    #[test]
    fn keystroke_buffer_handles_backspace_debounce_and_context_switch() {
        let mut buf = KeystrokeBuffer::new(1200, 1024);
        let sublime = ctx("Sublime Text");
        let notes = ctx("Notes");

        for ch in ['x', 'i', 'n', 'x'] {
            assert!(buf.push_key(sublime.clone(), KeyInput::Char(ch), 1000).is_none());
        }
        assert!(buf.push_key(sublime.clone(), KeyInput::Backspace, 1050).is_none());
        assert!(buf.push_key(sublime.clone(), KeyInput::Enter, 1100).is_none());

        assert!(buf.flush_due(2299).is_none());
        assert_eq!(
            buf.flush_due(2300),
            Some(CaptureEvent::TextSnapshot {
                context: sublime.clone(),
                text: "xin\n".to_string(),
                timestamp_ms: 2300,
            })
        );

        assert!(buf.push_key(sublime.clone(), KeyInput::Char('a'), 3000).is_none());
        let switched = buf.push_key(notes.clone(), KeyInput::Char('b'), 3200);
        assert_eq!(
            switched,
            Some(CaptureEvent::TextSnapshot {
                context: sublime,
                text: "a".to_string(),
                timestamp_ms: 3200,
            })
        );
        assert_eq!(
            buf.flush_now(3300),
            Some(CaptureEvent::TextSnapshot {
                context: notes,
                text: "b".to_string(),
                timestamp_ms: 3300,
            })
        );
    }

    #[test]
    fn keystroke_buffer_does_not_split_on_dynamic_window_title() {
        let mut buf = KeystrokeBuffer::new(1200, 1024);
        let typed = "khi chua cos tuwngf";
        let mut running_title = String::new();

        for (idx, ch) in typed.chars().enumerate() {
            running_title.push(ch);
            let ctx = AppContext {
                app_name: "Sublime Text".to_string(),
                bundle_id: Some("com.sublimetext.4".to_string()),
                window_title: Some(running_title.clone()),
            };
            assert!(buf.push_key(ctx, KeyInput::Char(ch), 1000 + idx as u64 * 50).is_none());
        }

        let flushed = buf.flush_due(5000).expect("should flush once after idle");
        assert_eq!(
            flushed,
            CaptureEvent::TextSnapshot {
                context: AppContext {
                    app_name: "Sublime Text".to_string(),
                    bundle_id: Some("com.sublimetext.4".to_string()),
                    window_title: Some(typed.to_string()),
                },
                text: typed.to_string(),
                timestamp_ms: 5000,
            }
        );
    }

    #[test]
    fn keystroke_buffer_flushes_on_app_change_without_new_keys() {
        let mut buf = KeystrokeBuffer::new(1200, 1024);
        let term = ctx("Terminal");
        let chrome = ctx("Chrome");

        assert!(buf.push_key(term.clone(), KeyInput::Char('l'), 1000).is_none());
        assert!(buf.push_key(term.clone(), KeyInput::Char('s'), 1050).is_none());

        // Switching to Chrome without typing anything yet must still flush "ls".
        let flushed = buf.flush_if_app_changed(&chrome, 1100);
        assert_eq!(
            flushed,
            Some(CaptureEvent::TextSnapshot {
                context: term,
                text: "ls".to_string(),
                timestamp_ms: 1100,
            })
        );
        assert!(buf.flush_now(1200).is_none());
    }

    #[test]
    fn rescue_fast_submit_keys_recovers_fast_enter_and_ignores_non_submit() {
        let slack = ctx("Slack");
        let rescued = rescue_fast_submit_keys(
            slack.clone(),
            &[
                KeyInput::Char('h'),
                KeyInput::Char('i'),
                KeyInput::Backspace,
                KeyInput::Char('e'),
                KeyInput::Char('y'),
                KeyInput::Enter,
            ],
            2000,
        );
        assert_eq!(
            rescued,
            Some(CaptureEvent::TextSnapshot {
                context: slack.clone(),
                text: "hey\n".to_string(),
                timestamp_ms: 2000,
            })
        );

        assert!(rescue_fast_submit_keys(slack.clone(), &[KeyInput::Enter], 2000).is_none());
        assert!(
            rescue_fast_submit_keys(slack, &[KeyInput::Char('a'), KeyInput::Char('b')], 2000)
                .is_none()
        );
    }
}
