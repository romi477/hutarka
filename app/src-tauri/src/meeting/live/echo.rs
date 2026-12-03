//! Ported from Yogurt (MIT), app/src/main/asr/echo.ts:
//! https://github.com/FrigadeHQ/yogurt/blob/26e49a41f7a3d87acb9761ca76d5d27314d963d3/app/src/main/asr/echo.ts
//! Changed in Hutarka: Rust; the audio evidence is a trait ([`EchoAudio`])
//! instead of an options object; the after-meeting sweep (`echoIds`) and
//! the verbatim-copy count (no longer evidence in Yogurt) are not ported.
//!
//! Without headphones the mic hears the other side's voice from the
//! speakers, so the same words land on both tracks. The computer's own sound
//! is clean, so the copy on the mic track is the one marked.

const WINDOW_MS: i64 = 1500;
/// A long line (8+ words) is an echo at this share of its words found in
/// theirs; shorter lines need more (see `echo_match`).
const THRESHOLD: f64 = 0.6;
const LONG_TOKENS: usize = 8;
/// 6 or 7 words: a few shared words come easily ("Sounds good, I can send
/// it" against "yes I can send it so you have it").
const MID_THRESHOLD: f64 = 0.8;
const MID_TOKENS: usize = 6;
/// Under 6 words: nearly whole, and only while the mic really echoed at
/// that moment.
const SHORT_THRESHOLD: f64 = 0.95;
/// Against several of their lines at once, more of the words must be
/// there: common words add up over a longer stretch.
const JOINED_THRESHOLD: f64 = 0.75;
/// A one or two word reply ("okay", "yes") is too short to compare by words.
const MIN_TOKENS: usize = 3;
/// The speakers' tail: a mic line that starts later than this after their
/// line ended is the person's own (a read-back).
const TAIL_MS: i64 = 500;
/// A line the audio calls pure still needs this many of its words in their
/// line at that moment, at the long-line share.
const PURE_SHARED: usize = 3;

/// A recognized line: meeting time and text.
#[derive(Debug, Clone, PartialEq)]
pub struct Seg {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// What a mic line's own audio says: the mic followed their track over it
/// (correlated); it was no louder than the leak usually is (loud: little on
/// it beyond their voice); it was nothing but their voice from the speakers
/// (pure); it followed their track closely at the leak's level even though
/// they spoke only a little inside the line (follows: enough to judge a
/// scrap of a word by).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Moment {
    pub correlated: bool,
    pub loud: bool,
    pub pure: bool,
    pub follows: bool,
}

/// Echo in this meeting as the audio shows it (`echo_detect.rs`).
pub trait EchoAudio {
    /// Their voice reaches the mic in this meeting (no headphones).
    fn present(&self) -> bool;
    /// The mic echoed in the 2 s window holding this moment.
    fn correlated_at(&self, ms: i64) -> bool;
    /// What a line's own span says; `None` before the room's lag is known.
    fn over(&mut self, start_ms: u64, end_ms: u64) -> Option<Moment>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confidence {
    High,
    Uncertain,
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF            // Hiragana, Katakana
        | 0x3400..=0x4DBF          // Han extension A
        | 0x4E00..=0x9FFF          // Han
        | 0xF900..=0xFAFF          // Han compatibility
        | 0x20000..=0x2FFFF) // Han extensions B-F
}

/// Words, lowercased and without punctuation. Text without spaces
/// (Japanese, Chinese) is compared by character.
pub fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let end = |word: &mut String, out: &mut Vec<String>| {
        if word.is_empty() {
            return;
        }
        if word.chars().any(is_cjk) {
            out.extend(word.chars().map(String::from));
        } else {
            out.push(word.clone());
        }
        word.clear();
    };
    for c in text.chars() {
        if c.is_alphanumeric() {
            word.extend(c.to_lowercase());
        } else {
            end(&mut word, &mut out);
        }
    }
    end(&mut word, &mut out);
    out
}

/// How many of `a`'s words `b` has too (each counted as often as it
/// appears in both).
fn shared(a: &[String], b: &[String]) -> usize {
    let mut left: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for w in b {
        *left.entry(w.as_str()).or_default() += 1;
    }
    let mut n = 0;
    for w in a {
        if let Some(k) = left.get_mut(w.as_str())
            && *k > 0
        {
            *k -= 1;
            n += 1;
        }
    }
    n
}

pub fn shared_tokens(a: &str, b: &str) -> usize {
    shared(&tokens(a), &tokens(b))
}

/// Share of the shorter text's words that the other has too.
pub fn token_overlap(a: &str, b: &str) -> f64 {
    let (ta, tb) = (tokens(a), tokens(b));
    if ta.is_empty() || tb.is_empty() {
        return 0.0;
    }
    shared(&ta, &tb) as f64 / ta.len().min(tb.len()) as f64
}

/// Sounds that are not words: a mic line of only these says nothing worth
/// keeping.
fn is_filler(w: &str) -> bool {
    let repeat = |prefix: &str, c: char| {
        w.strip_prefix(prefix)
            .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|x| x == c))
    };
    repeat("u", 'm')
        || repeat("u", 'h')
        || repeat("h", 'm')
        || repeat("m", 'm')
        || matches!(w, "mhm" | "erm" | "ah" | "oh" | "eh" | "huh")
}

/// The person's own short replies: never hidden, however their words fit in
/// theirs.
const ACK: &[&str] = &[
    "yeah",
    "yes",
    "yep",
    "yup",
    "no",
    "nope",
    "right",
    "okay",
    "ok",
    "sure",
    "exactly",
    "true",
    "agreed",
    "fine",
    "great",
    "good",
    "thanks",
    "thank",
    "you",
    "please",
    "sorry",
    "absolutely",
    "definitely",
    "indeed",
    "correct",
    "cool",
    "perfect",
    "hi",
    "hello",
    "bye",
    "alright",
    "well",
    "so",
    "and",
    "but",
    "i",
    "me",
    "too",
    "also",
];

fn is_ack(w: &str) -> bool {
    ACK.contains(&w)
}

fn t(ms: u64) -> i64 {
    ms as i64
}

/// Is this me line a copy of what them said around the same time? A long
/// line (8+ words) at 60% of its words, a 6 or 7 word line at 80%, a
/// shorter one only nearly whole and only while the mic really echoed then.
/// A long line is also judged against their lines together: the two tracks
/// are cut at different pauses, so the echo of one sentence can straddle
/// two lines.
fn echo_match(m: &Seg, them: &[Seg], audio: &mut dyn EchoAudio) -> Option<Confidence> {
    let (ms, me_end) = (t(m.start_ms), t(m.end_ms));
    // An echo is their voice on the mic while the line was said: a copy
    // said a second later (a read-back) is the person's own. The line's own
    // audio decides where it can, and never when the mic was far louder than
    // the leak.
    let span = audio.over(m.start_ms, m.end_ms);
    let in_window = audio.correlated_at(ms)
        || audio.correlated_at((ms + me_end) / 2)
        || audio.correlated_at(me_end);
    let mine = tokens(&m.text);
    // A scrap of a word: judged on its own audio before anything else, as
    // their voice may be too little in it for the checks below.
    if !mine.is_empty() && mine.len() < MIN_TOKENS && !mine.iter().all(|w| is_ack(w)) {
        // The canceller leaves a faint remnant of their voice, and the
        // recognizer makes a word of it ("Interesting." from a Russian
        // "Серьезно"): it matches nothing they said, but the mic over this
        // scrap only followed their track, at the leak's level, while their
        // line was running.
        if span.is_some_and(|s| s.follows)
            && them
                .iter()
                .any(|o| t(o.start_ms) < me_end && t(o.end_ms) > ms)
        {
            return Some(Confidence::Uncertain);
        }
    }
    let passes = match span {
        Some(s) => (s.correlated || in_window) && s.loud,
        None => in_window,
    };
    if !passes {
        return None;
    }
    // Nothing on the mic but their voice from the speakers, and their line
    // at that moment has most of its words: an echo at a lower word bar.
    // Never on the audio alone.
    if span.is_some_and(|s| s.pure)
        && mine.len() >= MIN_TOKENS
        && !mine.iter().all(|w| is_ack(w))
        && them.iter().any(|o| {
            t(o.start_ms) < me_end
                && t(o.end_ms) > ms
                && shared_tokens(&m.text, &o.text) >= PURE_SHARED
                && token_overlap(&m.text, &o.text) >= THRESHOLD
        })
    {
        return Some(Confidence::High);
    }
    // Their lines this one could be a copy of: near in time, and begun
    // before their line (and the speakers' tail) ended.
    let near: Vec<&Seg> = them
        .iter()
        .filter(|o| {
            ms <= t(o.end_ms) + WINDOW_MS
                && me_end >= t(o.start_ms) - WINDOW_MS
                && ms < t(o.end_ms) + TAIL_MS
        })
        .collect();
    if mine.len() < MIN_TOKENS {
        // Too short to compare by words: only filler, or a scrap of a line
        // of theirs said at the same moment; a short reply of the person's
        // own stays.
        if !mine.is_empty() && mine.iter().all(|w| is_filler(w)) {
            return (!near.is_empty()).then_some(Confidence::Uncertain);
        }
        if mine.is_empty() || mine.iter().all(|w| is_ack(w)) {
            return None;
        }
        let scrap = them.iter().any(|o| {
            ms < t(o.end_ms) + 300 && me_end > t(o.start_ms) - 300 && {
                let theirs = tokens(&o.text);
                mine.iter().all(|w| theirs.contains(w))
            }
        });
        return scrap.then_some(Confidence::Uncertain);
    }
    let long_enough = |o: &&&Seg| tokens(&o.text).len() >= MIN_TOKENS;
    if mine.len() < MID_TOKENS {
        let hit = near
            .iter()
            .filter(long_enough)
            .any(|o| token_overlap(&m.text, &o.text) >= SHORT_THRESHOLD);
        return hit.then_some(Confidence::High);
    }
    let needed = if mine.len() < LONG_TOKENS {
        MID_THRESHOLD
    } else {
        THRESHOLD
    };
    let overlap = near
        .iter()
        .filter(long_enough)
        .map(|o| token_overlap(&m.text, &o.text))
        .fold(0.0, f64::max);
    if overlap >= needed {
        return Some(if overlap >= MID_THRESHOLD {
            Confidence::High
        } else {
            Confidence::Uncertain
        });
    }
    let all: Vec<&str> = near.iter().map(|o| o.text.as_str()).collect();
    let joined = token_overlap(&m.text, &all.join(" "));
    if mine.len() >= LONG_TOKENS && near.len() > 1 && joined >= JOINED_THRESHOLD {
        return Some(if joined >= SHORT_THRESHOLD {
            Confidence::High
        } else {
            Confidence::Uncertain
        });
    }
    None
}

/// Whether a me line is an echo of their lines, and how sure. Without echo
/// heard in the audio nothing is an echo: with headphones a short reply
/// that repeats their words is the person's own.
pub fn echo_confidence(m: &Seg, them: &[Seg], audio: &mut dyn EchoAudio) -> Option<Confidence> {
    if !audio.present() {
        return None;
    }
    echo_match(m, them, audio)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        echo: bool,
        at: fn(i64) -> bool,
        over: Option<Moment>,
    }

    impl EchoAudio for Fake {
        fn present(&self) -> bool {
            self.echo
        }
        fn correlated_at(&self, ms: i64) -> bool {
            (self.at)(ms)
        }
        fn over(&mut self, _: u64, _: u64) -> Option<Moment> {
            self.over
        }
    }

    const ECHO: Fake = Fake {
        echo: true,
        at: |_| true,
        over: None,
    };
    const NONE: Fake = Fake {
        echo: false,
        at: |_| true,
        over: None,
    };

    fn seg(text: &str, start: u64) -> Seg {
        span(text, start, start + 2000)
    }

    fn span(text: &str, start: u64, end: u64) -> Seg {
        Seg {
            start_ms: start,
            end_ms: end,
            text: text.into(),
        }
    }

    fn dropped(m: Seg, them: &[Seg], mut audio: Fake) -> bool {
        echo_confidence(&m, them, &mut audio).is_some()
    }

    fn moment(correlated: bool, loud: bool, pure: bool) -> Option<Moment> {
        Some(Moment {
            correlated,
            loud,
            pure,
            ..Moment::default()
        })
    }

    #[test]
    fn same_words_a_moment_later_are_echo() {
        let them = [seg("we should move the launch", 10_000)];
        assert!(dropped(
            seg("we should move the launch", 10_200),
            &them,
            ECHO
        ));
        assert!(!dropped(
            seg("I can send the notes tonight", 10_200),
            &them,
            ECHO
        ));
        assert!(!dropped(
            seg("we should move the launch", 60_000),
            &them,
            ECHO
        ));
    }

    #[test]
    fn case_punctuation_and_a_few_missing_words_do_not_matter() {
        let them = [seg("Okay, we should move the launch to Friday.", 9_500)];
        assert!(dropped(
            seg("We should move... the launch!", 10_000),
            &them,
            ECHO
        ));
    }

    #[test]
    fn copy_must_begin_before_the_speakers_tail_ends() {
        let them = [span("we should move the launch", 10_000, 12_000)];
        assert!(dropped(
            span("we should move the launch", 12_400, 14_000),
            &them,
            ECHO
        ));
        assert!(!dropped(
            span("we should move the launch", 12_600, 14_000),
            &them,
            ECHO
        ));
    }

    #[test]
    fn a_short_answer_both_said_stays() {
        assert!(!dropped(seg("okay", 10_000), &[seg("okay", 10_000)], ECHO));
    }

    #[test]
    fn text_without_spaces_and_cyrillic_work() {
        let them = [seg("明日の会議は十時からです", 4_800)];
        assert!(dropped(seg("明日の会議は十時からです", 5_000), &them, ECHO));
        let them = [seg("Давайте перенесём релиз на пятницу", 4_800)];
        assert!(dropped(
            seg("давайте перенесём релиз на пятницу", 5_000),
            &them,
            ECHO
        ));
    }

    #[test]
    fn token_overlap_is_the_share_of_the_shorter_text() {
        assert_eq!(token_overlap("a b c d", "a b c d e f"), 1.0);
        assert_eq!(token_overlap("a b c d", "a b x y"), 0.5);
        assert_eq!(token_overlap("", "a"), 0.0);
        assert_eq!(
            shared_tokens(
                "My name is Eileen",
                "my name is Aileen and I work in marketing"
            ),
            3
        );
    }

    #[test]
    fn words_spread_over_two_of_their_lines() {
        let them = [
            span("okay so I think we will probably move the", 9_000, 11_000),
            span(
                "launch to next friday if that works for everyone",
                11_000,
                13_500,
            ),
        ];
        let copy = span(
            "I think we should move the launch to next friday",
            10_100,
            12_600,
        );
        let own = span("I think we should wait for more data first", 10_100, 12_600);
        assert!(dropped(copy, &them, ECHO));
        assert!(!dropped(own, &them, ECHO));
    }

    #[test]
    fn scraps_of_their_sentence_on_the_mic() {
        let them = [span(
            "the main responsibility is user interface and my role is to design a remote",
            28_000,
            32_000,
        )];
        assert!(dropped(span("role is", 29_000, 29_600), &them, ECHO));
        assert!(dropped(span("design a", 30_400, 30_900), &them, ECHO));
        assert!(!dropped(span("role is", 40_000, 40_600), &them, ECHO));
        assert!(!dropped(span("okay sure", 29_000, 29_600), &them, ECHO));
    }

    #[test]
    fn filler_while_they_talk_is_nothing() {
        let them = [span("so that is kind of our brief", 9_000, 12_000)];
        assert!(dropped(span("Um...", 10_000, 10_500), &them, ECHO));
        assert!(!dropped(span("Um...", 50_000, 50_500), &them, ECHO));
    }

    #[test]
    fn nothing_is_an_echo_without_evidence_in_the_audio() {
        let them_a = [span(
            "yeah I think we can ship it on Friday if design is right",
            10_000,
            16_000,
        )];
        for m in ["Yeah.", "Right.", "Friday?", "Mm-hmm.", "Okay.", "Ship it."] {
            assert!(!dropped(span(m, 12_000, 12_500), &them_a, NONE), "{m}");
        }
        let them = [seg("we should move the launch", 10_000)];
        assert!(!dropped(
            seg("we should move the launch", 10_200),
            &them,
            NONE
        ));
    }

    #[test]
    fn with_echo_heard_copies_scraps_and_fillers_go_replies_stay() {
        let them_a = [span(
            "yeah I think we can ship it on Friday if design is right",
            10_000,
            16_000,
        )];
        let them_b = [
            span("so I think we should do that now", 9000, 11_000),
            span("and yes I can send it so you have it", 11_200, 14_000),
        ];
        assert!(dropped(span("Friday?", 12_000, 12_500), &them_a, ECHO));
        assert!(dropped(span("Mm-hmm.", 12_000, 12_500), &them_a, ECHO));
        assert!(!dropped(span("Okay.", 12_000, 12_500), &them_a, ECHO));
        for m in [
            "Yes, I think so.",
            "I can do that.",
            "Sounds good, I can send it.",
        ] {
            assert!(!dropped(span(m, 11_000, 12_500), &them_b, ECHO), "{m}");
        }
        let both = [them_a.as_slice(), them_b.as_slice()].concat();
        for m in [
            "I think we can ship it on Friday",
            "ship it on Friday",
            "and yes I can send it so you have it",
            "we should do that now",
        ] {
            assert!(dropped(span(m, 11_000, 14_000), &both, ECHO), "{m}");
        }
        for m in ["ship it on Friday", "we should do that now"] {
            let not_then = Fake {
                at: |_| false,
                ..ECHO
            };
            assert!(!dropped(span(m, 11_000, 14_000), &both, not_then), "{m}");
        }
    }

    #[test]
    fn pure_audio_lowers_the_word_bar_but_never_decides_alone() {
        let pure = Fake {
            at: |_| false,
            over: moment(true, true, true),
            ..ECHO
        };
        let p = || Fake { ..pure };
        assert!(dropped(
            span("My name is Eileen.", 40_940, 42_220),
            &[span("My name is Aileen.", 41_200, 41_900)],
            p()
        ));
        let remote = [span(
            "so we are designing a new remote control and I have to",
            41_300,
            49_000,
        )];
        assert!(!dropped(
            span("- I agree it, okay.", 41_400, 44_100),
            &remote,
            p()
        ));
        assert!(!dropped(
            span("My name is Eileen.", 40_940, 42_220),
            &[span("My name is Aileen.", 39_500, 40_900)],
            p()
        ));
        for m in ["Okay.", "Yeah, right.", "Yes, thanks, great.", "with the"] {
            assert!(!dropped(span(m, 42_000, 42_600), &remote, p()), "{m}");
        }
    }

    #[test]
    fn a_mic_far_louder_than_the_leak_is_the_person_own() {
        let line = "so why don't we look at the presentation";
        let audio = Fake {
            over: moment(true, false, false),
            ..ECHO
        };
        assert!(!dropped(
            span(line, 65_200, 68_900),
            &[span(line, 65_300, 68_900)],
            audio
        ));
    }

    #[test]
    fn talking_over_them_the_window_verdict_counts_with_the_level_check() {
        let them = [span(
            "and I am a marketing person I want to figure out how to sell them",
            35_400,
            39_800,
        )];
        let m = || span("I want to figure out how to sell them.", 37_460, 40_040);
        let with = |at: fn(i64) -> bool, loud| Fake {
            at,
            over: moment(false, loud, false),
            ..ECHO
        };
        assert!(dropped(m(), &them, with(|_| true, true)));
        assert!(!dropped(m(), &them, with(|_| false, true)));
        assert!(!dropped(m(), &them, with(|_| true, false)));
    }

    #[test]
    fn a_scrap_the_mic_only_followed_is_echo_whatever_the_words() {
        // The canceller's remnant of "Серьезно" read as "Interesting".
        let them = [span("Серьезно.", 17_633, 18_273)];
        let follows = || Fake {
            over: Some(Moment {
                follows: true,
                ..Moment::default()
            }),
            ..ECHO
        };
        assert!(dropped(
            span("Interesting.", 17_569, 17_969),
            &them,
            follows()
        ));
        // Not while they are silent, not for a reply, not without the audio.
        assert!(!dropped(
            span("Interesting.", 30_000, 30_400),
            &them,
            follows()
        ));
        assert!(!dropped(span("Okay.", 17_569, 17_969), &them, follows()));
        assert!(!dropped(span("Interesting.", 17_569, 17_969), &them, ECHO));
        assert!(!dropped(span("Interesting.", 17_569, 17_969), &them, NONE));
    }

    #[test]
    fn a_one_word_scrap_of_a_one_word_line_is_echo() {
        assert!(dropped(
            span("minutes.", 18_540, 20_700),
            &[span("minutes.", 18_440, 18_760)],
            ECHO
        ));
    }

    #[test]
    fn a_read_back_a_moment_later_is_never_an_echo() {
        // The mic followed their track in the 2 s windows 5, 6, 10, 11.
        let at = |ms: i64| [5, 6, 10, 11].contains(&(ms / 2000));
        let audio = || Fake { at, ..ECHO };
        let them = [
            span("Can you send me the report by Friday?", 10_000, 12_500),
            span("so the deadline is next Friday the 14th", 20_000, 22_500),
        ];
        for m in [
            span("Send you the report by Friday? Sure.", 13_000, 15_000),
            span("Send you the report by Friday? Sure.", 15_000, 17_000),
            span(
                "The deadline is next Friday the 14th, okay.",
                23_000,
                25_000,
            ),
        ] {
            assert!(!dropped(m.clone(), &them, audio()), "{}", m.text);
        }
        assert!(dropped(
            span("can you send me the report by Friday", 10_100, 12_400),
            &them,
            audio()
        ));
        assert!(dropped(
            span("send me the report by Friday", 12_800, 14_000),
            &them,
            audio()
        ));
    }

    #[test]
    fn confidence_strong_copies_high_weak_matches_uncertain() {
        let theirs = [seg("we should move the launch to friday morning", 10_000)];
        let conf =
            |text: &str, mut audio: Fake| echo_confidence(&seg(text, 10_100), &theirs, &mut audio);
        assert_eq!(
            conf("we should move the launch to friday morning", ECHO),
            Some(Confidence::High)
        );
        assert_eq!(
            conf("we should move the launch beyond monday evening", ECHO),
            Some(Confidence::Uncertain)
        );
        let pure = Fake {
            over: moment(true, true, true),
            ..ECHO
        };
        assert_eq!(
            conf("we should move the launch beyond monday evening", pure),
            Some(Confidence::High)
        );
        assert_eq!(conf("okay", ECHO), None);
        assert_eq!(
            conf("we should move the launch to friday morning", NONE),
            None
        );
    }
}
