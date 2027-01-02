use std::{fs, io::Read, path::{Path, PathBuf}, process::{Command, Stdio}, sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use gtk::{gio, glib, prelude::*};

use crate::audio::{data, run, tied};

pub struct Item {
    pub name: &'static str,
    pub what: &'static str,
    pub license: &'static str,
    pub needed: bool,
    pub disk: u64,
    files: &'static [File],
}

struct File {
    url: &'static str,
    size: u64,
    sha256: &'static str,
    path: &'static str,
    inside: Option<(&'static str, u8)>,
}

pub const SECOND_WRITER: &str = "Qwen3-ASR 1.7B";

pub const SPLITTER: &str = "BS-RoFormer Karaoke";

pub const ITEMS: [Item; 6] = [
    Item {
        name: "Mel-Band RoFormer", what: "Separates the voice from the music", license: "MIT", needed: true, disk: 523_000_000,
        files: &[
            File { url: "https://github.com/chenmozhijin/BSRoformer.cpp/releases/download/v0.1.0/BSRoformer-linux-vulkan.tar.xz", size: 5_900_692, sha256: "bee2e9b5dd322b8d4fe1081583ce41709c2c1341550bbb557073c1216fef3e85", path: "tools/bsroformer", inside: Some(("", 0)) },
            File { url: "https://github.com/peebstr/lyricist/releases/download/models/kim-fp16.gguf", size: 457_008_704, sha256: "2a1cb9fc23f999151e87e4d9af7cee18bffae5556e134f5df7d26ffbdf83e6a0", path: "models/separation/kim-fp16.gguf", inside: None },
        ],
    },
    Item {
        name: "Whisper large v3", what: "Finds the language and writes down the words", license: "MIT", needed: true, disk: 1_081_140_203,
        files: &[File { url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-q5_0.bin", size: 1_081_140_203, sha256: "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1", path: "models/ggml-large-v3-q5_0.bin", inside: None }],
    },
    Item {
        name: "MMS aligner", what: "Finds when each letter is sung", license: "CC BY-NC 4.0", needed: true, disk: 1_262_529_881,
        files: &[File { url: "https://huggingface.co/onnx-community/mms-300m-1130-forced-aligner-ONNX/resolve/2100fb247d8e43962eef24491597fbeb8b469531/onnx/model.onnx", size: 1_262_529_881, sha256: "429e5d05c62acc8a9264db874a1b131e359fc626e40c253ac7b1fe52b11149b4", path: "models/mms-aligner.onnx", inside: None }],
    },
    Item {
        name: "UniDic", what: "Japanese dictionary: words and how they are read", license: "BSD", needed: true, disk: 262_000_000,
        files: &[File { url: "https://files.pythonhosted.org/packages/55/2b/8cf7514cb57d028abcef625afa847d60ff1ffbf0049c36b78faa7c35046f/unidic-lite-1.0.8.tar.gz", size: 47_356_746, sha256: "db9d4572d9fdd4d00a97949d4b0741ec480ee05a7e7e2e32f547500dae27b245", path: "models/unidic", inside: Some(("unidic-lite-1.0.8/unidic_lite/dicdir", 3)) }],
    },
    Item {
        name: SPLITTER, what: "Splits lead and backing vocals, so words in brackets can overlap the lead", license: "GPL-3.0", needed: false, disk: 102_430_304,
        files: &[File { url: "https://github.com/peebstr/lyricist/releases/download/models/karaoke-fp16.gguf", size: 102_430_304, sha256: "31b3c33e570ba5a2d0692202914f873d78cb0aec9252012df2b82a1bd3c14c11", path: "models/separation/karaoke-fp16.gguf", inside: None }],
    },
    Item {
        name: SECOND_WRITER, what: "Writes down the words a second time. Fewer mistakes in songs without lyrics", license: "Apache 2.0", needed: false, disk: 2_520_744_608,
        files: &[
            File { url: "https://huggingface.co/ggml-org/Qwen3-ASR-1.7B-GGUF/resolve/3b2c29585c2180452ccb14d3b6b58127f352400d/Qwen3-ASR-1.7B-Q8_0.gguf", size: 2_165_035_232, sha256: "cd5f5ce9d7c9c03ff47d54d7f2726e63a39e61e3001640c5d08b6e4d3aed1e6d", path: "models/Qwen3-ASR-1.7B-Q8_0.gguf", inside: None },
            File { url: "https://huggingface.co/ggml-org/Qwen3-ASR-1.7B-GGUF/resolve/3b2c29585c2180452ccb14d3b6b58127f352400d/mmproj-Qwen3-ASR-1.7B-Q8_0.gguf", size: 355_709_376, sha256: "24eaf9a96fa94fe36ed0c1de68d44cccdb3f2229ee614e5b1b5bab951bc37883", path: "models/mmproj-Qwen3-ASR-1.7B-Q8_0.gguf", inside: None },
        ],
    },
];

pub const PROGRAMS: [(&str, &str, &str); 6] = [
    ("ffmpeg", "ffmpeg", "reads songs"),
    ("bwrap", "bubblewrap", "keeps the voice separator in a sandbox"),
    ("whisper-cli", "whisper-cpp", "runs Whisper"),
    ("llama-server", "llama-cpp", "runs Qwen3-ASR"),
    ("curl", "curl", "downloads models"),
    ("tar", "tar", "unpacks models"),
];

pub fn absent_programs() -> Vec<&'static (&'static str, &'static str, &'static str)> {
    PROGRAMS.iter().filter(|p| glib::find_program_in_path(p.0).is_none()).collect()
}

#[derive(Default)]
pub struct Progress {
    pub bytes: AtomicU64,
    pub checking: AtomicBool,
    pub stop: AtomicBool,
}

impl File {
    fn here(&self, root: &Path) -> bool {
        root.join(self.path).metadata().is_ok_and(|m| self.inside.is_some() || m.len() == self.size)
    }

    fn part(&self, root: &Path) -> PathBuf {
        root.join("downloads").join(format!("{}.part", self.url.rsplit('/').next().unwrap()))
    }

    fn get(&self, root: &Path, before: u64, progress: &Progress) -> Result<()> {
        let part = self.part(root);
        let size = || part.metadata().map_or(0, |m| m.len());
        fs::create_dir_all(part.parent().unwrap())?;
        if size() < self.size {
            // curl, because it resumes, retries and gives up on a dead connection.
            let mut curl = tied(Command::new("curl").args(["-fsSL", "--proto", "=https,file", "-C", "-", "--retry", "5", "--connect-timeout", "20", "--speed-limit", "1000", "--speed-time", "60", "-o"]).arg(&part).arg(self.url))
                .stdin(Stdio::null()).stderr(Stdio::piped()).spawn().context("curl could not be started")?;
            let status = loop {
                progress.bytes.store(before + size(), Relaxed);
                if progress.stop.load(Relaxed) {
                    let _ = curl.kill();
                    curl.wait()?;
                    bail!("Stopped. It goes on from here next time.");
                }
                if let Some(s) = curl.try_wait()? {
                    break s;
                }
                std::thread::sleep(Duration::from_millis(100));
            };
            let mut said = String::new();
            curl.stderr.take().unwrap().read_to_string(&mut said)?;
            ensure!(status.success(), "The download failed: {}", said.lines().last().unwrap_or("no reason given").trim_start_matches("curl: "));
        }
        progress.bytes.store(before + self.size, Relaxed);
        progress.checking.store(true, Relaxed);
        let intact = sha256(&part);
        progress.checking.store(false, Relaxed);
        if intact? != self.sha256 {
            fs::remove_file(&part)?;
            bail!("The file from {} is not the expected one, so it was deleted.", self.url.split('/').nth(2).unwrap_or(self.url));
        }
        let target = root.join(self.path);
        fs::create_dir_all(target.parent().unwrap())?;
        let Some((inside, levels)) = self.inside else { return Ok(fs::rename(part, target)?) };
        let new = tempfile::tempdir_in(root.join("downloads"))?;
        run(Command::new("tar").arg("-xf").arg(&part).arg("-C").arg(new.path()).arg(format!("--strip-components={levels}")).args((!inside.is_empty()).then_some(inside)))?;
        for f in fs::read_dir(new.path())?.flatten() {
            // The programs look for libx.so.0, and the archive only has libx.so.0.15.1.
            let name = f.file_name().to_string_lossy().into_owned();
            if let Some((short, _)) = name.split_once(".so.0.") {
                std::os::unix::fs::symlink(&name, new.path().join(format!("{short}.so.0")))?;
            }
        }
        fs::rename(new.keep(), target)?;
        Ok(fs::remove_file(part)?)
    }
}

fn sha256(path: &Path) -> Result<String> {
    let (mut file, mut sum, mut buffer) = (fs::File::open(path)?, glib::Checksum::new(glib::ChecksumType::Sha256).unwrap(), vec![0; 1 << 20]);
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(sum.string().unwrap()),
            n => sum.update(&buffer[..n]),
        }
    }
}

impl Item {
    pub fn here(&self) -> bool {
        self.files.iter().all(|f| f.here(data()))
    }

    pub fn download(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    pub fn begun(&self) -> u64 {
        self.files.iter().map(|f| if f.here(data()) { f.size } else { f.part(data()).metadata().map_or(0, |m| m.len()) }).sum()
    }

    pub fn get(&self, progress: &Progress) -> Result<()> {
        self.get_in(data(), progress)
    }

    fn get_in(&self, root: &Path, progress: &Progress) -> Result<()> {
        fs::create_dir_all(root)?;
        let mut before = 0;
        for f in self.files {
            if !f.here(root) {
                f.get(root, before, progress)?;
            }
            before += f.size;
        }
        // Only works once it is empty.
        let _ = fs::remove_dir(root.join("downloads"));
        Ok(())
    }

    pub fn remove(&self) -> Result<()> {
        fs::create_dir_all(data())?;
        let lock = fs::File::create(data().join("lock"))?;
        ensure!(lock.try_lock().is_ok(), "A song is being processed. Remove it afterwards.");
        crate::align::unload();
        for f in self.files {
            for path in [data().join(f.path), f.part(data())] {
                match path.symlink_metadata() {
                    Ok(m) if m.is_dir() => fs::remove_dir_all(path)?,
                    Ok(_) => fs::remove_file(path)?,
                    Err(_) => {}
                }
            }
        }
        Ok(())
    }
}

pub fn free_space() -> Option<u64> {
    let _ = fs::create_dir_all(data());
    Some(gio::File::for_path(data()).query_filesystem_info("filesystem::free", gio::Cancellable::NONE).ok()?.attribute_uint64("filesystem::free"))
}

pub fn missing() -> Vec<&'static Item> {
    ITEMS.iter().filter(|i| i.needed && !i.here()).collect()
}

pub fn has(name: &str) -> bool {
    ITEMS.iter().any(|i| i.name == name && i.here())
}

pub fn check() -> Result<()> {
    let models: Vec<_> = missing().iter().map(|i| i.name).collect();
    ensure!(models.is_empty(), "Missing models: {}. Get them on the Models page of the app.", models.join(", "));
    let programs: Vec<_> = absent_programs().iter().filter(|p| p.0 != "llama-server" || has(SECOND_WRITER)).map(|p| p.1).collect();
    ensure!(programs.is_empty(), "Missing programs. Install: {}", programs.join(" "));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downloads_resume_and_wrong_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (root, source) = (dir.path().join("data"), dir.path().join("tiny.bin"));
        fs::write(&source, "hello world").unwrap();
        let url: &'static str = Box::leak(format!("file://{}", source.display()).into_boxed_str());
        let item = |sha256| Item { name: "", what: "", license: "", needed: true, disk: 0, files: Box::leak(Box::new([File { url, size: 11, sha256, path: "models/tiny", inside: None }])) };
        let good = item("b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9");
        let bad = item("00");
        assert!(bad.get_in(&root, &Progress::default()).is_err());
        assert!(!bad.files[0].here(&root) && !bad.files[0].part(&root).exists());
        fs::create_dir_all(root.join("downloads")).unwrap();
        fs::write(good.files[0].part(&root), "hello").unwrap();
        let progress = Progress::default();
        good.get_in(&root, &progress).unwrap();
        assert_eq!((fs::read_to_string(root.join("models/tiny")).unwrap().as_str(), progress.bytes.load(Relaxed)), ("hello world", 11));
        assert!(!root.join("downloads").exists());
    }

    #[test]
    fn archives_keep_only_the_named_folder() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("a/b")).unwrap();
        fs::write(dir.path().join("a/b/libx.so.0.15.1"), "x").unwrap();
        fs::write(dir.path().join("a/other"), "x").unwrap();
        let tar = dir.path().join("a.tar.gz");
        run(Command::new("tar").arg("-czf").arg(&tar).arg("-C").arg(dir.path()).arg("a")).unwrap();
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let f = File { url: leak(format!("file://{}", tar.display())), size: tar.metadata().unwrap().len(), sha256: leak(sha256(&tar).unwrap()), path: "tools/x", inside: Some(("a/b", 2)) };
        f.get(dir.path(), 0, &Progress::default()).unwrap();
        let mut found: Vec<_> = fs::read_dir(dir.path().join("tools/x")).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        found.sort();
        assert_eq!(found, ["libx.so.0", "libx.so.0.15.1"]);
        assert_eq!(fs::read_to_string(dir.path().join("tools/x/libx.so.0")).unwrap(), "x");
    }
}
