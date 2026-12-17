//! Translating meeting lines: one queue for the app, one request at a time
//! on its own thread. Each answer is appended to the source's `.ru.jsonl`
//! and announced to the meeting window as `meeting:translation`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use hutarka_llm::{Client, Request};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::lookup::AppState;
use crate::meeting::translation;
use crate::settings::PromptSpec;
use crate::translator::{Lang, render};
use crate::windows;

const MAX_TOKENS: u32 = 1024;
pub const NO_KEY: &str = crate::llm_text::NO_KEY;
/// The line changed while its translation was out (Transcribe once more, or
/// another meeting in the folder's old path).
pub const CHANGED: &str = "The transcript changed: translate the line again";

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslationEvent {
    pub folder: String,
    pub source: &'static str,
    /// The language code: `ru`, `de`…
    pub to: Lang,
    pub n: u64,
    /// `queued`, `done` or `error`.
    pub state: &'static str,
    pub text: Option<String>,
    pub error: Option<String>,
}

/// One line of one transcript file of one meeting folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub dir: PathBuf,
    /// `live.jsonl` or `transcript.jsonl`.
    pub source_file: &'static str,
    pub to: Lang,
    pub n: u64,
}

impl Job {
    fn event(&self, state: &'static str) -> TranslationEvent {
        TranslationEvent {
            folder: self
                .dir
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default(),
            source: source_name(self.source_file),
            to: self.to,
            n: self.n,
            state,
            text: None,
            error: None,
        }
    }
}

/// The window's name of a transcript file.
pub fn source_name(source_file: &str) -> &'static str {
    if source_file == crate::meeting::transcribe::FILE {
        "transcript"
    } else {
        "live"
    }
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Job>,
    running: Option<Job>,
    /// Waiting lines Auto queued (not asked for by a click).
    auto: Vec<Job>,
    /// Lines whose last translation failed: Auto leaves them to Retry.
    failed: Vec<Job>,
    /// The key that failed (missing or refused): Auto asks nothing until
    /// another key or a translation that works.
    paused_key: Option<String>,
}

/// An error no other line would get past: a missing or refused key.
fn key_error(error: &str) -> bool {
    crate::llm_text::is_key_problem(error)
}

impl Queue {
    /// False when the line is already waiting or being translated.
    /// `front`: a click, before Auto's lines; a click on a line Auto
    /// queued moves it up and makes it the author's.
    fn push(&mut self, job: Job, front: bool) -> bool {
        if front {
            self.failed.retain(|j| j != &job);
        }
        if self.running.as_ref() == Some(&job) {
            return false;
        }
        if let Some(at) = self.waiting.iter().position(|j| j == &job) {
            if front && self.auto.contains(&job) {
                self.auto.retain(|j| j != &job);
                self.waiting.remove(at);
                self.waiting.push_front(job);
            }
            return false;
        }
        if front {
            self.waiting.push_front(job);
        } else {
            self.auto.push(job.clone());
            self.waiting.push_back(job);
        }
        true
    }

    fn next(&mut self) -> Option<Job> {
        let job = self.waiting.pop_front()?;
        self.auto.retain(|j| j != &job);
        self.running = Some(job.clone());
        Some(job)
    }

    /// Auto or Translate was turned off (or its language changed): the
    /// lines it queued are not sent.
    fn drop_auto(&mut self) {
        let auto = std::mem::take(&mut self.auto);
        self.waiting.retain(|j| !auto.contains(j));
    }

    /// The window's Auto now serves this transcript: lines Auto queued for
    /// another meeting or transcript are not sent.
    fn keep_auto(&mut self, dir: &Path, source_file: &str) {
        let (keep, drop): (Vec<Job>, Vec<Job>) = std::mem::take(&mut self.auto)
            .into_iter()
            .partition(|j| j.dir == dir && j.source_file == source_file);
        self.auto = keep;
        self.waiting.retain(|j| !drop.contains(j));
    }

    fn failed(&mut self, job: &Job, error: &str, key: &str) {
        if error == CHANGED {
            return;
        }
        // A key error is the key's, not the line's: Auto pauses and takes
        // the line again once the key changes.
        if key_error(error) {
            self.paused_key = Some(key.to_string());
        } else if !self.failed.contains(job) {
            self.failed.push(job.clone());
        }
    }

    fn succeeded(&mut self) {
        self.paused_key = None;
    }

    fn auto_paused(&self, key: &str) -> bool {
        self.paused_key.as_deref() == Some(key)
    }

    fn failed_lines(&self, dir: &Path, source_file: &str, to: Lang) -> Vec<u64> {
        self.failed
            .iter()
            .filter(|j| j.dir == dir && j.source_file == source_file && j.to == to)
            .map(|j| j.n)
            .collect()
    }

    fn done(&mut self, job: &Job) {
        if self.running.as_ref() == Some(job) {
            self.running = None;
        }
    }

    fn drop_folder(&mut self, dir: &Path, source_file: &str) {
        self.waiting
            .retain(|j| !(j.dir == dir && j.source_file == source_file));
        let waiting = &self.waiting;
        self.auto.retain(|j| waiting.contains(j));
        self.failed
            .retain(|j| !(j.dir == dir && j.source_file == source_file));
    }

    /// The meeting folder was renamed: its lines go with it, the one being
    /// translated too (the worker asks again under the new path).
    fn moved(&mut self, from: &Path, to: &Path) {
        let lists = [
            self.running.iter_mut().collect::<Vec<_>>(),
            self.waiting.iter_mut().collect(),
            self.auto.iter_mut().collect(),
            self.failed.iter_mut().collect(),
        ];
        for job in lists.into_iter().flatten().filter(|j| j.dir == from) {
            job.dir = to.to_path_buf();
        }
    }

    fn pending(&self, dir: &Path, source_file: &str, to: Lang) -> Vec<u64> {
        self.running
            .iter()
            .chain(self.waiting.iter())
            .filter(|j| j.dir == dir && j.source_file == source_file && j.to == to)
            .map(|j| j.n)
            .collect()
    }
}

const OPEN: &str = "<translation>";
const CLOSE: &str = "</translation>";

/// The translation in the answer: inside the last `<translation>` tag, so
/// whatever the model says around it is dropped. No tag (a prompt edited
/// without it): the whole answer.
fn answer_text(answer: &str) -> String {
    let Some(start) = answer.rfind(OPEN) else {
        return answer.trim().to_string();
    };
    let inner = &answer[start + OPEN.len()..];
    inner
        .split(CLOSE)
        .next()
        .unwrap_or(inner)
        .trim()
        .to_string()
}

/// Translates one line and saves the answer. `client` is None without a
/// key: no request is sent.
/// Same words, ignoring case and punctuation.
fn same_words(a: &str, b: &str) -> bool {
    let words = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    words(a) == words(b)
}

/// The request's error as the line shows it; the raw one goes to the log.
fn describe_error(e: hutarka_llm::Error) -> String {
    log::warn!("translation request: {e}");
    crate::llm_text::describe(&e)
}

async fn translate_one(
    job: &Job,
    prompt: &PromptSpec,
    client: Option<Client>,
) -> Result<String, String> {
    let client = client.ok_or(NO_KEY)?;
    // One read of the journal: the row is bound to the journal's own line, not
    // to the voice label the window shows (a label changes with Find voices, a
    // rename or a merge, and the window reads rows against the journal's
    // lines), and the prompt is made from a labeled copy of the same lines, so
    // a transcript replaced meanwhile cannot give one line's words and another
    // line's fingerprint.
    let raw = crate::meeting::live::journal::read_file(&job.dir, job.source_file)
        .map_err(|e| format!("Cannot read the transcript: {e}"))?;
    let lines = crate::meeting::voices::labeled(&job.dir, raw.clone());
    let text = translation::user_text(
        &lines,
        job.n,
        crate::meeting::name::topic(&job.dir).as_deref(),
    )
    .ok_or("Line not found")?;
    let source = raw.iter().find(|l| l.n == job.n).ok_or("Line not found")?;
    let line = source.text.as_str();
    let mut req = Request::new(prompt.model.clone(), render(&prompt.system, job.to), text);
    req.effort = prompt.effort;
    req.max_tokens = MAX_TOKENS;
    let mut answer = answer_text(&client.complete(&req).await.map_err(describe_error)?);
    // Now and then the model sends the line back untranslated: ask once
    // more. Twice the same is a line already in the target language.
    if same_words(&answer, line) {
        answer = answer_text(&client.complete(&req).await.map_err(describe_error)?);
    }
    if answer.is_empty() {
        return Err("Empty translation".into());
    }
    // The file may have been replaced (Transcribe once more) or another meeting
    // may sit in this path now: the answer belongs only to the same line.
    // The row carries the line it was made from, so one saved just after a
    // replacement is never shown against another phrase either.
    let same = crate::meeting::live::journal::read_file(&job.dir, job.source_file)
        .ok()
        .and_then(|lines| lines.into_iter().find(|l| l.n == job.n))
        .is_some_and(|now| translation::fingerprint(&now) == translation::fingerprint(source));
    if !same {
        return Err(CHANGED.into());
    }
    translation::append(&job.dir, job.source_file, job.to, source, &answer)
        .map_err(|e| format!("Cannot save the translation: {e}"))?;
    Ok(answer)
}

type Emit = dyn Fn(TranslationEvent) + Send + Sync;

pub struct Translations {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    emit: Arc<Emit>,
}

impl Translations {
    pub fn new(app: AppHandle) -> Self {
        let emitter = app.clone();
        let emit: Arc<Emit> = Arc::new(move |e: TranslationEvent| {
            if let Err(err) = emitter.emit_to(windows::LIVE, "meeting:translation", e) {
                log::warn!("meeting:translation: {err}");
            }
        });
        let this = Translations {
            queue: Default::default(),
            emit: emit.clone(),
        };
        let queue = this.queue.clone();
        std::thread::spawn(move || work(&app, &queue, &*emit));
        this
    }

    /// Queues a line (at the front for a click); a line already queued is
    /// left where it is.
    pub fn ask(&self, job: Job, front: bool) {
        let (lock, wake) = &*self.queue;
        let Ok(mut q) = lock.lock() else { return };
        let event = job.event("queued");
        if q.push(job, front) {
            (self.emit)(event);
            wake.notify_one();
        }
    }

    /// Drops the waiting lines of a transcript file (it is being replaced).
    pub fn forget(&self, dir: &Path, source_file: &str) {
        if let Ok(mut q) = self.queue.0.lock() {
            q.drop_folder(dir, source_file);
        }
    }

    /// Auto stopped: the lines it queued are not sent.
    pub fn drop_auto(&self) {
        if let Ok(mut q) = self.queue.0.lock() {
            q.drop_auto();
        }
    }

    /// Auto now serves this transcript: drops its lines queued for others.
    pub fn keep_auto(&self, dir: &Path, source_file: &str) {
        if let Ok(mut q) = self.queue.0.lock() {
            q.keep_auto(dir, source_file);
        }
    }

    /// Auto asks nothing while `key` is the one that was missing or refused.
    pub fn auto_paused(&self, key: &str) -> bool {
        self.queue
            .0
            .lock()
            .map(|q| q.auto_paused(key))
            .unwrap_or(false)
    }

    /// Lines whose last translation failed, left to Retry.
    pub fn failed_lines(&self, dir: &Path, source_file: &str, to: Lang) -> Vec<u64> {
        self.queue
            .0
            .lock()
            .map(|q| q.failed_lines(dir, source_file, to))
            .unwrap_or_default()
    }

    /// The meeting folder `from` is now `to`.
    pub fn moved(&self, from: &Path, to: &Path) {
        if let Ok(mut q) = self.queue.0.lock() {
            q.moved(from, to);
        }
    }

    /// Lines of a transcript file waiting or being translated into `to`.
    pub fn pending(&self, dir: &Path, source_file: &str, to: Lang) -> Vec<u64> {
        self.queue
            .0
            .lock()
            .map(|q| q.pending(dir, source_file, to))
            .unwrap_or_default()
    }
}

fn work(app: &AppHandle, queue: &(Mutex<Queue>, Condvar), emit: &Emit) {
    let (lock, wake) = queue;
    loop {
        let job = {
            let Ok(mut q) = lock.lock() else { return };
            loop {
                if let Some(job) = q.next() {
                    break job;
                }
                q = match wake.wait(q) {
                    Ok(q) => q,
                    Err(_) => return,
                };
            }
        };
        let settings = app.state::<AppState>().settings();
        let key = settings.api_key.trim().to_string();
        let started = Instant::now();
        let outcome = if key.is_empty() {
            Err(NO_KEY.to_string())
        } else {
            match app.state::<AppState>().client_for(&key) {
                Ok(client) => tauri::async_runtime::block_on(translate_one(
                    &job,
                    &settings.prompts.meeting,
                    Some(client),
                )),
                Err(e) => Err(describe_error(e)),
            }
        };
        // The folder moved while the answer was on its way (a name saved on
        // Stop): the answer was not saved; ask again under the new path.
        if outcome.as_ref().is_err_and(|e| e.as_str() == CHANGED)
            && let Ok(mut q) = lock.lock()
            && let Some(now) = q.running.clone().filter(|r| r.dir != job.dir)
        {
            q.done(&now);
            q.push(now, true);
            continue;
        }
        let mut event = job.event("done");
        match outcome {
            Ok(text) => {
                log::info!(
                    "translation {} {} n={}: done in {} ms",
                    event.folder,
                    event.source,
                    job.n,
                    started.elapsed().as_millis()
                );
                event.text = Some(text);
                if let Ok(mut q) = lock.lock() {
                    q.succeeded();
                }
            }
            Err(e) => {
                log::warn!(
                    "translation {} {} n={}: failed: {e}",
                    event.folder,
                    event.source,
                    job.n
                );
                if let Ok(mut q) = lock.lock() {
                    q.failed(&job, &e, &key);
                }
                event.state = "error";
                event.error = Some(e);
            }
        }
        if let Ok(mut q) = lock.lock() {
            q.done(&job);
        }
        emit(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::live::journal;
    use crate::meeting::protocol::Track;
    use hutarka_llm::Effort;
    use std::io::Write;
    use wiremock::matchers::{body_string_contains, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn job(dir: &str, source_file: &'static str, n: u64) -> Job {
        Job {
            dir: PathBuf::from(dir),
            source_file,
            to: Lang::Ru,
            n,
        }
    }

    #[test]
    fn a_rename_takes_the_running_line_along() {
        let mut q = Queue::default();
        q.push(job("/m/a", "live.jsonl", 1), true);
        q.push(job("/m/a", "live.jsonl", 2), false);
        assert!(q.next().is_some());
        q.moved(Path::new("/m/a"), Path::new("/m/a_Sync"));
        assert_eq!(q.running, Some(job("/m/a_Sync", "live.jsonl", 1)));
        assert_eq!(q.waiting.front(), Some(&job("/m/a_Sync", "live.jsonl", 2)));
    }

    fn prompt() -> PromptSpec {
        PromptSpec {
            system: "Translate into {to}.".into(),
            model: "claude-haiku-5-5".into(),
            effort: Effort::Low,
        }
    }

    fn write_lines(dir: &Path) {
        let mut f = std::fs::File::create(dir.join("live.jsonl")).expect("file");
        for (n, track, text) in [
            (1, Track::Them, "hello there"),
            (2, Track::Me, "hi"),
            (3, Track::Them, "we will ship it"),
        ] {
            let l = journal::line(n, track, n * 1000, n * 1000 + 900, text);
            writeln!(f, "{}", serde_json::to_string(&l).expect("json")).expect("write");
        }
    }

    fn lines_of(dir: &Path) -> Vec<crate::meeting::live::journal::Line> {
        crate::meeting::live::journal::read_file(dir, "live.jsonl").expect("lines")
    }

    #[test]
    fn only_the_tagged_translation_is_kept() {
        assert_eq!(answer_text(" <translation>Привет</translation> "), "Привет");
        assert_eq!(
            answer_text(
                "<translation>Ра</translation>\nHmm, not right. Cleaner:\n<translation>Ра, очень «ра»</translation>"
            ),
            "Ра, очень «ра»"
        );
        assert_eq!(
            answer_text(
                "that video\n\nWait, I must output:\n\n<translation>то видео</translation>"
            ),
            "то видео"
        );
        assert_eq!(answer_text("<translation>\nнезакрытый"), "незакрытый");
        // A prompt edited to drop the tag: the whole answer.
        assert_eq!(answer_text("  просто текст \n"), "просто текст");
    }

    #[test]
    fn queued_line_is_not_queued_twice() {
        let mut q = Queue::default();
        let j1 = job("/a", "live.jsonl", 1);
        assert!(q.push(j1.clone(), false));
        assert!(!q.push(j1.clone(), false));
        assert_eq!(q.next(), Some(j1.clone()));
        assert!(!q.push(j1.clone(), false));
        assert_eq!(q.pending(Path::new("/a"), "live.jsonl", Lang::Ru), vec![1]);
        q.done(&j1);
        assert!(q.push(j1, false));
    }

    #[test]
    fn same_line_into_another_language_is_its_own_job() {
        let mut q = Queue::default();
        let ru = job("/a", "live.jsonl", 1);
        let de = Job {
            to: Lang::De,
            ..ru.clone()
        };
        assert!(q.push(ru, false));
        assert!(q.push(de, false));
        assert_eq!(q.pending(Path::new("/a"), "live.jsonl", Lang::De), vec![1]);
    }

    #[test]
    fn manual_translate_goes_first() {
        let mut q = Queue::default();
        let (j1, j2, j3) = (
            job("/a", "live.jsonl", 1),
            job("/a", "live.jsonl", 2),
            job("/a", "live.jsonl", 3),
        );
        q.push(j1.clone(), false);
        q.push(j2.clone(), false);
        q.push(j3.clone(), true);
        assert_eq!(q.next(), Some(j3));
        assert_eq!(q.next(), Some(j1));
        assert_eq!(q.next(), Some(j2));
        assert_eq!(q.next(), None);
    }

    #[test]
    fn forgetting_a_folder_drops_its_queued_lines() {
        let mut q = Queue::default();
        q.push(job("/a", "live.jsonl", 1), false);
        q.push(job("/a", "transcript.jsonl", 2), false);
        q.push(job("/b", "transcript.jsonl", 3), false);
        q.drop_folder(Path::new("/a"), "transcript.jsonl");
        assert_eq!(q.pending(Path::new("/a"), "live.jsonl", Lang::Ru), vec![1]);
        assert!(
            q.pending(Path::new("/a"), "transcript.jsonl", Lang::Ru)
                .is_empty()
        );
        assert_eq!(
            q.pending(Path::new("/b"), "transcript.jsonl", Lang::Ru),
            vec![3]
        );
    }

    #[test]
    fn stopping_auto_drops_only_the_lines_auto_queued() {
        let mut q = Queue::default();
        q.push(job("/a", "live.jsonl", 1), false);
        q.push(job("/a", "live.jsonl", 2), true);
        q.push(job("/a", "live.jsonl", 3), false);
        // A click on a line Auto queued makes it the author's.
        assert!(!q.push(job("/a", "live.jsonl", 3), true));
        q.drop_auto();
        assert_eq!(q.next(), Some(job("/a", "live.jsonl", 3)));
        assert_eq!(q.next(), Some(job("/a", "live.jsonl", 2)));
        assert_eq!(q.next(), None);
    }

    #[test]
    fn auto_for_another_transcript_drops_the_lines_auto_queued_elsewhere() {
        let mut q = Queue::default();
        q.push(job("/a", "live.jsonl", 1), false);
        q.push(job("/a", "live.jsonl", 2), true);
        q.push(job("/a", "transcript.jsonl", 3), false);
        q.push(job("/b", "live.jsonl", 4), false);
        // The window now shows /b's live lines.
        q.keep_auto(Path::new("/b"), "live.jsonl");
        assert_eq!(q.next(), Some(job("/a", "live.jsonl", 2)));
        assert_eq!(q.next(), Some(job("/b", "live.jsonl", 4)));
        assert_eq!(q.next(), None);
    }

    #[test]
    fn auto_leaves_failed_lines_to_retry_and_waits_after_a_key_error() {
        let mut q = Queue::default();
        let (j1, j2) = (job("/a", "live.jsonl", 1), job("/a", "live.jsonl", 2));
        q.failed(&j1, "API error 429: slow down", "key");
        assert_eq!(
            q.failed_lines(Path::new("/a"), "live.jsonl", Lang::Ru),
            vec![1]
        );
        assert!(!q.auto_paused("key"));
        // Retry by hand clears it.
        q.push(j1.clone(), true);
        assert!(
            q.failed_lines(Path::new("/a"), "live.jsonl", Lang::Ru)
                .is_empty()
        );
        q.failed(&j2, crate::llm_text::KEY_REFUSED, "key");
        assert!(q.auto_paused("key"));
        assert!(
            q.failed_lines(Path::new("/a"), "live.jsonl", Lang::Ru)
                .is_empty()
        );
        assert!(!q.auto_paused("new key"));
        q.failed(&j2, NO_KEY, "");
        assert!(q.auto_paused(""));
        q.succeeded();
        assert!(!q.auto_paused(""));
    }

    #[test]
    fn waiting_lines_follow_a_renamed_folder() {
        let mut q = Queue::default();
        q.push(job("/m/a", "live.jsonl", 1), false);
        q.push(job("/m/b", "live.jsonl", 2), false);
        q.moved(Path::new("/m/a"), Path::new("/m/a_Sync"));
        assert_eq!(
            q.pending(Path::new("/m/a_Sync"), "live.jsonl", Lang::Ru),
            vec![1]
        );
        assert!(
            q.pending(Path::new("/m/a"), "live.jsonl", Lang::Ru)
                .is_empty()
        );
        assert_eq!(
            q.pending(Path::new("/m/b"), "live.jsonl", Lang::Ru),
            vec![2]
        );
    }

    #[tokio::test]
    async fn no_key_fails_without_a_request() {
        let d = tempfile::tempdir().expect("dir");
        write_lines(d.path());
        let j = Job {
            dir: d.path().to_owned(),
            source_file: "live.jsonl",
            to: Lang::Ru,
            n: 3,
        };
        assert_eq!(
            translate_one(&j, &prompt(), None).await,
            Err(NO_KEY.to_string())
        );
        assert!(!d.path().join("live.ru.jsonl").exists());
    }

    #[tokio::test]
    async fn answer_is_saved_next_to_its_source() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(body_string_contains("<line>\\nwe will ship it\\n</line>"))
            .and(body_string_contains("Translate into Russian."))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "content": [{"type": "text", "text": "<translation>Мы выпустим это</translation>"}],
                "stop_reason": "end_turn"
            })))
            .expect(1)
            .mount(&server)
            .await;
        let d = tempfile::tempdir().expect("dir");
        write_lines(d.path());
        let j = Job {
            dir: d.path().to_owned(),
            source_file: "live.jsonl",
            to: Lang::Ru,
            n: 3,
        };
        let client = Client::new("k".into(), server.uri()).expect("client");
        assert_eq!(
            translate_one(&j, &prompt(), Some(client)).await,
            Ok("Мы выпустим это".to_string())
        );
        let saved =
            translation::read(d.path(), "live.jsonl", Lang::Ru, &lines_of(d.path())).expect("read");
        assert_eq!(saved.get(&3).map(String::as_str), Some("Мы выпустим это"));
    }

    fn reply(text: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "content": [{"type": "text", "text": format!("<translation>{text}</translation>")}],
            "stop_reason": "end_turn"
        }))
    }

    fn job_3(dir: &Path) -> Job {
        Job {
            dir: dir.to_owned(),
            source_file: "live.jsonl",
            to: Lang::Ru,
            n: 3,
        }
    }

    #[tokio::test]
    async fn an_answer_that_repeats_the_line_is_asked_again() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(reply("We will ship it."))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(reply("Мы выпустим это"))
            .expect(1)
            .mount(&server)
            .await;
        let d = tempfile::tempdir().expect("dir");
        write_lines(d.path());
        let client = Client::new("k".into(), server.uri()).expect("client");
        assert_eq!(
            translate_one(&job_3(d.path()), &prompt(), Some(client)).await,
            Ok("Мы выпустим это".to_string())
        );
    }

    #[tokio::test]
    async fn a_line_with_a_voice_label_is_translated_and_shown() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(reply("Мы выпустим это"))
            .mount(&server)
            .await;
        let d = tempfile::tempdir().expect("dir");
        write_lines(d.path());
        // Find voices was run: the window's lines now carry voice labels that
        // the journal's lines do not.
        let span = |start_ms, end_ms, voice| hutarka_speech::VoiceSpan {
            start_ms,
            end_ms,
            voice,
        };
        crate::meeting::voices::write(
            d.path(),
            &[
                span(0, 2000, 1),
                span(2000, 70_000, 2),
                span(70_000, 140_000, 1),
            ],
        )
        .expect("voices");
        let raw = lines_of(d.path());
        let labeled = crate::meeting::voices::read_lines(d.path(), "live.jsonl").expect("lines");
        assert_ne!(raw[2].speaker, labeled[2].speaker, "the test needs a label");
        let client = Client::new("k".into(), server.uri()).expect("client");
        assert_eq!(
            translate_one(&job_3(d.path()), &prompt(), Some(client)).await,
            Ok("Мы выпустим это".to_string())
        );
        // The window reads rows against the journal's lines.
        let shown = translation::read(d.path(), "live.jsonl", Lang::Ru, &raw).expect("read");
        assert_eq!(shown.get(&3).map(String::as_str), Some("Мы выпустим это"));
    }

    #[tokio::test]
    async fn an_answer_for_a_replaced_transcript_is_not_saved() {
        let server = MockServer::start().await;
        let d = tempfile::tempdir().expect("dir");
        write_lines(d.path());
        let dir = d.path().to_owned();
        // Transcribing once more replaces the file while the request is out.
        Mock::given(method("POST"))
            .respond_with(move |_: &wiremock::Request| {
                let l = journal::line(3, Track::Them, 3000, 3900, "a different line");
                std::fs::write(
                    dir.join("live.jsonl"),
                    format!("{}\n", serde_json::to_string(&l).expect("json")),
                )
                .expect("rewrite");
                reply("Мы выпустим это")
            })
            .mount(&server)
            .await;
        let client = Client::new("k".into(), server.uri()).expect("client");
        assert_eq!(
            translate_one(&job_3(d.path()), &prompt(), Some(client)).await,
            Err(CHANGED.to_string())
        );
        assert!(!d.path().join("live.ru.jsonl").exists());
    }

    #[tokio::test]
    async fn a_line_repeated_twice_is_kept_as_is() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(reply("we will ship it"))
            .expect(2)
            .mount(&server)
            .await;
        let d = tempfile::tempdir().expect("dir");
        write_lines(d.path());
        let client = Client::new("k".into(), server.uri()).expect("client");
        assert_eq!(
            translate_one(&job_3(d.path()), &prompt(), Some(client)).await,
            Ok("we will ship it".to_string())
        );
        let saved =
            translation::read(d.path(), "live.jsonl", Lang::Ru, &lines_of(d.path())).expect("read");
        assert_eq!(saved.get(&3).map(String::as_str), Some("we will ship it"));
    }

    #[tokio::test]
    async fn a_line_that_is_gone_is_an_error() {
        let d = tempfile::tempdir().expect("dir");
        write_lines(d.path());
        let j = Job {
            dir: d.path().to_owned(),
            source_file: "live.jsonl",
            to: Lang::Ru,
            n: 9,
        };
        let client = Client::new("k".into(), "http://127.0.0.1:9".into()).expect("client");
        assert_eq!(
            translate_one(&j, &prompt(), Some(client)).await,
            Err("Line not found".to_string())
        );
    }
}
