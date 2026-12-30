use std::sync::{LazyLock, Mutex};

use anyhow::{Result, anyhow};
use ort::{environment::Environment, ep, session::Session, value::Tensor};

use crate::audio::{RATE, data, going};

pub const FRAME: f64 = 320. / RATE as f64;
// The last one stands for any other sound and is always 0.
const LETTERS: &str = "-aienoutsrmkldghybpwcvjzf'qx*";
const SIZE: usize = LETTERS.len();
const STAR: usize = SIZE - 1;
const OUTPUTS: usize = SIZE + 2;

#[derive(Clone, Default)]
pub struct Emission(pub Vec<f32>);

impl Emission {
    pub fn frames(&self) -> usize {
        self.0.len() / SIZE
    }
    pub fn from_bytes(raw: &[u8]) -> Self {
        Self(raw.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
    }
    pub fn bytes(&self) -> impl Iterator<Item = u8> {
        self.0.iter().flat_map(|x| x.to_le_bytes())
    }
    pub fn together<const N: usize>(heard: [&Self; N]) -> Self {
        let size = heard.iter().map(|e| e.0.len()).min().unwrap_or(0);
        Self((0..size).map(|i| heard.iter().map(|e| e.0[i]).sum::<f32>() / N as f32).collect())
    }
    pub fn row_bytes() -> usize {
        SIZE * 4
    }
}

static MODEL: Mutex<Option<Session>> = Mutex::new(None);
// ONNX Runtime refuses to start a second environment in the same process, so this is never dropped.
static ENVIRONMENT: LazyLock<Result<Environment, String>> = LazyLock::new(|| ort::init().build().map_err(|e| e.to_string()));

fn open() -> Result<Session> {
    let environment = ENVIRONMENT.as_ref().map_err(|e| anyhow!("The timing model could not be started: {e}"))?;
    let file = data().join("models/mms-aligner.onnx");
    let gpu = || -> ort::Result<Session> { Ok(Session::builder(environment)?.with_execution_providers([ep::WebGPU::default().build().error_on_failure()])?.commit_from_file(&file)?) };
    let cpu = || -> ort::Result<Session> { Ok(Session::builder(environment)?.with_intra_threads(std::thread::available_parallelism().map_or(4, |n| n.get() * 2 / 3))?.commit_from_file(&file)?) };
    let session = match gpu() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("The graphics card cannot run the timing model, so the processor will, about ten times slower: {e}");
            cpu()?
        }
    };
    Ok(session)
}

pub fn unload() {
    *MODEL.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // Without this, glibc keeps most of the freed memory for itself.
    unsafe { libc::malloc_trim(0) };
}

fn level(x: &mut [f32]) {
    let n = x.len() as f64;
    let mean = x.iter().map(|&v| v as f64).sum::<f64>() / n;
    let spread = (x.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / n + 1e-5).sqrt();
    x.iter_mut().for_each(|v| *v = ((*v as f64 - mean) / spread) as f32);
}

fn chances(row: &[f32]) -> impl Iterator<Item = f32> {
    // Outputs 1 to 3 are padding and other marks that are never sung.
    let used = std::iter::once(row[0]).chain(row[4..].iter().copied());
    let top = used.clone().fold(f32::MIN, f32::max);
    let total = top + used.clone().map(|x| (x - top).exp()).sum::<f32>().ln();
    used.map(move |x| x - total).chain([0.])
}

pub fn emission(audio: &[f32]) -> Result<Emission> {
    let mut model = MODEL.lock().unwrap_or_else(|e| e.into_inner());
    if model.is_none() {
        *model = Some(open()?);
    }
    let session = model.as_mut().unwrap();
    // The model reads its whole input at once, so a full song needs too much memory.
    let (size, pad) = (20 * RATE, 2 * RATE);
    let mut out = vec![];
    for start in (0..audio.len()).step_by(size) {
        going()?;
        let left = start.min(pad);
        let mut chunk = audio[start - left..(start + size + pad).min(audio.len())].to_vec();
        chunk.resize(chunk.len().max(RATE), 0.);
        level(&mut chunk);
        let result = session.run(ort::inputs![Tensor::from_array(([1, chunk.len()], chunk))?])?;
        let all: Vec<f32> = result[0].try_extract_tensor::<f32>()?.1.chunks_exact(OUTPUTS).flat_map(chances).collect();
        let rest = &all[(left / 320 * SIZE).min(all.len())..];
        let keep = if start + size < audio.len() { (size / 320 * SIZE).min(rest.len()) } else { rest.len() };
        out.extend_from_slice(&rest[..keep]);
    }
    Ok(Emission(out))
}

// Same steps and tie rules as torchaudio's forced_align.
fn path(em: &[f32], ids: &[usize]) -> Vec<Option<usize>> {
    let (frames, states) = (em.len() / SIZE, 2 * ids.len() + 1);
    let at = |t: usize, i: usize| em[t * SIZE + if i % 2 == 0 { 0 } else { ids[i / 2] }];
    let mut back = vec![0u8; frames * states];
    let mut before = vec![f32::NEG_INFINITY; states];
    let mut now = before.clone();
    before[0] = at(0, 0);
    before[1] = at(0, 1);
    for t in 1..frames {
        for i in 0..states {
            let stay = before[i];
            let step = if i > 0 { before[i - 1] } else { f32::NEG_INFINITY };
            let skip = if i % 2 == 1 && i > 1 && ids[i / 2] != ids[i / 2 - 1] { before[i - 2] } else { f32::NEG_INFINITY };
            let (best, from) = if skip > step && skip > stay { (skip, 2) } else if step > stay && step > skip { (step, 1) } else { (stay, 0) };
            now[i] = best + at(t, i);
            back[t * states + i] = from;
        }
        std::mem::swap(&mut before, &mut now);
    }
    let mut i = if before[states - 1] > before[states - 2] { states - 1 } else { states - 2 };
    let mut out = vec![None; frames];
    for t in (0..frames).rev() {
        out[t] = (i % 2 == 1).then_some(i / 2);
        i -= back[t * states + i] as usize;
    }
    out
}

fn stretch(em: &Emission, start: f64, end: f64) -> &[f32] {
    let first = ((start.max(0.) / FRAME) as usize).min(em.frames());
    let last = ((end.max(0.) / FRAME) as usize).clamp(first, em.frames());
    &em.0[first * SIZE..last * SIZE]
}

pub fn likeness(em: &Emission, start: f64, end: f64, letters: &str) -> Option<f64> {
    let em = stretch(em, start, end);
    let ids: Vec<usize> = letters.chars().map(|c| LETTERS.find(c)).collect::<Option<_>>()?;
    let repeats = ids.windows(2).filter(|w| w[0] == w[1]).count();
    if ids.is_empty() || em.len() / SIZE < ids.len() + repeats {
        return None;
    }
    let total: f64 = path(em, &ids).into_iter().enumerate().map(|(t, l)| em[t * SIZE + l.map_or(0, |l| ids[l])] as f64).sum();
    Some(total / (em.len() / SIZE) as f64)
}

pub fn heard_letters(em: &Emission, start: f64, end: f64) -> String {
    let mut last = 0;
    stretch(em, start, end).chunks_exact(SIZE).filter_map(|row| {
        let best = (0..STAR).reduce(|a, b| if row[b] > row[a] { b } else { a })?;
        let new = best != last && best != 0;
        last = best;
        new.then(|| LETTERS.as_bytes()[best] as char)
    }).collect()
}

pub fn align<S: AsRef<str>>(em: &Emission, start: f64, end: f64, pieces: &[S]) -> Option<Vec<(f64, f64, f64)>> {
    let first = ((start.max(0.) / FRAME) as usize).min(em.frames());
    let last = ((end.max(0.) / FRAME) as usize).clamp(first, em.frames());
    let em = &em.0[first * SIZE..last * SIZE];
    let (mut ids, mut own) = (vec![STAR], vec![None]);
    for (i, piece) in pieces.iter().enumerate() {
        for c in piece.as_ref().chars() {
            ids.push(LETTERS.find(c)?);
            own.push(Some(i));
        }
    }
    ids.push(STAR);
    own.push(None);
    let repeats = ids.windows(2).filter(|w| w[0] == w[1]).count();
    if ids.len() == 2 || em.len() / SIZE < ids.len() + repeats {
        return None;
    }
    // Per letter: first frame, last frame, summed probability, frames
    let mut spans = vec![(usize::MAX, 0, 0f64, 0); ids.len()];
    for (t, letter) in path(em, &ids).into_iter().enumerate() {
        if let Some(l) = letter {
            let s = &mut spans[l];
            *s = (s.0.min(t), t + 1, s.2 + em[t * SIZE + ids[l]].exp() as f64, s.3 + 1);
        }
    }
    (0..pieces.len()).map(|i| {
        let own: Vec<_> = spans.iter().zip(&own).filter(|(_, o)| **o == Some(i)).map(|(s, _)| s).collect();
        let score = own.iter().map(|s| s.2 / s.3.max(1) as f64).sum::<f64>() / own.len() as f64;
        Some(((first + own.first()?.0) as f64 * FRAME, (first + own.last()?.1) as f64 * FRAME, score))
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs the timing model"]
    fn works_again_after_unloading() {
        let video = || std::fs::read_to_string("/sys/class/drm/card1/device/mem_info_vram_used").map_or(0, |s| s.trim().parse::<u64>().unwrap() >> 20);
        for _ in 0..3 {
            assert!(emission(&vec![0.01; RATE * 3]).unwrap().frames() > 100);
            let loaded = video();
            unload();
            println!("video memory: {loaded} MB loaded, {} MB after unloading", video());
        }
    }
}
