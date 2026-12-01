use hutarka_speech::{Dictionary, EXAMPLE};
use serde::Serialize;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use tauri::{AppHandle, Manager, State};

pub struct DictionaryFile {
    path: PathBuf,
    cache: Mutex<Cache>,
}

#[derive(Default)]
struct Cache {
    version: Option<FileVersion>,
    dictionary: Arc<Dictionary>,
    errors: Vec<String>,
}

#[derive(PartialEq, Eq)]
enum FileVersion {
    Missing,
    Unreadable(String),
    Present {
        modified: Option<SystemTime>,
        inode: u64,
        size: u64,
        changed: (i64, i64),
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryStatus {
    pub exists: bool,
    pub entries: usize,
    pub errors: Vec<String>,
}

impl DictionaryFile {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            cache: Mutex::default(),
        }
    }

    pub fn current(&self) -> Arc<Dictionary> {
        self.read(|cache| cache.dictionary.clone())
    }

    pub fn status(&self) -> DictionaryStatus {
        self.read(|cache| DictionaryStatus {
            exists: matches!(cache.version, Some(FileVersion::Present { .. })),
            entries: cache.dictionary.len(),
            errors: cache.errors.clone(),
        })
    }

    fn read<T>(&self, read_cache: impl FnOnce(&Cache) -> T) -> T {
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        let version = match fs::metadata(&self.path) {
            Ok(meta) if meta.is_file() => FileVersion::Present {
                modified: meta.modified().ok(),
                inode: meta.ino(),
                size: meta.len(),
                changed: (meta.ctime(), meta.ctime_nsec()),
            },
            Ok(_) => FileVersion::Unreadable("Dictionary path is not a file".into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => FileVersion::Missing,
            Err(e) => FileVersion::Unreadable(format!("Cannot access dictionary: {e}")),
        };
        if cache.version.as_ref() != Some(&version) {
            let (dictionary, errors) = match &version {
                FileVersion::Present { .. } => match fs::read_to_string(&self.path) {
                    Ok(text) => Dictionary::parse(&text),
                    Err(e) => (
                        Dictionary::default(),
                        vec![format!("Cannot read dictionary: {e}")],
                    ),
                },
                FileVersion::Unreadable(error) => (Dictionary::default(), vec![error.clone()]),
                FileVersion::Missing => (Dictionary::default(), Vec::new()),
            };
            for error in &errors {
                log::warn!("dictionary: {error}");
            }
            *cache = Cache {
                version: Some(version),
                dictionary: Arc::new(dictionary),
                errors,
            };
        }
        read_cache(&cache)
    }

    fn ensure_file(&self) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.path)
        {
            Ok(mut file) => file.write_all(EXAMPLE.as_bytes()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && self.path.is_file() => Ok(()),
            Err(e) => Err(e),
        }
    }

    fn create(&self) -> io::Result<()> {
        let _cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        self.ensure_file()
    }

    fn add(&self, heard: &str) -> io::Result<()> {
        let heard = hutarka_speech::literal_variant(heard).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Select a word or phrase without internal punctuation",
            )
        })?;
        let _cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        self.ensure_file()?;
        // One click on an already listed phrase just opens the file.
        if hutarka_speech::mentions(&fs::read_to_string(&self.path)?, &heard) {
            return Ok(());
        }
        OpenOptions::new()
            .append(true)
            .open(&self.path)?
            .write_all(format!("\n{heard} → \n").as_bytes())
    }

    fn open_editor(&self) -> Result<(), String> {
        if !self.path.is_file() {
            return Err(format!("{} is not a file", self.path.display()));
        }
        let status = Command::new("/usr/bin/open")
            .arg("-t")
            .arg(&self.path)
            .status()
            .map_err(|e| format!("Cannot open {}: {e}", self.path.display()))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!(
                "Cannot open {} in the text editor",
                self.path.display()
            ))
        }
    }
}

#[tauri::command]
pub fn dictionary_status(file: State<'_, Arc<DictionaryFile>>) -> DictionaryStatus {
    file.status()
}

/// `open` and the file work run off the main thread: a sync command would
/// freeze the windows while the editor starts.
#[tauri::command]
pub async fn dictionary_open(file: State<'_, Arc<DictionaryFile>>) -> Result<(), String> {
    let file = file.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        file.create()
            .map_err(|e| format!("Cannot create {}: {e}", file.path.display()))?;
        file.open_editor()
    })
    .await
    .map_err(|e| e.to_string())?
}

/// The menu bar item: the same as the Settings button, with the error in the log.
pub fn open_from_menu(app: &AppHandle) {
    let file = app.state::<Arc<DictionaryFile>>().inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let opened = file
            .create()
            .map_err(|e| format!("Cannot create {}: {e}", file.path.display()))
            .and_then(|()| file.open_editor());
        if let Err(e) = opened {
            log::error!("dictionary: {e}");
        }
    });
}

#[tauri::command]
pub async fn dictionary_add(
    file: State<'_, Arc<DictionaryFile>>,
    heard: String,
) -> Result<(), String> {
    let file = file.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        file.add(&heard)
            .map_err(|e| format!("Cannot add to {}: {e}", file.path.display()))?;
        file.open_editor()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use hutarka_speech::Segment;
    use std::{
        fs,
        time::{Duration, SystemTime},
    };

    #[test]
    fn file_edits_and_deletion_reach_the_next_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dictionary.txt");
        let file = DictionaryFile::new(path.clone());
        assert!(file.current().is_empty());
        assert!(!file.status().exists);
        fs::write(&path, "пропертиз → properties\n").unwrap();
        assert_eq!(file.current().apply("пропертиз"), "properties");

        let edited = fs::File::create(&path).unwrap();
        (&edited)
            .write_all("пропертиз → properties\nbad\n".as_bytes())
            .unwrap();
        edited
            .set_modified(SystemTime::now() + Duration::from_secs(2))
            .unwrap();
        let status = file.status();
        assert_eq!((status.entries, status.errors.len()), (1, 1));
        assert!(status.exists);
        fs::remove_file(&path).unwrap();
        assert!(file.current().is_empty());
        assert!(file.status().errors.is_empty());
    }

    #[test]
    fn segments_keep_their_times() {
        let d = Dictionary::parse("пропертиз → properties").0;
        let mut s = vec![Segment {
            start_ms: 5,
            end_ms: 9,
            text: "пропертиз.".into(),
        }];
        d.apply_segments(&mut s);
        assert_eq!(
            s,
            [Segment {
                start_ms: 5,
                end_ms: 9,
                text: "properties.".into()
            }]
        );
    }

    #[test]
    fn history_drafts_one_valid_variant() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data/dictionary.txt");
        let file = DictionaryFile::new(path.clone());
        file.add("  «интернал\n статус».  ").unwrap();
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.starts_with(EXAMPLE));
        assert!(contents.ends_with("\nинтернал статус → \n"));
        let (dict, errors) = Dictionary::parse(&contents.replace("→ \n", "→ internal_status\n"));
        assert!(errors.is_empty());
        assert_eq!(dict.apply("интернал статус"), "internal_status");
        assert!(file.add("да, пропертиз").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), contents);
        file.add("Интернал статус").unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), contents);
    }
}
