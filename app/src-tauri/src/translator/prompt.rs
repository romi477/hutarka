use serde::{Deserialize, Serialize};

use super::Lang;

/// What the answer should be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Plain translation.
    Text,
    /// Dictionary entry for a word or short phrase.
    Word,
    /// Deep explanation with example sentences.
    Explain,
    /// Whether the text is correct in its own language, and a better version.
    Check,
}

/// How the popup answers: the switch the user remembers between lookups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// Translation, or a dictionary entry for a word.
    Plain,
    Explain,
    Check,
}

/// Longest selection sent to the model.
pub const MAX_CHARS: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextError {
    Blank,
    TooLong(usize),
}

impl std::fmt::Display for TextError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TextError::Blank => write!(f, "Nothing selected"),
            TextError::TooLong(n) => {
                write!(f, "Selection too long ({n} characters, limit {MAX_CHARS})")
            }
        }
    }
}

/// A character that shows nothing: whitespace, control codes and the
/// invisible format characters pages put in text (zero-width spaces and
/// joiners, direction marks, the byte order mark, the object placeholder).
fn is_invisible(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFC}'
        )
}

/// Whether `text` has nothing to read: empty, or only characters that show
/// nothing. Such a selection is not translated.
pub fn is_blank(text: &str) -> bool {
    text.chars().all(is_invisible)
}

/// Checks a selection; returns it unchanged when it can be sent.
pub fn prepare_text(raw: &str) -> Result<String, TextError> {
    if is_blank(raw) {
        return Err(TextError::Blank);
    }
    let count = raw.chars().count();
    if count > MAX_CHARS {
        return Err(TextError::TooLong(count));
    }
    Ok(raw.to_string())
}

/// Explain or Check when asked; a word or short phrase (up to three words,
/// 40 characters, no sentence punctuation) gets a dictionary entry.
pub fn kind_for(text: &str, style: Style) -> Kind {
    match style {
        Style::Explain => return Kind::Explain,
        Style::Check => return Kind::Check,
        Style::Plain => {}
    }
    let trimmed = text.trim();
    let short = trimmed.split_whitespace().count() <= 3 && trimmed.chars().count() <= 40;
    if short && !trimmed.contains(['.', '!', '?']) {
        Kind::Word
    } else {
        Kind::Text
    }
}

/// The source language is the model's to work out.
pub const ORIGINAL_LANGUAGE: &str = "the original language";

/// Fills `{to}` with the target's name; `{from}` (older edited prompts) with
/// "the original language".
pub fn render(template: &str, to: Lang) -> String {
    template
        .replace("{from}", ORIGINAL_LANGUAGE)
        .replace("{to}", to.name())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translator::Lang;

    #[test]
    fn explain_wins() {
        assert_eq!(kind_for("leverage", Style::Explain), Kind::Explain);
        assert_eq!(
            kind_for("We can leverage it.", Style::Explain),
            Kind::Explain
        );
    }

    #[test]
    fn single_word_is_word() {
        assert_eq!(kind_for("leverage", Style::Plain), Kind::Word);
    }

    #[test]
    fn three_words_is_word() {
        assert_eq!(kind_for("gain the upper", Style::Plain), Kind::Word);
    }

    #[test]
    fn four_words_is_text() {
        assert_eq!(kind_for("gain the upper hand", Style::Plain), Kind::Text);
    }

    #[test]
    fn sentence_is_text() {
        assert_eq!(kind_for("We can leverage it.", Style::Plain), Kind::Text);
        assert_eq!(kind_for("Really?", Style::Plain), Kind::Text);
    }

    #[test]
    fn prepare_text_rejects_blank() {
        assert_eq!(prepare_text("  \n"), Err(TextError::Blank));
        assert_eq!(TextError::Blank.to_string(), "Nothing selected");
    }

    #[test]
    fn text_that_shows_nothing_is_blank() {
        assert!(is_blank(""));
        assert!(is_blank(" \u{200B}\u{FEFF}\u{A0}\n\u{FFFC}"));
        assert!(!is_blank("\u{200B}я"));
        assert!(!is_blank("."));
        assert_eq!(prepare_text("\u{200B}\u{200B}"), Err(TextError::Blank));
    }

    #[test]
    fn prepare_text_rejects_over_limit() {
        let long = "a".repeat(MAX_CHARS + 1);
        assert_eq!(prepare_text(&long), Err(TextError::TooLong(20_001)));
        assert_eq!(
            TextError::TooLong(20_001).to_string(),
            "Selection too long (20001 characters, limit 20000)"
        );
    }

    #[test]
    fn prepare_text_keeps_text_as_is() {
        assert_eq!(prepare_text(" Привет\n"), Ok(" Привет\n".to_string()));
        assert!(prepare_text(&"я".repeat(MAX_CHARS)).is_ok());
    }

    #[test]
    fn render_fills_to_and_original_language() {
        assert_eq!(
            render("{from} into {to}, {to}", Lang::De),
            "the original language into German, German"
        );
    }

    #[test]
    fn check_wins_even_for_one_word() {
        assert_eq!(kind_for("leverage", Style::Check), Kind::Check);
        assert_eq!(kind_for("We can leverage it.", Style::Check), Kind::Check);
    }

    #[test]
    fn kind_serde_lowercase() {
        assert_eq!(serde_json::to_string(&Kind::Check).unwrap(), "\"check\"");
        assert_eq!(serde_json::to_string(&Style::Check).unwrap(), "\"check\"");
        assert_eq!(
            serde_json::to_string(&Kind::Explain).unwrap(),
            "\"explain\""
        );
    }
}
