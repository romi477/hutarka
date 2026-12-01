use std::collections::HashSet;
use std::fmt::Write as _;
use std::ops::Range;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

pub const EXAMPLE: &str = "\
# Personal dictionary: heard variants on the left, written form on the right.
# Separate variants with commas. Use * for a word ending and ? for a hint.
# интернал статус, интернал статуз → internal_status
# пропертиз, проперт* → properties
# хуторк*, хутарк* → Хутарк*
# зенит → Денис ?
";

#[derive(Default, Clone, Debug)]
pub struct Dictionary {
    entries: Vec<Entry>,
    variants: Vec<Variant>,
}

#[derive(Clone, Debug)]
struct Entry {
    written: String,
    carry_ending: bool,
    hint: bool,
}

#[derive(Clone, Debug)]
struct Variant {
    entry: usize,
    words: Vec<String>,
    wildcard: bool,
    // Normalized spelling for edit distance checks.
    spelling: Vec<char>,
    last_len: usize,
    letters: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoundKind {
    Exact,
    Near,
    Hint,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub heard: String,
    pub written: String,
    pub kind: FoundKind,
}

struct Word {
    range: Range<usize>,
    lower: String,
    chars: Vec<char>,
    // Whether the gap before this word contains only horizontal whitespace.
    joined: bool,
}

impl Dictionary {
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut dictionary = Self::default();
        let mut errors = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or_default().trim();
            if !line.is_empty()
                && let Err(error) = dictionary.add_line(line)
            {
                errors.push(format!("line {}: {error}", i + 1));
            }
        }
        dictionary.variants.sort_by_key(|variant| {
            std::cmp::Reverse((
                variant.words.len(),
                variant.spelling.len(),
                !variant.wildcard,
            ))
        });
        (dictionary, errors)
    }

    fn add_line(&mut self, line: &str) -> Result<(), &'static str> {
        let (heard, written) = line
            .split_once('→')
            .or_else(|| line.split_once("->"))
            .ok_or("no \"→\"")?;
        let written = written.trim();
        let hint = written.ends_with('?');
        let written = written.strip_suffix('?').unwrap_or(written).trim_end();
        let carry_ending = written.ends_with('*');
        let written = written.strip_suffix('*').unwrap_or(written);
        if written.is_empty() {
            return Err("nothing after \"→\"");
        }
        if written.contains(['*', '?', '→']) || written.contains("->") {
            return Err("invalid written form");
        }
        let variants = heard
            .split(',')
            .map(|form| Variant::parse(form.trim(), self.entries.len()))
            .collect::<Result<Vec<_>, _>>()?;
        if carry_ending && !variants.iter().all(|variant| variant.wildcard) {
            return Err("a written * needs a * on every heard variant");
        }
        self.entries.push(Entry {
            written: written.into(),
            carry_ending,
            hint,
        });
        self.variants.extend(variants);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn apply(&self, text: &str) -> String {
        if self.is_empty() {
            return text.into();
        }
        let words = words(text);
        let mut output = String::new();
        let mut end = 0;
        let mut index = 0;
        while index < words.len() {
            let Some((variant, ending)) = self.exact(text, &words[index..], false) else {
                index += 1;
                continue;
            };
            let entry = &self.entries[variant.entry];
            let start = words[index].range.start;
            output.push_str(&text[end..start]);
            entry.write_replacement(
                &mut output,
                text[start..].chars().next().is_some_and(char::is_uppercase),
                ending,
            );
            index += variant.words.len();
            end = words[index - 1].range.end;
        }
        output.push_str(&text[end..]);
        output
    }

    pub fn found(&self, text: &str) -> Vec<Found> {
        if self.is_empty() {
            return Vec::new();
        }
        let words = words(text);
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        let mut index = 0;
        let mut spelling = Vec::new();
        while index < words.len() {
            let rest = &words[index..];
            let found = self
                .exact(text, rest, true)
                .map(|(variant, ending)| {
                    let kind = if self.entries[variant.entry].hint {
                        FoundKind::Hint
                    } else {
                        FoundKind::Exact
                    };
                    (variant, kind, ending)
                })
                .or_else(|| {
                    self.variants
                        .iter()
                        .filter(|v| !self.entries[v.entry].hint)
                        .find(|v| v.near(rest, &mut spelling))
                        .map(|v| (v, FoundKind::Near, ""))
                });
            let Some((variant, kind, ending)) = found else {
                index += 1;
                continue;
            };
            let start = words[index].range.start;
            let heard = &text[start..words[index + variant.words.len() - 1].range.end];
            // Suggestions must not mask a replacement starting at a later word.
            index += if kind == FoundKind::Exact {
                variant.words.len()
            } else {
                1
            };
            let entry = &self.entries[variant.entry];
            let mut written = String::new();
            entry.write_replacement(
                &mut written,
                heard.chars().next().is_some_and(char::is_uppercase),
                ending,
            );
            if seen.insert((heard, written.clone())) {
                result.push(Found {
                    heard: heard.into(),
                    written,
                    kind,
                });
            }
        }
        result
    }

    fn exact<'a, 't>(
        &'a self,
        text: &'t str,
        words: &[Word],
        include_hints: bool,
    ) -> Option<(&'a Variant, &'t str)> {
        let mut hint = None;
        for variant in &self.variants {
            let is_hint = self.entries[variant.entry].hint;
            if is_hint && (!include_hints || hint.is_some()) {
                continue;
            }
            if let Some(ending) = variant.exact(text, words) {
                if !is_hint {
                    return Some((variant, ending));
                }
                hint = Some((variant, ending));
            }
        }
        hint
    }
}

impl Entry {
    fn write_replacement(&self, output: &mut String, capitalized: bool, ending: &str) {
        let mut chars = self.written.chars();
        match chars.next() {
            Some(first) if capitalized && cyrillic_letter(first) && first.is_lowercase() => {
                output.extend(first.to_uppercase());
                output.push_str(chars.as_str());
            }
            _ => output.push_str(&self.written),
        }
        if self.carry_ending {
            output.push_str(ending);
        }
    }
}

impl Variant {
    fn parse(form: &str, entry: usize) -> Result<Self, &'static str> {
        let wildcard = form.ends_with('*');
        let stem = form.strip_suffix('*').unwrap_or(form);
        let words: Vec<_> = stem.split_whitespace().map(normalized_lower).collect();
        if words.is_empty()
            || stem.ends_with(char::is_whitespace)
            || !words.iter().all(|word| {
                word.chars().next().is_some_and(word_start) && word.chars().all(word_char)
            })
        {
            return Err("invalid heard variant");
        }
        let spelling: Vec<_> = words.join(" ").chars().collect();
        let letters = spelling.iter().filter(|c| c.is_alphabetic()).count();
        let last_len = words.last().map_or(0, |last| last.chars().count());
        Ok(Self {
            entry,
            words,
            wildcard,
            spelling,
            last_len,
            letters,
        })
    }

    fn phrase<'a>(&self, words: &'a [Word]) -> Option<(&'a Word, &'a [Word])> {
        let phrase = words.get(..self.words.len())?;
        if phrase[1..].iter().any(|word| !word.joined) {
            return None;
        }
        phrase.split_last()
    }

    fn exact<'t>(&self, text: &'t str, words: &[Word]) -> Option<&'t str> {
        let (last, first) = self.phrase(words)?;
        if first
            .iter()
            .zip(&self.words)
            .any(|(word, variant)| word.lower != *variant)
        {
            return None;
        }
        let stem = self.words.last()?;
        if !self.wildcard {
            return (last.lower == *stem).then_some("");
        }
        let suffix = last.lower.strip_prefix(stem)?;
        if !suffix.chars().all(cyrillic_letter) {
            return None;
        }
        let original = &text[last.range.clone()];
        let ending = if suffix.is_empty() {
            original.len()
        } else {
            // Recover the original byte range even when NFC combined an accent.
            original
                .char_indices()
                .rev()
                .filter(|&(_, c)| !is_combining_mark(c))
                .nth(suffix.chars().count() - 1)?
                .0
        };
        Some(&original[ending..])
    }

    fn near(&self, words: &[Word], spelling: &mut Vec<char>) -> bool {
        let limit = match self.letters {
            0..=5 => return false,
            6..=9 => 1,
            _ => 2,
        };
        let Some((last, first)) = self.phrase(words) else {
            return false;
        };
        let tail = last.chars.as_slice();
        let endings = if self.wildcard {
            self.last_len.saturating_sub(limit).max(1)..=(self.last_len + limit).min(tail.len())
        } else {
            tail.len()..=tail.len()
        };
        let prefix_len = first.iter().map(|word| word.chars.len() + 1).sum::<usize>();
        endings.into_iter().any(|end| {
            if (prefix_len + end).abs_diff(self.spelling.len()) > limit
                || !tail[end..].iter().copied().all(cyrillic_letter)
            {
                return false;
            }
            spelling.clear();
            for word in first {
                spelling.extend_from_slice(&word.chars);
                spelling.push(' ');
            }
            spelling.extend_from_slice(&tail[..end]);
            within_distance(&self.spelling, spelling, limit)
        })
    }
}

/// Convert History text to a single literal variant, trimming punctuation at
/// the ends. Internal punctuation would change where the rule can match.
pub fn literal_variant(text: &str) -> Option<String> {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let tokens = words(&flat);
    let first = tokens.first()?.range.start;
    let last = tokens.last()?.range.end;
    tokens[1..]
        .iter()
        .all(|word| word.joined)
        .then(|| flat[first..last].to_owned())
}

fn word_start(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn word_char(c: char) -> bool {
    word_start(c) || is_combining_mark(c)
}

fn normalized_lower(text: &str) -> String {
    if text.is_ascii() {
        text.to_ascii_lowercase()
    } else {
        text.nfc().collect::<String>().to_lowercase()
    }
}

fn cyrillic_letter(c: char) -> bool {
    c.is_alphabetic()
        && matches!(c, '\u{0400}'..='\u{052f}' | '\u{1c80}'..='\u{1c8f}' | '\u{2de0}'..='\u{2dff}' | '\u{a640}'..='\u{a69f}' | '\u{1e030}'..='\u{1e08f}')
}

fn words(text: &str) -> Vec<Word> {
    let mut result = Vec::new();
    let mut start = None;
    let mut previous_end = 0;
    for (i, c) in text
        .char_indices()
        .chain(std::iter::once((text.len(), '\0')))
    {
        if word_start(c) || (start.is_some() && is_combining_mark(c)) {
            start.get_or_insert(i);
        } else if let Some(from) = start.take() {
            let lower = normalized_lower(&text[from..i]);
            result.push(Word {
                range: from..i,
                chars: lower.chars().collect(),
                lower,
                joined: text[previous_end..from]
                    .chars()
                    .all(|c| matches!(c, ' ' | '\t')),
            });
            previous_end = i;
        }
    }
    result
}

fn within_distance(mut a: &[char], mut b: &[char], limit: usize) -> bool {
    while !a.is_empty() && a.first() == b.first() {
        a = &a[1..];
        b = &b[1..];
    }
    while !a.is_empty() && a.last() == b.last() {
        a = &a[..a.len() - 1];
        b = &b[..b.len() - 1];
    }
    if a.is_empty() || b.is_empty() {
        return a.len().max(b.len()) <= limit;
    }
    // A band around the diagonal suffices when only distances 1 and 2 matter.
    let mut row: Vec<_> = (0..=b.len()).collect();
    for (i, left) in a.iter().enumerate() {
        let i = i + 1;
        let from = i.saturating_sub(limit).max(1);
        let to = (i + limit).min(b.len());
        let mut diagonal = row[from - 1];
        row[from - 1] = if from == 1 { i } else { limit + 1 };
        let mut best = row[from - 1];
        for j in from..=to {
            let above = row[j];
            row[j] = (diagonal + usize::from(*left != b[j - 1])).min(1 + above.min(row[j - 1]));
            diagonal = above;
            best = best.min(row[j]);
        }
        if best > limit {
            return false;
        }
        if to < b.len() {
            row[to + 1] = limit + 1;
        }
    }
    row[b.len()] <= limit
}

pub fn prompt_block(found: &[Found]) -> Option<String> {
    if found.is_empty() {
        return None;
    }
    let mut block = String::from(
        "Personal dictionary entries found in this text (heard → written). Write these terms in the written form where the speaker meant them; \"(maybe)\" is a near match, \"(hint)\" only if it fits the context:",
    );
    for item in found {
        let qualifier = match item.kind {
            FoundKind::Exact => "",
            FoundKind::Near => " (maybe)",
            FoundKind::Hint => " (hint)",
        };
        let _ = write!(block, "\n- {} → {}{qualifier}", item.heard, item.written);
    }
    Some(block)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "\
# comment
интернал статус, интернал статуз → internal_status
пропертиз, проперт* -> properties
хуторк*, хутарк* → Хутарк*
зенит → Денис ?
статуз → статус
broken line
нет справа →
";

    fn dict() -> Dictionary {
        Dictionary::parse(FILE).0
    }

    #[test]
    fn a_file_parses_and_bad_lines_are_reported() {
        let (d, errors) = Dictionary::parse(FILE);
        assert_eq!(d.len(), 5);
        assert_eq!(errors, ["line 7: no \"→\"", "line 8: nothing after \"→\""]);
        assert!(Dictionary::parse("").0.is_empty());
    }

    #[test]
    fn exact_variants_keep_punctuation_and_inflections() {
        let d = dict();
        assert_eq!(
            d.apply("поле интернал статус пустое"),
            "поле internal_status пустое"
        );
        assert_eq!(d.apply("Интернал  статус, да."), "internal_status, да.");
        assert_eq!(d.apply("там пропертями"), "там properties");
        assert_eq!(d.apply("Хуторке."), "Хутарке.");
        assert_eq!(d.apply("в хуторке"), "в Хутарке");
        assert_eq!(d.apply("Статуз"), "Статус");
    }

    #[test]
    fn only_whole_words_match() {
        let text = "статузы интернал-статус интернал\nстатус проперт7 проперт_api";
        assert_eq!(dict().apply(text), text);
    }

    #[test]
    fn longer_variants_win_and_replacements_do_not_cascade() {
        let (d, _) = Dictionary::parse(
            "интернал статуз → internal_status\nстатуз → статус\ninternal_status → other",
        );
        assert_eq!(d.apply("интернал статуз"), "internal_status");
    }

    #[test]
    fn hints_are_not_replaced() {
        assert_eq!(dict().apply("Зенит выиграл"), "Зенит выиграл");
    }

    #[test]
    fn found_lists_exact_near_and_hint_entries() {
        let f = dict().found("интернал статус и пропэртиз, Зенит, пропэртиз");
        assert_eq!(
            f,
            [
                Found {
                    heard: "интернал статус".into(),
                    written: "internal_status".into(),
                    kind: FoundKind::Exact
                },
                Found {
                    heard: "пропэртиз".into(),
                    written: "properties".into(),
                    kind: FoundKind::Near
                },
                Found {
                    heard: "Зенит".into(),
                    written: "Денис".into(),
                    kind: FoundKind::Hint
                },
            ]
        );
    }

    #[test]
    fn an_exact_wildcard_match_is_not_labelled_near() {
        let found = dict().found("пропертис");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, FoundKind::Exact);
    }

    #[test]
    fn near_threshold_counts_letters_and_hints_are_exact_only() {
        let (d, _) = Dictionary::parse("abc de → short\nabcdefghij → long\nзеленый → green ?");
        assert!(d.found("abc do зеланый").is_empty());
        assert_eq!(d.found("abzdefghix").len(), 1);
        assert!(d.found("abzdefyhix").is_empty());
        assert_eq!(dict().found("интернал стотус")[0].kind, FoundKind::Near);
    }

    #[test]
    fn exact_matches_keep_inflections_in_the_prompt() {
        let found = dict().found("в хуторке");
        assert_eq!(found[0].written, "Хутарке");
    }

    #[test]
    fn near_phrases_do_not_hide_following_exact_matches() {
        let (d, _) = Dictionary::parse("другой термин → other\nтермин → term");
        let found = d.found("другай термин");
        assert!(
            found
                .iter()
                .any(|entry| entry.heard == "термин" && entry.kind == FoundKind::Exact)
        );
    }

    #[test]
    fn combining_marks_remain_part_of_the_word() {
        let (d, _) = Dictionary::parse("cafe → Bistro\nélève → étudiant\nхуторк* → Хутарк*");
        assert_eq!(d.apply("Cafe\u{0301}."), "Cafe\u{0301}.");
        assert_eq!(d.apply("e\u{0301}lève"), "étudiant");
        assert_eq!(d.apply("хуторкои\u{0306}"), "Хутаркои\u{0306}");
    }

    #[test]
    fn deleting_a_letter_from_a_wildcard_stem_is_near() {
        let (d, _) = Dictionary::parse("проперт* → properties");
        assert_eq!(d.apply("прпертями"), "прпертями");
        assert!(
            d.found("прпертями")
                .iter()
                .any(|item| item.kind == FoundKind::Near)
        );
    }

    #[test]
    fn prompt_block_lists_only_what_was_found() {
        assert_eq!(prompt_block(&[]), None);
        let block = prompt_block(&dict().found("пропертиз и пропэртиз и Зенит")).unwrap();
        assert!(block.contains("пропертиз → properties"));
        assert!(block.contains("пропэртиз → properties (maybe)"));
        assert!(block.contains("Зенит → Денис (hint)"));
        assert!(!block.contains("internal_status"));
    }
}
