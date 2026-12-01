//! Recognized text without what is not speech: hesitations ("э-э",
//! "хмм"), the dialogue dash a line starts with, a dot heard in noise.

/// `text` without hesitations, a leading dash and doubled dots; `None` when
/// nothing with a letter or digit is left.
pub fn tidy(text: &str) -> Option<String> {
    let text = text.trim().trim_start_matches(['—', '–', ' ']);
    let text = no_space_before_marks(&single_dots(&no_dialogue_dashes(text)));
    let mut kept: Vec<String> = Vec::new();
    let mut capital = false;
    for word in text.split_whitespace() {
        let core = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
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
    out.chars().any(char::is_alphanumeric).then_some(out)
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
    parts.iter().all(|p| hum(p)) || (parts.len() >= 2 && parts.iter().all(|p| only(p, 'а')))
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
    fn a_line_without_letters_is_dropped() {
        assert_eq!(t("."), None);
        assert_eq!(t("—."), None);
        assert_eq!(t("  "), None);
        assert_eq!(t("5."), Some("5.".into()));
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
