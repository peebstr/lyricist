use std::{cell::RefCell, fs, os::unix::process::CommandExt, path::{Path, PathBuf}, process::{Command, Output, Stdio}, sync::{Arc, LazyLock, Mutex, atomic::{AtomicBool, Ordering::SeqCst}}, time::SystemTime};

use anyhow::{Context, Result, bail, ensure};
use lofty::{config::{ParseOptions, WriteOptions}, file::{AudioFile, TaggedFileExt}, flac::FlacFile, id3::v2::{Frame, FrameId, Id3v2Tag, Id3v2Version, UnsynchronizedTextFrame}, mp4::{Atom, AtomData, AtomIdent, Ilst, Mp4File}, mpeg::MpegFile, ogg::{OggPictureStorage, OpusFile, VorbisFile, tag::VorbisComments}, picture::Picture, tag::{Accessor, ItemKey}, TextEncoding};

use crate::models::{self, SPLITTER};

pub const RATE: usize = 16000;

pub fn data() -> &'static Path {
    static DATA: LazyLock<PathBuf> = LazyLock::new(|| match std::env::var_os("LYRICIST_DATA") {
        Some(p) => p.into(),
        None => std::env::home_dir().expect("no home folder").join(".local/share/lyricist"),
    });
    &DATA
}

pub fn tied(command: &mut Command) -> &mut Command {
    // Safety: prctl is safe to call between fork and exec.
    unsafe {
        command.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        })
    }
}

#[derive(Default)]
pub struct Task {
    stopped: AtomicBool,
    child: Mutex<Option<u32>>,
}

thread_local!(static TASK: RefCell<Option<Arc<Task>>> = const { RefCell::new(None) });

pub const STOPPED: &str = "Stopped";

impl Task {
    pub fn begin(self: &Arc<Self>) {
        TASK.set(Some(self.clone()));
    }

    pub fn stop(&self) {
        self.stopped.store(true, SeqCst);
        if let Some(id) = *self.child.lock().unwrap() {
            // Safety: the id is cleared as soon as the program has ended.
            unsafe { libc::kill(id as i32, libc::SIGTERM) };
        }
    }
}

pub fn going() -> Result<()> {
    ensure!(!TASK.with_borrow(|t| t.as_ref().is_some_and(|t| t.stopped.load(SeqCst))), STOPPED);
    Ok(())
}

fn finish(command: &mut Command) -> Result<Output> {
    let name = command.get_program().to_string_lossy().into_owned();
    let task = TASK.with_borrow(Clone::clone).unwrap_or_default();
    let child = {
        let mut slot = task.child.lock().unwrap();
        going()?;
        let child = tied(command).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().with_context(|| format!("{name} could not be started. Is it installed?"))?;
        *slot = Some(child.id());
        child
    };
    let out = child.wait_with_output();
    *task.child.lock().unwrap() = None;
    going()?;
    Ok(out?)
}

pub fn run(command: &mut Command) -> Result<Vec<u8>> {
    let name = command.get_program().to_string_lossy().into_owned();
    let out = finish(command)?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        bail!("{name} failed:\n{}", text.chars().skip(text.chars().count().saturating_sub(1000)).collect::<String>());
    }
    Ok(out.stdout)
}

pub fn ffmpeg() -> Command {
    let mut c = Command::new("ffmpeg");
    c.args(["-v", "error", "-nostdin", "-y"]);
    c
}

pub fn samples(raw: &[u8]) -> Vec<f32> {
    raw.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

// ffmpeg would mix in 16 bits without aformat, and that alone changed what the speech models heard.
pub fn load(path: &Path) -> Result<Vec<f32>> {
    Ok(samples(&run(ffmpeg().arg("-i").arg(path).args(["-af", "aformat=fltp,pan=mono|c0=0.5*c0+0.5*c1,aresample=16000:resampler=soxr", "-f", "f32le", "-"]))?))
}

pub fn load_sides(path: &Path, start: f64, length: f64) -> Result<[Vec<f32>; 3]> {
    let both = samples(&run(ffmpeg().args(["-ss", &start.to_string(), "-t", &length.to_string(), "-i"]).arg(path).args(["-af", "aformat=fltp,aresample=16000:resampler=soxr", "-ac", "2", "-f", "f32le", "-"]))?);
    let side = |i: usize| both.iter().skip(i).step_by(2).copied().collect();
    Ok([side(0), side(1), both.as_chunks().0.iter().map(|[l, r]| (l + r) / 2.).collect()])
}

fn hash(path: &Path) -> Result<String> {
    let out = String::from_utf8(run(ffmpeg().arg("-i").arg(path).args(["-map", "0:a:0", "-f", "md5", "-"]))?)?;
    Ok(out.trim().split('=').nth(1).context("ffmpeg gave no hash")?.to_string())
}

pub fn folder(song: &Path) -> Result<PathBuf> {
    Ok(data().join("projects").join(hash(song)?))
}

fn decode(song: &Path, target: &Path) -> Result<()> {
    let part = target.with_extension("part.flac");
    run(ffmpeg().arg("-i").arg(song).args(["-map", "0:a:0", "-map_metadata", "-1", "-ar", "44100", "-ac", "2", "-sample_fmt", "s16"]).arg(&part))?;
    Ok(fs::rename(part, target)?)
}

fn separate(mix: &Path, model: &str, target: &Path) -> Result<()> {
    // The separator is a small third-party binary, so it gets no network and sees only its own files and the song.
    const SANDBOX: &str = "--unshare-all --die-with-parent --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib64 /lib64 --ro-bind /etc/ld.so.cache /etc/ld.so.cache --proc /proc --dev /dev --dev-bind /dev/dri /dev/dri --ro-bind /sys /sys --tmpfs /tmp --setenv LD_LIBRARY_PATH /app";
    let tmp = tempfile::tempdir()?;
    run(ffmpeg().arg("-i").arg(mix).args(["-c:a", "pcm_f32le"]).arg(tmp.path().join("in.wav")))?;
    let out = finish(Command::new("bwrap").args(SANDBOX.split(' '))
        .arg("--ro-bind").arg(data().join("tools/bsroformer")).arg("/app")
        .arg("--ro-bind").arg(data().join("models/separation").join(model)).arg("/model.gguf")
        .arg("--bind").arg(tmp.path()).arg("/work")
        .args(["/app/bs_roformer-cli", "/model.gguf", "/work/in.wav", "/work/out.wav", "--overlap", "2"]))?;
    let said = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    ensure!(out.status.success() && said.contains("Using backend: Vulkan"), "Vocal separation failed:\n{}", said.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"));
    let part = target.with_extension("part.flac");
    run(ffmpeg().arg("-i").arg(tmp.path().join("out.wav")).args(["-sample_fmt", "s16"]).arg(&part))?;
    Ok(fs::rename(part, target)?)
}

pub fn prepare(song: &Path, folder: &Path, say: &dyn Fn(&str)) -> Result<(PathBuf, PathBuf)> {
    fs::create_dir_all(folder)?;
    let (mix, vocals) = (folder.join("mix.flac"), folder.join("vocals.flac"));
    if !mix.exists() {
        say("Reading the song");
        decode(song, &mix)?;
    }
    fs::File::open(&mix)?.set_modified(SystemTime::now())?;
    if !vocals.exists() {
        say("Isolating the voice");
        separate(&mix, "kim-fp16.gguf", &vocals)?;
    }
    Ok((mix, vocals))
}

pub fn lead_voice(folder: &Path, say: &dyn Fn(&str)) -> Result<Option<Vec<f32>>> {
    let lead = folder.join("lead.flac");
    if !lead.exists() {
        if !models::has(SPLITTER) {
            return Ok(None);
        }
        say("Splitting the lead and backing vocals");
        separate(&folder.join("mix.flac"), "karaoke-fp16.gguf", &lead)?;
    }
    load(&lead).map(Some)
}

const KEPT: usize = 2;

pub fn in_use() -> Result<fs::File> {
    fs::create_dir_all(data())?;
    let lock = fs::File::create(data().join("lock"))?;
    lock.lock_shared()?;
    Ok(lock)
}

pub fn tidy() {
    let Ok(lock) = fs::File::create(data().join("lock")) else { return };
    // Whoever holds it tidies up when done.
    if lock.try_lock().is_ok() {
        clear_old(&data().join("projects"));
    }
}

fn clear_old(projects: &Path) {
    let mut songs: Vec<_> = fs::read_dir(projects).into_iter().flatten().flatten().map(|f| f.path()).collect();
    songs.sort_by_cached_key(|f| std::cmp::Reverse(f.join("mix.flac").metadata().and_then(|m| m.modified()).ok()));
    for folder in songs.iter().skip(KEPT) {
        for name in ["mix.flac", "vocals.flac", "heard.json", "heard.f32", "lead.flac", "mix.part.flac", "vocals.part.flac", "lead.part.flac"] {
            let _ = fs::remove_file(folder.join(name));
        }
        // Only works on an empty folder, which is one without lyrics.
        let _ = fs::remove_dir(folder);
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub track: u32,
    pub lyrics: String,
    pub seconds: f64,
}

pub fn tags(path: &Path) -> Result<Tags> {
    // Covers can be several MB each, and nothing here shows them.
    let file = lofty::probe::Probe::open(path)?.options(ParseOptions::new().read_cover_art(false)).guess_file_type()?.read()?;
    let mut out = Tags { seconds: file.properties().duration().as_secs_f64(), ..Default::default() };
    for tag in file.primary_tag().into_iter().chain(file.tags()) {
        let fill = |old: &mut String, new: Option<&str>| if old.is_empty() { *old = new.unwrap_or("").to_string() };
        fill(&mut out.title, tag.title().as_deref());
        fill(&mut out.artist, tag.artist().as_deref());
        fill(&mut out.album, tag.album().as_deref());
        fill(&mut out.lyrics, tag.get_string(ItemKey::Lyrics).or(tag.get_string(ItemKey::UnsyncLyrics)));
        out.track = if out.track == 0 { tag.track().unwrap_or(0) } else { out.track };
    }
    Ok(out)
}

type Everything = (Vec<(String, String)>, Vec<Picture>);

fn everything_else(tags: &VorbisComments, pictures: &[(Picture, lofty::picture::PictureInformation)]) -> Everything {
    let mut items: Vec<_> = tags.items().filter(|(k, _)| !k.eq_ignore_ascii_case("lyrics")).map(|(k, v)| (k.to_lowercase(), v.to_string())).collect();
    items.sort();
    (items, pictures.iter().map(|p| p.0.clone()).collect())
}

fn tagged(path: &Path, lyrics: Option<&str>) -> Result<(Option<String>, Everything)> {
    let mut f = fs::File::open(path)?;
    let options = ParseOptions::new();
    macro_rules! put {
        ($file:ident, $tags:expr) => {
            if let Some(l) = lyrics {
                $tags.insert("LYRICS".into(), l.into());
                $file.save_to_path(path, WriteOptions::default())?;
            }
        };
    }
    match path.extension().and_then(|e| e.to_str()).map(str::to_lowercase).as_deref() {
        Some("flac") => {
            let mut file = FlacFile::read_from(&mut f, options)?;
            if file.vorbis_comments().is_none() {
                file.set_vorbis_comments(VorbisComments::new());
            }
            put!(file, file.vorbis_comments_mut().unwrap());
            let tags = file.vorbis_comments().unwrap();
            Ok((tags.get("LYRICS").map(String::from), everything_else(tags, file.pictures())))
        }
        Some("opus") => {
            let mut file = OpusFile::read_from(&mut f, options)?;
            put!(file, file.vorbis_comments_mut());
            let tags = file.vorbis_comments();
            Ok((tags.get("LYRICS").map(String::from), everything_else(tags, tags.pictures())))
        }
        Some("ogg") => {
            let mut file = VorbisFile::read_from(&mut f, options)?;
            put!(file, file.vorbis_comments_mut());
            let tags = file.vorbis_comments();
            Ok((tags.get("LYRICS").map(String::from), everything_else(tags, tags.pictures())))
        }
        Some("mp3") => {
            let mut file = MpegFile::read_from(&mut f, options)?;
            if let Some(l) = lyrics {
                if file.id3v2().is_none() {
                    file.set_id3v2(Id3v2Tag::new());
                }
                let tags = file.id3v2_mut().unwrap();
                let old = tags.original_version() == Id3v2Version::V3;
                let _ = tags.remove(&FrameId::Valid("USLT".into())).count();
                tags.insert(Frame::UnsynchronizedText(UnsynchronizedTextFrame::new(TextEncoding::UTF16, *b"und", String::new(), l.to_string())));
                file.save_to_path(path, WriteOptions::default().use_id3v23(old))?;
            }
            let (mut items, mut pictures, mut text) = (vec![], vec![], None);
            for frame in file.id3v2().into_iter().flatten() {
                match frame {
                    Frame::UnsynchronizedText(t) => text = Some(t.content.to_string()),
                    Frame::Picture(p) => pictures.push(p.picture.clone().into_owned()),
                    _ => items.push((frame.id_str().to_string(), format!("{frame:?}"))),
                }
            }
            items.sort();
            Ok((text, (items, pictures)))
        }
        Some("m4a") => {
            const LYRICS: AtomIdent<'static> = AtomIdent::Fourcc(*b"\xa9lyr");
            let mut file = Mp4File::read_from(&mut f, options)?;
            if let Some(l) = lyrics {
                if file.ilst().is_none() {
                    file.set_ilst(Ilst::new());
                }
                file.ilst_mut().unwrap().replace_atom(Atom::new(LYRICS, AtomData::UTF8(l.into())));
                file.save_to_path(path, WriteOptions::default())?;
            }
            let Some(tags) = file.ilst() else { return Ok((None, Default::default())) };
            let text = tags.get(&LYRICS).and_then(|a| a.data().next()).and_then(|d| if let AtomData::UTF8(t) = d { Some(t.clone()) } else { None });
            let mut items: Vec<_> = tags.into_iter().filter(|a| *a.ident() != LYRICS && *a.ident() != AtomIdent::Fourcc(*b"covr")).map(|a| (format!("{:?}", a.ident()), format!("{a:?}"))).collect();
            items.sort();
            Ok((text, (items, tags.pictures().into_iter().flatten().cloned().collect())))
        }
        _ => bail!("Writing lyrics into this kind of file is not supported yet. Save an .lrc file instead."),
    }
}

pub fn backup(song: &Path) -> PathBuf {
    let mut name = song.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    song.with_file_name(name)
}

pub fn write_lyrics(song: &Path, lrc: &str) -> Result<PathBuf> {
    let (_, before) = tagged(song, None)?;
    let backup = backup(song);
    if !backup.exists() {
        fs::copy(song, &backup)?;
    }
    // The copy sits beside the song so that the last step is a rename, which cannot leave half a file.
    let copy = tempfile::Builder::new().prefix(".lyricist-").suffix(&format!(".{}", song.extension().unwrap_or_default().to_string_lossy())).tempfile_in(song.parent().context("no folder")?)?;
    fs::copy(song, copy.path())?;
    tagged(copy.path(), Some(lrc))?;
    let (written, after) = tagged(copy.path(), None)?;
    ensure!(written.as_deref() == Some(lrc) && before == after && hash(song)? == hash(copy.path())?, "The tagged copy did not match the original, so the song was left alone.");
    copy.persist(song)?;
    Ok(backup)
}

pub fn replace(path: &Path, text: &[u8]) -> Result<()> {
    let part = path.with_extension("part");
    fs::write(&part, text)?;
    Ok(fs::rename(part, path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clears_old_sound_but_never_lyrics() {
        let dir = tempfile::tempdir().unwrap();
        let has = |song: &str, name: &str| dir.path().join(song).join(name).exists();
        for (age, song) in ["new", "recent", "old", "no lyrics"].into_iter().enumerate() {
            fs::create_dir(dir.path().join(song)).unwrap();
            for name in ["mix.flac", "vocals.flac", "heard.json", "heard.f32", "project.json", "edits.json"] {
                if song != "no lyrics" || !name.ends_with("t.json") && name != "edits.json" {
                    fs::write(dir.path().join(song).join(name), "x").unwrap();
                }
            }
            let used = SystemTime::now() - std::time::Duration::from_secs(age as u64 * 60);
            fs::File::open(dir.path().join(song).join("mix.flac")).unwrap().set_modified(used).unwrap();
        }
        clear_old(dir.path());
        assert!(["new", "recent"].iter().all(|s| has(s, "mix.flac") && has(s, "vocals.flac") && has(s, "heard.f32")));
        assert!(!["mix.flac", "vocals.flac", "heard.json", "heard.f32"].iter().any(|n| has("old", n)));
        assert!(has("old", "project.json") && has("old", "edits.json") && !dir.path().join("no lyrics").exists());
    }

    #[test]
    fn a_stopped_task_ends_its_program() {
        let task = Arc::new(Task::default());
        let (other, began) = (task.clone(), std::time::Instant::now());
        let work = std::thread::spawn(move || { other.begin(); run(Command::new("sleep").arg("20")).unwrap_err().to_string() });
        std::thread::sleep(std::time::Duration::from_millis(200));
        task.stop();
        assert_eq!(work.join().unwrap(), STOPPED);
        assert!(began.elapsed().as_secs() < 5 && run(&mut Command::new("true")).is_ok());
    }

    #[test]
    fn tagging_keeps_sound_and_other_tags() {
        let dir = tempfile::tempdir().unwrap();
        let cover = dir.path().join("cover.png");
        run(ffmpeg().args(["-f", "lavfi", "-i", "color=red:s=64x64:d=1", "-frames:v", "1"]).arg(&cover)).unwrap();
        for kind in ["flac", "opus", "ogg", "mp3", "m4a", "wav"] {
            let song = dir.path().join(format!("song.{kind}"));
            let mut make = ffmpeg();
            make.args(["-f", "lavfi", "-i", "sine=d=1"]);
            if ["flac", "mp3", "m4a"].contains(&kind) {
                make.arg("-i").arg(&cover).args(["-map", "0", "-map", "1", "-disposition:v", "attached_pic", "-c:v", "copy"]);
            }
            if kind == "mp3" {
                make.args(["-id3v2_version", "3"]);
            }
            run(make.args(["-metadata", "title=T", "-metadata", "artist=A", "-metadata", "comment=B"]).arg(&song)).unwrap();
            let before = hash(&song).unwrap();
            assert_eq!(tags(&song).unwrap().title, "T");
            if kind == "wav" {
                assert!(write_lyrics(&song, "x").is_err() && !backup(&song).exists());
                continue;
            }
            let had = tagged(&song, None).unwrap().1;
            assert!(format!("{:?}", had.0).contains('B') && (had.1.len() == 1) == ["flac", "mp3", "m4a"].contains(&kind), "{kind}");
            let old = write_lyrics(&song, "[00:00.00]la").unwrap();
            write_lyrics(&song, "[00:00.00]ラララ").unwrap();
            let now = tags(&song).unwrap();
            assert_eq!((now.artist.as_str(), now.lyrics.as_str()), ("A", "[00:00.00]ラララ"), "{kind}");
            assert_eq!((hash(&song).unwrap(), hash(&old).unwrap()), (before.clone(), before));
            assert!(tagged(&song, None).unwrap().1 == had);
            assert_eq!(fs::read_dir(dir.path()).unwrap().filter(|f| f.as_ref().unwrap().file_name().to_string_lossy().starts_with('.')).count(), 0);
            if kind == "mp3" {
                assert_eq!(fs::read(&song).unwrap()[..4], *b"ID3\x03");
            }
        }
    }
}
