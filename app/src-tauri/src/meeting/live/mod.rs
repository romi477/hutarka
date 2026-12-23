//! Live transcript of a meeting: the helper's audio cut at pauses,
//! recognized piece by piece and appended to `live.jsonl`.
//!
//! Follows Yogurt's (MIT) app/src/main/asr/pipeline.ts:
//! https://github.com/FrigadeHQ/yogurt/blob/26e49a41f7a3d87acb9761ca76d5d27314d963d3/app/src/main/asr/pipeline.ts
//! Changed in Hutarka: one thread and one piece in flight for both tracks
//! (one engine); no partials or Apple speech; echo
//! lines are written marked instead of hidden in a store.

pub mod aec;
pub mod chunker;
pub mod echo;
pub mod echo_detect;
pub mod journal;

use std::collections::{HashSet, VecDeque};
use std::io;
use std::path::Path;
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use hutarka_speech::Segment;

use crate::dictionary::DictionaryFile;
use crate::meeting::protocol::Track;
use aec::MicCleaner;
pub use chunker::MaxPiece;
use chunker::{Chunk, Chunker};
use echo::{EchoAudio, Seg};
use echo_detect::EchoDetector;
use journal::{Journal, Line};

/// Recognizes one piece of 16 kHz mono audio; segment times are from the
/// piece's start. Nothing heard is an empty list.
pub trait Transcriber: Send + Sync {
    fn transcribe(&self, pcm: Vec<f32>) -> Result<Vec<Segment>, String>;
}

/// Trouble worth showing; each kind is reported once per meeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LiveWarning {
    FallingBehind,
    RecognitionFailed,
    NotSaved,
}

impl LiveWarning {
    pub fn label(&self) -> &'static str {
        match self {
            Self::FallingBehind => "Live transcript is falling behind: some speech was skipped",
            Self::RecognitionFailed => "Live transcript: recognition failed for some speech",
            Self::NotSaved => "Live transcript is not being saved: cannot write live.jsonl",
        }
    }
}

/// A me line waits this long before it is judged, so a copy of their voice
/// picked up by the mic can be marked once their line has arrived.
const HOLD: Duration = Duration::from_millis(2000);
/// If their lines are still being worked on, or they are mid-sentence, a
/// held me line waits for them, but not longer than this.
const EXTRA_WAIT: Duration = Duration::from_millis(6000);
/// After Pause, the helper's last buffers arrive within this.
const PAUSE_SETTLE: Duration = Duration::from_millis(500);
/// Audio waiting for the recognizer, per track. Past this the oldest pieces
/// are dropped, so a stuck engine can't grow memory without end.
const MAX_QUEUED_SAMPLES: usize = 3 * 60 * 16_000;
/// Under this much clearly loud audio a piece is a faint sound, where
/// recognizers make up stock lines.
const MIN_CLEAR_MS: u64 = 300;
/// Their lines kept for the echo check of later me lines.
const THEM_KEPT_MS: u64 = 60_000;

/// Recognizers' stock lines on quiet audio, from video subtitles; whole
/// lines only. From Yogurt's app/src/main/asr/hallucination.ts (same commit).
const GUESSES: &[&str] = &[
    "you",
    "thank you",
    "thank you very much",
    "thanks",
    "thanks for watching",
    "thank you for watching",
    "thanks for watching bye",
    "thank you bye",
    "bye",
    "bye bye",
    "please subscribe",
    "like and subscribe",
    "продолжение следует",
];

/// One of the stock lines for silence. Only dropped where the audio was not
/// clearly speech: people do say thank you.
fn is_silence_guess(text: &str) -> bool {
    let words = echo::tokens(text).join(" ");
    GUESSES.contains(&words.as_str())
}

/// A piece cut by the limit whose last words run into the next piece (no
/// gap longer than this) is joined to it.
const JOIN_GAP_MS: u64 = 2000;

/// The text ends a sentence: `.`, `?`, `!` or `…`, closing quotes and
/// brackets aside.
fn ends_sentence(text: &str) -> bool {
    text.trim_end()
        .trim_end_matches(['"', '\'', '»', '”', '’', ')', ']'])
        .ends_with(['.', '?', '!', '…'])
}

#[derive(Clone, Copy)]
struct Timing {
    hold: Duration,
    extra_wait: Duration,
    max_queued: usize,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            hold: HOLD,
            extra_wait: EXTRA_WAIT,
            max_queued: MAX_QUEUED_SAMPLES,
        }
    }
}

struct Held {
    seg: Seg,
    ready_at: Instant,
}

struct Shared {
    cut: Chunker,
    /// The mic without the speakers' sound, before it is cut.
    aec: MicCleaner,
    echo: EchoDetector,
    #[cfg(test)]
    echo_override: Option<Box<dyn EchoAudio + Send>>,
    waiting: [VecDeque<Chunk>; 2],
    /// The track of the piece being recognized.
    running: Option<Track>,
    held: Vec<Held>,
    /// Per track: the last words of a piece cut mid-sentence by the limit,
    /// waiting for the rest in the next piece.
    unfinished: [Option<Seg>; 2],
    them: Vec<Seg>,
    journal: Journal,
    dictionary: Arc<DictionaryFile>,
    warned: HashSet<LiveWarning>,
    /// Paused at: once the helper's last buffers are in, what is held back
    /// (the mic waiting for their audio, a piece waiting for its pause)
    /// goes to recognition.
    paused_at: Option<Instant>,
    /// Stop asked: work off what is queued, then end.
    closing: bool,
    /// Stop gave up waiting: the piece in flight is thrown away.
    abandoned: bool,
}

fn index(track: Track) -> usize {
    match track {
        Track::Me => 0,
        Track::Them => 1,
    }
}

/// What to tell the outside once the lock is let go.
#[derive(Default)]
struct Out {
    lines: Vec<Line>,
    warnings: Vec<LiveWarning>,
}

impl Shared {
    fn warn(&mut self, w: LiveWarning, out: &mut Out) {
        if self.warned.insert(w) {
            out.warnings.push(w);
        }
    }

    /// Everything held back before recognition goes to it: the rest of the
    /// mic in the echo canceller, then the pieces being collected.
    fn cut_all(&mut self, max_queued: usize, out: &mut Out) {
        for (ms, samples) in self.aec.flush() {
            for chunk in self.cut.push(Track::Me, ms, &samples) {
                self.queue(chunk, max_queued, out);
            }
        }
        for chunk in self.cut.flush() {
            self.queue(chunk, max_queued, out);
        }
    }

    fn queue(&mut self, chunk: Chunk, max_queued: usize, out: &mut Out) {
        let q = &mut self.waiting[index(chunk.track)];
        q.push_back(chunk);
        let mut size: usize = q.iter().map(|c| c.samples.len()).sum();
        let mut dropped = false;
        while size > max_queued
            && let Some(old) = q.pop_front()
        {
            size -= old.samples.len();
            log::warn!(
                "live transcript: dropped {} ms of {:?} speech at {} ms, falling behind",
                old.samples.len() / 16,
                old.track,
                old.start_ms
            );
            dropped = true;
        }
        if dropped {
            self.warn(LiveWarning::FallingBehind, out);
        }
    }

    /// The waiting piece said earliest, on either track.
    fn next_chunk(&mut self) -> Option<Chunk> {
        let pick = match (self.waiting[0].front(), self.waiting[1].front()) {
            (Some(a), Some(b)) => Some(if a.start_ms <= b.start_ms { 0 } else { 1 }),
            (Some(_), None) => Some(0),
            (None, Some(_)) => Some(1),
            (None, None) => None,
        };
        pick.and_then(|i| self.waiting[i].pop_front())
    }

    fn write(&mut self, track: Track, seg: &Seg, echo: bool, out: &mut Out) {
        // Keep recognition text intact for joining and echo detection.
        let dictionary = self.dictionary.current();
        let text = dictionary.apply(&seg.text);
        if hutarka_speech::is_word_scrap(&text, &dictionary) {
            return;
        }
        match self
            .journal
            .append(track, seg.start_ms, seg.end_ms, &text, echo)
        {
            Ok(line) => out.lines.push(line),
            Err(e) => {
                log::error!("live transcript: cannot write {}: {e}", journal::FILE);
                self.warn(LiveWarning::NotSaved, out);
            }
        }
    }

    /// Recognized lines of one piece: theirs are written at once, mine are
    /// held for the echo check. A piece cut mid-sentence keeps its last
    /// words back to join them with the next piece's first.
    fn take_lines(&mut self, chunk: &Chunk, segments: Vec<Segment>, hold: Duration, out: &mut Out) {
        let faint = chunk.clear_ms < MIN_CLEAR_MS;
        let mut segs: Vec<Seg> = segments
            .into_iter()
            .map(|s| Seg {
                start_ms: chunk.start_ms + s.start_ms,
                end_ms: chunk.start_ms + s.end_ms,
                text: s.text.trim().to_string(),
            })
            .filter(|s| !s.text.is_empty() && !(faint && is_silence_guess(&s.text)))
            .collect();
        let i = index(chunk.track);
        // The first line holds words carried from the last piece: it is not
        // carried again, so nonstop speech still shows every piece or two.
        let carried = self.unfinished[i].take().is_some_and(|head| {
            match segs.first_mut() {
                Some(next) if next.start_ms <= head.end_ms + JOIN_GAP_MS => {
                    next.text = format!("{} {}", head.text, next.text);
                    next.start_ms = head.start_ms;
                }
                _ => segs.insert(0, head),
            }
            true
        });
        if chunk.cut
            && !(carried && segs.len() == 1)
            && segs.last().is_some_and(|s| !ends_sentence(&s.text))
        {
            self.unfinished[i] = segs.pop();
        }
        self.route(chunk.track, segs, hold, out);
    }

    /// Words kept back for `track` go out as they are: the rest is not
    /// coming (its piece failed, or the meeting ends).
    fn flush_unfinished(&mut self, track: Track, hold: Duration, out: &mut Out) {
        if let Some(head) = self.unfinished[index(track)].take() {
            self.route(track, vec![head], hold, out);
        }
    }

    fn route(&mut self, track: Track, segs: Vec<Seg>, hold: Duration, out: &mut Out) {
        match track {
            Track::Them => {
                for seg in &segs {
                    self.write(Track::Them, seg, false, out);
                }
                self.them.extend(segs);
                if let Some(newest) = self.them.last().map(|s| s.end_ms) {
                    self.them.retain(|s| s.end_ms + THEM_KEPT_MS > newest);
                }
            }
            Track::Me => {
                let ready_at = Instant::now() + hold;
                self.held
                    .extend(segs.into_iter().map(|seg| Held { seg, ready_at }));
            }
        }
    }

    /// Held me lines whose wait is over (all of them when `force`) are
    /// judged against what them said, then written.
    fn release(&mut self, force: bool, timing: &Timing, out: &mut Out) {
        let now = Instant::now();
        // Their line may still be on its way, or they are mid-sentence: the
        // echo check needs it.
        let waiting_on_them = !self.waiting[1].is_empty()
            || self.running == Some(Track::Them)
            || self.cut.is_open(Track::Them);
        let (due, keep): (Vec<Held>, Vec<Held>) =
            std::mem::take(&mut self.held).into_iter().partition(|h| {
                force
                    || (now >= h.ready_at
                        && (!waiting_on_them || now >= h.ready_at + timing.extra_wait))
            });
        self.held = keep;
        for h in due {
            let them = std::mem::take(&mut self.them);
            let echo = {
                #[cfg(test)]
                let audio: &mut dyn EchoAudio = match self.echo_override.as_mut() {
                    Some(o) => o.as_mut(),
                    None => &mut self.echo,
                };
                #[cfg(not(test))]
                let audio: &mut dyn EchoAudio = &mut self.echo;
                echo::echo_confidence(&h.seg, &them, audio).is_some()
            };
            self.them = them;
            self.write(Track::Me, &h.seg, echo, out);
        }
    }
}

type OnLine = Arc<dyn Fn(&Line) + Send + Sync>;
type OnWarn = Arc<dyn Fn(LiveWarning) + Send + Sync>;

fn tell(on_line: &OnLine, on_warn: &OnWarn, out: Out) {
    for line in &out.lines {
        on_line(line);
    }
    for w in out.warnings {
        on_warn(w);
    }
}

/// One meeting's live transcription.
pub struct Live {
    shared: Arc<(Mutex<Shared>, Condvar)>,
    timing: Timing,
    done: Mutex<Option<mpsc::Receiver<()>>>,
    on_line: OnLine,
    on_warn: OnWarn,
}

fn lock(m: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Live {
    /// Starts writing `dir/live.jsonl` (numbering continues after lines
    /// already there). `on_line` is called for every line written,
    /// `on_warn` once per kind of trouble; both without a lock held.
    /// `max` is the longest piece of continuous speech, read as it goes.
    pub fn start(
        dir: &Path,
        transcriber: Arc<dyn Transcriber>,
        dictionary: Arc<DictionaryFile>,
        max: MaxPiece,
        on_line: Box<dyn Fn(&Line) + Send + Sync>,
        on_warn: Box<dyn Fn(LiveWarning) + Send + Sync>,
    ) -> io::Result<Live> {
        Self::start_with(
            dir,
            transcriber,
            dictionary,
            max,
            on_line,
            on_warn,
            Timing::default(),
        )
    }

    fn start_with(
        dir: &Path,
        transcriber: Arc<dyn Transcriber>,
        dictionary: Arc<DictionaryFile>,
        max: MaxPiece,
        on_line: Box<dyn Fn(&Line) + Send + Sync>,
        on_warn: Box<dyn Fn(LiveWarning) + Send + Sync>,
        timing: Timing,
    ) -> io::Result<Live> {
        let shared = Arc::new((
            Mutex::new(Shared {
                cut: Chunker::with_max(max),
                aec: MicCleaner::new(),
                echo: EchoDetector::new(),
                #[cfg(test)]
                echo_override: None,
                waiting: [VecDeque::new(), VecDeque::new()],
                running: None,
                held: Vec::new(),
                unfinished: [None, None],
                them: Vec::new(),
                journal: Journal::open(dir)?,
                dictionary,
                warned: HashSet::new(),
                paused_at: None,
                closing: false,
                abandoned: false,
            }),
            Condvar::new(),
        ));
        let on_line: OnLine = Arc::from(on_line);
        let on_warn: OnWarn = Arc::from(on_warn);
        let (done_tx, done) = mpsc::channel();
        let worker = Worker {
            shared: shared.clone(),
            transcriber,
            timing,
            on_line: on_line.clone(),
            on_warn: on_warn.clone(),
        };
        std::thread::Builder::new()
            .name("live-transcript".into())
            .spawn(move || {
                worker.run();
                let _ = done_tx.send(());
            })?;
        Ok(Live {
            shared,
            timing,
            done: Mutex::new(Some(done)),
            on_line,
            on_warn,
        })
    }

    #[cfg(test)]
    fn set_echo(&self, audio: Box<dyn EchoAudio + Send>) {
        lock(&self.shared.0).echo_override = Some(audio);
    }

    /// `ms` is the meeting time of `samples[0]`.
    pub fn push(&self, track: Track, ms: u64, samples: &[f32]) {
        let (m, cv) = &*self.shared;
        let mut out = Out::default();
        {
            let mut s = lock(m);
            if s.closing {
                return;
            }
            // The echo check compares the raw mic with their track.
            s.echo.push(track, ms, samples);
            let mic = match track {
                Track::Them => {
                    for chunk in s.cut.push(track, ms, samples) {
                        s.queue(chunk, self.timing.max_queued, &mut out);
                    }
                    s.aec.push_them(ms, samples)
                }
                Track::Me => s.aec.push_mic(ms, samples),
            };
            for (ms, samples) in mic {
                for chunk in s.cut.push(Track::Me, ms, &samples) {
                    s.queue(chunk, self.timing.max_queued, &mut out);
                }
            }
        }
        cv.notify_all();
        tell(&self.on_line, &self.on_warn, out);
    }

    /// Recording paused: what was said up to now is recognized without
    /// waiting for Resume, once the helper's last buffers are in.
    pub fn pause(&self) {
        let (m, cv) = &*self.shared;
        lock(m).paused_at = Some(Instant::now());
        cv.notify_all();
    }

    pub fn resume(&self) {
        lock(&self.shared.0).paused_at = None;
    }

    /// The meeting is over: what is being said is cut, the queue is worked
    /// off for at most `wait`, held lines are judged and written now.
    /// Whatever is left after `wait` is dropped with a log line.
    pub fn finish(&self, wait: Duration) {
        let (m, cv) = &*self.shared;
        let mut out = Out::default();
        {
            let mut s = lock(m);
            if s.closing {
                return;
            }
            s.closing = true;
            s.cut_all(self.timing.max_queued, &mut out);
        }
        cv.notify_all();
        tell(&self.on_line, &self.on_warn, out);
        let done = self.done.lock().unwrap_or_else(|p| p.into_inner()).take();
        let Some(done) = done else {
            return;
        };
        if done.recv_timeout(wait).is_ok() {
            return;
        }
        let mut out = Out::default();
        {
            let mut s = lock(m);
            s.abandoned = true;
            let left: usize = s.waiting.iter().map(VecDeque::len).sum();
            log::warn!(
                "live transcript: stopped waiting after {} s, {left} pieces not recognized",
                wait.as_secs()
            );
            s.waiting = [VecDeque::new(), VecDeque::new()];
            for track in [Track::Them, Track::Me] {
                s.flush_unfinished(track, Duration::ZERO, &mut out);
            }
            s.release(true, &self.timing, &mut out);
        }
        cv.notify_all();
        tell(&self.on_line, &self.on_warn, out);
    }
}

struct Worker {
    shared: Arc<(Mutex<Shared>, Condvar)>,
    transcriber: Arc<dyn Transcriber>,
    timing: Timing,
    on_line: OnLine,
    on_warn: OnWarn,
}

impl Worker {
    fn run(&self) {
        let (m, cv) = &*self.shared;
        loop {
            let mut out = Out::default();
            let mut s = lock(m);
            if s.abandoned {
                return;
            }
            if !s.closing
                && let Some(at) = s.paused_at
                && at.elapsed() >= PAUSE_SETTLE
            {
                s.paused_at = None;
                s.cut_all(self.timing.max_queued, &mut out);
                drop(s);
                tell(&self.on_line, &self.on_warn, out);
                continue;
            }
            let Some(chunk) = s.next_chunk() else {
                let closing = s.closing;
                if closing {
                    for track in [Track::Them, Track::Me] {
                        s.flush_unfinished(track, Duration::ZERO, &mut out);
                    }
                }
                s.release(closing, &self.timing, &mut out);
                if !closing {
                    let wait = if s.held.is_empty() && s.paused_at.is_none() {
                        Duration::from_secs(1)
                    } else {
                        Duration::from_millis(100)
                    };
                    let _unused = cv
                        .wait_timeout(s, wait)
                        .map(|(g, _)| g)
                        .unwrap_or_else(|p| p.into_inner().0);
                } else {
                    drop(s);
                }
                tell(&self.on_line, &self.on_warn, out);
                if closing {
                    return;
                }
                continue;
            };
            s.running = Some(chunk.track);
            drop(s);
            let result = self.transcriber.transcribe(chunk.samples.clone());
            let mut s = lock(m);
            s.running = None;
            if s.abandoned {
                return;
            }
            match result {
                Ok(segments) => s.take_lines(&chunk, segments, self.timing.hold, &mut out),
                Err(e) => {
                    log::warn!(
                        "live transcript: {:?} piece at {} ms not recognized: {e}",
                        chunk.track,
                        chunk.start_ms
                    );
                    s.warn(LiveWarning::RecognitionFailed, &mut out);
                    s.flush_unfinished(chunk.track, self.timing.hold, &mut out);
                }
            }
            s.release(false, &self.timing, &mut out);
            drop(s);
            tell(&self.on_line, &self.on_warn, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use echo::Moment;
    use journal::read_lines;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Answers `piece of {n} ms` for each piece (or `text`), after `delay`;
    /// the call numbered `fail` (from 1) errors.
    struct Fake {
        delay: Duration,
        /// The first call that waits `delay` (from 1).
        delay_from: usize,
        fail: Option<usize>,
        calls: AtomicUsize,
        text: Option<&'static str>,
    }

    impl Fake {
        fn new() -> Self {
            Fake {
                delay: Duration::ZERO,
                delay_from: 1,
                fail: None,
                calls: AtomicUsize::new(0),
                text: None,
            }
        }
    }

    impl Transcriber for Fake {
        fn transcribe(&self, pcm: Vec<f32>) -> Result<Vec<Segment>, String> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if n >= self.delay_from {
                std::thread::sleep(self.delay);
            }
            if self.fail == Some(n) {
                return Err("worker crashed".into());
            }
            let len = pcm.len() as u64 / 16;
            let text = self
                .text
                .map_or(format!("piece of {len} ms"), str::to_string);
            Ok(vec![Segment {
                start_ms: 0,
                end_ms: len,
                text,
            }])
        }
    }

    struct Always;
    impl EchoAudio for Always {
        fn present(&self) -> bool {
            true
        }
        fn correlated_at(&self, _: i64) -> bool {
            true
        }
        fn over(&mut self, _: u64, _: u64) -> Option<Moment> {
            None
        }
    }

    fn tone(ms: usize, amp: f32) -> Vec<f32> {
        pitch(ms, amp, 0.0864)
    }

    fn pitch(ms: usize, amp: f32, step: f32) -> Vec<f32> {
        (0..ms * 16)
            .map(|i| amp * (i as f32 * step).sin())
            .collect()
    }

    /// `quiet` ms of silence, `talk` ms of speech, then 1.2 s silence, from
    /// meeting time `at`, in 100 ms frames.
    fn say(live: &Live, track: Track, at: u64, quiet: usize, talk: usize) {
        // Different voices: the same sound on both tracks would be the mic
        // hearing the speakers, and taken off it.
        let step = if track == Track::Me { 0.0864 } else { 0.157 };
        let audio = [
            vec![0.0; quiet * 16],
            pitch(talk, 0.05, step),
            vec![0.0; 1200 * 16],
        ]
        .concat();
        for (i, f) in audio.chunks(1600).enumerate() {
            live.push(track, at + i as u64 * 100, f);
        }
    }

    struct Run {
        dir: tempfile::TempDir,
        live: Live,
        lines: Arc<Mutex<Vec<Line>>>,
        warnings: Arc<Mutex<Vec<LiveWarning>>>,
    }

    fn run(fake: Fake, timing: Timing) -> Run {
        let dir = tempfile::tempdir().unwrap();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let (l, w) = (lines.clone(), warnings.clone());
        let live = Live::start_with(
            dir.path(),
            Arc::new(fake),
            Arc::new(DictionaryFile::new(dir.path().join("dictionary.txt"))),
            MaxPiece::default(),
            Box::new(move |line| l.lock().unwrap().push(line.clone())),
            Box::new(move |warn| w.lock().unwrap().push(warn)),
            timing,
        )
        .unwrap();
        Run {
            dir,
            live,
            lines,
            warnings,
        }
    }

    fn quick() -> Timing {
        Timing {
            hold: Duration::from_millis(300),
            extra_wait: Duration::from_millis(300),
            max_queued: MAX_QUEUED_SAMPLES,
        }
    }

    fn wait_for(what: &str, cond: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(5);
        while !cond() {
            assert!(Instant::now() < until, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn unfinished_piece_cut_by_the_limit_joins_the_next() {
        let r = run(
            Fake {
                text: Some("and then"),
                ..Fake::new()
            },
            quick(),
        );
        say(&r.live, Track::Them, 0, 1000, 20_000);
        say(&r.live, Track::Me, 0, 2000, 20_000);
        r.live.finish(Duration::from_secs(5));
        let lines = read_lines(r.dir.path()).unwrap();
        assert_eq!(lines.len(), 2, "{lines:?}");
        for l in &lines {
            assert_eq!(l.text, "and then and then");
        }
        let them = lines.iter().find(|l| l.track == Track::Them).unwrap();
        assert_eq!(them.start_ms, 1000);
        assert!(them.end_ms >= 20_000);
    }

    #[test]
    fn dictionary_runs_after_lines_are_joined_across_pieces() {
        let r = run(
            Fake {
                text: Some("and then"),
                ..Fake::new()
            },
            quick(),
        );
        std::fs::write(
            r.dir.path().join("dictionary.txt"),
            "and then and then → complete phrase",
        )
        .unwrap();
        say(&r.live, Track::Them, 0, 1000, 20_000);
        r.live.finish(Duration::from_secs(5));
        let lines = read_lines(r.dir.path()).unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "complete phrase");
    }

    #[test]
    fn a_scrap_of_a_word_is_not_written() {
        for (heard, lines) in [("лин.", 0), ("пять.", 1)] {
            let r = run(
                Fake {
                    text: Some(heard),
                    ..Fake::new()
                },
                quick(),
            );
            say(&r.live, Track::Them, 0, 1000, 2_000);
            r.live.finish(Duration::from_secs(5));
            let written = read_lines(r.dir.path()).unwrap_or_default();
            assert_eq!(written.len(), lines, "{heard}: {written:?}");
        }
    }

    #[test]
    fn finished_sentence_at_the_limit_stays_its_own_line() {
        let r = run(
            Fake {
                text: Some("That is all."),
                ..Fake::new()
            },
            quick(),
        );
        say(&r.live, Track::Them, 0, 1000, 20_000);
        r.live.finish(Duration::from_secs(5));
        let lines = read_lines(r.dir.path()).unwrap();
        assert_eq!(lines.len(), 2, "{lines:?}");
    }

    #[test]
    fn unfinished_piece_is_written_when_the_next_fails() {
        let r = run(
            Fake {
                text: Some("and then"),
                fail: Some(2),
                ..Fake::new()
            },
            quick(),
        );
        say(&r.live, Track::Them, 0, 1000, 20_000);
        r.live.finish(Duration::from_secs(5));
        let lines = read_lines(r.dir.path()).unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0].text, "and then");
    }

    #[test]
    fn unfinished_piece_is_written_when_stop_gives_up_on_the_next() {
        let r = run(
            Fake {
                text: Some("and then"),
                delay: Duration::from_secs(3),
                delay_from: 2,
                ..Fake::new()
            },
            quick(),
        );
        say(&r.live, Track::Them, 0, 1000, 20_000);
        wait_for("the first piece", || {
            lock(&r.live.shared.0).unfinished[1].is_some()
        });
        r.live.finish(Duration::from_millis(500));
        let lines = read_lines(r.dir.path()).unwrap();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0].text, "and then");
    }

    #[test]
    fn unfinished_words_are_carried_over_one_piece_only() {
        let r = run(
            Fake {
                text: Some("and then"),
                ..Fake::new()
            },
            Timing {
                hold: Duration::ZERO,
                ..quick()
            },
        );
        // Nonstop speech: pieces cut at 15, 30, 45 s; none ends a sentence.
        say(&r.live, Track::Them, 0, 0, 44_000);
        wait_for("a line before Stop", || !r.lines.lock().unwrap().is_empty());
        let first = r.lines.lock().unwrap()[0].clone();
        assert_eq!(first.text, "and then and then");
        r.live.finish(Duration::from_secs(5));
    }

    #[test]
    fn journal_that_cannot_be_written_is_warned() {
        let r = run(Fake::new(), quick());
        std::fs::remove_dir(r.dir.path()).unwrap();
        say(&r.live, Track::Them, 0, 2000, 1000);
        r.live.finish(Duration::from_secs(5));
        assert_eq!(*r.warnings.lock().unwrap(), [LiveWarning::NotSaved]);
    }

    #[test]
    fn sentence_end_is_read_past_quotes() {
        assert!(ends_sentence("Он сказал: «Хватит.»"));
        assert!(ends_sentence("Really?"));
        assert!(ends_sentence("Wait…"));
        assert!(!ends_sentence("just to test it via"));
        assert!(!ends_sentence("пауза, стоп и"));
    }

    #[test]
    fn what_was_said_before_a_pause_comes_out_while_paused() {
        let r = run(Fake::new(), quick());
        // Their track is there up to 1.5 s, so the mic after it waits in
        // the echo canceller, and the pause after its words is too short.
        for i in 0..15 {
            r.live.push(Track::Them, i * 100, &[0.0; 1600]);
        }
        let audio = [vec![0.0; 500 * 16], tone(1000, 0.05), vec![0.0; 1200 * 16]].concat();
        for (i, f) in audio.chunks(1600).enumerate() {
            r.live.push(Track::Me, i as u64 * 100, f);
        }
        r.live.pause();
        wait_for("the mic line", || {
            r.lines.lock().unwrap().iter().any(|l| l.track == Track::Me)
        });
    }

    #[test]
    fn speech_on_both_tracks_becomes_lines() {
        let r = run(Fake::new(), quick());
        say(&r.live, Track::Them, 0, 2000, 1500);
        say(&r.live, Track::Me, 0, 5000, 1000);
        r.live.finish(Duration::from_secs(5));
        let lines = read_lines(r.dir.path()).unwrap();
        assert_eq!(lines.len(), 2);
        let them = lines.iter().find(|l| l.track == Track::Them).unwrap();
        assert_eq!(them.start_ms, 2000);
        assert_eq!(them.speaker, "Them");
        let me = lines.iter().find(|l| l.track == Track::Me).unwrap();
        assert_eq!(me.start_ms, 5000);
        assert!(!me.echo);
        assert_eq!(*r.lines.lock().unwrap(), lines);
    }

    #[test]
    fn me_line_waits_for_the_hold() {
        let r = run(
            Fake::new(),
            Timing {
                hold: Duration::from_millis(800),
                ..quick()
            },
        );
        say(&r.live, Track::Me, 0, 1000, 1000);
        let said = Instant::now();
        say(&r.live, Track::Them, 0, 4000, 1000);
        wait_for("both lines", || r.lines.lock().unwrap().len() == 2);
        assert!(said.elapsed() >= Duration::from_millis(800));
        let lines = r.lines.lock().unwrap();
        assert_eq!(lines[0].track, Track::Them, "their later line comes first");
        assert_eq!(lines[1].track, Track::Me);
    }

    #[test]
    fn the_speakers_heard_by_the_mic_make_no_mic_line() {
        let r = run(Fake::new(), quick());
        // Their voice for 8 s; the mic hears it 40 ms late, 10 dB down.
        let mut x = 3u32;
        let mut them: Vec<f32> = (0..8 * 16_000)
            .map(|i| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let syllable = (i as f32 / 16_000.0 * 6.0).sin().abs();
                ((x >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.4 * syllable
            })
            .collect();
        them.extend(vec![0.0; 2 * 16_000]);
        let mic: Vec<f32> = (0..them.len())
            .map(|i| if i >= 640 { them[i - 640] * 0.3 } else { 0.0 })
            .collect();
        for (i, (m, t)) in mic.chunks(1600).zip(them.chunks(1600)).enumerate() {
            r.live.push(Track::Me, i as u64 * 100, m);
            r.live.push(Track::Them, i as u64 * 100, t);
        }
        r.live.finish(Duration::from_secs(5));
        let lines = read_lines(r.dir.path()).unwrap();
        assert!(lines.iter().any(|l| l.track == Track::Them));
        assert!(!lines.iter().any(|l| l.track == Track::Me), "{lines:?}");
    }

    #[test]
    fn echo_line_is_marked_not_dropped() {
        let r = run(
            Fake {
                text: Some("we should move the launch to friday"),
                ..Fake::new()
            },
            quick(),
        );
        r.live.set_echo(Box::new(Always));
        say(&r.live, Track::Them, 0, 2000, 2000);
        wait_for("their line", || r.lines.lock().unwrap().len() == 1);
        say(&r.live, Track::Me, 0, 2100, 2000);
        r.live.finish(Duration::from_secs(5));
        let lines = read_lines(r.dir.path()).unwrap();
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().any(|l| l.track == Track::Me && l.echo));
    }

    #[test]
    fn failed_piece_is_skipped_and_warned_once() {
        let r = run(
            Fake {
                fail: Some(1),
                ..Fake::new()
            },
            quick(),
        );
        say(&r.live, Track::Them, 0, 2000, 1000);
        say(&r.live, Track::Them, 4200, 0, 1000);
        r.live.finish(Duration::from_secs(5));
        assert_eq!(read_lines(r.dir.path()).unwrap().len(), 1);
        assert_eq!(
            *r.warnings.lock().unwrap(),
            [LiveWarning::RecognitionFailed]
        );
    }

    #[test]
    fn queue_over_its_limit_drops_oldest_and_warns() {
        let r = run(
            Fake {
                delay: Duration::from_millis(300),
                ..Fake::new()
            },
            Timing {
                max_queued: 3 * 16_000,
                ..quick()
            },
        );
        for k in 0..6 {
            say(&r.live, Track::Them, k * 2700, 500, 1000);
        }
        r.live.finish(Duration::from_secs(5));
        assert!(read_lines(r.dir.path()).unwrap().len() < 6);
        assert_eq!(*r.warnings.lock().unwrap(), [LiveWarning::FallingBehind]);
    }

    #[test]
    fn finish_returns_within_wait_with_a_slow_transcriber() {
        let r = run(
            Fake {
                delay: Duration::from_millis(1000),
                ..Fake::new()
            },
            quick(),
        );
        for k in 0..10 {
            say(&r.live, Track::Them, k * 2700, 500, 1000);
        }
        say(&r.live, Track::Me, 27_000, 500, 1000);
        let started = Instant::now();
        r.live.finish(Duration::from_secs(2));
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
        let lines = read_lines(r.dir.path()).unwrap();
        assert!(!lines.is_empty() && lines.len() < 11, "{}", lines.len());
        // Nothing more after the end.
        say(&r.live, Track::Them, 60_000, 500, 1000);
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(read_lines(r.dir.path()).unwrap().len(), lines.len());
    }

    #[test]
    fn a_stock_line_over_a_faint_sound_is_dropped() {
        let r = run(
            Fake {
                text: Some("Thank you."),
                ..Fake::new()
            },
            quick(),
        );
        let audio = [
            vec![0.0; 3 * 16_000],
            tone(1000, 0.0042),
            vec![0.0; 2 * 16_000],
        ]
        .concat();
        for (i, f) in audio.chunks(1600).enumerate() {
            r.live.push(Track::Them, i as u64 * 100, f);
        }
        say(&r.live, Track::Them, 6000, 500, 1000);
        r.live.finish(Duration::from_secs(5));
        let lines = read_lines(r.dir.path()).unwrap();
        assert_eq!(lines.len(), 1, "only the clear one: {lines:?}");
        assert_eq!(lines[0].start_ms, 6500);
    }
}
