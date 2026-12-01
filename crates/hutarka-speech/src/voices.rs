//! Voices of a long recording, found in overlapping windows.
//!
//! Sortformer keeps its four speaker slots for the whole run, and on a
//! recording longer than about an hour they drift: the second speaker of a
//! 107-minute podcast was merged into the first one, and what was left of
//! them showed up as extra voices. Each window below is short enough for the
//! slots to hold; the windows overlap, and the labels of a window are matched
//! to the labels already in the result by who speaks in the overlap.

use std::ops::Range;

use crate::engine::VoiceSpan;

const RATE: usize = 16_000;
/// One Sortformer run covers this much audio.
const WINDOW: usize = 20 * 60 * RATE;
/// A window starts this much before the end of the previous one.
const OVERLAP: usize = 5 * 60 * RATE;
/// Voices are named 1 to this number.
const VOICES: usize = 4;
/// Less shared speech than this does not tie a label to a voice.
const MIN_MATCH_MS: u64 = 1_000;

/// The windows (sample ranges) for a recording of `len` samples. Audio up to
/// a window and an overlap is one window. The last window reaches the end and
/// is at least twice the overlap long.
pub(crate) fn plan(len: usize) -> Vec<Range<usize>> {
    let mut windows = Vec::new();
    let mut start = 0;
    loop {
        let mut end = start + WINDOW;
        if len < end + OVERLAP {
            end = len;
        }
        windows.push(start..end);
        if end == len {
            return windows;
        }
        start += WINDOW - OVERLAP;
    }
}

/// What one window found, on the recording's own time.
pub(crate) struct Window {
    pub range_ms: Range<u64>,
    pub spans: Vec<VoiceSpan>,
}

/// Joins the windows (in time order) into one list of spans whose voice
/// numbers mean the same person from start to end.
pub(crate) fn stitch(windows: Vec<Window>) -> Vec<VoiceSpan> {
    let mut out: Vec<VoiceSpan> = Vec::new();
    let mut previous_end = 0;
    for (k, window) in windows.into_iter().enumerate() {
        let mut spans = window.spans;
        if k > 0 {
            let (from, to) = (window.range_ms.start, previous_end);
            let map = label_map(&out, &spans, from, to);
            for span in &mut spans {
                span.voice = map[span.voice as usize];
            }
            let cut = from + to.saturating_sub(from) / 2;
            out.retain(|s| s.start_ms < cut);
            for span in &mut out {
                span.end_ms = span.end_ms.min(cut);
            }
            spans.retain(|s| s.end_ms > cut);
            for span in &mut spans {
                span.start_ms = span.start_ms.max(cut);
            }
        }
        out.extend(spans);
        previous_end = window.range_ms.end;
    }
    merge_touching(out)
}

/// For each of the window's labels (index 1 to 4), the voice it is.
fn label_map(result: &[VoiceSpan], spans: &[VoiceSpan], from: u64, to: u64) -> [u8; VOICES + 1] {
    // overlap[voice][label]: how long both speak in the overlap.
    let mut overlap = [[0_u64; VOICES + 1]; VOICES + 1];
    for a in result {
        for b in spans {
            let start = a.start_ms.max(b.start_ms).max(from);
            let end = a.end_ms.min(b.end_ms).min(to);
            if end > start {
                overlap[a.voice as usize][b.voice as usize] += end - start;
            }
        }
    }
    let tie = |voice: usize, label: usize| {
        let ms = overlap[voice][label];
        if ms >= MIN_MATCH_MS { ms } else { 0 }
    };

    // The best way to give each label its own voice.
    let mut best: (u64, [u8; VOICES + 1]) = (0, [0; VOICES + 1]);
    let mut voices = [1_u8, 2, 3, 4];
    permutations(&mut voices, 0, &mut |p| {
        let score: u64 = (1..=VOICES).map(|l| tie(p[l - 1] as usize, l)).sum();
        if score > best.0 {
            let mut map = [0; VOICES + 1];
            for l in 1..=VOICES {
                if tie(p[l - 1] as usize, l) > 0 {
                    map[l] = p[l - 1];
                }
            }
            best = (score, map);
        }
    });
    let mut map = best.1;

    // Labels with no one to match are new people (or noise): they take a
    // voice nobody claimed, the one not heard for the longest.
    let mut heard = [None::<u64>; VOICES + 1];
    for s in result {
        let slot = &mut heard[s.voice as usize];
        *slot = Some(slot.map_or(s.end_ms, |e| e.max(s.end_ms)));
    }
    let mut unmatched: Vec<usize> = (1..=VOICES).filter(|&l| map[l] == 0).collect();
    let talk = |l: usize| -> u64 {
        spans
            .iter()
            .filter(|s| s.voice as usize == l)
            .map(|s| s.end_ms - s.start_ms)
            .sum()
    };
    unmatched.sort_by_key(|&l| std::cmp::Reverse(talk(l)));
    for label in unmatched {
        let free = (1..=VOICES as u8)
            .filter(|v| !map.contains(v))
            .min_by_key(|&v| heard[v as usize]);
        if let Some(v) = free {
            map[label] = v;
        }
    }
    map
}

fn permutations(items: &mut [u8; VOICES], from: usize, visit: &mut impl FnMut(&[u8; VOICES])) {
    if from == items.len() {
        visit(items);
        return;
    }
    for i in from..items.len() {
        items.swap(from, i);
        permutations(items, from + 1, visit);
        items.swap(from, i);
    }
}

/// Spans of one voice that touch (a turn cut by a window edge) become one.
fn merge_touching(mut spans: Vec<VoiceSpan>) -> Vec<VoiceSpan> {
    spans.sort_by_key(|s| (s.start_ms, s.voice));
    let mut merged: Vec<VoiceSpan> = Vec::with_capacity(spans.len());
    for span in spans {
        let joined = (merged.len().saturating_sub(4)..merged.len())
            .rev()
            .find(|&i| merged[i].voice == span.voice && merged[i].end_ms == span.start_ms);
        match joined {
            Some(i) => merged[i].end_ms = span.end_ms,
            None => merged.push(span),
        }
    }
    merged
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: u64 = 60_000;

    fn span(start_ms: u64, end_ms: u64, voice: u8) -> VoiceSpan {
        VoiceSpan {
            start_ms,
            end_ms,
            voice,
        }
    }

    /// Two people taking turns of 10 s from `from` to `to`; `labels` are the
    /// window's numbers for the first and the second person.
    fn talk(from: u64, to: u64, labels: [u8; 2]) -> Vec<VoiceSpan> {
        (from / 10_000..to / 10_000)
            .map(|i| span(i * 10_000, i * 10_000 + 9_000, labels[(i % 2) as usize]))
            .collect()
    }

    fn voice_at(spans: &[VoiceSpan], ms: u64) -> Option<u8> {
        spans
            .iter()
            .find(|s| s.start_ms <= ms && ms < s.end_ms)
            .map(|s| s.voice)
    }

    #[test]
    fn a_short_recording_is_one_window() {
        assert_eq!(plan(10 * RATE), vec![0..10 * RATE]);
        let limit = WINDOW + OVERLAP - 1;
        assert_eq!(plan(limit), vec![0..limit]);
        assert!(plan(0).len() == 1);
    }

    #[test]
    fn windows_overlap_and_reach_the_end() {
        for minutes in [26, 40, 59, 107, 110, 300] {
            let len = minutes * 60 * RATE;
            let windows = plan(len);
            assert_eq!(windows[0].start, 0);
            assert_eq!(windows.last().unwrap().end, len, "{minutes} min");
            for w in &windows {
                assert!(w.end - w.start <= WINDOW + OVERLAP, "{minutes} min");
            }
            for pair in windows.windows(2) {
                assert!(pair[0].end >= pair[1].start + OVERLAP, "{minutes} min");
            }
            let last = windows.last().unwrap();
            assert!(last.end - last.start >= 2 * OVERLAP, "{minutes} min");
        }
    }

    #[test]
    fn labels_that_move_between_windows_are_matched() {
        // The same two people; every window numbers them differently.
        let windows = vec![
            Window {
                range_ms: 0..20 * MIN,
                spans: talk(0, 20 * MIN, [3, 4]),
            },
            Window {
                range_ms: 15 * MIN..35 * MIN,
                spans: talk(15 * MIN, 35 * MIN, [2, 1]),
            },
            Window {
                range_ms: 30 * MIN..50 * MIN,
                spans: talk(30 * MIN, 50 * MIN, [4, 3]),
            },
        ];
        let out = stitch(windows);
        for t in (5_000..50 * MIN).step_by(10_000) {
            let first = (t / 10_000) % 2 == 0;
            assert_eq!(voice_at(&out, t), Some(if first { 3 } else { 4 }), "{t}");
        }
    }

    #[test]
    fn a_new_person_takes_a_voice_nobody_holds() {
        // Window 1 hears a third person who was silent in the overlap.
        let mut second = talk(15 * MIN, 35 * MIN, [2, 1]);
        second.retain(|s| s.end_ms <= 25 * MIN || s.start_ms >= 25 * MIN + 30_000);
        second.push(span(25 * MIN, 25 * MIN + 30_000, 3));
        let out = stitch(vec![
            Window {
                range_ms: 0..20 * MIN,
                spans: talk(0, 20 * MIN, [1, 2]),
            },
            Window {
                range_ms: 15 * MIN..35 * MIN,
                spans: second,
            },
        ]);
        let new_voice = voice_at(&out, 25 * MIN + 1_000).unwrap();
        assert!(new_voice == 3 || new_voice == 4, "{new_voice}");
        assert_eq!(voice_at(&out, 5_000), Some(1));
        assert_eq!(voice_at(&out, 30 * MIN + 5_000), Some(1));
    }

    #[test]
    fn the_overlap_is_cut_in_the_middle_and_a_cut_turn_is_joined() {
        let out = stitch(vec![
            Window {
                range_ms: 0..20 * MIN,
                spans: vec![span(0, 20 * MIN, 1)],
            },
            Window {
                range_ms: 15 * MIN..35 * MIN,
                spans: vec![span(15 * MIN, 35 * MIN, 2)],
            },
        ]);
        assert_eq!(out, vec![span(0, 35 * MIN, 1)]);
    }

    #[test]
    fn little_shared_speech_does_not_tie_a_label_to_a_voice() {
        // One half second of overlap in the shared minutes is no match.
        let out = stitch(vec![
            Window {
                range_ms: 0..20 * MIN,
                spans: vec![span(0, 20 * MIN, 1)],
            },
            Window {
                range_ms: 15 * MIN..35 * MIN,
                spans: vec![span(19 * MIN + 59_500, 35 * MIN, 1)],
            },
        ]);
        // Label 1 had no match, so it took a voice nobody had heard.
        assert_eq!(voice_at(&out, 30 * MIN), Some(2));
    }
}
