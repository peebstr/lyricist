use std::{collections::HashMap, fs, path::{Path, PathBuf}, sync::Mutex, time::UNIX_EPOCH};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::{audio::{self, data, replace}, draft::Project, editor, re, text::has};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lyrics {
    None,
    Plain,
    Lines,
    Words,
}

impl Lyrics {
    fn of(text: &str) -> Self {
        if text.trim().is_empty() {
            Self::None
        } else if has(re!(r"<\d+:\d+(\.\d+)?>"), text) {
            Self::Words
        } else if has(re!(r"(?m)^\s*\[\d+:\d+(\.\d+)?\]"), text) {
            Self::Lines
        } else {
            Self::Plain
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub path: PathBuf,
    changed: (u64, u64),
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track: u32,
    pub seconds: f64,
    pub lyrics: Lyrics,
    #[serde(skip)]
    pub work: Option<Work>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Work {
    pub folder: PathBuf,
    pub left: usize,
    pub edited: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Settings {
    music: Vec<PathBuf>,
}

fn settings() -> PathBuf {
    data().join("settings.json")
}

pub fn folders() -> Vec<PathBuf> {
    let own: Settings = fs::read(settings()).ok().and_then(|s| serde_json::from_slice(&s).ok()).unwrap_or_default();
    if own.music.is_empty() { gtk::glib::user_special_dir(gtk::glib::UserDirectory::Music).into_iter().collect() } else { own.music }
}

pub fn set_folder(folder: PathBuf) -> Result<()> {
    fs::create_dir_all(data())?;
    replace(&settings(), &serde_json::to_vec_pretty(&Settings { music: vec![folder] })?)
}

pub fn is_song(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["flac", "mp3", "opus", "ogg", "m4a", "aac", "wav", "aiff", "wv", "ape"].contains(&e.to_lowercase().as_str())) && path.is_file()
}

fn songs_in(folder: &Path, out: &mut Vec<PathBuf>) {
    for f in fs::read_dir(folder).into_iter().flatten().flatten() {
        let (path, Ok(kind)) = (f.path(), f.file_type()) else { continue };
        if f.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if kind.is_dir() {
            songs_in(&path, out);
        } else if is_song(&path) {
            out.push(path);
        }
    }
}

fn read(path: PathBuf, changed: (u64, u64)) -> Entry {
    let tags = audio::tags(&path).unwrap_or_default();
    let title = if tags.title.is_empty() { path.file_stem().unwrap_or_default().to_string_lossy().into_owned() } else { tags.title };
    Entry { path, changed, title, artist: tags.artist, album: tags.album, track: tags.track, seconds: tags.seconds, lyrics: Lyrics::of(&tags.lyrics), work: None }
}

fn work() -> HashMap<PathBuf, Work> {
    fs::read_dir(data().join("projects")).into_iter().flatten().flatten().filter_map(|f| {
        let project = Project::load(&f.path()).ok()?;
        let (left, edited) = editor::left_to_check(&f.path(), &project);
        Some((project.song, Work { folder: f.path(), left, edited }))
    }).collect()
}

pub fn scan(folders: &[PathBuf]) -> Vec<Entry> {
    let cache = data().join("library.json");
    let known: HashMap<PathBuf, Entry> = fs::read(&cache).ok().and_then(|s| serde_json::from_slice::<Vec<Entry>>(&s).ok()).unwrap_or_default().into_iter().map(|e| (e.path.clone(), e)).collect();
    let mut paths = vec![];
    folders.iter().for_each(|f| songs_in(f, &mut paths));
    paths.sort();
    paths.dedup();
    let queue = Mutex::new(paths.into_iter());
    let found = Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| loop {
                let Some(path) = queue.lock().unwrap().next() else { break };
                let Ok(info) = path.metadata() else { continue };
                let changed = (info.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64), info.len());
                let entry = known.get(&path).filter(|e| e.changed == changed).cloned().unwrap_or_else(|| read(path, changed));
                found.lock().unwrap().push(entry);
            });
        }
    });
    let mut found = found.into_inner().unwrap();
    let key = |e: &Entry| (e.artist.to_lowercase(), e.album.to_lowercase(), e.track, e.path.clone());
    found.sort_by_cached_key(key);
    if let Err(e) = serde_json::to_vec(&found).map_err(Into::into).and_then(|s| replace(&cache, &s)) {
        eprintln!("The song list was not kept for next time: {e}");
    }
    let mut work = work();
    for e in &mut found {
        e.work = fs::canonicalize(&e.path).ok().and_then(|p| work.remove(&p));
    }
    found
}

impl Entry {
    pub fn matches(&self, search: &str) -> bool {
        let all = format!("{} {} {}", self.title, self.artist, self.album).to_lowercase();
        search.to_lowercase().split_whitespace().all(|w| all.contains(w))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_kinds_of_lyrics_apart() {
        assert_eq!(Lyrics::of(" \n"), Lyrics::None);
        assert_eq!(Lyrics::of("I <3 you"), Lyrics::Plain);
        assert_eq!(Lyrics::of("[ar:X]\n[00:01.00] Hello"), Lyrics::Lines);
        assert_eq!(Lyrics::of("[00:01.00]<00:01.00>Hel<00:01.20>lo"), Lyrics::Words);
    }
}
