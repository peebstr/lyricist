mod align;
mod audio;
mod draft;
mod edit_page;
mod editor;
mod hear;
mod jobs;
mod library;
mod look;
mod lyrics;
mod mecab;
mod models;
mod models_page;
mod player;
mod side_pages;
mod songs_page;
mod text;
mod window;

use std::{fs, path::PathBuf, process::ExitCode, time::Instant};

use anyhow::{Context, Result, bail, ensure};

const HELP: &str = "Makes timed lyrics for songs, and lets you correct them by eye and ear.

lyricist                      open the window
lyricist edit SONG            open the window with this song
lyricist SONG [options]       make timed lyrics without a window

  --lyrics FILE   text or .lrc file to use instead of looking lyrics up
  --lang CODE     language, such as en, ko or ja (default: detect)
  --from-audio    ignore existing lyrics and write them from the audio
  --offline       do not ask LRCLIB
  --lrc           save an .lrc file next to the song
  --tag           write the lyrics into the song, after making a .bak copy";

fn clock(t: f64) -> String {
    format!("{}:{:02}", t as u64 / 60, t as u64 % 60)
}

fn make(args: Vec<String>) -> Result<()> {
    let (mut song, mut options, mut beside, mut tag) = (None, draft::Options::default(), false, false);
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        let mut value = || args.next().with_context(|| format!("{a} needs a value"));
        match a.as_str() {
            "--lyrics" => options.text = Some({ let f = value()?; fs::read_to_string(&f).with_context(|| f)? }),
            "--lang" => options.lang = Some(value()?),
            "--from-audio" => options.from_audio = true,
            "--offline" => options.offline = true,
            "--lrc" => beside = true,
            "--tag" => tag = true,
            _ if a.starts_with("--") => bail!("Unknown option {a}\n\n{HELP}"),
            _ => ensure!(song.replace(PathBuf::from(&a)).is_none(), "One song at a time, please"),
        }
    }
    let song = song.context(HELP)?;
    ensure!(song.is_file(), "No such file: {}", song.display());
    if beside || tag {
        let edits = audio::data().join("projects").join(audio::hash(&song)?).join("edits.json");
        ensure!(!edits.exists(), "This song has edits. Save them from: lyricist edit SONG. To drop them, delete {}", edits.display());
    }
    let began = Instant::now();
    let (project, folder) = draft::draft(&song, &options, &|s| eprintln!("{s}"))?;
    let lines: Vec<editor::Line> = project.lines.iter().map(editor::Line::from).collect();
    ensure!(!lines.is_empty(), "No singing was found.");
    let count = |level| lines.iter().filter(|l| l.level == level).count();
    println!("\n{} lines ({}), {}: {} green, {} yellow, {} red. Took {:.0} s.", lines.len(), project.language, project.source, count("green"), count("yellow"), count("red"), began.elapsed().as_secs_f64());
    project.notes.iter().for_each(|n| println!("{n}"));
    for l in lines.iter().filter(|l| !l.reasons.is_empty()) {
        println!("  {:>5}  {:7}{}", clock(l.begin()), l.level, l.text.chars().take(60).collect::<String>());
        l.reasons.iter().for_each(|r| println!("{:16}{r}", ""));
    }
    for m in &project.missing {
        println!("  {:>5}  missing words are sung here until {}: {}", clock(m.start), clock(m.end), m.text.chars().take(80).collect::<String>());
    }
    let text = draft::lrc(project.lines.iter().map(|l| (l.highlights.iter().map(|h| (h.0, h.1.as_str())).collect(), l.end)));
    if beside {
        println!("{}", editor::write_beside(&song, &folder, &text)?);
    }
    if tag {
        println!("{}", editor::write_to_song(&song, &text)?);
    }
    if !beside && !tag {
        println!("\nNothing was written to the song. To check it: lyricist edit SONG");
    }
    Ok(())
}

fn show(song: Option<&String>) -> Result<()> {
    let song = song.map(PathBuf::from);
    if let Some(s) = &song {
        ensure!(s.is_file(), "No such file: {}", s.display());
    }
    ensure!(window::run(song.as_deref()) == gtk::glib::ExitCode::SUCCESS, "The window could not be opened.");
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.first().map(String::as_str) {
        None => show(None),
        Some("edit") => show(args.get(1)),
        Some("-h" | "--help") => { println!("{HELP}"); Ok(()) }
        _ => make(args),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => { eprintln!("{e:#}"); ExitCode::FAILURE }
    }
}
