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

pub fn has_kanji(s: &str) -> bool {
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

pub fn latin(kana: &str) -> String {
    re!("っ([a-z])").replace_all(&kana_letters(kana), |m: &Captures<str>| if &m[1] == "c" { "tc".into() } else { m[1].repeat(2) }).into_owned()
}

pub fn kana_from(typed: &str) -> Option<String> {
    static TABLE: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
        let mut out = HashMap::new();
        for (kana, latin) in KANA.split(' ').map(|x| x.split_at(x.find(|c: char| c.is_ascii()).unwrap())).filter(|(k, _)| !["ゃ", "ゅ", "ょ", "ぁ", "ぃ", "ぅ", "ぇ", "ぉ", "ゎ", "ゕ"].contains(k)) {
            out.entry(latin).or_insert(kana);
        }
        out
    });
    let typed = hiragana(&typed.trim().to_lowercase());
    let (mut out, mut rest) = (String::new(), typed.as_str());
    while let Some(c) = rest.chars().next() {
        if ('ぁ'..='ゖ').contains(&c) || c == 'ー' {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        } else if let Some((n, kana)) = [3, 2, 1].into_iter().find_map(|n| rest.get(..n).filter(|r| *r != "n").and_then(|r| TABLE.get(r)).map(|k| (n, *k))) {
            out += kana;
            rest = &rest[n..];
        } else if c == 'n' {
            out.push('ん');
            rest = rest[1..].trim_start_matches('\'');
        } else if c.is_ascii_alphabetic() && rest[1..].starts_with(if c == 't' && rest[1..].starts_with("ch") { 'c' } else { c }) {
            out.push('っ');
            rest = &rest[1..];
        } else {
            return None;
        }
    }
    (!out.is_empty()).then_some(out)
}

// Only kana after kanji is a reading. Korean and Chinese put titles in the same brackets.
fn ruby() -> &'static Regex {
    re!("(?:｜([^｜《》\\s]+)|([々〆一-鿿]+))《([ぁ-ゖァ-ヺー]+)》")
}

pub fn plain(text: &str) -> String {
    ruby().replace_all(text, "$1$2").into_owned()
}

fn bracketed() -> &'static Regex {
    re!("([々〆一-鿿]+)(?:《[ぁ-ゖァ-ヺー]+》)?[(（]([ぁ-ゖァ-ヺー]+)[)）]")
}

pub fn bracketed_at(text: &str) -> Vec<std::ops::Range<usize>> {
    bracketed().find_iter(text).flatten().filter(|m| mark_readings(m.as_str()) != m.as_str()).map(|m| m.range()).collect()
}

// Many lyrics write 未来(あす) for a word sung another way. Backing vocals usually have a space before the bracket.
pub fn mark_readings(text: &str) -> String {
    bracketed().replace_all(text, |m: &Captures<str>| {
        let first = m[2].chars().next();
        let sound = m[2].chars().count() > 1 && m[2].chars().all(|c| Some(c) == first || c == 'ー');
        if sound || m[2].chars().count() > 4 * m[1].chars().count() { m[0].to_string() } else { format!("{}《{}》", &m[1], &m[2]) }
    }).into_owned()
}

pub fn chosen_reading(text: &str) -> Option<String> {
    ruby().captures(text).ok().flatten().map(|m| m[3].to_string())
}

fn written(word: &str) -> Option<std::ops::Range<usize>> {
    let mut found = word.char_indices().filter(|(_, c)| has_kanji(c.encode_utf8(&mut [0; 4])));
    let (start, first) = found.next()?;
    let (last, c) = found.next_back().unwrap_or((start, first));
    Some(start..last + c.len_utf8())
}

pub fn with_reading(word: &str, kana: &str, after_kanji: bool) -> String {
    let word = plain(word);
    let Some(at) = written(&word).filter(|_| !kana.is_empty()) else { return word };
    let bar = if after_kanji && at.start == 0 || !word[at.clone()].chars().all(|c| has_kanji(c.encode_utf8(&mut [0; 4]))) { "｜" } else { "" };
    format!("{}{bar}{}《{kana}》{}", &word[..at.start], &word[at.clone()], &word[at.end..])
}

pub fn ends_in_kanji(text: &str) -> bool {
    has(re!("[々〆一-鿿]$"), &plain(text))
}

pub fn typed_reading(word: &str, typed: &str) -> Option<String> {
    let kana = kana_from(typed)?;
    let word = plain(word);
    let at = written(&word)?;
    let own = |s: &str| hiragana(s).chars().filter(|c| ('ぁ'..='ゖ').contains(c) || *c == 'ー').collect::<String>();
    let (before, after) = (own(&word[..at.start]), own(&word[at.end..]));
    let inner = kana.strip_prefix(before.as_str()).and_then(|k| k.strip_suffix(after.as_str())).filter(|k| !k.is_empty());
    Some(inner.unwrap_or(&kana).to_string())
}

pub fn readings(word: &str, following: &str) -> Vec<String> {
    let word = plain(word);
    let Some(at) = written(&word) else { return vec![] };
    let rest = format!("{}{}", &word[at.start..], if word.ends_with(' ') { String::new() } else { plain(following) });
    let size = at.len();
    let mut out: Vec<String> = vec![];
    let mut usual = vec![(0, String::new())];
    for w in TAGGER.words(&rest) {
        let (length, kana) = usual.last().unwrap();
        let Some(own) = w.kana().filter(|_| *length < size) else { break };
        usual.push((length + w.surface.len(), kana.clone() + own));
    }
    for (length, kana) in usual.into_iter().chain(TAGGER.readings(&rest)) {
        if length < size || has_kanji(&rest[size..length]) {
            continue;
        }
        if let Some(own) = hiragana(&kana).strip_suffix(&hiragana(&rest[size..length])) && !own.is_empty() && !out.iter().any(|o| o == own) {
            out.push(own.to_string());
        }
    }
    out
}

pub fn letters_with(word: &str, kana: &str) -> String {
    units(&with_reading(word, kana, false), "ja").iter().map(|u| u.roman.as_str()).collect()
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
        20..100 => format!("{} {}", TENS[n as usize / 10], if !n.is_multiple_of(10) { SMALL[n as usize % 10] } else { "" }),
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
        return format!("{}{name}{}", if many > 1 { korean_number(many) } else { String::new() }, if !n.is_multiple_of(unit) { korean_number(n % unit) } else { String::new() });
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
    let pattern: String = pieces.iter().map(|p| if has_kanji(p) { "(.+?)".into() } else { format!("({})", fancy_regex::escape(&hiragana(p))) }).collect();
    match Regex::new(&format!("^{pattern}$")).unwrap().captures(reading.as_str()) {
        Ok(Some(m)) => pieces.iter().enumerate().map(|(i, p)| (p.to_string(), Some(m[i + 1].replace('を', "お")))).collect(),
        _ => whole(Some(reading.clone())),
    }
}

fn with_chosen(raw: &str, pieces: Vec<(String, String, f64)>) -> Vec<(String, String, f64)> {
    let mut marks = vec![];
    let mut hidden = 0;
    for m in ruby().captures_iter(raw).flatten() {
        let (all, own) = (m.get(0).unwrap(), m.get(1).or(m.get(2)).unwrap());
        let start = all.start() - hidden;
        marks.push((start, start + own.as_str().len(), all.as_str(), m[3].to_string()));
        hidden += all.as_str().len() - own.as_str().len();
    }
    let (mut out, mut at) = (vec![], 0);
    let mut marks = marks.into_iter().peekable();
    for (text, roman, begins) in pieces {
        let (start, end) = (at, at + text.len());
        at = end;
        let mut from = start;
        while let Some((a, b, shown, kana)) = marks.next_if(|m| m.0 < end) {
            if a > from {
                let own = &text[from - start..a - start];
                out.push((own.to_string(), letters(own, "ja", None), if from == start { begins } else { 0. }));
            }
            out.push((shown.to_string(), letters("", "ja", Some(&kana)), if a == start { begins } else { 0. }));
            from = b;
        }
        if from == start && covered(&out) <= start {
            out.push((text, roman, begins));
        } else {
            let from = from.max(covered(&out));
            if from < end {
                let own = &text[from - start..];
                out.push((own.to_string(), letters(own, "ja", None), 0.));
            }
        }
    }
    out
}

fn covered(pieces: &[(String, String, f64)]) -> usize {
    pieces.iter().map(|p| plain(&p.0).len()).sum()
}

// A space at the end of the text ends the word.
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
    #[serde(skip)]
    pub whole: bool,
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
            let (raw, chunk) = (chunk, plain(chunk));
            for w in TAGGER.words(&chunk) {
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
            pieces = with_chosen(raw, pieces);
        } else if hangul(chunk) {
            for (i, m) in re!("[가-힣]|[^가-힣]+").find_iter(chunk).flatten().enumerate() {
                pieces.push((m.as_str().into(), letters(m.as_str(), "ko", None), first(i)));
            }
        } else if has_kanji(chunk) {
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

pub fn in_brackets<'a>(parts: impl IntoIterator<Item = &'a str>) -> Vec<bool> {
    let balance = |s: &str| count(re!(r"[(（]"), s) - count(re!(r"[)）]"), s);
    let mut depth = 0;
    parts.into_iter().map(|s| {
        let at = s.find(|c: char| c.is_alphanumeric() || c == '_').unwrap_or(s.len());
        depth += balance(&s[..at]);
        let inside = depth > 0;
        depth = (depth + balance(&s[at..])).max(0);
        inside
    }).collect()
}

pub fn mark_backing(line: &mut [Unit]) {
    let inside = in_brackets(line.iter().map(|u| u.text.as_str()));
    line.iter_mut().zip(inside).for_each(|(u, b)| u.backing = b);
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
        for m in re!("[가-힣]+|[^가-힣]").find_iter(line).flatten() {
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
    fn a_chosen_reading_replaces_the_usual_one() {
        let us = units("この生命《いのち》ある", "ja");
        assert_eq!(us.iter().map(|u| u.roman.as_str()).collect::<Vec<_>>(), ["ko", "no", "inochi", "a", "ru"]);
        assert_eq!(us.iter().map(|u| u.text.as_str()).collect::<String>(), "この生命《いのち》ある");
        assert_eq!(sounds("生命《いのち》ある", "ja").unwrap().concat(), "inochiaru");
        assert_eq!(units("交響｜曲《うた》が", "ja").iter().map(|u| u.roman.as_str()).collect::<String>(), "koukyouutaga");
        assert_eq!(plain("時間《とき》が｜取り引き《とりひき》"), "時間が取り引き");
        assert_eq!(plain("노래《제목》 歌《曲》"), "노래《제목》 歌《曲》");
    }

    #[test]
    fn readings_are_written_beside_their_kanji() {
        assert_eq!(with_reading("思い出せ ", "おもいだ", false), "｜思い出《おもいだ》せ ");
        assert_eq!(with_reading("曲", "うた", true), "｜曲《うた》");
        assert_eq!(with_reading("運命《さだめ》の", "", false), "運命の");
        assert_eq!(typed_reading("聴こえ", "kikoe").as_deref(), Some("き"));
        assert_eq!(typed_reading("者", "もの").as_deref(), Some("もの"));
        assert_eq!(["kitto", "shin'ai", "matchi", "ryokan", "xx1"].map(kana_from), [Some("きっと".into()), Some("しんあい".into()), Some("まっち".into()), Some("りょかん".into()), None]);
        assert!(readings("聴", "こえてる").contains(&"き".into()));
        assert_eq!(readings("降", "る雨は")[0], "ふ");
        assert_eq!(latin("きっと"), "kitto");
        assert!(readings("生命", "ある").contains(&"いのち".into()));
        assert_eq!(mark_readings("この時間(とき)と理由（わけ）を"), "この時間《とき》と理由《わけ》を");
        assert_eq!(mark_readings("青い空 (ラララ) 愛(ああー)"), "青い空 (ラララ) 愛(ああー)");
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
