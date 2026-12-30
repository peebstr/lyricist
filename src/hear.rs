use std::{fs, net::TcpListener, path::Path, process::{Child, Command, Stdio}, thread::sleep, time::Duration};

use anyhow::{Context, Result, bail};
use base64::prelude::*;
use fancy_regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{align::{Emission, align, emission}, audio::{RATE, data, going, replace, run, tied}, text::{letters, words}, models};

const VERSION: u32 = 1;

fn qwen_language(code: &str) -> Option<&'static str> {
    Some(match code {
        "en" => "English", "ko" => "Korean", "ja" => "Japanese", "zh" => "Chinese", "yue" => "Cantonese", "es" => "Spanish", "fr" => "French", "de" => "German", "it" => "Italian",
        "pt" => "Portuguese", "ru" => "Russian", "ar" => "Arabic", "hi" => "Hindi", "id" => "Indonesian", "th" => "Thai", "vi" => "Vietnamese", "tr" => "Turkish",
        _ => return None,
    })
}

pub struct Sound {
    pub vocals: Vec<f32>,
    pub mix: Vec<f32>,
}

fn rms(x: &[f32], frame: usize, hop: usize) -> Vec<f64> {
    (0..=x.len() / hop).map(|i| {
        let (a, b) = ((i * hop).saturating_sub(frame / 2), (i * hop + frame / 2).min(x.len()));
        (x[a.min(b)..b].iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / frame as f64).sqrt()
    }).collect()
}

pub fn percentile(x: &[f64], p: f64) -> f64 {
    let mut x = x.to_vec();
    x.sort_by(f64::total_cmp);
    let at = p / 100. * (x.len() - 1) as f64;
    let (i, part) = (at as usize, at.fract());
    x[i] + (x[(i + 1).min(x.len() - 1)] - x[i]) * part
}

fn windows(audio: &[f32]) -> Vec<(f64, f64)> {
    let (shortest, longest) = (10., 28.);
    let level = rms(audio, RATE / 5, RATE / 20);
    let end = audio.len() as f64 / RATE as f64;
    let mut cuts = vec![0.];
    let mut start = 0.;
    while end - start > longest {
        let (a, b) = (((start + shortest) * 20.) as usize, ((start + longest) * 20.) as usize);
        let quietest = level[a..b].iter().enumerate().reduce(|x, y| if y.1 < x.1 { y } else { x }).unwrap().0;
        start = (a + quietest) as f64 / 20.;
        cuts.push(start);
    }
    cuts.push(end);
    cuts.windows(2).map(|w| (w[0], w[1])).collect()
}

// Speech models invent lines over silent vocals.
pub fn sung(sound: &Sound, spans: &[(f64, f64)]) -> Vec<bool> {
    let loud = |x: &[f32]| rms(x, RATE / 5, RATE / 20).into_iter().map(|v| 20. * (v + 1e-6).log10()).collect::<Vec<_>>();
    let (vocals, mix) = (loud(&sound.vocals), loud(&sound.mix));
    let top = percentile(&vocals, 95.);
    spans.iter().map(|&(a, b)| {
        let range = ((a * 20.) as usize).min(vocals.len())..((b * 20.) as usize).min(vocals.len());
        let share = |test: &dyn Fn(usize) -> bool| range.clone().filter(|&i| test(i)).count() as f64 > 0.25 * range.len() as f64;
        // In a fade-out the voice is quiet for the song but still loud next to the music.
        share(&|i| vocals[i] > top - 25.) || share(&|i| vocals[i] > mix.get(i).copied().unwrap_or(-120.) - 10. && vocals[i] > top - 50.)
    }).collect()
}

fn wav(clip: &[f32]) -> Vec<u8> {
    let size = clip.len() as u32 * 2;
    let mut out = Vec::with_capacity(size as usize + 44);
    out.extend(b"RIFF");
    out.extend((size + 36).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend([1, 0, 1, 0]);
    out.extend((RATE as u32).to_le_bytes());
    out.extend((RATE as u32 * 2).to_le_bytes());
    out.extend([2, 0, 16, 0]);
    out.extend(b"data");
    out.extend(size.to_le_bytes());
    out.extend(clip.iter().flat_map(|x| ((x * 32768.).floor().clamp(-32768., 32767.) as i16).to_le_bytes()));
    out
}

fn whisper(clips: &[&[f32]], lang: &str) -> Result<Vec<Value>> {
    let tmp = tempfile::tempdir()?;
    let files: Vec<_> = (0..clips.len()).map(|i| tmp.path().join(format!("{i:03}.wav"))).collect();
    for (file, clip) in files.iter().zip(clips) {
        fs::write(file, wav(clip))?;
    }
    run(Command::new("whisper-cli").arg("-m").arg(data().join("models/ggml-large-v3-q5_0.bin")).args(["-l", lang, "-mc", "0", "-np", "-oj"]).args(if lang == "auto" { &[][..] } else { &["-nth", "1.0"] }).args(&files))?;
    files.iter().map(|f| Ok(serde_json::from_str(&String::from_utf8_lossy(&fs::read(f.with_extension("wav.json"))?))?)).collect()
}

fn whisper_text(result: &Value) -> String {
    result["transcription"].as_array().into_iter().flatten().filter_map(|s| s["text"].as_str()).collect::<String>().trim().to_string()
}

fn deep(pattern: &str) -> Regex {
    RegexBuilder::new(pattern).backtrack_limit(100_000_000).build().unwrap()
}

fn unloop(text: &str) -> String {
    deep(r"(?s)(.{1,20}?)\1{19,}").replace_all(text, "$1").into_owned()
}

struct Qwen {
    server: Child,
    port: u16,
}

impl Drop for Qwen {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

impl Qwen {
    fn start() -> Result<Self> {
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let log = tempfile::NamedTempFile::new()?;
        let models = data().join("models");
        let server = tied(Command::new("llama-server").arg("-m").arg(models.join("Qwen3-ASR-1.7B-Q8_0.gguf")).arg("--mmproj").arg(models.join("mmproj-Qwen3-ASR-1.7B-Q8_0.gguf"))
            .args(["-ngl", "99", "-c", "8192", "--host", "127.0.0.1", "--port", &port.to_string()]))
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(log.reopen()?).spawn().context("llama-server could not be started. Is llama.cpp installed?")?;
        let mut out = Self { server, port };
        for _ in 0..480 {
            going()?;
            if out.server.try_wait()?.is_some() {
                break;
            }
            if ureq::get(format!("http://127.0.0.1:{port}/health")).call().is_ok() {
                return Ok(out);
            }
            sleep(Duration::from_millis(250));
        }
        let text = fs::read_to_string(log.path()).unwrap_or_default();
        bail!("llama-server did not start:\n{}", text.lines().rev().take(10).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n"))
    }

    fn hear(&self, clip: &[f32], language: &str) -> Result<String> {
        going()?;
        let body = json!({"temperature": 0, "max_tokens": 600, "messages": [
            {"role": "user", "content": [{"type": "input_audio", "input_audio": {"data": BASE64_STANDARD.encode(wav(clip)), "format": "wav"}}]},
            {"role": "assistant", "content": format!("language {language}<asr_text>")}]});
        let answer: Value = ureq::post(format!("http://127.0.0.1:{}/v1/chat/completions", self.port)).send_json(&body)?.body_mut().read_json()?;
        Ok(unloop(answer["choices"][0]["message"]["content"].as_str().unwrap_or("").rsplit("<asr_text>").next().unwrap().trim()))
    }
}

pub fn pairs(a: &[String], b: &[String]) -> (Vec<(Option<usize>, Option<usize>)>, usize) {
    let w = b.len() + 1;
    let mut d = vec![0u32; (a.len() + 1) * w];
    for j in 0..w {
        d[j] = j as u32;
    }
    for i in 1..=a.len() {
        d[i * w] = i as u32;
        for j in 1..w {
            d[i * w + j] = (d[(i - 1) * w + j - 1] + (a[i - 1] != b[j - 1]) as u32).min(d[(i - 1) * w + j] + 1).min(d[i * w + j - 1] + 1);
        }
    }
    let (mut i, mut j, mut out) = (a.len(), b.len(), vec![]);
    while i > 0 || j > 0 {
        let here = d[i * w + j];
        if i > 0 && j > 0 && here == d[(i - 1) * w + j - 1] + (a[i - 1] != b[j - 1]) as u32 {
            (i, j) = (i - 1, j - 1);
            out.push((Some(i), Some(j)));
        } else if i > 0 && here == d[(i - 1) * w + j] + 1 {
            i -= 1;
            out.push((Some(i), None));
        } else {
            j -= 1;
            out.push((None, Some(j)));
        }
    }
    out.reverse();
    (out, *d.last().unwrap() as usize)
}

fn tally<T: PartialEq>(items: impl IntoIterator<Item = T>) -> Vec<(T, usize)> {
    let mut out: Vec<(T, usize)> = vec![];
    for x in items {
        match out.iter_mut().find(|(y, _)| *y == x) {
            Some(e) => e.1 += 1,
            None => out.push((x, 1)),
        }
    }
    out
}

fn first_max<T, K: PartialOrd>(items: impl IntoIterator<Item = T>, key: impl Fn(&T) -> K) -> Option<T> {
    items.into_iter().reduce(|a, b| if key(&b) > key(&a) { b } else { a })
}

type Heard = Vec<(String, String)>;

fn vote(heard: &[Heard]) -> Vec<(String, f64, Vec<String>)> {
    let keys: Vec<Vec<String>> = heard.iter().map(|h| h.iter().map(|x| x.0.clone()).collect()).collect();
    let far = |i: usize| keys.iter().map(|k| pairs(&keys[i], k).1).sum::<usize>();
    let Some(base) = first_max(0..heard.len(), |&i| -(far(i) as i64)) else { return vec![] };
    let n = keys[base].len();
    let mut slots: Vec<Heard> = vec![vec![]; n];
    let mut gaps: Vec<Vec<Heard>> = vec![vec![]; n + 1];
    for (h, k) in heard.iter().zip(&keys) {
        let mut at = 0;
        let mut runs: Vec<Heard> = vec![vec![]; n + 1];
        for (i, j) in pairs(&keys[base], k).0 {
            match i {
                None => runs[at].push(h[j.unwrap()].clone()),
                Some(i) => {
                    slots[i].push(j.map(|j| h[j].clone()).unwrap_or_default());
                    at = i + 1;
                }
            }
        }
        for (g, run) in runs.into_iter().enumerate().filter(|(_, r)| !r.is_empty()) {
            gaps[g].push(run);
        }
    }
    let same = |a: &Heard, b: &Heard| a.iter().map(|x| &x.0).eq(b.iter().map(|x| &x.0));
    let all = heard.len() as f64;
    let mut out = vec![];
    for i in 0..=n {
        if let Some(run) = first_max(&gaps[i], |r| gaps[i].iter().filter(|o| same(o, r)).count()) {
            let votes = gaps[i].iter().filter(|o| same(o, run)).count();
            if votes * 2 > heard.len() {
                out.extend(run.iter().map(|(_, w)| (w.clone(), votes as f64 / all, vec![])));
            }
        }
        if i < n {
            let counts = tally(slots[i].iter().map(|x| x.0.as_str()));
            let (best, votes) = first_max(counts, |(k, c)| (*c, *k == keys[base][i])).unwrap();
            if !best.is_empty() {
                let spelling = if best == keys[base][i] { &heard[base][i].1 } else { &slots[i].iter().find(|x| x.0 == best).unwrap().1 };
                let mut other: Vec<String> = slots[i].iter().filter(|(k, _)| !k.is_empty() && k != best).map(|x| x.1.clone()).collect();
                other.sort();
                other.dedup();
                out.push((spelling.clone(), votes as f64 / all, other));
            }
        }
    }
    out
}

fn median_length(sizes: &[usize]) -> f64 {
    percentile(&sizes.iter().map(|&n| n as f64).collect::<Vec<_>>(), 50.)
}

fn sane(heard: Vec<Heard>) -> Vec<Heard> {
    let loops = |h: &Heard| deep(r"(?s) (.{1,60}?) (?:\1 ){7,}").is_match(&format!(" {} ", h.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(" "))).unwrap_or(true);
    let sizes: Vec<usize> = heard.iter().map(Vec::len).collect();
    heard.into_iter().enumerate().filter(|(i, h)| {
        let mut others: Vec<usize> = sizes.iter().enumerate().filter(|(j, _)| j != i).map(|x| *x.1).collect();
        if others.is_empty() {
            others.push(h.len());
        }
        h.len() as f64 <= 1.5 * median_length(&others) + 5. || !loops(h)
    }).map(|x| x.1).collect()
}

#[derive(Serialize, Deserialize)]
pub struct Listened {
    version: u32,
    pub lang: String,
    pub spans: Vec<(f64, f64)>,
    texts: Vec<(String, String, Vec<String>)>,
    #[serde(skip)]
    pub vocals: Emission,
    #[serde(skip)]
    pub mix: Emission,
}

impl Listened {
    pub fn load(folder: &Path) -> Option<Self> {
        let mut out: Self = serde_json::from_slice(&fs::read(folder.join("heard.json")).ok()?).ok()?;
        let raw = fs::read(folder.join("heard.f32")).ok()?;
        if out.version != VERSION || raw.is_empty() || raw.len() % (2 * Emission::row_bytes()) != 0 {
            return None;
        }
        let (a, b) = raw.split_at(raw.len() / 2);
        (out.vocals, out.mix) = (Emission::from_bytes(a), Emission::from_bytes(b));
        Some(out)
    }

    fn save(&self, folder: &Path) -> Result<()> {
        replace(&folder.join("heard.f32"), &self.vocals.bytes().chain(self.mix.bytes()).collect::<Vec<_>>())?;
        replace(&folder.join("heard.json"), &serde_json::to_vec(self)?)
    }

    pub fn listen(sound: &Sound, lang: Option<&str>, folder: &Path, say: &dyn Fn(&str)) -> Result<Self> {
        let spans = windows(&sound.vocals);
        fn cut<'a>(x: &'a [f32], spans: &[(f64, f64)]) -> Vec<&'a [f32]> {
            spans.iter().map(|&(a, b)| &x[((a * RATE as f64) as usize).min(x.len())..((b * RATE as f64) as usize).min(x.len())]).collect()
        }
        let (vocals, mix) = (cut(&sound.vocals, &spans), cut(&sound.mix, &spans));
        let lang = match lang {
            Some(l) => l.to_string(),
            None => {
                say("Finding the language");
                let voiced = sung(sound, &spans);
                let mut clips: Vec<&[f32]> = vocals.iter().zip(voiced).filter(|x| x.1).map(|x| *x.0).collect();
                if clips.is_empty() {
                    clips.push(&sound.mix[..sound.mix.len().min(30 * RATE)]);
                }
                let seen = tally(whisper(&clips, "auto")?.iter().map(|r| r["result"]["language"].as_str().unwrap_or("en").to_string()));
                first_max(seen, |x| x.1).unwrap().0
            }
        };
        let mut texts = vec![];
        // vote() settles ties in favour of the first transcript, and Qwen on the vocals was the most accurate.
        if let Some(language) = qwen_language(&lang).filter(|_| models::has_second_writer()) {
            say("Listening to the words");
            let qwen = Qwen::start()?;
            for (name, clips) in [("vocals", &vocals), ("mix", &mix)] {
                texts.push(("qwen".into(), name.into(), clips.iter().map(|c| qwen.hear(c, language)).collect::<Result<_>>()?));
            }
        }
        say(if texts.is_empty() { "Listening to the words" } else { "Listening again with a second model" });
        for (name, clips) in [("vocals", &vocals), ("mix", &mix)] {
            texts.push(("whisper".into(), name.into(), whisper(clips, &lang)?.iter().map(whisper_text).collect()));
        }
        say("Finding when each letter is sung");
        let mut out = Self { version: VERSION, lang, spans, texts, vocals: emission(&sound.vocals)?, mix: emission(&sound.mix)? };
        // Both must have the same length on disk, and the two files can differ by a frame.
        let n = out.vocals.0.len().min(out.mix.0.len());
        out.vocals.0.truncate(n);
        out.mix.0.truncate(n);
        out.save(folder)?;
        Ok(out)
    }

    pub fn merge(&self, voiced: &[bool]) -> Vec<Said> {
        let mut out = vec![];
        for (i, (&(a, b), &voiced)) in self.spans.iter().zip(voiced).enumerate() {
            // Separation can erase real singing, so over silent vocals words count only if every transcript of the mix has them.
            let heard = self.texts.iter().filter(|t| voiced || t.1 == "mix").map(|t| words(&t.2[i], &self.lang)).collect();
            let (found, roman): (Vec<_>, Vec<_>) = vote(&sane(heard)).into_iter().map(|f| (letters(&f.0, &self.lang, None), f)).filter(|(r, f)| !r.is_empty() && (voiced || f.1 == 1.)).map(|(r, f)| (f, r)).unzip();
            if let Some(timed) = align(&self.vocals, a - 0.3, b + 0.3, &roman).or_else(|| align(&self.mix, a - 0.3, b + 0.3, &roman)) {
                out.extend(found.into_iter().zip(timed).map(|((text, share, other), t)| Said { text, start: t.0, end: t.1, share, other }));
            }
        }
        out
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Said {
    pub text: String,
    pub start: f64,
    pub end: f64,
    pub share: f64,
    pub other: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcripts_vote() {
        let h = |s: &str| s.split(' ').map(|w| (w.to_string(), w.to_string())).collect::<Heard>();
        let said = |x: &[&str]| vote(&x.iter().map(|s| h(s)).collect::<Vec<_>>()).into_iter().map(|w| w.0).collect::<Vec<_>>().join(" ");
        assert_eq!(said(&["i stay here now", "i say here now", "i stay here"]), "i stay here now");
        assert_eq!(said(&["b c", "a b c", "a b c"]), "a b c");
        assert_eq!(said(&["a x b", "a b", "a b"]), "a b");
        assert_eq!(sane(vec![h("la ".repeat(60).trim()), h("go home now")]).len(), 1);
        assert_eq!(sane(vec![h("la ".repeat(12).trim()), h("la ".repeat(12).trim())]).len(), 2);
        assert_eq!(unloop(&format!("go {}now", "la ".repeat(30))), "go la now");
    }
}
