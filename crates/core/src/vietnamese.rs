//! Offline Vietnamese Telex/VNI decoder and hardware keystroke buffer.

use crate::{AppContext, CaptureEvent};

/// Display/decoding mode for captured raw hardware keystrokes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeMode {
    Auto,
    Raw,
    Telex,
    Vni,
    Korean2Set,
    JapaneseRomaji,
}

impl DecodeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Raw => "raw",
            Self::Telex => "telex",
            Self::Vni => "vni",
            Self::Korean2Set => "korean",
            Self::JapaneseRomaji => "japanese",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "raw" | "none" => Self::Raw,
            "telex" => Self::Telex,
            "vni" => Self::Vni,
            "korean" | "kr" | "hangul" | "2set" => Self::Korean2Set,
            "japanese" | "jp" | "romaji" | "kana" => Self::JapaneseRomaji,
            _ => Self::Auto,
        }
    }
}

/// Maps a macOS Carbon `kTISPropertyInputSourceID` string to the corresponding fallback decoder.
pub fn resolve_decode_mode_for_input_source(input_source_id: Option<&str>) -> DecodeMode {
    let Some(id) = input_source_id else {
        return DecodeMode::Raw;
    };
    let lower = id.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return DecodeMode::Raw;
    }
    if lower.contains("vni") {
        DecodeMode::Vni
    } else if lower.contains("telex")
        || lower.contains("vietnamese")
        || lower.contains("unikey")
        || lower.contains("openkey")
        || lower.contains("evkey")
        || lower.contains("xkey")
        || lower.contains("gotiengviet")
        || lower.contains("vnkey")
    {
        DecodeMode::Telex
    } else if lower.contains("korean") || lower.contains("2set") || lower.contains("hangul") {
        DecodeMode::Korean2Set
    } else if lower.contains("japanese")
        || lower.contains("kotoeri")
        || lower.contains("hiragana")
        || lower.contains("romaji")
    {
        DecodeMode::JapaneseRomaji
    } else {
        DecodeMode::Raw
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

/// Decodes raw ASCII keystrokes using `mode` (resolving `DecodeMode::Auto` via `input_source_id`).
pub fn decode_fallback(raw: &str, mode: DecodeMode, input_source_id: Option<&str>) -> String {
    let resolved = match mode {
        DecodeMode::Auto => resolve_decode_mode_for_input_source(input_source_id),
        other => other,
    };
    match resolved {
        DecodeMode::Raw | DecodeMode::Auto => raw.to_string(),
        DecodeMode::Telex | DecodeMode::Vni => decode_vietnamese(raw, resolved),
        DecodeMode::Korean2Set => decode_korean_2set(raw),
        DecodeMode::JapaneseRomaji => decode_japanese_romaji(raw),
    }
}

/// Decodes raw ASCII keystrokes into Vietnamese text using the requested mode.
pub fn decode_vietnamese(raw: &str, mode: DecodeMode) -> String {
    if raw.is_empty() {
        return String::new();
    }
    match mode {
        DecodeMode::Raw => return raw.to_string(),
        DecodeMode::Auto | DecodeMode::Korean2Set | DecodeMode::JapaneseRomaji => {
            return decode_fallback(raw, mode, None);
        }
        DecodeMode::Telex | DecodeMode::Vni => {}
    }

    let definition = match mode {
        DecodeMode::Telex => &vi::TELEX,
        DecodeMode::Vni => &vi::VNI,
        _ => unreachable!(),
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

/// Decodes QWERTY ASCII keystrokes using standard Korean 2-Set (2-beolsik) Hangul composition.
pub fn decode_korean_2set(raw: &str) -> String {
    const COMPAT_INITIAL: [char; 19] = [
        'ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ',
        'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
    ];
    const COMPAT_MEDIAL: [char; 21] = [
        'ㅏ', 'ㅐ', 'ㅑ', 'ㅒ', 'ㅓ', 'ㅔ', 'ㅕ', 'ㅖ', 'ㅗ', 'ㅘ', 'ㅙ', 'ㅚ', 'ㅛ', 'ㅜ', 'ㅝ',
        'ㅞ', 'ㅟ', 'ㅠ', 'ㅡ', 'ㅢ', 'ㅣ',
    ];
    const COMPAT_FINAL: [char; 28] = [
        '\0', 'ㄱ', 'ㄲ', 'ㄳ', 'ㄴ', 'ㄵ', 'ㄶ', 'ㄷ', 'ㄹ', 'ㄺ', 'ㄻ', 'ㄼ', 'ㄽ', 'ㄾ', 'ㄿ',
        'ㅀ', 'ㅁ', 'ㅂ', 'ㅄ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ',
    ];

    fn initial_idx(ch: char) -> Option<u32> {
        Some(match ch {
            'r' => 0,
            'R' => 1,
            's' => 2,
            'e' => 3,
            'E' => 4,
            'f' => 5,
            'a' => 6,
            'q' => 7,
            'Q' => 8,
            't' => 9,
            'T' => 10,
            'd' => 11,
            'w' => 12,
            'W' => 13,
            'c' => 14,
            'z' => 15,
            'x' => 16,
            'v' => 17,
            'g' => 18,
            _ => return None,
        })
    }

    fn medial_idx(ch: char) -> Option<u32> {
        Some(match ch {
            'k' => 0,
            'o' => 1,
            'i' => 2,
            'O' => 3,
            'j' => 4,
            'p' => 5,
            'u' => 6,
            'P' => 7,
            'h' => 8,
            'y' => 12,
            'n' => 13,
            'b' => 17,
            'm' => 18,
            'l' => 20,
            _ => return None,
        })
    }

    fn combine_medial(v1: u32, v2: u32) -> Option<u32> {
        Some(match (v1, v2) {
            (8, 0) => 9,    // ㅗ + ㅏ -> ㅘ
            (8, 1) => 10,   // ㅗ + ㅐ -> ㅙ
            (8, 20) => 11,  // ㅗ + ㅣ -> ㅚ
            (13, 4) => 14,  // ㅜ + ㅓ -> ㅝ
            (13, 5) => 15,  // ㅜ + ㅔ -> ㅞ
            (13, 20) => 16, // ㅜ + ㅣ -> ㅟ
            (18, 20) => 19, // ㅡ + ㅣ -> ㅢ
            _ => return None,
        })
    }

    fn final_idx(ch: char) -> Option<u32> {
        Some(match ch {
            'r' => 1,
            'R' => 2,
            's' => 4,
            'e' => 7,
            'f' => 8,
            'a' => 16,
            'q' => 17,
            't' => 19,
            'T' => 20,
            'd' => 21,
            'w' => 22,
            'c' => 23,
            'z' => 24,
            'x' => 25,
            'v' => 26,
            'g' => 27,
            _ => return None,
        })
    }

    fn combine_final(t1: u32, ch2: char) -> Option<u32> {
        Some(match (t1, ch2) {
            (1, 't') => 3,   // ㄳ
            (4, 'w') => 5,   // ㄵ
            (4, 'g') => 6,   // ㄶ
            (8, 'r') => 9,   // ㄺ
            (8, 'a') => 10,  // ㄻ
            (8, 'q') => 11,  // ㄼ
            (8, 't') => 12,  // ㄽ
            (8, 'x') => 13,  // ㄾ
            (8, 'v') => 14,  // ㄿ
            (8, 'g') => 15,  // ㅀ
            (17, 't') => 18, // ㅄ
            _ => return None,
        })
    }

    fn split_final_to_initial(t: u32) -> (u32, u32) {
        match t {
            3 => (1, 9),
            5 => (4, 12),
            6 => (4, 18),
            9 => (8, 0),
            10 => (8, 6),
            11 => (8, 7),
            12 => (8, 9),
            13 => (8, 16),
            14 => (8, 17),
            15 => (8, 18),
            18 => (17, 9),
            other => {
                let ch = COMPAT_FINAL[other as usize];
                let l = COMPAT_INITIAL.iter().position(|&c| c == ch).unwrap_or(0) as u32;
                (0, l)
            }
        }
    }

    fn flush(out: &mut String, l: &mut Option<u32>, v: &mut Option<u32>, t: &mut u32) {
        match (*l, *v) {
            (Some(li), Some(vi)) => {
                let code = 0xAC00 + (li * 21 + vi) * 28 + *t;
                if let Some(c) = char::from_u32(code) {
                    out.push(c);
                }
            }
            (Some(li), None) => out.push(COMPAT_INITIAL[li as usize]),
            (None, Some(vi)) => out.push(COMPAT_MEDIAL[vi as usize]),
            (None, None) => {}
        }
        *l = None;
        *v = None;
        *t = 0;
    }

    let mut out = String::with_capacity(raw.len());
    let mut l: Option<u32> = None;
    let mut v: Option<u32> = None;
    let mut t: u32 = 0;

    for ch in raw.chars() {
        if let Some(vi) = medial_idx(ch) {
            if let Some(cur_v) = v {
                if t == 0 {
                    if let Some(combined) = combine_medial(cur_v, vi) {
                        v = Some(combined);
                    } else {
                        flush(&mut out, &mut l, &mut v, &mut t);
                        v = Some(vi);
                    }
                } else {
                    let (prev_t, next_l) = split_final_to_initial(t);
                    t = prev_t;
                    flush(&mut out, &mut l, &mut v, &mut t);
                    l = Some(next_l);
                    v = Some(vi);
                }
            } else {
                v = Some(vi);
            }
        } else if let Some(li) = initial_idx(ch) {
            if l.is_some() && v.is_some() {
                if t == 0 {
                    if let Some(fi) = final_idx(ch) {
                        t = fi;
                    } else {
                        flush(&mut out, &mut l, &mut v, &mut t);
                        l = Some(li);
                    }
                } else if let Some(combined) = combine_final(t, ch) {
                    t = combined;
                } else {
                    flush(&mut out, &mut l, &mut v, &mut t);
                    l = Some(li);
                }
            } else {
                flush(&mut out, &mut l, &mut v, &mut t);
                l = Some(li);
            }
        } else {
            flush(&mut out, &mut l, &mut v, &mut t);
            out.push(ch);
        }
    }

    flush(&mut out, &mut l, &mut v, &mut t);
    out
}

/// Decodes ASCII Romaji keystrokes into Japanese Hiragana.
pub fn decode_japanese_romaji(raw: &str) -> String {
    const TABLE: &[(&str, &str)] = &[
        ("kya", "きゃ"),
        ("kyu", "きゅ"),
        ("kyo", "きょ"),
        ("sha", "しゃ"),
        ("shi", "し"),
        ("shu", "しゅ"),
        ("sho", "しょ"),
        ("sya", "しゃ"),
        ("syu", "しゅ"),
        ("syo", "しょ"),
        ("cha", "ちゃ"),
        ("chi", "ち"),
        ("chu", "ちゅ"),
        ("cho", "ちょ"),
        ("tya", "ちゃ"),
        ("tyu", "ちゅ"),
        ("tyo", "ちょ"),
        ("tsu", "つ"),
        ("nya", "にゃ"),
        ("nyu", "にゅ"),
        ("nyo", "にょ"),
        ("hya", "ひゃ"),
        ("hyu", "ひゅ"),
        ("hyo", "ひょ"),
        ("mya", "みゃ"),
        ("myu", "みゅ"),
        ("myo", "みょ"),
        ("rya", "りゃ"),
        ("ryu", "りゅ"),
        ("ryo", "りょ"),
        ("gya", "ぎゃ"),
        ("gyu", "ぎゅ"),
        ("gyo", "ぎょ"),
        ("zya", "じゃ"),
        ("zyu", "じゅ"),
        ("zyo", "じょ"),
        ("jya", "じゃ"),
        ("jyu", "じゅ"),
        ("jyo", "じょ"),
        ("bya", "びゃ"),
        ("byu", "びゅ"),
        ("byo", "びょ"),
        ("pya", "ぴゃ"),
        ("pyu", "ぴゅ"),
        ("pyo", "ぴょ"),
        ("ka", "か"),
        ("ki", "き"),
        ("ku", "く"),
        ("ke", "け"),
        ("ko", "こ"),
        ("sa", "さ"),
        ("si", "し"),
        ("su", "す"),
        ("se", "せ"),
        ("so", "そ"),
        ("ta", "た"),
        ("ti", "ち"),
        ("tu", "つ"),
        ("te", "て"),
        ("to", "と"),
        ("na", "な"),
        ("ni", "に"),
        ("nu", "ぬ"),
        ("ne", "ね"),
        ("no", "の"),
        ("ha", "は"),
        ("hi", "ひ"),
        ("hu", "ふ"),
        ("he", "へ"),
        ("ho", "ほ"),
        ("fa", "ふぁ"),
        ("fi", "ふぃ"),
        ("fu", "ふ"),
        ("fe", "ふぇ"),
        ("fo", "ふぉ"),
        ("ma", "ま"),
        ("mi", "み"),
        ("mu", "む"),
        ("me", "め"),
        ("mo", "も"),
        ("ya", "や"),
        ("yu", "ゆ"),
        ("yo", "よ"),
        ("ra", "ら"),
        ("ri", "り"),
        ("ru", "る"),
        ("re", "れ"),
        ("ro", "ろ"),
        ("wa", "わ"),
        ("wi", "ゐ"),
        ("we", "ゑ"),
        ("wo", "を"),
        ("ga", "が"),
        ("gi", "ぎ"),
        ("gu", "ぐ"),
        ("ge", "げ"),
        ("go", "ご"),
        ("za", "ざ"),
        ("zi", "じ"),
        ("ji", "じ"),
        ("zu", "ず"),
        ("ze", "ぜ"),
        ("zo", "ぞ"),
        ("ja", "じゃ"),
        ("ju", "じゅ"),
        ("jo", "じょ"),
        ("da", "だ"),
        ("di", "ぢ"),
        ("du", "づ"),
        ("de", "で"),
        ("do", "ど"),
        ("ba", "ば"),
        ("bi", "び"),
        ("bu", "ぶ"),
        ("be", "べ"),
        ("bo", "ぼ"),
        ("pa", "ぱ"),
        ("pi", "ぴ"),
        ("pu", "ぷ"),
        ("pe", "ぺ"),
        ("po", "ぽ"),
        ("nn", "ん"),
        ("n'", "ん"),
        ("a", "あ"),
        ("i", "い"),
        ("u", "う"),
        ("e", "え"),
        ("o", "お"),
        ("-", "ー"),
    ];

    let bytes = raw.as_bytes();
    let mut out = String::with_capacity(raw.len());
    let mut i = 0;

    while i < bytes.len() {
        let b = bytes[i];
        if !b.is_ascii() {
            let ch = raw[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        let rest_lower: String = raw[i..]
            .chars()
            .take(4)
            .map(|c| c.to_ascii_lowercase())
            .collect();

        // Geminate consonant (kk, tt, ss, pp, cc, ...) -> っ
        let rest_bytes = rest_lower.as_bytes();
        if rest_bytes.len() >= 2
            && rest_bytes[0] == rest_bytes[1]
            && rest_bytes[0].is_ascii_alphabetic()
            && !matches!(rest_bytes[0], b'a' | b'i' | b'u' | b'e' | b'o' | b'n')
        {
            out.push('っ');
            i += 1;
            continue;
        }

        let mut matched = false;
        for &(romaji, kana) in TABLE {
            if rest_lower.starts_with(romaji) {
                out.push_str(kana);
                i += romaji.len();
                matched = true;
                break;
            }
        }
        if matched {
            continue;
        }

        // Standalone 'n' before a non-vowel/non-'y' or end of token -> ん
        if rest_bytes.first() == Some(&b'n') {
            let next = rest_bytes.get(1).copied();
            if !matches!(next, Some(b'a' | b'i' | b'u' | b'e' | b'o' | b'y')) {
                out.push('ん');
                i += 1;
                continue;
            }
        }

        out.push(b as char);
        i += 1;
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
    leading_backspaces: usize,
    last_key_ms: u64,
}

impl KeystrokeBuffer {
    pub fn new(debounce_ms: u64, max_bytes: usize) -> Self {
        Self {
            debounce_ms,
            max_bytes,
            context: None,
            text: String::new(),
            leading_backspaces: 0,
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
                if self.text.pop().is_none() {
                    self.leading_backspaces += 1;
                }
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
        if (!self.text.is_empty() || self.leading_backspaces > 0)
            && now_ms.saturating_sub(self.last_key_ms) >= self.debounce_ms
        {
            self.flush_now(now_ms)
        } else {
            None
        }
    }

    /// Immediately flushes any non-whitespace buffered keystrokes or pending cross-flush backspaces.
    pub fn flush_now(&mut self, now_ms: u64) -> Option<CaptureEvent> {
        if self.leading_backspaces == 0 && self.text.trim().is_empty() {
            self.text.clear();
            return None;
        }
        let context = self.context.clone()?;
        let bs = std::mem::take(&mut self.leading_backspaces);
        let taken = std::mem::take(&mut self.text);
        let text = if bs > 0 {
            format!("{}{}", "\x08".repeat(bs), taken)
        } else {
            taken
        };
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
        DecodeMode, KeyInput, KeystrokeBuffer, decode_fallback, decode_japanese_romaji,
        decode_korean_2set, decode_vietnamese, rescue_fast_submit_keys,
        resolve_decode_mode_for_input_source,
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
            assert!(
                buf.push_key(sublime.clone(), KeyInput::Char(ch), 1000)
                    .is_none()
            );
        }
        assert!(
            buf.push_key(sublime.clone(), KeyInput::Backspace, 1050)
                .is_none()
        );
        assert!(
            buf.push_key(sublime.clone(), KeyInput::Enter, 1100)
                .is_none()
        );

        assert!(buf.flush_due(2299).is_none());
        assert_eq!(
            buf.flush_due(2300),
            Some(CaptureEvent::TextSnapshot {
                context: sublime.clone(),
                text: "xin\n".to_string(),
                timestamp_ms: 2300,
            })
        );

        assert!(
            buf.push_key(sublime.clone(), KeyInput::Char('a'), 3000)
                .is_none()
        );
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
            assert!(
                buf.push_key(ctx, KeyInput::Char(ch), 1000 + idx as u64 * 50)
                    .is_none()
            );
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

        assert!(
            buf.push_key(term.clone(), KeyInput::Char('l'), 1000)
                .is_none()
        );
        assert!(
            buf.push_key(term.clone(), KeyInput::Char('s'), 1050)
                .is_none()
        );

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

    #[test]
    fn resolves_input_source_ids_to_expected_decode_modes() {
        assert_eq!(
            resolve_decode_mode_for_input_source(Some("com.apple.keylayout.ABC")),
            DecodeMode::Raw
        );
        assert_eq!(
            resolve_decode_mode_for_input_source(Some("com.apple.inputmethod.VietnameseIM.Telex")),
            DecodeMode::Telex
        );
        assert_eq!(
            resolve_decode_mode_for_input_source(Some("com.codetay.inputmethod.XKey")),
            DecodeMode::Telex
        );
        assert_eq!(
            resolve_decode_mode_for_input_source(Some("com.trankynam.inputmethod.GoTiengViet")),
            DecodeMode::Telex
        );
        assert_eq!(
            resolve_decode_mode_for_input_source(Some("com.apple.inputmethod.VietnameseIM.VNI")),
            DecodeMode::Vni
        );
        assert_eq!(
            resolve_decode_mode_for_input_source(Some("com.apple.inputmethod.Korean.2SetKorean")),
            DecodeMode::Korean2Set
        );
        assert_eq!(
            resolve_decode_mode_for_input_source(Some(
                "com.apple.inputmethod.Kotoeri.RomajiTyping.Japanese"
            )),
            DecodeMode::JapaneseRomaji
        );
        assert_eq!(resolve_decode_mode_for_input_source(None), DecodeMode::Raw);
    }

    #[test]
    fn decodes_korean_2set_hangul_syllables() {
        assert_eq!(decode_korean_2set("dkssudgktpdy"), "안녕하세요");
        assert_eq!(decode_korean_2set("gksrmf!"), "한글!");
    }

    #[test]
    fn decodes_japanese_romaji_to_hiragana() {
        assert_eq!(decode_japanese_romaji("konnnichiha"), "こんにちは");
        assert_eq!(decode_japanese_romaji("arigatou"), "ありがとう");
        assert_eq!(decode_japanese_romaji("kitte"), "きって");
    }

    #[test]
    fn auto_decode_fallback_respects_input_source_id() {
        assert_eq!(
            decode_fallback("food", DecodeMode::Auto, Some("com.apple.keylayout.ABC")),
            "food"
        );
        assert_eq!(
            decode_fallback(
                "xin chaof",
                DecodeMode::Auto,
                Some("com.apple.inputmethod.VietnameseIM.Telex")
            ),
            "xin chào"
        );
        assert_eq!(
            decode_fallback(
                "gksrmf",
                DecodeMode::Auto,
                Some("com.apple.inputmethod.Korean.2SetKorean")
            ),
            "한글"
        );
    }

    #[test]
    fn keystroke_buffer_emits_leading_backspaces_across_flush() {
        let ctx = AppContext {
            app_name: "Orca".to_string(),
            bundle_id: Some("com.stablyai.orca".to_string()),
            window_title: None,
        };
        let mut buf = KeystrokeBuffer::new(500, 1024);
        assert!(
            buf.push_key(ctx.clone(), KeyInput::Char('m'), 1000)
                .is_none()
        );
        assert!(
            buf.push_key(ctx.clone(), KeyInput::Char('d'), 1010)
                .is_none()
        );
        assert!(
            buf.push_key(ctx.clone(), KeyInput::Char('g'), 1020)
                .is_none()
        );
        assert!(buf.flush_due(1600).is_some());

        for i in 0..3 {
            assert!(
                buf.push_key(ctx.clone(), KeyInput::Backspace, 2000 + i * 10)
                    .is_none()
            );
        }
        assert!(
            buf.push_key(ctx.clone(), KeyInput::Char('d'), 2030)
                .is_none()
        );
        assert!(
            buf.push_key(ctx.clone(), KeyInput::Char('m'), 2040)
                .is_none()
        );
        assert!(buf.push_key(ctx, KeyInput::Char('g'), 2050).is_none());

        let ev = buf
            .flush_due(2600)
            .expect("must flush cross-chunk backspace edit");
        match ev {
            CaptureEvent::TextSnapshot { text, .. } => assert_eq!(text, "\x08\x08\x08dmg"),
            _ => panic!("expected TextSnapshot"),
        }
    }
}
