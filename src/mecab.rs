use std::{fs::File, path::Path};

use anyhow::{Result, ensure};
use memmap2::Mmap;

#[derive(Clone, Debug)]
pub struct Word {
    pub surface: String,
    features: Vec<String>,
}

impl Word {
    fn feature(&self, i: usize) -> Option<&str> {
        self.features.get(i).map(String::as_str)
    }
    pub fn kind(&self) -> (&str, &str) {
        (self.feature(0).unwrap_or(""), self.feature(1).unwrap_or(""))
    }
    pub fn spoken(&self) -> &str {
        self.feature(9).filter(|s| !s.is_empty()).unwrap_or(&self.surface)
    }
    pub fn kana(&self) -> Option<&str> {
        self.feature(17)
    }
}

struct Dictionary {
    file: Mmap,
    tokens: usize,
    features: usize,
}

#[derive(Clone, Copy)]
struct Token {
    left: u16,
    right: u16,
    cost: i16,
    feature: usize,
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

const HEADER: usize = 72;

impl Dictionary {
    fn open(path: &Path) -> Result<Self> {
        // Safety: the file is ours and nothing rewrites it while the program runs.
        let file = unsafe { Mmap::map(&File::open(path)?)? };
        ensure!(file.len() > HEADER && u32_at(&file, 0) ^ 0xef718f77 == file.len() as u32, "{} is damaged", path.display());
        let tokens = HEADER + u32_at(&file, 24) as usize;
        let features = tokens + u32_at(&file, 28) as usize;
        Ok(Self { file, tokens, features })
    }

    fn unit(&self, i: usize) -> (i32, u32) {
        let at = HEADER + i * 8;
        if at + 8 > self.tokens { (0, u32::MAX) } else { (u32_at(&self.file, at) as i32, u32_at(&self.file, at + 4)) }
    }

    fn prefixes(&self, text: &[u8]) -> Vec<(usize, Vec<Token>)> {
        let mut out = vec![];
        let mut b = self.unit(0).0;
        for i in 0..=text.len() {
            let (base, check) = self.unit(b as usize);
            if check == b as u32 && base < 0 {
                let value = (-base - 1) as usize;
                out.push((i, (0..value & 0xff).map(|k| self.token((value >> 8) + k)).collect()));
            }
            let Some(&byte) = text.get(i) else { break };
            let (base, check) = self.unit(b as usize + byte as usize + 1);
            if check != b as u32 {
                break;
            }
            b = base;
        }
        out
    }

    fn token(&self, i: usize) -> Token {
        let (f, at) = (&self.file, self.tokens + i * 16);
        Token { left: u16_at(f, at), right: u16_at(f, at + 2), cost: u16_at(f, at + 6) as i16, feature: u32_at(f, at + 8) as usize }
    }

    fn features(&self, token: &Token) -> Vec<String> {
        let raw = &self.file[self.features + token.feature..];
        let raw = String::from_utf8_lossy(&raw[..raw.iter().position(|&b| b == 0).unwrap_or(raw.len())]).into_owned();
        let (mut out, mut quoted) = (vec![String::new()], false);
        for c in raw.chars() {
            match c {
                '"' => quoted = !quoted,
                ',' if !quoted => out.push(String::new()),
                c => out.last_mut().unwrap().push(c),
            }
        }
        out
    }
}

#[derive(Clone, Copy)]
struct Kind {
    types: u32,
    default: usize,
    length: u32,
    group: bool,
    invoke: bool,
}

struct Node {
    start: usize,
    end: usize,
    token: Token,
    known: bool,
    before: usize,
    cost: i64,
}

pub struct Tagger {
    system: Dictionary,
    unknown: Dictionary,
    matrix: Mmap,
    chars: Mmap,
    kinds: Vec<Vec<Token>>,
    space: u32,
}

impl Tagger {
    pub fn open(folder: &Path) -> Result<Self> {
        // Safety: as above.
        let map = |name| -> Result<Mmap> { Ok(unsafe { Mmap::map(&File::open(folder.join(name))?)? }) };
        let (system, unknown, matrix, chars) = (Dictionary::open(&folder.join("sys.dic"))?, Dictionary::open(&folder.join("unk.dic"))?, map("matrix.bin")?, map("char.bin")?);
        let names: Vec<&[u8]> = (0..u32_at(&chars, 0) as usize).map(|i| chars[4 + i * 32..36 + i * 32].split(|&b| b == 0).next().unwrap()).collect();
        let kinds = names.iter().map(|n| unknown.prefixes(n).into_iter().find(|(l, _)| *l == n.len()).map(|(_, t)| t).unwrap_or_default()).collect();
        let mut tagger = Self { system, unknown, matrix, chars, kinds, space: 0 };
        tagger.space = tagger.kind(' ').types;
        Ok(tagger)
    }

    fn kind(&self, c: char) -> Kind {
        let c = if (c as u32) < 0xffff { c as usize } else { 0 };
        let v = u32_at(&self.chars, 4 + u32_at(&self.chars, 0) as usize * 32 + c * 4);
        Kind { types: v & 0x3ffff, default: (v >> 18 & 0xff) as usize, length: v >> 26 & 0xf, group: v >> 30 & 1 == 1, invoke: v >> 31 == 1 }
    }

    fn skip(&self, text: &str, mut at: usize, mut types: u32) -> (usize, usize) {
        let mut n = 0;
        for c in text[at..].chars() {
            let k = self.kind(c);
            if k.types & types == 0 {
                break;
            }
            at += c.len_utf8();
            n += 1;
            types = k.types;
        }
        (at, n)
    }

    fn candidates(&self, text: &str, from: usize) -> Vec<(usize, usize, Token, bool)> {
        let (start, _) = self.skip(text, from, self.space);
        let mut out = vec![];
        let Some(first) = text[start..].chars().next() else { return out };
        for (length, tokens) in self.system.prefixes(&text.as_bytes()[start..]) {
            out.extend(tokens.into_iter().map(|t| (start, start + length, t, true)));
        }
        let kind = self.kind(first);
        if !out.is_empty() && !kind.invoke {
            return out;
        }
        let found = !out.is_empty();
        let mut add = |end: usize| out.extend(self.kinds[kind.default].iter().map(|&t| (start, end, t, false)));
        let mut end = start + first.len_utf8();
        let mut grouped = 0;
        let mut added = false;
        if kind.group {
            let (stop, n) = self.skip(text, end, kind.types);
            if n <= 24 {
                add(stop);
                added = true;
            }
            grouped = stop;
        }
        for _ in 0..kind.length {
            if end == grouped {
                break;
            }
            add(end);
            added = true;
            match text[end..].chars().next() {
                Some(c) if self.kind(c).types & kind.types != 0 => end += c.len_utf8(),
                _ => break,
            }
        }
        if !found && !added {
            add(start + first.len_utf8());
        }
        out
    }

    pub fn readings(&self, text: &str) -> Vec<(usize, String)> {
        self.system.prefixes(text.as_bytes()).into_iter().flat_map(|(n, tokens)| tokens.into_iter().map(move |t| (n, t))).filter_map(|(n, t)| {
            let word = Word { surface: text[..n].to_string(), features: self.system.features(&t) };
            word.kana().filter(|k| !k.is_empty()).map(|k| (n, k.to_string()))
        }).collect()
    }

    pub fn words(&self, text: &str) -> Vec<Word> {
        let size = u16_at(&self.matrix, 0) as usize;
        let join = |right: u16, left: u16| u16_at(&self.matrix, 4 + 2 * (right as usize + size * left as usize)) as i16 as i64;
        let edge = Token { left: 0, right: 0, cost: 0, feature: 0 };
        let mut nodes = vec![Node { start: 0, end: 0, token: edge, known: true, before: 0, cost: 0 }];
        let mut ending = vec![vec![]; text.len() + 1];
        ending[0].push(0usize);
        // The newest wins a tie, as in MeCab.
        let best = |nodes: &[Node], ends: &[usize], left: u16| ends.iter().rev().map(|&i| (nodes[i].cost + join(nodes[i].token.right, left), i)).reduce(|a, b| if b.0 < a.0 { b } else { a });
        for at in 0..text.len() {
            if ending[at].is_empty() {
                continue;
            }
            for (start, end, token, known) in self.candidates(text, at).into_iter().rev() {
                let (cost, before) = best(&nodes, &ending[at], token.left).unwrap();
                ending[end].push(nodes.len());
                nodes.push(Node { start, end, token, known, before, cost: cost + token.cost as i64 });
            }
        }
        let Some(last) = ending.iter().rposition(|e| !e.is_empty()) else { return vec![] };
        let mut i = best(&nodes, &ending[last], 0).unwrap().1;
        let mut out = vec![];
        while i != 0 {
            let n = &nodes[i];
            let source = if n.known { &self.system } else { &self.unknown };
            out.push(Word { surface: text[n.start..n.end].to_string(), features: source.features(&n.token) });
            i = n.before;
        }
        out.reverse();
        out
    }
}
