//! From YouTube link…: a video's audio, downloaded with `yt-dlp`, becomes
//! a meeting folder holding only `them.m4a`.

use std::path::{Path, PathBuf};

/// The link, trimmed and with a scheme, when it names one YouTube video
/// (`watch?v=`, `youtu.be/`, `shorts/`, `live/`); playlists, channels and
/// other sites give `None`. Extra parameters (`&t=`, `&list=`) stay: yt-dlp
/// is told to take the one video.
pub fn video_url(input: &str) -> Option<String> {
    let link = input.trim();
    let rest = link
        .strip_prefix("https://")
        .or_else(|| link.strip_prefix("http://"))
        .unwrap_or(link);
    let (host, path) = rest.split_once('/')?;
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let path = path.split('#').next().unwrap_or_default();
    let host = host.to_ascii_lowercase();
    let host = ["www.", "m.", "music."]
        .iter()
        .find_map(|p| host.strip_prefix(p))
        .unwrap_or(&host);
    let id = |s: &str| !s.is_empty() && !s.contains('/');
    let one_video = match host {
        "youtu.be" => id(path),
        "youtube.com" => {
            if path == "watch" {
                query
                    .split('&')
                    .any(|kv| kv.strip_prefix("v=").is_some_and(|v| !v.is_empty()))
            } else {
                path.strip_prefix("shorts/")
                    .or_else(|| path.strip_prefix("live/"))
                    .is_some_and(id)
            }
        }
        _ => false,
    };
    one_video.then(|| {
        if rest.len() == link.len() {
            format!("https://{link}")
        } else {
            link.to_owned()
        }
    })
}

/// The first of `candidates` that exists.
pub fn find_ytdlp(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| p.is_file()).cloned()
}

/// Where Homebrew and pip put `yt-dlp`: an app started from Finder has no
/// shell PATH to search.
pub fn default_candidates() -> Vec<PathBuf> {
    let mut list = vec![
        PathBuf::from("/opt/homebrew/bin/yt-dlp"),
        PathBuf::from("/usr/local/bin/yt-dlp"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        list.push(PathBuf::from(home).join(".local/bin/yt-dlp"));
    }
    list
}

/// The audio of one video as `out_dir/them.m4a`: the m4a audio-only format
/// when there is one (no conversion), else the best audio turned into m4a
/// by ffmpeg. The title comes before the download as `TITLE …`, progress as
/// `PROGRESS 42.5%` lines.
pub fn args(url: &str, out_dir: &Path) -> Vec<String> {
    let out = out_dir.join("them.%(ext)s");
    [
        "--no-playlist",
        "--newline",
        "--no-warnings",
        "-f",
        "ba[ext=m4a]/ba",
        "-x",
        "--audio-format",
        "m4a",
        "-o",
        &out.to_string_lossy(),
        "-O",
        "before_dl:TITLE %(title)s",
        "--progress",
        "--progress-template",
        "download:PROGRESS %(progress._percent_str)s",
        url,
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

/// What a line of yt-dlp's output says.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Title(String),
    Progress(f32),
    Error(String),
}

pub fn parse_line(line: &str) -> Option<Event> {
    let line = line.trim_end();
    if let Some(title) = line.strip_prefix("TITLE ") {
        return Some(Event::Title(title.trim().to_owned()));
    }
    if let Some(p) = line.strip_prefix("PROGRESS") {
        return p
            .trim()
            .trim_end_matches('%')
            .parse()
            .ok()
            .map(Event::Progress);
    }
    line.strip_prefix("ERROR:")
        .map(|e| Event::Error(e.trim().to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_single_video_links() {
        for link in [
            "https://www.youtube.com/watch?v=abc&t=120s",
            "https://www.youtube.com/watch?v=abc&list=PL1&index=3",
            " https://youtu.be/abc?si=z ",
            "https://youtube.com/shorts/abc",
            "https://www.youtube.com/live/abc?feature=share",
            "https://m.youtube.com/watch?v=abc",
            "https://music.youtube.com/watch?v=abc",
            "youtube.com/watch?v=abc",
        ] {
            assert!(video_url(link).is_some(), "{link}");
        }
        assert_eq!(
            video_url(" https://youtu.be/abc?si=z ").as_deref(),
            Some("https://youtu.be/abc?si=z")
        );
    }

    #[test]
    fn refuses_other_links() {
        for link in [
            "https://www.youtube.com/playlist?list=PL1",
            "https://www.youtube.com/@channel",
            "https://www.youtube.com/watch?list=PL1",
            "https://youtu.be/",
            "https://vimeo.com/1",
            "https://notyoutube.com/watch?v=abc",
            "",
            "hello",
        ] {
            assert_eq!(video_url(link), None, "{link}");
        }
    }

    #[test]
    fn parses_title_progress_error() {
        assert_eq!(
            parse_line("TITLE Lecture: one"),
            Some(Event::Title("Lecture: one".into()))
        );
        assert_eq!(parse_line("PROGRESS  42.5%"), Some(Event::Progress(42.5)));
        assert_eq!(parse_line("PROGRESS N/A"), None);
        assert_eq!(
            parse_line("ERROR: [youtube] abc: Private video"),
            Some(Event::Error("[youtube] abc: Private video".into()))
        );
        assert_eq!(parse_line("[youtube] Extracting URL"), None);
    }

    #[test]
    fn finds_first_existing_ytdlp() {
        let d = tempfile::tempdir().unwrap();
        let first = d.path().join("a");
        let second = d.path().join("b");
        assert_eq!(find_ytdlp(&[first.clone(), second.clone()]), None);
        std::fs::write(&second, "").unwrap();
        assert_eq!(find_ytdlp(&[first, second.clone()]), Some(second));
    }

    #[test]
    fn args_keep_one_video_and_output() {
        let args = args("https://youtu.be/abc", Path::new("/tmp/x"));
        assert!(args.iter().any(|a| a == "--no-playlist"));
        let o = args.iter().position(|a| a == "-o").unwrap();
        assert_eq!(args[o + 1], "/tmp/x/them.%(ext)s");
        assert_eq!(
            args.last().map(String::as_str),
            Some("https://youtu.be/abc")
        );
    }
}
