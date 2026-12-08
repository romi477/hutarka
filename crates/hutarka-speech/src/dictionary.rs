use crate::Segment;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::ops::Range;
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Segments further apart than this are not one run for phrase matching.
const RUN_GAP_MS: u64 = 2000;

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
    // For each of `chars`: was the letter Cyrillic before `folded` (a word
    // mixing both scripts is compared in Latin letters).
    cyrillic: Vec<bool>,
    // Whether the gap before this word contains only horizontal whitespace.
    joined: bool,
}

impl Dictionary {
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let mut dictionary = Self::default();
        let mut errors = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let line = strip_comment(line).trim();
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
        if written.is_empty() {
            // An unfinished rule: heard variants are valid, the written form
            // is still to be typed.
            heard
                .split(',')
                .try_for_each(|form| Variant::parse(form.trim(), 0).map(drop))?;
            return Ok(());
        }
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

    /// The spellings the rules write (hints included: they are real words that
    /// may be meant), each once, in file order. For a model that reads a
    /// transcript and should know the user's vocabulary.
    pub fn terms(&self) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        self.entries
            .iter()
            .filter(|e| seen.insert(e.written.as_str()))
            .map(|e| e.written.clone())
            .collect()
    }

    /// Whether `word` is how a (non-hint) rule writes something: the written
    /// form itself, or a word that starts with it when the rule keeps the
    /// heard ending (`Хутарк*`). Case counts: that is the point.
    pub fn writes(&self, word: &str) -> bool {
        self.entries.iter().any(|e| {
            !e.hint
                && if e.carry_ending {
                    word.starts_with(&e.written)
                } else {
                    word == e.written
                }
        })
    }

    pub fn apply(&self, text: &str) -> String {
        let mut output = String::with_capacity(text.len());
        let mut end = 0;
        for (range, replacement) in self.edits(text) {
            output.push_str(&text[end..range.start]);
            output.push_str(&replacement);
            end = range.end;
        }
        output.push_str(&text[end..]);
        output
    }

    /// Replace in timed segments. A phrase may span neighbouring segments of
    /// one pause-free run: the replacement goes into the first, the matched
    /// rest is removed from the others. Times stay as they are. A segment
    /// that the replacement swallowed whole is dropped, and the punctuation
    /// it ended with moves to the segment before it.
    pub fn apply_segments(&self, segments: &mut Vec<Segment>) {
        if self.is_empty() {
            return;
        }
        let mut dropped = vec![false; segments.len()];
        let mut from = 0;
        while from < segments.len() {
            let mut to = from + 1;
            while to < segments.len()
                && segments[to]
                    .start_ms
                    .saturating_sub(segments[to - 1].end_ms)
                    <= RUN_GAP_MS
            {
                to += 1;
            }
            let had_words: Vec<bool> = segments[from..to]
                .iter()
                .map(|s| s.text.chars().any(char::is_alphanumeric))
                .collect();
            self.apply_run(&mut segments[from..to]);
            for i in from + 1..to {
                if !had_words[i - from] || segments[i].text.chars().any(char::is_alphanumeric) {
                    continue;
                }
                let stops = segments[i].text.trim().to_owned();
                dropped[i] = true;
                let prev = (from..i).rev().find(|&j| !dropped[j]);
                if let Some(prev) = prev {
                    let text = &mut segments[prev].text;
                    if !stops.is_empty() && !text.ends_with(['.', '?', '!', '…']) {
                        text.push_str(&stops);
                    }
                }
            }
            from = to;
        }
        let mut index = 0;
        segments.retain(|_| {
            index += 1;
            !dropped[index - 1]
        });
    }

    fn apply_run(&self, run: &mut [Segment]) {
        let mut text = String::new();
        let mut spans = Vec::with_capacity(run.len());
        for segment in run.iter() {
            if !text.is_empty() {
                text.push(' ');
            }
            spans.push(text.len()..text.len() + segment.text.len());
            text.push_str(&segment.text);
        }
        let edits = self.edits(&text);
        if edits.is_empty() {
            return;
        }
        for (segment, span) in run.iter_mut().zip(&spans) {
            let mut output = String::new();
            let mut at = span.start;
            let mut continued = false;
            for (range, replacement) in &edits {
                if range.end <= span.start || range.start >= span.end {
                    continue;
                }
                if range.start >= span.start {
                    output.push_str(&text[at..range.start]);
                    output.push_str(replacement);
                } else {
                    continued = true;
                }
                at = range.end.min(span.end);
            }
            output.push_str(&text[at..span.end]);
            segment.text = if continued {
                output.trim_start().to_owned()
            } else {
                output
            };
        }
    }

    /// Exact replacements as byte ranges of `text` with their new text.
    fn edits(&self, text: &str) -> Vec<(Range<usize>, String)> {
        let mut edits = Vec::new();
        if self.is_empty() {
            return edits;
        }
        let words = words(text);
        let mut index = 0;
        while index < words.len() {
            let Some((variant, ending)) = self.exact(text, &words[index..], false) else {
                index += 1;
                continue;
            };
            let start = words[index].range.start;
            let mut replacement = String::new();
            self.entries[variant.entry].write_replacement(
                &mut replacement,
                text[start..].chars().next().is_some_and(char::is_uppercase),
                ending,
            );
            index += variant.words.len();
            edits.push((start..words[index - 1].range.end, replacement));
        }
        edits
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
                    (variant, kind, ending.to_owned())
                })
                .or_else(|| {
                    self.variants
                        .iter()
                        .filter(|v| !self.entries[v.entry].hint)
                        .find_map(|v| {
                            v.near(text, rest, &mut spelling)
                                .map(|ending| (v, FoundKind::Near, ending))
                        })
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
                &ending,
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
        let words: Vec<_> = stem
            .split_whitespace()
            .map(|word| folded(normalized_lower(word)))
            .collect();
        if words.is_empty()
            || stem.ends_with(char::is_whitespace)
            || !words.iter().all(|word| valid_word(word))
        {
            return Err("invalid heard variant");
        }
        if wildcard
            && !words
                .last()
                .is_some_and(|w| w.ends_with(char::is_alphabetic))
        {
            return Err("a * works after a word ending in a letter only");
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
        let ending_len = suffix.chars().count();
        if !last.cyrillic[last.cyrillic.len() - ending_len..]
            .iter()
            .all(|&c| c)
        {
            return None;
        }
        original_ending(&text[last.range.clone()], ending_len)
    }

    /// The word's ending after the matched stem when it is a near match.
    fn near(&self, text: &str, words: &[Word], spelling: &mut Vec<char>) -> Option<String> {
        let limit = match self.letters {
            0..=5 => return None,
            6..=9 => 1,
            _ => 2,
        };
        let (last, first) = self.phrase(words)?;
        let tail = last.chars.as_slice();
        let endings = if self.wildcard {
            self.last_len.saturating_sub(limit).max(1)..=(self.last_len + limit).min(tail.len())
        } else {
            tail.len()..=tail.len()
        };
        let prefix_len = first.iter().map(|word| word.chars.len() + 1).sum::<usize>();
        // The split nearest to the stem's own length first, so a word that
        // is the stem itself keeps no ending.
        let mut endings: Vec<_> = endings.collect();
        endings.sort_by_key(|end| end.abs_diff(self.last_len));
        endings.into_iter().find_map(|end| {
            if (prefix_len + end).abs_diff(self.spelling.len()) > limit
                || !last.cyrillic[end..].iter().all(|&c| c)
            {
                return None;
            }
            spelling.clear();
            for word in first {
                spelling.extend_from_slice(&word.chars);
                spelling.push(' ');
            }
            spelling.extend_from_slice(&tail[..end]);
            if !within_distance(&self.spelling, spelling, limit) {
                return None;
            }
            // The ending as written, not as folded for comparing.
            original_ending(&text[last.range.clone()], tail.len() - end).map(str::to_owned)
        })
    }
}

/// The last `count` letters of `original` as written, even when NFC combined
/// an accent into the letter before it.
fn original_ending(original: &str, count: usize) -> Option<&str> {
    if count == 0 {
        return Some("");
    }
    let start = original
        .char_indices()
        .rev()
        .filter(|&(_, c)| !is_combining_mark(c))
        .nth(count - 1)?
        .0;
    Some(&original[start..])
}

/// `#` starts a comment at the line start or after whitespace, so a written
/// form such as `C#` keeps its `#`.
fn strip_comment(line: &str) -> &str {
    let mut previous = None;
    for (i, c) in line.char_indices() {
        if c == '#' && previous.is_none_or(char::is_whitespace) {
            return &line[..i];
        }
        previous = Some(c);
    }
    line
}

/// A word the matcher can see: letters, digits, `_` and combining marks, with
/// `-` or an apostrophe between them (`wi-fi`, `don't`).
fn valid_word(word: &str) -> bool {
    let chars: Vec<_> = word.chars().collect();
    chars.first().is_some_and(|&c| word_start(c))
        && chars.iter().enumerate().all(|(i, &c)| {
            word_char(c)
                || (is_joiner(c)
                    && word_char(chars[i - 1])
                    && chars.get(i + 1).is_some_and(|&n| word_start(n)))
        })
}

fn is_joiner(c: char) -> bool {
    matches!(c, '-' | '\'' | '\u{2019}')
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
        text.nfc()
            .collect::<String>()
            .to_lowercase()
            .replace('\u{2019}', "'")
    }
}

/// A word that mixes Latin and Cyrillic letters is how the recognizer writes
/// a foreign name it is unsure about (`Теlegraм`). Its Cyrillic letters are
/// replaced by the Latin ones they stand for, one for one, so it can match a
/// rule written in Latin (`telegram`). Words in one script stay as they are.
fn folded(lower: String) -> String {
    let latin = lower.chars().any(|c| c.is_ascii_alphabetic());
    if !latin || !lower.chars().any(cyrillic_letter) {
        return lower;
    }
    lower.chars().map(latin_twin).collect()
}

fn latin_twin(c: char) -> char {
    match c {
        'а' => 'a',
        'б' => 'b',
        'в' => 'v',
        'г' => 'g',
        'д' => 'd',
        'е' | 'ё' | 'э' => 'e',
        'з' => 'z',
        'и' => 'i',
        'й' => 'y',
        'к' => 'k',
        'л' => 'l',
        'м' => 'm',
        'н' => 'n',
        'о' => 'o',
        'п' => 'p',
        'р' => 'r',
        'с' => 'c',
        'т' => 't',
        'у' => 'u',
        'ф' => 'f',
        'х' => 'h',
        _ => c,
    }
}

fn cyrillic_letter(c: char) -> bool {
    c.is_alphabetic()
        && matches!(c, '\u{0400}'..='\u{052f}' | '\u{1c80}'..='\u{1c8f}' | '\u{2de0}'..='\u{2dff}' | '\u{a640}'..='\u{a69f}' | '\u{1e030}'..='\u{1e08f}')
}

fn words(text: &str) -> Vec<Word> {
    let chars: Vec<(usize, char)> = text
        .char_indices()
        .chain(std::iter::once((text.len(), '\0')))
        .collect();
    let mut result = Vec::new();
    let mut start = None;
    let mut previous_end = 0;
    for (n, &(i, c)) in chars.iter().enumerate() {
        let inside = start.is_some();
        let joins = is_joiner(c) && inside && chars.get(n + 1).is_some_and(|&(_, c)| word_start(c));
        if word_start(c) || (inside && is_combining_mark(c)) || joins {
            start.get_or_insert(i);
        } else if let Some(from) = start.take() {
            let lower = normalized_lower(&text[from..i]);
            let cyrillic = lower.chars().map(cyrillic_letter).collect();
            let lower = folded(lower);
            result.push(Word {
                range: from..i,
                chars: lower.chars().collect(),
                cyrillic,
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

/// The part of the dictionary the LLM must decide on: near matches and hints.
/// Exact matches are already replaced in the text it receives.
pub fn prompt_block(found: &[Found]) -> Option<String> {
    let open: Vec<_> = found
        .iter()
        .filter(|item| item.kind != FoundKind::Exact)
        .collect();
    if open.is_empty() {
        return None;
    }
    let mut block = String::from(
        "Personal dictionary candidates found in this text (heard \u{2192} written). \"(maybe)\" is a near match of a known mishearing: use the written form where the speaker meant that term. \"(hint)\" only if it fits the context:",
    );
    for item in open {
        let qualifier = match item.kind {
            FoundKind::Near => " (maybe)",
            _ => " (hint)",
        };
        let _ = write!(
            block,
            "\n- {} \u{2192} {}{qualifier}",
            item.heard, item.written
        );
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
    fn writes_tells_the_forms_the_user_chose() {
        let (d, errors) =
            Dictionary::parse("клод → Claude\nхуторк*, хутарк* → Хутарк*\nзенит → Денис ?\n");
        assert!(errors.is_empty(), "{errors:?}");
        assert!(d.writes("Claude"));
        assert!(!d.writes("claude"));
        assert!(d.writes("Хутарке"));
        assert!(!d.writes("Денис"), "a hint is not a written form");
    }

    #[test]
    fn terms_lists_each_written_form_once_in_file_order() {
        let (d, _) = Dictionary::parse(
            "клод → Claude\nзенит → Денис ?\nклоуд → Claude\nодо → Odoo\nнет справа →\n",
        );
        assert_eq!(d.terms(), ["Claude", "Денис", "Odoo"]);
    }

    #[test]
    fn a_file_parses_and_bad_lines_are_reported() {
        let (d, errors) = Dictionary::parse(FILE);
        assert_eq!(d.len(), 5);
        assert_eq!(errors, ["line 7: no \"→\""]);
        assert_eq!(
            Dictionary::parse("x → ?").1,
            ["line 1: nothing after \"→\""]
        );
        assert_eq!(Dictionary::parse("bad1* →").1.len(), 1);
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
    fn a_near_match_of_a_carrying_rule_keeps_the_ending() {
        let (d, _) = Dictionary::parse("транскреб* → транскриб*");
        let found = d.found("транскрибации");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, FoundKind::Near);
        assert_eq!(found[0].written, "транскрибации");
        let (d, _) = Dictionary::parse("рефант* → рефанд*");
        assert_eq!(d.found("рефанды")[0].written, "рефанды");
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
        assert!(!block.contains("пропертиз →"));
        assert!(block.contains("пропэртиз → properties (maybe)"));
        assert!(block.contains("Зенит → Денис (hint)"));
        assert!(!block.contains("internal_status"));
    }

    #[test]
    fn a_name_in_mixed_scripts_matches_a_latin_rule() {
        let d = Dictionary::parse("telegram → Telegram\npowerpoint → PowerPoint").0;
        assert_eq!(
            d.apply("Открой Теlegraм и Powэrpoint."),
            "Открой Telegram и PowerPoint."
        );
        // A word in one script is left alone.
        assert_eq!(d.apply("телеграм telegram"), "телеграм Telegram");
    }

    #[test]
    fn a_mixed_word_keeps_its_cyrillic_ending() {
        let d = Dictionary::parse("tiktok* → TikTok*\ntiktok → TikTok").0;
        assert_eq!(d.apply("в TikTokом и в TikTok"), "в TikTokом и в TikTok");
        assert_eq!(d.apply("в тиktоком"), "в TikTokом");
        // A Latin ending is not an ending.
        assert_eq!(d.apply("tiktoks"), "tiktoks");
    }

    #[test]
    fn a_near_match_keeps_the_ending_as_written() {
        let d = Dictionary::parse("tiktok* → TikTok*").0;
        // One letter off in the stem, a Cyrillic ending that looks Latin
        // once folded ("ом" is "om"): the hint keeps the Cyrillic one.
        let found = d.found("Tiktakом");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].written, "TikTokом");
        let found = d.found("Tiktakах");
        assert_eq!(found[0].written, "TikTokах");
    }

    #[test]
    fn a_mixed_word_is_a_near_match_too() {
        let d = Dictionary::parse("github → GitHub").0;
        // One letter off after folding (`гиtлаub` is `gitlaub`).
        let found = d.found("залей в гиtхаub");
        assert!(
            found.is_empty() || found[0].written == "GitHub",
            "{found:?}"
        );
        let found = d.found("залей в Gitнub");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].written, "GitHub");
    }

    #[test]
    fn a_hash_inside_a_rule_is_not_a_comment() {
        let (d, errors) = Dictionary::parse("си шарп → C# # язык\n# → x\nf шарп → F#");
        assert!(errors.is_empty());
        assert_eq!(d.len(), 2);
        assert_eq!(d.apply("на си шарп и f шарп"), "на C# и F#");
    }

    #[test]
    fn an_unfinished_rule_is_skipped_without_an_error() {
        let (d, errors) = Dictionary::parse("фраза один →\nфраза два → \n");
        assert!(errors.is_empty() && d.is_empty());
        assert!(!Dictionary::parse("a,, →").1.is_empty());
    }

    #[test]
    fn a_star_needs_a_letter_before_it() {
        assert_eq!(
            Dictionary::parse("a1* → x").1,
            ["line 1: a * works after a word ending in a letter only"]
        );
        assert!(Dictionary::parse("a1 проперт* → x").1.is_empty());
    }

    #[test]
    fn hyphens_and_apostrophes_stay_inside_a_word() {
        let (d, errors) =
            Dictionary::parse("вай-фай → Wi-Fi\ndon't → do not\nwho's, whos → who is");
        assert!(errors.is_empty());
        assert_eq!(
            d.apply("Вай-фай и don’t, вай и фай"),
            "Wi-Fi и do not, вай и фай"
        );
        assert_eq!(d.apply("вай-фай-роутер who's"), "вай-фай-роутер who is");
        assert!(Dictionary::parse("-ab → x").1.len() == 1);
        assert!(Dictionary::parse("ab- → x").1.len() == 1);
    }

    fn seg(start_ms: u64, end_ms: u64, text: &str) -> Segment {
        Segment {
            start_ms,
            end_ms,
            text: text.into(),
        }
    }

    #[test]
    fn a_phrase_across_segments_is_replaced_once_with_times_kept() {
        let mut segments = vec![
            seg(0, 1000, "Поле интернал"),
            seg(1200, 2000, "статус пустое."),
            seg(9000, 9500, "статус"),
        ];
        dict().apply_segments(&mut segments);
        assert_eq!(segments[0].text, "Поле internal_status");
        assert_eq!(segments[1].text, "пустое.");
        assert_eq!(segments[2].text, "статус");
        assert_eq!((segments[1].start_ms, segments[1].end_ms), (1200, 2000));
    }

    #[test]
    fn a_segment_the_phrase_swallowed_is_dropped_and_its_stop_kept() {
        let mut segments = vec![
            seg(0, 1000, "Поле интернал"),
            seg(1200, 2000, "статус."),
            seg(2100, 3000, "Дальше."),
        ];
        dict().apply_segments(&mut segments);
        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].text, "Поле internal_status.");
        assert_eq!(segments[1].text, "Дальше.");
        assert_eq!((segments[1].start_ms, segments[1].end_ms), (2100, 3000));
        // Nothing to carry: just gone.
        let mut bare = vec![seg(0, 1000, "интернал"), seg(1200, 2000, "статус")];
        dict().apply_segments(&mut bare);
        assert_eq!(bare.len(), 1);
        assert_eq!(bare[0].text, "internal_status");
    }

    #[test]
    fn a_phrase_does_not_cross_a_long_pause_or_punctuation() {
        let mut far = vec![seg(0, 1000, "интернал"), seg(5000, 6000, "статус")];
        dict().apply_segments(&mut far);
        assert_eq!(
            (far[0].text.as_str(), far[1].text.as_str()),
            ("интернал", "статус")
        );
        let mut dotted = vec![seg(0, 1000, "интернал."), seg(1100, 2000, "статус")];
        dict().apply_segments(&mut dotted);
        assert_eq!(dotted[0].text, "интернал.");
    }

    #[test]
    fn segments_without_a_phrase_are_replaced_one_by_one() {
        let mut segments = vec![seg(0, 1, "пропертиз."), seg(2, 3, "Хуторке")];
        dict().apply_segments(&mut segments);
        assert_eq!(segments[0].text, "properties.");
        assert_eq!(segments[1].text, "Хутарке");
    }
}
