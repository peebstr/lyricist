use serde::Deserialize;

use crate::{hear::{Said, pairs, percentile}, re, text::{has, key, lead, mark_readings, plain, words}};

pub type Known = Vec<(Option<f64>, String)>;

fn stamps(row: &str) -> Vec<f64> {
    re!(r"[\[<](\d+):(\d+(?:\.\d+)?)[\]>]").captures_iter(row).flatten().map(|m| m[1].parse::<f64>().unwrap() * 60. + m[2].parse::<f64>().unwrap()).collect()
}

pub fn parse(text: &str) -> Known {
    let mut out: Known = vec![];
    let mut sung = None;
    for raw in text.lines() {
        if let Some(bg) = re!(r"(?i)^\s*\[bg:\s*(.*)\]\s*$").captures(raw).ok().flatten() {
            let words = mark_readings(re!(r"<[^>]*>").replace_all(&bg[1], "").trim());
            let words = if words.starts_with(['(', '（']) || !has(re!(r"\w"), &words) { words } else { format!("({words})") };
            let start = stamps(raw).first().copied();
            // A row of its own if the line before it is over, or has its backing vocals already.
            // shortcut: brackets from the middle of a line come back at its end, place them by time if that matters.
            match (sung.take(), out.last_mut()) {
                (Some((begin, end)), Some(line)) if start.is_none_or(|s| s < end + 1.) => {
                    let first = start.is_some_and(|s| s < begin);
                    *line = if first { (start, format!("{words} {}", line.1)) } else { (line.0, format!("{} {words}", line.1)) };
                }
                _ if has(re!(r"\w"), &words) => out.push((start, words)),
                _ => {}
            }
            continue;
        }
        if has(re!(r"(?i)^\s*[\[(](intro|verse|pre-?chorus|chorus|bridge|outro|hook|refrain|interlude|instrumental)\b.*[\])]\s*$"), raw) || has(re!(r"(?i)^\s*\[[a-z#]+:"), raw) {
            continue;
        }
        let line = mark_readings(&re!(r"\[\d+:[\d.]+\]|<[^>]*>").replace_all(raw, "").split_whitespace().collect::<Vec<_>>().join(" "));
        if !has(re!(r"\w"), &line) {
            continue;
        }
        let times = stamps(raw);
        sung = Some((times.first().copied().unwrap_or(0.), times.last().copied().unwrap_or(f64::INFINITY)));
        let from = out.len();
        for m in re!(r"\[(\d+):(\d+(?:\.\d+)?)\]").captures_iter(raw).flatten() {
            out.push((Some(m[1].parse::<f64>().unwrap() * 60. + m[2].parse::<f64>().unwrap()), line.clone()));
        }
        if out.len() == from {
            out.push((None, line));
        }
    }
    if out.iter().all(|x| x.0.is_some()) {
        out.sort_by(|a, b| a.0.unwrap().total_cmp(&b.0.unwrap()));
    } else {
        out.iter_mut().for_each(|x| x.0 = None);
    }
    out
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Found {
    id: u64,
    duration: Option<f64>,
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
}

// Only the title and artist are sent.
pub fn lookup(title: &str, artist: &str, duration: f64) -> anyhow::Result<Vec<(String, String)>> {
    if title.is_empty() || artist.is_empty() {
        return Ok(vec![]);
    }
    let title = re!(r"(?i)\s*[(\[](feat|ft|with)\b.*?[)\]]").replace_all(title, "");
    let cut = re!(r"\s+feat\.?\s|;").find(artist)?.map_or(artist.len(), |m| m.start());
    let found: Vec<Found> = ureq::get("https://lrclib.net/api/search").query("track_name", &*title).query("artist_name", &artist[..cut]).header("User-Agent", "lyricist/0.2")
        .config().timeout_global(Some(std::time::Duration::from_secs(20))).build().call()?.body_mut().read_json()?;
    let off = |x: &Found| (x.duration.unwrap_or(0.) - duration).abs();
    let given = |x: &Option<String>| x.clone().filter(|t| !t.is_empty());
    let mut found: Vec<Found> = found.into_iter().filter(|x| off(x) <= 3.).collect();
    found.sort_by(|a, b| given(&a.synced_lyrics).is_none().cmp(&given(&b.synced_lyrics).is_none()).then(off(a).total_cmp(&off(b))));
    let mut out: Vec<(String, String)> = vec![];
    for x in &found {
        if let Some(text) = given(&x.synced_lyrics).or_else(|| given(&x.plain_lyrics)) && !out.iter().any(|o| o.1 == text) {
            out.push((format!("LRCLIB {}", x.id), text));
        }
    }
    out.truncate(5);
    Ok(out)
}

fn letters_of(k: String, lang: &str) -> Vec<String> {
    if lang == "en" { vec![k] } else { k.chars().map(String::from).collect() }
}

pub struct Placed {
    pub fit: f64,
    pub starts: Vec<f64>,
    pub share: Vec<f64>,
    pub shift: Option<f64>,
    pub rate: f64,
    pub on_time: f64,
}

fn close_to(gaps: &[f64], x: f64, reach: f64) -> Vec<f64> {
    gaps.iter().copied().filter(|g| (g - x).abs() < reach).collect()
}

fn largest_group(gaps: &[f64], keep: impl Fn(f64) -> bool) -> Vec<f64> {
    gaps.iter().filter(|g| keep(**g)).map(|&g| close_to(gaps, g, 0.3)).max_by_key(Vec::len).unwrap_or_default()
}

// Repeated lines get matched to each other, so many gaps can be wrong. Right ones sit close together.
// A second group means a version with a part added or cut.
fn agreed_offset(gaps: &[f64]) -> Option<f64> {
    let group = largest_group(gaps, |_| true);
    if group.len() < 5 {
        return None;
    }
    let middle = percentile(&group, 50.);
    let other = largest_group(gaps, |g| (g - middle).abs() > 1.).len();
    let most = close_to(gaps, middle, 1.).len() as f64 >= 0.6 * gaps.len() as f64;
    (most || group.len() as f64 >= 0.35 * gaps.len() as f64 && 2 * other < group.len()).then_some(middle)
}

fn gaps_at(rate: f64, pairs: &[(f64, f64)]) -> Vec<f64> {
    pairs.iter().map(|(given, heard)| heard - rate * given).collect()
}

// The same recording is sold at slightly different speeds, and then the gap grows through the song.
fn agreed_rate(pairs: &[(f64, f64)]) -> f64 {
    let fit = |rate: f64| {
        let group = largest_group(&gaps_at(rate, pairs), |_| true);
        let middle = if group.is_empty() { 0. } else { percentile(&group, 50.) };
        (group.len(), -group.iter().map(|g| (g - middle).abs()).sum::<f64>())
    };
    let (best, found) = (-60..=60).map(|i| 1. + i as f64 * 0.0005).map(|r| (r, fit(r))).reduce(|a, b| if b.1 > a.1 { b } else { a }).unwrap();
    if found.0 as f64 > 1.25 * fit(1.).0 as f64 { best } else { 1. }
}

pub fn place(lines: &Known, heard: &[Said], lang: &str) -> Placed {
    let (mut keys, mut place, mut sizes) = (vec![], vec![], vec![]);
    for (n, (_, text)) in lines.iter().enumerate() {
        let own: Vec<String> = words(&lead(&plain(text)), lang).into_iter().flat_map(|(k, _)| letters_of(k, lang)).collect();
        sizes.push(own.len());
        place.extend((0..own.len()).map(|i| (n, i)));
        keys.extend(own);
    }
    let (mut sounds, mut times) = (vec![], vec![]);
    for w in heard {
        let own = letters_of(key(&w.text, lang), lang);
        times.extend((0..own.len()).map(|i| w.start + (w.end - w.start) * i as f64 / own.len() as f64));
        sounds.extend(own);
    }
    let pace = if lang == "en" { 0.3 } else { 0.17 };
    let mut hits: Vec<Vec<f64>> = vec![vec![]; lines.len()];
    for pair in pairs(&keys, &sounds).0 {
        if let (Some(a), Some(b)) = pair && keys[a] == sounds[b] {
            let (n, i) = place[a];
            hits[n].push(times[b] - i as f64 * pace);
        }
    }
    let share: Vec<f64> = hits.iter().zip(&sizes).map(|(h, &s)| h.len() as f64 / s.max(1) as f64).collect();
    let mut starts: Vec<Option<f64>> = hits.iter().zip(&share).map(|(h, &s)| if s >= 0.3 { h.first().copied() } else { None }).collect();
    let (mut shift, mut rate, mut on_time) = (None, 1., 0.);
    if let Some(given) = lines.iter().map(|x| x.0).collect::<Option<Vec<f64>>>() {
        let pairs: Vec<(f64, f64)> = given.iter().zip(&starts).filter_map(|(t, s)| s.map(|s| (*t, s))).collect();
        rate = agreed_rate(&pairs);
        let gaps = gaps_at(rate, &pairs);
        if let Some(offset) = agreed_offset(&gaps) {
            shift = Some(offset);
            on_time = close_to(&gaps, offset, 1.).len() as f64 / gaps.len() as f64;
            starts = given.iter().map(|t| Some(rate * t + offset)).collect();
        }
    }
    let at: Vec<(usize, f64)> = starts.iter().enumerate().filter_map(|(i, s)| s.map(|s| (i, s))).collect();
    let mut last = f64::NEG_INFINITY;
    let starts = if at.is_empty() { vec![] } else {
        (0..lines.len()).map(|i| {
            let next = at.partition_point(|x| x.0 < i);
            let t = if next == 0 { at[0].1 } else if next == at.len() { at[next - 1].1 } else {
                let (a, b) = (at[next - 1], at[next]);
                a.1 + (b.1 - a.1) * (i - a.0) as f64 / (b.0 - a.0) as f64
            };
            last = t.max(last);
            last
        }).collect()
    };
    Placed { fit: hits.iter().map(Vec::len).sum::<usize>() as f64 / keys.len().max(1) as f64, starts, share, shift, rate, on_time }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_lines_with_and_without_times() {
        assert_eq!(parse("[ar:X]\n[Chorus]\n[00:01.00]<00:01.00>Hel<00:01.20>lo (oh yeah)\n[00:03.00](Hey)\n"), [(Some(1.), "Hello (oh yeah)".into()), (Some(3.), "(Hey)".into())]);
        assert_eq!(parse("[00:01.00]<00:01.00>Hello<00:02.00>\n[bg:<00:01.50>(oh <00:01.70>yeah)<00:03.50>]\n[bg:<00:09.00>(Hey)<00:09.50>]\n[00:12.00]<00:12.00>Bye<00:13.00>\n[bg:<00:11.00>oh<00:11.50>]\n"), [(Some(1.), "Hello (oh yeah)".into()), (Some(9.), "(Hey)".into()), (Some(11.), "(oh) Bye".into())]);
        assert_eq!(parse("One\n\nTwo"), [(None, "One".into()), (None, "Two".into())]);
    }

    #[test]
    fn finds_the_shift_and_rejects_other_songs() {
        let names = ["red blue", "green gold", "black white", "pink grey", "brown teal", "lime rust"];
        let heard: Vec<Said> = names.iter().enumerate().flat_map(|(i, l)| l.split(' ').enumerate().map(move |(j, w)| {
            let start = 10. + 5. * i as f64 + j as f64 * 0.3;
            Said { text: w.into(), start, end: start + 0.2, share: 1., other: vec![] }
        })).collect();
        let found = place(&names.iter().enumerate().map(|(i, l)| (Some(5. * i as f64), l.to_string())).collect(), &heard, "en");
        assert!(found.fit == 1. && (found.shift.unwrap() - 10.).abs() < 0.01 && (found.starts[2] - 20.).abs() < 0.01);
        let late = |n: usize| place(&names.iter().enumerate().map(|(i, l)| (Some(5. * i as f64 - if i < n { 0. } else { 20. }), l.to_string())).collect(), &heard, "en").on_time;
        assert_eq!((late(6), late(5)), (1., 5. / 6.));
        assert_eq!(place(&vec![(None, "nothing here matches".into())], &heard, "en").fit, 0.);
    }

    #[test]
    fn line_times_for_a_faster_copy_are_stretched() {
        let at = |rate: f64| (0..20).map(|i| (10. * i as f64, 10. * rate * i as f64 + [0.2, 0.3, 0.25, 5.][i % 4])).collect::<Vec<_>>();
        assert!((agreed_rate(&at(1.014)) - 1.014).abs() < 0.001 && agreed_offset(&gaps_at(1., &at(1.014))).is_none());
        assert_eq!(agreed_rate(&at(1.)), 1.);
    }

    #[test]
    fn line_times_are_trusted_when_a_close_group_agrees() {
        let right = [0.2, 0.25, 0.3, 0.3, 0.35, 0.4];
        assert!((agreed_offset(&[&right[..], &[-16., -5., -3.6, -1.7, 2.3, 3.8, 3.8]].concat()).unwrap() - 0.3).abs() < 0.06);
        assert_eq!(agreed_offset(&[&right[..], &[9., 9.1, 9.1, 9.2, 9.2, -4.]].concat()), None);
        assert_eq!(agreed_offset(&[0., 2., 4., 6., 8., 10., 12.]), None);
    }
}
