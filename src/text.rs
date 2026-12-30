use std::{collections::HashMap, sync::LazyLock};

use fancy_regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use uroman::{Uroman, rom_format};

use crate::{audio::data, mecab::{Tagger, Word}};

const SHORTEST: f64 = 0.30;
const LONG_NOTE: f64 = 0.55;

#[macro_export]
macro_rules! re {
    ($p:expr) => {{
        static R: std::sync::LazyLock<fancy_regex::Regex> = std::sync::LazyLock::new(|| fancy_regex::Regex::new($p).unwrap());
        &*R
    }};
}

pub fn has(r: &Regex, s: &str) -> bool {
    r.is_match(s).unwrap_or(false)
}

fn count(r: &Regex, s: &str) -> i32 {
    r.find_iter(s).count() as i32
}

static TAGGER: LazyLock<Tagger> = LazyLock::new(|| Tagger::open(&data().join("models/unidic")).expect("the Japanese dictionary is missing or damaged"));
static ROMAN: LazyLock<Uroman> = LazyLock::new(Uroman::new);
static SPOKEN: LazyLock<HashMap<&str, Vec<usize>>> = LazyLock::new(|| {
    let mut out: HashMap<&str, Vec<usize>> = HashMap::new();
    for line in include_str!("../data/cmudict.dict").lines() {
        let mut parts = line.split('#').next().unwrap().split_whitespace();
        if let Some(word) = parts.next() {
            out.entry(word.split('(').next().unwrap()).or_default().push(parts.filter(|p| p.ends_with(|c: char| c.is_ascii_digit())).count());
        }
    }
    out
});
static READINGS: LazyLock<HashMap<String, Vec<(String, String)>>> = LazyLock::new(|| {
    let mut out = HashMap::from([("鋭い".into(), vec![("鋭".into(), "する".into()), ("い".into(), "どい".into())])]);
    if let Ok(own) = std::fs::read_to_string(data().join("readings.json")) {
        out.extend(serde_json::from_str::<HashMap<String, Vec<(String, String)>>>(&own).expect("readings.json is not valid"));
    }
    out
});

pub fn japanese(s: &str) -> bool {
    has(re!("[ぁ-ゖァ-ヺー々〆一-鿿]"), s)
}

fn kanji(s: &str) -> bool {
    has(re!("[々〆一-鿿]"), s)
}

fn hangul(s: &str) -> bool {
    has(re!("[가-힣]"), s)
}

fn hiragana(s: &str) -> String {
    s.chars().map(|c| if ('ァ'..='ヶ').contains(&c) { char::from_u32(c as u32 - 0x60).unwrap() } else { c }).collect()
}

const KANA: &str = "きゃkya きゅkyu きょkyo ぎゃgya ぎゅgyu ぎょgyo しゃsha しゅshu しょsho じゃja じゅju じょjo ちゃcha ちゅchu ちょcho にゃnya にゅnyu にょnyo ひゃhya ひゅhyu ひょhyo ふぁfa ふぃfi ふぇfe ふぉfo みゃmya みゅmyu みょmyo りゃrya りゅryu りょryo びゃbya びゅbyu びょbyo ぴゃpya ぴゅpyu ぴょpyo ゔぁva ゔぃvi ゔぅvuu ゔぇve ゔぉvo がga ぎgi ぐgu げge ごgo ざza じji ずzu ぜze ぞzo だda ぢji づzu でde どdo ばba びbi ぶbu べbe ぼbo ぱpa ぴpi ぷpu ぺpe ぽpo かka きki くku けke こko さsa しshi すsu せse そso たta ちchi つtsu てte とto なna にni ぬnu ねne のno はha ひhi ふfu へhe ほho まma みmi むmu めme もmo らra りri るru れre ろro やya ゆyu よyo わwa ゐwi をwo ゑwe ゃya ゅyu ょyo ぁa ぃi ぅu ぇe ぉo ゎwa ゔvu ゕka あa いi うu えe おo んn";

fn kana_letters(s: &str) -> String {
    static TABLE: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| KANA.split(' ').map(|x| x.split_at(x.find(|c: char| c.is_ascii()).unwrap())).collect());
    let (mut out, mut rest) = (String::new(), s);
    while let Some(c) = rest.chars().next() {
        let one = c.len_utf8();
        let two = one + rest[one..].chars().next().map_or(0, char::len_utf8);
        let (size, letters) = [two, one].into_iter().find_map(|n| TABLE.get(&rest[..n]).map(|l| (n, *l))).unwrap_or((one, &rest[..one]));
        out += letters;
        rest = &rest[size..];
    }
    out
}

pub fn key(word: &str, lang: &str) -> String {
    let mut word = word.to_lowercase().replace('’', "'");
    if lang == "ja" {
        word = TAGGER.words(&word).iter().map(Word::spoken).collect();
    }
    re!(r"[^\w']|_").replace_all(&word, "").trim_matches('\'').to_string()
}

pub fn words(text: &str, lang: &str) -> Vec<(String, String)> {
    let split: Vec<String> = match lang {
        "ja" => TAGGER.words(text).into_iter().map(|w| w.surface).collect(),
        "zh" | "yue" | "th" => text.chars().filter(|c| !c.is_whitespace()).map(String::from).collect(),
        _ => text.split_whitespace().map(String::from).collect(),
    };
    split.into_iter().map(|w| (key(&w, lang), w)).filter(|(k, _)| !k.is_empty()).collect()
}

fn english_number(n: u64) -> String {
    const SMALL: [&str; 20] = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen"];
    const TENS: [&str; 10] = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
    let joined = |unit: u64, name: &str| {
        let rest = n % unit;
        let and = if rest == 0 { String::new() } else { format!("{}{}", if rest < 100 { " and " } else { " " }, english_number(rest)) };
        format!("{} {name}{and}", english_number(n / unit))
    };
    match n {
        0..20 => SMALL[n as usize].into(),
        20..100 => format!("{} {}", TENS[n as usize / 10], if n % 10 > 0 { SMALL[n as usize % 10] } else { "" }),
        100..1000 => joined(100, "hundred"),
        1000..1_000_000 => joined(1000, "thousand"),
        1_000_000..1_000_000_000 => joined(1_000_000, "million"),
        _ => joined(1_000_000_000, "billion"),
    }
}

fn korean_number(n: u64) -> String {
    const DIGITS: [&str; 10] = ["", "일", "이", "삼", "사", "오", "육", "칠", "팔", "구"];
    if n == 0 {
        return "영".into();
    }
    if let Some((unit, name)) = [(100_000_000, "억"), (10_000, "만")].into_iter().find(|(u, _)| n >= *u) {
        let many = n / unit;
        return format!("{}{name}{}", if many > 1 { korean_number(many) } else { String::new() }, if n % unit > 0 { korean_number(n % unit) } else { String::new() });
    }
    [(1000, "천"), (100, "백"), (10, "십")].iter().map(|&(u, name)| match n / u % 10 {
        0 => String::new(),
        1 => name.into(),
        d => format!("{}{name}", DIGITS[d as usize]),
    }).collect::<String>() + DIGITS[n as usize % 10]
}

pub fn letters(text: &str, lang: &str, kana: Option<&str>) -> String {
    let mut text = text.to_string();
    if lang == "ja" && (kana.is_some() || japanese(&text)) {
        let kana = kana.map(String::from).unwrap_or_else(|| TAGGER.words(&text).iter().map(Word::spoken).collect());
        text = kana_letters(&hiragana(&kana).replace(['っ', 'ー'], ""));
    }
    // shortcut: digits are only read out in English and Korean, add a language when its songs contain numbers
    let text = re!(r"\d+").replace_all(&text, |m: &Captures<str>| match (lang, m[0].parse::<u64>()) {
        ("en", Ok(n @ 1100..2000)) => match n % 100 {
            0 => format!(" {} hundred ", english_number(n / 100)),
            r => format!(" {} {}{} ", english_number(n / 100), if r < 10 { "oh " } else { "" }, english_number(r)),
        },
        ("en", Ok(n)) => format!(" {} ", english_number(n)),
        ("ko", Ok(n)) => format!(" {} ", korean_number(n)),
        _ => " ".into(),
    });
    ROMAN.romanize_string::<rom_format::Str>(&text, None).to_string().to_lowercase().chars().filter(char::is_ascii_lowercase).collect()
}

pub fn syllables(word: &str) -> Vec<String> {
    let whole = || vec![word.to_string()];
    let Ok(Some(m)) = re!(r"(?s)^([^A-Za-z]*)([A-Za-z']+)(.*)$").captures(word) else { return whole() };
    let (before, middle, after) = (&m[1], &m[2], &m[3]);
    let core = re!("in'$").replace(&middle.to_lowercase(), "ing").trim_end_matches('\'').to_string();
    for start in ["some", "every"] {
        // Compounds, where the usual rules would give "so-meone".
        if core.starts_with(start) && core.len() > start.len() + 2 {
            let (a, b) = word.split_at(start.len() + before.len());
            return [syllables(a), syllables(b)].concat();
        }
    }
    let mut vowels: Vec<(usize, usize)> = re!(r"[aeiou]*y(?=ings?$)|[aeiou]+(?=ings?$)|[aeiou]y(?![aeiou])|(?<![aeiou])y(?![aeiou])|[aeiou]+").find_iter(&core).flatten().map(|v| (v.start(), v.end())).collect();
    let known = SPOKEN.get(core.as_str());
    let mut counts = known.cloned().unwrap_or_else(|| vec![0]);
    counts.sort();
    counts.dedup();
    if has(re!(r"[aiou]re$"), &core) {
        counts[0] = counts[0].min(vowels.len().saturating_sub(1));
    }
    if vowels.len() > 1 && has(re!(r"[^aeiou]e('?[sd])?$"), &core) && !has(re!(r"[^aeiourlw]le('?[sd])?$"), &core) {
        // In "science" and "exfoliate" the count matches by accident: "ie" is two sounds and the last e is none.
        if vowels.len() > counts[0].max(1) || has(re!(r"(ie|ua)nce$|iate$"), &core) {
            vowels.pop();
        }
    }
    let mut silent = vec![];
    // "every" is sung "ev-ry" and "limelight" "lime-light": these middle vowels make no sound
    for pattern in [re!(r"(?<=.)[eo](?=r[aeiouy])"), re!(r"(?<=[aeiouy][^aeiouy])e(?=[^aeiouyrx])")] {
        for v in pattern.find_iter(&core).flatten() {
            if known.is_some() && vowels.len() > counts[0] && let Some(i) = vowels.iter().position(|&x| x == (v.start(), v.end())) {
                vowels.remove(i);
                silent.push(v.end());
            }
        }
    }
    let negated = core.ends_with("n't") && known.is_some() && *counts.last().unwrap() == vowels.len() + 1;
    if known.is_some() && !negated && !counts.contains(&vowels.len()) {
        return whole();
    }
    let mut cuts = vec![0];
    for w in vowels.windows(2) {
        let (a, b) = (w[0].1, w[1].0);
        let (between, following) = (&core[a..b], &core[b..]);
        let cut = if let Some(&e) = silent.iter().find(|&&e| a < e && e < b) {
            e
        } else if ["ing", "ings"].contains(&following) && !between.ends_with("th") {
            b - has(re!(r"([bdgkmnprt])\1$"), between) as usize
        } else if between == "gh" || (core[..b].ends_with("with") || core[..b].ends_with("out")) && following.starts_with("out") {
            b
        } else if (between.len() > 1 && has(re!(r"[bcdfgkpstz]l$"), between) && following.starts_with('e') && following.len() <= 3)
            || (between.len() > 1 && has(re!(r"(th|ch|sh|ph|wh|[bcdfgkpt]r|[bcfgkp]l|qu|tw|sw|(?<=.)s[tpk])$"), between) && !has(re!(r"^s[tpk]$"), between))
        {
            b - 2
        } else {
            b - between.len().min(1)
        };
        cuts.push(cut - (cut > 0 && core.as_bytes()[cut - 1] == b'\'') as usize);
    }
    if negated {
        cuts.push(core.len() - 3);
    }
    cuts.push(middle.len());
    if cuts.windows(2).any(|w| w[0] >= w[1]) {
        return whole();
    }
    let mut parts: Vec<String> = cuts.windows(2).map(|w| middle[w[0]..w[1]].to_string()).collect();
    parts[0].insert_str(0, before);
    parts.last_mut().unwrap().push_str(after);
    parts
}

fn kana_units(word: &Word) -> Vec<(String, Option<String>)> {
    let surface = word.surface.as_str();
    let whole = |reading: Option<String>| vec![(surface.to_string(), reading)];
    if let Some(own) = READINGS.get(surface) {
        return own.iter().map(|(t, r)| (t.clone(), Some(r.clone()))).collect();
    }
    if !japanese(surface) {
        return whole(None);
    }
    if word.kind().0 == "助詞" && let Some(said) = match surface { "は" => Some("わ"), "へ" => Some("え"), _ => None } {
        return whole(Some(said.into()));
    }
    let pieces: Vec<&str> = re!("[々〆一-鿿]+|[ぁ-ゖァ-ヺー][ゃゅょぁぃぅぇぉっャュョァィゥェォッー]*").find_iter(surface).flatten().map(|m| m.as_str()).collect();
    let Some(reading) = word.kana().filter(|r| !r.is_empty() && pieces.concat() == surface).map(hiragana) else { return whole(None) };
    let pattern: String = pieces.iter().map(|p| if kanji(p) { "(.+?)".into() } else { format!("({})", fancy_regex::escape(&hiragana(p))) }).collect();
    match Regex::new(&format!("^{pattern}$")).unwrap().captures(reading.as_str()) {
        Ok(Some(m)) => pieces.iter().enumerate().map(|(i, p)| (p.to_string(), Some(m[i + 1].replace('を', "お")))).collect(),
        _ => whole(Some(reading.clone())),
    }
}

// begins: how strongly a highlight should begin here, 0 inside a word. A space ends a word.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Unit {
    pub text: String,
    #[serde(default)]
    pub roman: String,
    #[serde(default)]
    pub begins: f64,
    #[serde(default)]
    pub backing: bool,
    pub start: f64,
    #[serde(default, rename = "match")]
    pub fit: f64,
    #[serde(default)]
    pub doubt: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub snapped: bool,
}

pub fn units(line: &str, lang: &str) -> Vec<Unit> {
    // shortcut: only the old-style characters seen so far, extend when lyrics contain others
    let modern = |c| match c { '氣' => '気', '銳' => '鋭', '壞' => '壊', '雜' => '雑', '關' => '関', c => c };
    let line: String = if lang == "ja" { line.chars().map(modern).collect() } else { line.into() };
    let mut out: Vec<Unit> = vec![];
    for chunk in line.split_whitespace() {
        let mut pieces: Vec<(String, String, f64)> = vec![];
        let first = |i: usize| if i == 0 { 1.5 } else { 0. };
        if lang == "ja" && japanese(chunk) {
            for w in TAGGER.words(chunk) {
                let (kind, detail) = w.kind();
                let minor = ["助詞", "助動詞", "接尾辞"].contains(&kind) || detail == "非自立可能";
                for (i, (text, kana)) in kana_units(&w).into_iter().enumerate() {
                    let roman = letters(&text, lang, kana.as_deref());
                    pieces.push((text, roman, if i > 0 { 0. } else if minor { 0.35 } else { 1.5 }));
                }
            }
            for (start, _) in chunk.match_indices("だって") {
                let mut at = 0;
                for p in &mut pieces {
                    if at == start {
                        p.2 = 1.5;
                    }
                    at += p.0.len();
                }
            }
        } else if hangul(chunk) {
            for (i, m) in re!("[가-힣]|[^가-힣]+").find_iter(chunk).flatten().enumerate() {
                pieces.push((m.as_str().into(), letters(m.as_str(), "ko", None), first(i)));
            }
        } else if kanji(chunk) {
            pieces = chunk.chars().map(|c| (c.to_string(), letters(&c.to_string(), lang, None), 1.5)).collect();
        } else {
            let split = if lang == "en" || chunk.is_ascii() { syllables(chunk) } else { vec![chunk.into()] };
            for (i, text) in split.into_iter().enumerate() {
                let roman = letters(&text, if chunk.is_ascii() { "en" } else { lang }, None);
                pieces.push((text, roman, first(i)));
            }
        }
        let (from, mut lead) = (out.len(), String::new());
        for (text, roman, begins) in pieces {
            if !roman.is_empty() {
                out.push(Unit { text: std::mem::take(&mut lead) + &text, roman, begins, ..Default::default() });
            } else if out.len() > from {
                out.last_mut().unwrap().text += &text;
            } else {
                lead += &text;
            }
        }
        if out.len() > from {
            out.last_mut().unwrap().text += &(lead + " ");
        }
    }
    if let Some(u) = out.last_mut() {
        u.text.truncate(u.text.trim_end().len());
    }
    out
}

pub fn lead(text: &str) -> String {
    let rest = re!(r"[(（][^)）]*[)）]?").replace_all(text, " ");
    let kept = if has(re!(r"\w"), &rest) { &*rest } else { text };
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn mark_backing(line: &mut [Unit]) {
    let balance = |s: &str| count(re!(r"[(（]"), s) - count(re!(r"[)）]"), s);
    let mut depth = 0;
    for u in line.iter_mut() {
        let at = u.text.find(|c: char| c.is_alphanumeric() || c == '_').unwrap_or(u.text.len());
        depth += balance(&u.text[..at]);
        u.backing = depth > 0;
        depth = (depth + balance(&u.text[at..])).max(0);
    }
    if line.iter().all(|u| u.backing) {
        line.iter_mut().for_each(|u| u.backing = false);
    }
}

pub fn group(line: &[Unit], end: f64) -> Vec<(f64, String)> {
    let n = line.len();
    let times: Vec<f64> = line.iter().map(|u| u.start).chain([end]).collect();
    let cost = |i: usize, j: usize| {
        let length = times[j] - times[i];
        let mut c = 25. * (SHORTEST - length).max(0.) + if line[i].begins != 0. { 0. } else { 0.8 };
        for k in i + 1..j {
            c += line[k].begins + 5. * (times[k] - times[k - 1] - LONG_NOTE).max(0.) + 5. * (times[k + 1] - times[k] - LONG_NOTE).max(0.);
            c += if line[k - 1].text.ends_with(' ') { 1000. } else { 0. };
        }
        if j < n && line[j].begins == 0. && line[i + 1..j].iter().any(|u| u.begins != 0.) {
            c += 2.;
        }
        c + if j - i > 1 { 0.6 * (length - 0.9).max(0.) } else { 0. }
    };
    let mut best = vec![(0., 0)];
    for j in 1..=n {
        best.push((j.saturating_sub(12)..j).map(|i| (best[i].0 + cost(i, j), i)).reduce(|a, b| if b.0 < a.0 { b } else { a }).unwrap());
    }
    let (mut out, mut j) = (vec![], n);
    while j > 0 {
        let i = best[j].1;
        out.push((times[i], line[i..j].iter().map(|u| u.text.as_str()).collect()));
        j = i;
    }
    out.reverse();
    out
}

// The rules and tables of peebify's Romanizer.swift, so both show the same.
const ONSETS: [&str; 19] = ["g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t", "p", "h"];
const VOWELS: [&str; 21] = ["a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo", "we", "wi", "yu", "eu", "ui", "i"];
const ENDS: [&str; 28] = ["", "k", "k", "k", "n", "n", "n", "t", "l", "k", "m", "l", "l", "l", "p", "l", "m", "p", "p", "t", "t", "ng", "t", "t", "k", "t", "p", ""];
const LINKS: [(&str, &str); 28] = [("", ""), ("", "g"), ("", "kk"), ("k", "s"), ("", "n"), ("n", "j"), ("", "n"), ("", "d"), ("", "r"), ("l", "g"), ("l", "m"), ("l", "b"), ("l", "s"), ("l", "t"), ("l", "p"), ("", "r"), ("", "m"), ("", "b"), ("p", "s"), ("", "s"), ("", "ss"), ("ng", ""), ("", "j"), ("", "ch"), ("", "k"), ("", "t"), ("", "p"), ("", "")];

fn korean_sounds(word: &str) -> Vec<String> {
    let codes: Vec<usize> = word.chars().map(|c| c as usize - 0xAC00).collect();
    let mut onset = ONSETS[codes[0] / 588];
    let mut out = vec![];
    for (i, c) in codes.iter().enumerate() {
        let (mut piece, end) = (format!("{onset}{}", VOWELS[c / 28 % 21]), c % 28);
        let mut coda = ENDS[end];
        if let Some(following) = codes.get(i + 1) {
            onset = ONSETS[following / 588];
            if onset.is_empty() {
                (coda, onset) = LINKS[end];
                if following / 28 % 21 == 20 {
                    onset = match onset { "d" => "j", "t" => "ch", o => o };
                }
            } else if [6, 15, 27].contains(&end) && ["g", "d", "j", "s"].contains(&onset) {
                onset = match onset { "g" => "k", "d" => "t", "j" => "ch", _ => "ss" };
            } else if ["n", "m", "r"].contains(&onset) {
                if onset == "r" && ["n", "l"].contains(&coda) {
                    (coda, onset) = ("l", "l");
                } else if onset == "r" && !coda.is_empty() {
                    onset = "n";
                } else if onset == "n" && coda == "l" {
                    onset = "l";
                }
                coda = match coda { "k" => "ng", "t" => "n", "p" => "m", c => c };
            }
        }
        piece += coda;
        out.push(piece);
    }
    out
}

pub fn sounds(line: &str, lang: &str) -> Option<Vec<String>> {
    if !hangul(line) && !japanese(line) {
        return None;
    }
    if !japanese(line) {
        let mut out = vec![];
        for m in re!("[가-힣]+|[^가-힣]").find_iter(&line.replace('\n', " ")).flatten() {
            if hangul(m.as_str()) { out.extend(korean_sounds(m.as_str())) } else { out.push(m.as_str().into()) }
        }
        return Some(out);
    }
    let pieces = units(line, lang);
    if pieces.iter().map(|u| u.text.chars().count()).sum::<usize>() != line.chars().count() {
        return None;
    }
    let mut out = vec![];
    for u in pieces {
        let own = u.text.trim_end();
        if own.is_ascii() {
            out.extend(u.text.chars().map(String::from));
        } else {
            let n = own.chars().count();
            out.push(u.roman.clone());
            out.extend(vec![String::new(); n - 1]);
            out.extend(vec![" ".to_string(); u.text.chars().count() - n]);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timed(line: &str, lengths: &[f64], lang: &str) -> String {
        let mut us = units(line, lang);
        assert_eq!(us.len(), lengths.len());
        let mut t = 0.;
        for (u, n) in us.iter_mut().zip(lengths) {
            u.start = t;
            t += n;
        }
        group(&us, t).iter().map(|(_, x)| x.trim()).collect::<Vec<_>>().join("|")
    }

    #[test]
    fn corrections_made_by_ear() {
        assert_eq!(timed("鋭い棘", &[0.70, 0.88, 0.80], "ja"), "鋭|い|棘");
        assert_eq!(units("鋭い棘", "ja").iter().map(|u| u.roman.as_str()).collect::<Vec<_>>(), ["suru", "doi", "toge"]);
        assert_eq!(timed("刺さる", &[0.42, 0.44, 0.82], "ja"), "刺さ|る");
        assert_eq!(timed("愛だって", &[0.34, 0.41, 0.45], "ja"), "愛|だって");
        assert_eq!(timed("負けない", &[0.20, 0.24, 0.30, 0.26], "ja"), "負け|ない");
        assert_eq!(timed("so I am", &[0.05, 0.05, 0.5], "en"), "so|I|am");
    }

    #[test]
    fn splits_words_as_they_are_sung() {
        let want = "with|out look|ing eve|ry no|thing ci|ty no|tic|ing try|ing may|be be|tween ne|ver sus|pen|ded si|lence re|fuse e|nough you're fire qzx lime|light some|thing some|times lone|ly eve|ry|where mo|ment hap|pened lo|ver im|por|tant could|n't go|ing be|ing some|one un|der|stand re|wire lit|tle tes|ta|ros|sa some|where don't a|gain lay|ing your|self should|'ve high|er land|lord pop|ping call|ing go|in' play|in' yeah wan|ted ta|ble science";
        for w in want.split(' ') {
            assert_eq!(syllables(&w.replace('|', "")).join("|"), w);
        }
    }

    #[test]
    fn keeps_and_marks_backing_vocals() {
        let flags = |line| {
            let mut us = units(line, "en");
            mark_backing(&mut us);
            us.iter().map(|u| if u.backing { 'x' } else { '.' }).collect::<String>()
        };
        assert_eq!(flags("Get out (he's all) of (it)"), "..xx.x");
        assert_eq!(flags("(Hey you)"), "..");
        assert_eq!(lead("Get out (he's all) of"), "Get out of");
        assert_eq!(lead("(Hey)"), "(Hey)");
    }

    #[test]
    fn korean_reads_as_it_sounds() {
        for (word, sound) in [("같이", "gachi"), ("좋아해", "joahae"), ("괜찮아", "gwaenchana"), ("있어", "isseo"), ("독립", "dongnip"), ("신라", "silla"), ("좋다", "jota"), ("한국말", "hangungmal")] {
            assert_eq!(korean_sounds(word).concat(), sound);
        }
        assert_eq!(sounds("only English", "ko"), None);
        assert_eq!(sounds("今日は WHY", "ja").unwrap().concat(), "kyouwa WHY");
    }
}
