//! Fallback-safe generic localization catalog (`EN`/`KR`+) and deterministic
//! Latin/CJK word-wrap helper for `ui_core` (`Phase 9-B`).

use crate::ui_core::UiTree;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Returns `true` if `ch` is a CJK/Hangul/Kana full-width glyph that can break at character boundaries.
pub fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{1100}'..='\u{11FF}'
            | '\u{3040}'..='\u{30FF}'
            | '\u{3130}'..='\u{318F}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{AC00}'..='\u{D7AF}'
    )
}

/// Deterministic text word-wrapper supporting both ASCII whitespace words and CJK/Korean chars.
pub fn wrap_text_lines(
    text: &str,
    max_width_px: f32,
    latin_char_w_px: f32,
    cjk_char_w_px: f32,
) -> Vec<String> {
    let max_w = max_width_px.max(cjk_char_w_px.max(latin_char_w_px).max(1.0));
    let mut lines = Vec::new();
    for raw_para in text.split('\n') {
        if raw_para.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut cur = String::new();
        let mut cur_w = 0.0_f32;
        let mut word = String::new();
        let mut word_w = 0.0_f32;

        let flush_word = |cur: &mut String,
                          cur_w: &mut f32,
                          word: &mut String,
                          word_w: &mut f32,
                          lines: &mut Vec<String>| {
            if word.is_empty() {
                return;
            }
            if !cur.is_empty() && *cur_w + *word_w > max_w {
                lines.push(std::mem::take(cur));
                *cur_w = 0.0;
            }
            cur.push_str(word);
            *cur_w += *word_w;
            word.clear();
            *word_w = 0.0;
        };

        for ch in raw_para.chars() {
            let cw = if is_cjk_char(ch) {
                cjk_char_w_px
            } else {
                latin_char_w_px
            };
            if ch.is_whitespace() {
                flush_word(&mut cur, &mut cur_w, &mut word, &mut word_w, &mut lines);
                if !cur.is_empty() && cur_w + cw <= max_w {
                    cur.push(ch);
                    cur_w += cw;
                } else if !cur.is_empty() {
                    lines.push(std::mem::take(&mut cur));
                    cur_w = 0.0;
                }
            } else if is_cjk_char(ch) {
                flush_word(&mut cur, &mut cur_w, &mut word, &mut word_w, &mut lines);
                if !cur.is_empty() && cur_w + cw > max_w {
                    lines.push(std::mem::take(&mut cur));
                    cur_w = 0.0;
                }
                cur.push(ch);
                cur_w += cw;
            } else {
                word.push(ch);
                word_w += cw;
                if word_w > max_w {
                    if !cur.is_empty() {
                        lines.push(std::mem::take(&mut cur));
                        cur_w = 0.0;
                    }
                    lines.push(std::mem::take(&mut word));
                    word_w = 0.0;
                }
            }
        }
        flush_word(&mut cur, &mut cur_w, &mut word, &mut word_w, &mut lines);
        if !cur.is_empty() {
            lines.push(cur);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Generic fallback-safe localization catalog (`active_locale` -> `default_locale` -> raw key).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct L10nCatalog {
    pub default_locale: String,
    pub active_locale: String,
    pub tables: BTreeMap<String, BTreeMap<String, String>>,
}

impl Default for L10nCatalog {
    fn default() -> Self {
        Self::with_en_ko_defaults()
    }
}

impl L10nCatalog {
    pub fn new(default_locale: impl Into<String>) -> Self {
        let loc = default_locale.into();
        Self {
            default_locale: loc.clone(),
            active_locale: loc,
            tables: BTreeMap::new(),
        }
    }

    pub fn with_en_ko_defaults() -> Self {
        let mut cat = Self::new("en");
        for (k, en, ko) in [
            ("ui.ok", "OK", "확인"),
            ("ui.cancel", "Cancel", "취소"),
            ("ui.resume", "Resume", "계속하기"),
            ("ui.settings", "Settings", "설정"),
            ("ui.quit", "Quit", "종료"),
            ("ui.loading", "Loading...", "불러오는 중..."),
        ] {
            cat.insert("en", k, en);
            cat.insert("ko", k, ko);
        }
        cat
    }

    pub fn from_json_bytes(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }

    pub fn insert(
        &mut self,
        locale: impl Into<String>,
        key: impl Into<String>,
        value: impl Into<String>,
    ) {
        self.tables
            .entry(locale.into())
            .or_default()
            .insert(key.into(), value.into());
    }

    pub fn set_locale(&mut self, locale: impl Into<String>) {
        self.active_locale = locale.into();
    }

    pub fn active_locale(&self) -> &str {
        &self.active_locale
    }

    /// Resolves `key` via `active_locale` -> `default_locale` -> raw `key`.
    pub fn translate<'a>(&'a self, key: &'a str) -> &'a str {
        if let Some(v) = self
            .tables
            .get(&self.active_locale)
            .and_then(|m| m.get(key))
        {
            return v.as_str();
        }
        if let Some(v) = self
            .tables
            .get(&self.default_locale)
            .and_then(|m| m.get(key))
        {
            return v.as_str();
        }
        key
    }

    pub fn translate_format(&self, key: &str, args: &[(&str, &str)]) -> String {
        let mut out = self.translate(key).to_owned();
        for (name, val) in args {
            out = out.replace(&format!("{{{name}}}"), val);
        }
        out
    }

    /// Applies localized text to every node in `tree` carrying `label_l10n_key`.
    pub fn apply_to_ui_tree(&self, tree: &mut UiTree) -> usize {
        let keys = tree.all_node_keys();
        let mut updated = 0usize;
        for k in keys {
            if let Some(node) = tree.node_mut(k)
                && let Some(l10n_key) = node.label_l10n_key.as_deref()
            {
                node.text = self.translate(l10n_key).to_owned();
                updated += 1;
            }
        }
        updated
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn l10n_fallback_and_en_ko_wrap() {
        let mut cat = L10nCatalog::with_en_ko_defaults();
        cat.insert("en", "hud.hp", "HP {cur}/{max}");
        cat.set_locale("ko");
        assert_eq!(cat.translate("ui.ok"), "확인");
        assert_eq!(cat.translate("hud.hp"), "HP {cur}/{max}"); // falls back to `en`
        assert_eq!(cat.translate("missing.key"), "missing.key"); // falls back to raw key
        assert_eq!(
            cat.translate_format("hud.hp", &[("cur", "80"), ("max", "100")]),
            "HP 80/100"
        );
        cat.set_locale("fr");
        assert_eq!(cat.translate("ui.quit"), "Quit"); // missing locale -> default `en`

        let en_lines = wrap_text_lines("Golden Hammer Combat Ready", 110.0, 8.0, 14.0);
        assert!(en_lines.len() >= 2);
        let ko_lines = wrap_text_lines("황금해머전투준비완료", 72.0, 8.0, 14.0);
        assert!(ko_lines.len() >= 2);
    }
}
