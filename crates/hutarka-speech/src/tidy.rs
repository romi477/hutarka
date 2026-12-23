//! Recognized text without what is not speech: hesitations ("э-э",
//! "хмм"), the dialogue dash a line starts with, a dot heard in noise; and
//! mended: "гу." is "Угу.".

use objc2::rc::autoreleasepool;
use objc2_app_kit::NSSpellChecker;
use objc2_foundation::NSString;

use crate::dictionary::Dictionary;

/// `text` without hesitations, a leading dash and doubled dots; `None` when
/// nothing with a letter or digit is left.
pub fn tidy(text: &str) -> Option<String> {
    let text = text.trim();
    let restored = restore_clipped(text);
    let text = restored.as_deref().unwrap_or(text);
    // "-5 градусов": the minus of a number is not a dash.
    let signed = text
        .strip_prefix('-')
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    // "-а" is what is left of "а-а" cut at its hyphen.
    let tail_of_hesitation = text.starts_with('-') && !signed;
    let text = if signed {
        text
    } else {
        text.trim_start_matches(['—', '–', '-', ' '])
    };
    let text = if tail_of_hesitation {
        without_lone_a(text)
    } else {
        text.to_string()
    };
    let text = text.as_str();
    let text = no_space_before_marks(&single_dots(&no_doubled_commas(&no_dialogue_dashes(text))));
    let mut kept: Vec<String> = Vec::new();
    let mut capital = false;
    for word in text.split_whitespace() {
        let core = word.trim_matches(|c: char| !c.is_alphanumeric());
        if !is_hesitation(core) || is_unit_or_initial(word, kept.last()) {
            let mut word = word.to_string();
            if std::mem::take(&mut capital) {
                word = capitalized(&word);
            }
            kept.push(word);
            continue;
        }
        let ends = |w: &str| w.ends_with(['.', '?', '!', '…']);
        capital = kept.last().is_none_or(|w| ends(w));
        // "так что, э-э." is "так что.": the sentence ends where it did.
        let after = word
            .rsplit(|c: char| c.is_alphanumeric())
            .next()
            .unwrap_or("");
        let stop: String = after.chars().filter(|c| ".?!…".contains(*c)).collect();
        if let Some(prev) = kept.last_mut()
            && !stop.is_empty()
            && !ends(prev)
        {
            prev.truncate(prev.trim_end_matches([',', ';', ':']).len());
            prev.push_str(&stop);
        }
    }
    let out = kept.join(" ");
    let noise =
        !out.chars().any(char::is_alphanumeric) || is_stray_letter(&out) || is_hesitating_a(&out);
    (!noise).then_some(out)
}

/// The words the recognizer drops the first sound of when it hears them
/// alone: "гу." is "Угу.", "кей." is "Окей.". Only a lone word that starts
/// with a lowercase letter, as a cut leaves it; punctuation stays.
fn restore_clipped(text: &str) -> Option<String> {
    if text.split_whitespace().count() != 1 || !text.starts_with(char::is_lowercase) {
        return None;
    }
    let core = text.trim_matches(|c: char| !c.is_alphanumeric());
    let whole = match core {
        "гу" => "Угу",
        "кей" => "Окей",
        _ => return None,
    };
    let at = text.find(core)?;
    Some(format!(
        "{}{}{}",
        &text[..at],
        whole,
        &text[at + core.len()..]
    ))
}

/// What a cut leaves of a word: a line that is one lowercase Russian word of
/// up to four letters with a full stop ("лин.", "ции."), which neither macOS
/// nor the user's dictionary knows. Longer ones stay, they still tell
/// something ("ейросетку."). Not for dictation, where a lone word is meant;
/// after the dictionary's replacements, which may turn it into a word.
///
/// shortcut: scraps that happen to be words ("сит.", "кон.") stay, look at
/// the time to the line before if they get in the way.
pub fn is_word_scrap(line: &str, dictionary: &Dictionary) -> bool {
    let Some(word) = line.trim().strip_suffix('.') else {
        return false;
    };
    (1..=4).contains(&word.chars().count())
        && word.chars().all(|c| matches!(c, 'а'..='я' | 'ё'))
        && !dictionary.writes(word)
        && !is_russian_word(word)
}

/// Asks the macOS spell checker. Without its Russian every word is a word.
/// AppKit does not promise this works off the main thread; 400,000 calls from
/// six threads and the main one at once gave no wrong answer (macOS 27.3).
fn is_russian_word(word: &str) -> bool {
    autoreleasepool(|_| {
        // SAFETY: a null word count is allowed: the count is not wanted.
        let misspelled = unsafe {
            NSSpellChecker::sharedSpellChecker()
                .checkSpellingOfString_startingAt_language_wrap_inSpellDocumentWithTag_wordCount(
                    &NSString::from_str(word),
                    0,
                    Some(&NSString::from_str("ru")),
                    false,
                    0,
                    std::ptr::null_mut(),
                )
        };
        misspelled.length == 0
    })
}

/// A lone "А" trailing off ("А...") is a hesitation, not an answer.
fn is_hesitating_a(text: &str) -> bool {
    let letters: String = text.chars().filter(|c| c.is_alphanumeric()).collect();
    letters.to_lowercase() == "а" && (text.contains("...") || text.contains('…'))
}

/// ",," is ",", and a comma before the end of a sentence goes.
fn no_doubled_commas(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if ".?!…".contains(c) && out.ends_with(',') {
            out.pop();
        }
        if c == ',' && out.ends_with(',') {
            continue;
        }
        out.push(c);
    }
    out
}

/// `text` without the full stop that ends it, the way a chat message is
/// written: "Да." is "Да", "Я пришёл. Всё готово." is "Я пришёл. Всё готово".
/// A question mark, an exclamation mark, an ellipsis and the dot of an
/// abbreviation ("и т.д.", "и др.") stay.
pub fn without_final_period(text: &str) -> String {
    let trimmed = text.trim_end();
    let Some(body) = trimmed.strip_suffix('.') else {
        return text.to_string();
    };
    if body.ends_with('.') || body.is_empty() {
        return text.to_string();
    }
    let last = body.rsplit(char::is_whitespace).next().unwrap_or(body);
    let segments: Vec<&str> = last.split('.').collect();
    let initials = segments.len() >= 2 && segments.iter().all(|s| s.chars().count() <= 1);
    let abbreviation = matches!(
        last.to_lowercase().as_str(),
        "др" | "пр" | "руб" | "тыс" | "etc" | "т.д" | "т.п" | "т.е"
    );
    if initials || abbreviation {
        return text.to_string();
    }
    format!("{body}{}", &text[trimmed.len()..])
}

/// A lone dictated word without the capital the recognizer gave it: "Привет"
/// is "привет", so it fits in the middle of a sentence being edited. Names
/// and the like keep theirs: a word with a capital anywhere after the first
/// letter (`iPhone`, `НАТО`, `Нью-Йорк`), with a digit, of one letter, and
/// whatever `keep` says is written that way on purpose (the dictionary).
/// Punctuation around the word stays. More than one word: untouched.
pub fn lowercase_single_word(text: &str, keep: impl Fn(&str) -> bool) -> String {
    let trimmed = text.trim();
    if trimmed.split_whitespace().count() != 1 {
        return text.to_string();
    }
    let core = trimmed.trim_matches(|c: char| !c.is_alphanumeric());
    let mut letters = core.chars();
    let plain_capital = letters.next().is_some_and(char::is_uppercase)
        && core.chars().count() >= 2
        && letters.all(|c| c.is_lowercase());
    if !plain_capital || keep(core) {
        return text.to_string();
    }
    let at = text.find(core).unwrap_or(0);
    let lower = core.to_lowercase();
    format!("{}{}{}", &text[..at], lower, &text[at + core.len()..])
}

/// The "а" a line starts with, with its comma or dot; the next word gets
/// the capital.
fn without_lone_a(text: &str) -> String {
    let (first, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    if first
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
        == "а"
    {
        capitalized(rest.trim_start())
    } else {
        text.to_string()
    }
}

/// A line that is one Russian letter ("Х.", "У") is noise heard in a pause
/// or in the other side's sound, not a phrase. "я", "а", "и", "о" can stand
/// alone; so can a Latin letter ("B", the answer to "A or B?").
fn is_stray_letter(text: &str) -> bool {
    let mut letters = text.chars().filter(|c| c.is_alphanumeric());
    match (letters.next(), letters.next()) {
        (Some(c), None) => {
            matches!(c.to_lowercase().next(), Some('а'..='я' | 'ё'))
                && !matches!(c.to_lowercase().next(), Some('я' | 'а' | 'и' | 'о'))
        }
        _ => false,
    }
}

/// "э-э", "ээ", "хмм", "м", "эм", "а-а"; a lone "а" is a word ("А чего?").
fn is_hesitation(word: &str) -> bool {
    fn only(p: &str, c: char) -> bool {
        !p.is_empty() && p.chars().all(|x| x == c)
    }
    // э, ээ; м, мм; хм, хмм; эм.
    fn hum(p: &str) -> bool {
        let rest = p.strip_prefix(['х', 'э']).unwrap_or(p);
        only(p, 'э') || only(rest, 'м')
    }
    let word = word.to_lowercase();
    let parts: Vec<&str> = word.split('-').collect();
    // "аа", "ааа", "уу", "эа": a sound, not a word.
    let drawn_out = parts.len() == 1
        && ((word.chars().count() >= 2 && (only(&word, 'а') || only(&word, 'у')))
            || matches!(word.as_str(), "эа" | "аэ"));
    drawn_out
        || parts.iter().all(|p| hum(p))
        || (parts.len() >= 2 && parts.iter().all(|p| only(p, 'а')))
}

/// "мм" after a number is millimetres ("10 мм"); a capital "М." inside a
/// sentence is an initial ("написал М. Горький"). Neither is a hesitation.
fn is_unit_or_initial(word: &str, prev: Option<&String>) -> bool {
    let Some(prev) = prev else {
        return false;
    };
    let core: String = word.chars().filter(|c| c.is_alphabetic()).collect();
    if matches!(core.as_str(), "м" | "мм") && prev.chars().any(|c| c.is_ascii_digit()) {
        return true;
    }
    let mut chars = word.chars();
    let initial = matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some(c), Some('.'), None) if c.is_uppercase()
    );
    initial && !prev.ends_with(['.', '?', '!', '…'])
}

/// A dash right after the end of a sentence opens the next speaker's
/// words, as in a book ("в каком?— — Он"): it goes. One inside a sentence
/// ("на пост — это") stays.
fn no_dialogue_dashes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let after_stop = out.trim_end_matches(' ').ends_with(['.', '?', '!', '…']);
        if matches!(c, '—' | '–') && after_stop {
            continue;
        }
        if c == ' ' && out.ends_with(' ') {
            continue;
        }
        out.push(c);
    }
    out
}

/// ".." is ".", "..." stays.
fn single_dots(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '.' {
            out.push(c);
            continue;
        }
        let mut run = 1;
        while chars.peek() == Some(&'.') {
            chars.next();
            run += 1;
        }
        out.push_str(if run == 2 { "." } else { &"..."[..run.min(3)] });
    }
    out
}

/// "Кирилл . Да" is "Кирилл. Да".
fn no_space_before_marks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ' ' && chars.peek().is_some_and(|n| ".,?!…;:".contains(*n)) {
            continue;
        }
        out.push(c);
    }
    out
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Option<String> {
        tidy(s)
    }

    #[test]
    fn a_clipped_word_is_mended() {
        assert_eq!(t("гу."), Some("Угу.".into()));
        assert_eq!(t("гу"), Some("Угу".into()));
        assert_eq!(t("кей."), Some("Окей.".into()));
        // Only a lone word with a lowercase start: a cut left it.
        assert_eq!(t("Гу."), Some("Гу.".into()));
        assert_eq!(t("гу, да"), Some("гу, да".into()));
    }

    #[test]
    fn drawn_out_sounds_are_hesitations() {
        for noise in ["Аа.", "Ааа", "Уу", "Эа.", "аэ"] {
            assert_eq!(t(noise), None, "{noise}");
        }
        assert_eq!(t("Аа, да."), Some("Да.".into()));
        assert_eq!(t("А."), Some("А.".into()));
        assert_eq!(t("А что?"), Some("А что?".into()));
        assert_eq!(t("А..."), None);
        assert_eq!(t("а…"), None);
        assert_eq!(t("А... и всё."), Some("А... и всё.".into()));
    }

    #[test]
    fn a_lone_short_word_stays() {
        for word in ["пять.", "один.", "могу.", "хочу.", "да.", "лин."] {
            assert_eq!(t(word), Some(word.into()), "{word}");
        }
    }

    #[test]
    fn a_scrap_is_told_from_a_short_word() {
        let (dictionary, _) = Dictionary::parse("опи → апи");
        let scrap = |line: &str| is_word_scrap(line, &dictionary);
        for line in ["лин.", "ции.", "ния.", "йки.", "орош."] {
            assert!(scrap(line), "{line}");
        }
        for line in [
            "пять.",
            "один.",
            "могу.",
            "хочу.",
            "меня.",
            "всё.",
            "да.",
            "угу.",
            // The dictionary's word, a name, no full stop, long, not alone.
            "апи.",
            "Лин.",
            "лин",
            "ейросетку.",
            "лин да.",
            ".",
            "",
        ] {
            assert!(!scrap(line), "{line}");
        }
        assert!(is_word_scrap("апи.", &Dictionary::default()));
    }

    #[test]
    fn doubled_commas_and_a_comma_before_a_stop_go() {
        assert_eq!(
            t("Я в вайпкоже,, ну, на выходных."),
            Some("Я в вайпкоже, ну, на выходных.".into())
        );
        assert_eq!(t("Не,."), Some("Не.".into()));
        assert_eq!(t("Да,?"), Some("Да?".into()));
        assert_eq!(t("Да, нет, ладно."), Some("Да, нет, ладно.".into()));
    }

    #[test]
    fn a_line_without_letters_is_dropped() {
        assert_eq!(t("."), None);
        assert_eq!(t("—."), None);
        assert_eq!(t("  "), None);
        assert_eq!(t("5."), Some("5.".into()));
    }

    #[test]
    fn a_lone_word_loses_its_capital_unless_it_is_a_name_or_an_abbreviation() {
        let none = |_: &str| false;
        assert_eq!(lowercase_single_word("Привет", none), "привет");
        assert_eq!(lowercase_single_word("Привет.", none), "привет.");
        assert_eq!(lowercase_single_word("Почему?\n", none), "почему?\n");
        assert_eq!(lowercase_single_word("«Привет»", none), "«привет»");
        for same in [
            "НАТО",
            "iPhone",
            "Нью-Йорк",
            "Я",
            "привет",
            "Python3",
            "Привет мир",
            "Привет, мир",
            "",
            "...",
        ] {
            assert_eq!(lowercase_single_word(same, none), same, "{same}");
        }
        // A written form the user chose stays.
        assert_eq!(
            lowercase_single_word("Claude.", |w| w == "Claude"),
            "Claude."
        );
    }

    #[test]
    fn the_final_period_goes() {
        assert_eq!(without_final_period("Да."), "Да");
        assert_eq!(
            without_final_period("Я пришёл. Всё готово."),
            "Я пришёл. Всё готово"
        );
        assert_eq!(without_final_period("Готово.\n"), "Готово\n");
        assert_eq!(
            without_final_period("Смотри AGENTS.md."),
            "Смотри AGENTS.md"
        );
        for s in [
            "Да?",
            "Да!",
            "Ну…",
            "Ну...",
            "Да",
            "И так далее и т.д.",
            "Это и др.",
            ".",
        ] {
            assert_eq!(without_final_period(s), s, "{s}");
        }
    }

    #[test]
    fn a_line_of_one_letter_is_noise() {
        for s in ["Х.", "У", "г.", "Д.", "Ч", "к."] {
            assert_eq!(t(s), None, "{s}");
        }
        // Words that can stand alone, one digit and one Latin letter stay.
        for s in ["А.", "Я.", "И.", "О!", "5.", "B", "C."] {
            assert_eq!(t(s), Some(s.into()), "{s}");
        }
        // Only a line of one letter goes, not one letter inside a phrase.
        assert_eq!(t("Ну, у меня всё."), Some("Ну, у меня всё.".into()));
    }

    #[test]
    fn the_minus_of_a_number_stays() {
        assert_eq!(t("-5 градусов"), Some("-5 градусов".into()));
        assert_eq!(t("-0,5."), Some("-0,5.".into()));
        // A hyphen before a word is still a cut hesitation or a dash.
        assert_eq!(t("-а Да."), Some("Да.".into()));
    }

    #[test]
    fn a_hyphen_before_a_hesitation_goes() {
        assert_eq!(
            t("-а И просто созвонимся."),
            Some("И просто созвонимся.".into())
        );
        assert_eq!(
            t("-а-а И просто созвонимся."),
            Some("И просто созвонимся.".into())
        );
        assert_eq!(t("Да, -э-э, хорошо."), Some("Да, хорошо.".into()));
        assert_eq!(t("-"), None);
    }

    #[test]
    fn hesitations_go() {
        assert_eq!(t("Э-э-э."), None);
        assert_eq!(t("Хмм."), None);
        assert_eq!(t("Э"), None);
        assert_eq!(t("А-а."), None);
        assert_eq!(
            t("Ээ, ну точно нет смысла."),
            Some("Ну точно нет смысла.".into())
        );
        assert_eq!(
            t("Хмм, я один ключик добавил."),
            Some("Я один ключик добавил.".into())
        );
        assert_eq!(
            t("и там, э-э, немножко главную страницу"),
            Some("и там, немножко главную страницу".into())
        );
        assert_eq!(t("так что, э-э."), Some("так что.".into()));
        assert_eq!(
            t("Это гит, э-э-э. Ну ладно"),
            Some("Это гит. Ну ладно".into())
        );
        assert_eq!(
            t("Вот. Э-э, потом что ещё?"),
            Some("Вот. Потом что ещё?".into())
        );
    }

    #[test]
    fn words_that_mean_something_stay() {
        for s in [
            "А чего?",
            "А Павлу напиши.",
            "Вот.",
            "Ну.",
            "Угу.",
            "Ага.",
            "Мама мыла раму.",
            "Эх, жаль.",
            "Ам-ам.",
        ] {
            assert_eq!(t(s), Some(s.into()), "{s}");
        }
    }

    #[test]
    fn a_unit_after_a_number_stays() {
        assert_eq!(t("Зазор 10 мм."), Some("Зазор 10 мм.".into()));
        assert_eq!(
            t("толщина 2,5 мм, не больше"),
            Some("толщина 2,5 мм, не больше".into())
        );
        assert_eq!(t("в 5, э-э, часов"), Some("в 5, часов".into()));
    }

    #[test]
    fn an_initial_inside_a_sentence_stays() {
        assert_eq!(
            t("Это написал М. Горький."),
            Some("Это написал М. Горький.".into())
        );
        assert_eq!(t("М. Хорошо."), Some("Хорошо.".into()));
    }

    #[test]
    fn a_dialogue_dash_at_the_start_goes() {
        assert_eq!(t("— А чего?"), Some("А чего?".into()));
        assert_eq!(t("–Да, конечно."), Some("Да, конечно.".into()));
        assert_eq!(
            t("Ну, в каком?— — Он уже готов, да. — Да."),
            Some("Ну, в каком? Он уже готов, да. Да.".into())
        );
        assert_eq!(
            t("на пост — это, ну, всё"),
            Some("на пост — это, ну, всё".into())
        );
    }

    #[test]
    fn doubled_dots_and_spaces_before_marks_go() {
        assert_eq!(t("Вот.."), Some("Вот.".into()));
        assert_eq!(t("У меня всё ровно.."), Some("У меня всё ровно.".into()));
        assert_eq!(t("Ну, тогда..."), Some("Ну, тогда...".into()));
        assert_eq!(t("Кирилл . Да"), Some("Кирилл. Да".into()));
        assert_eq!(t("Ну , да"), Some("Ну, да".into()));
    }
}
