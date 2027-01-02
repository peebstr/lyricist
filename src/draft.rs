use std::{fs, ops::Range, path::{Path, PathBuf}};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::{align::{Emission, align, emission, heard_letters, likeness}, audio::{self, RATE}, editor, hear::{Listened, Said, Sound, percentile, sung}, lyrics, models, re, text::{Unit, letters_with, mark_readings, readings, typed_reading, group, has, in_brackets, mark_backing, units}};

const FITS: f64 = 0.4;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Line {
    #[serde(default)]
    pub source: usize,
    pub text: String,
    pub units: Vec<Unit>,
    pub end: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aside_end: Option<f64>,
    #[serde(default)]
    pub spread: f64,
    #[serde(default)]
    pub borrowed: bool,
    #[serde(default)]
    pub strayed: bool,
    #[serde(default)]
    pub spaced: bool,
    #[serde(skip)]
    pub moved: bool,
    #[serde(skip)]
    pub apart: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agree: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<Said>,
    pub level: String,
    pub reasons: Vec<String>,
    pub highlights: Vec<(f64, String)>,
}

impl Line {
    fn lead(&self) -> impl DoubleEndedIterator<Item = &Unit> {
        self.units.iter().filter(|u| !u.backing)
    }
    fn lead_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut Unit> {
        self.units.iter_mut().filter(|u| !u.backing)
    }
    fn starts(&self) -> Vec<f64> {
        self.lead().map(|u| u.start).collect()
    }
    fn aside(&self) -> bool {
        in_brackets(self.units.iter().map(|u| u.text.as_str())).iter().all(|b| *b)
    }
    // Words in brackets may overlap the lead, so each layer has its own order.
    fn layer(&mut self, aside: bool) -> impl DoubleEndedIterator<Item = &mut Unit> {
        let whole = self.aside();
        self.units.iter_mut().filter(move |u| (whole || u.backing) == aside)
    }
    fn roman(&self) -> Vec<&str> {
        self.lead().map(|u| u.roman.as_str()).collect()
    }
    fn first(&self) -> f64 {
        self.lead().next().map_or(0., |u| u.start)
    }
    fn last(&self) -> f64 {
        self.lead().next_back().map_or(0., |u| u.start)
    }
    fn fit(&self) -> f64 {
        mean(&self.lead().map(|u| u.fit).collect::<Vec<_>>())
    }
    fn set(&mut self, starts: impl IntoIterator<Item = f64>) {
        self.lead_mut().zip(starts).for_each(|(u, t)| u.start = t);
    }
    fn timed(&mut self, found: impl IntoIterator<Item = (f64, f64, f64)>) {
        for (u, t) in self.lead_mut().zip(found) {
            (u.start, u.fit) = (t.0, t.2);
        }
    }
}

fn mean(x: &[f64]) -> f64 {
    x.iter().sum::<f64>() / x.len() as f64
}

fn median(x: &[f64]) -> f64 {
    percentile(x, 50.)
}

fn diff(x: &[f64]) -> Vec<f64> {
    x.windows(2).map(|w| w[1] - w[0]).collect()
}

fn repeats(lines: &[Line]) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = vec![];
    for (i, l) in lines.iter().enumerate() {
        match out.iter_mut().find(|g| lines[g[0]].roman() == l.roman()) {
            Some(g) => g.push(i),
            None => out.push(vec![i]),
        }
    }
    out
}

fn split_lines(ws: &[Said]) -> Vec<&[Said]> {
    let (usual, longest) = (6., 12);
    let pull = |i: usize| {
        let Some(first) = ws.get(i) else { return 0. };
        let last = &ws[i - 1];
        let capital = first.text.chars().next().is_some_and(char::is_uppercase) && !has(re!(r"^I\b"), &first.text);
        2. * (first.start - last.end).min(1.5) + if capital { 0.7 } else { 0. } + if last.text.ends_with(['.', '?', '!', ',', '。', '？', '！', '、']) { 1. } else { 0. }
    };
    let mut best = vec![(0., 0)];
    for end in 1..=ws.len() {
        let one = |i: usize| best[i].0 + 1. + 0.06 * ((end - i) as f64 - usual).powi(2) - pull(end);
        best.push((end.saturating_sub(longest)..end).map(|i| (one(i), i)).reduce(|a, b| if b.0 < a.0 { b } else { a }).unwrap());
    }
    let (mut out, mut end) = (vec![], ws.len());
    while end > 0 {
        out.push(&ws[best[end].1..end]);
        end = best[end].1;
    }
    out.reverse();
    out
}

fn loudness(audio: &[f32]) -> Vec<f64> {
    let hop = RATE / 100;
    let level: Vec<f64> = audio.chunks_exact(hop).map(|c| (c.iter().map(|x| (*x as f64).powi(2)).sum::<f64>() / hop as f64).sqrt()).collect();
    (0..level.len()).map(|i| level[i.saturating_sub(2)..(i + 3).min(level.len())].iter().sum::<f64>() / 5.).collect()
}

fn slice(level: &[f64], a: usize, b: usize) -> &[f64] {
    &level[a.min(level.len())..b.min(level.len()).max(a.min(level.len()))]
}

fn peak(level: &[f64], a: usize, b: usize) -> f64 {
    slice(level, a, b).iter().fold(0., |x, y| x.max(*y))
}

fn step(t: f64) -> usize {
    (t * 100.) as usize
}

fn fade(level: &[f64], first: f64, last: f64, limit: f64) -> f64 {
    let mut i = step(last + 0.12);
    let top = peak(level, step(first), i + 40);
    while (i as f64) < limit * 100. && peak(level, i, i + 25) > 0.1 * top {
        i += 1;
    }
    (last + 0.05).max((i as f64 / 100.).min(limit))
}

fn spread_out<'a>(line: impl Iterator<Item = &'a mut Unit>, start: f64, end: f64) {
    let line: Vec<_> = line.collect();
    let total: usize = line.iter().map(|u| u.roman.len() + 1).sum();
    let mut before = 0;
    for u in line {
        (u.start, u.fit) = (start + (end - start) * before as f64 / total as f64, 0.);
        before += u.roman.len() + 1;
    }
}

fn voice_end(level: &[f64], start: f64, following: f64) -> f64 {
    let a = step(start);
    let own = slice(level, a, step(following + 0.3));
    let top = peak(own, 0, own.len());
    let quiet = |i: usize| own[i - 1] < 0.1 * top;
    let mut i = own.len();
    while i > 0 && !quiet(i) {
        i -= 1;
    }
    let end = i;
    while i > 0 && quiet(i) {
        i -= 1;
    }
    if end - i >= 25 && i > 0 && (a + end) as f64 / 100. > following - 0.6 { (a + i) as f64 / 100. } else { following }
}

fn middle(timings: &[Vec<f64>]) -> Vec<f64> {
    (0..timings[0].len()).map(|k| median(&timings.iter().map(|t| t[k]).collect::<Vec<_>>())).collect()
}

fn agreed(timings: &[Vec<f64>]) -> Option<Vec<f64>> {
    let (n, middle) = (timings[0].len(), middle(timings));
    let close = timings.iter().flat_map(|t| t.iter().zip(&middle)).filter(|(a, b)| (*a - *b).abs() < 0.15).count();
    (close as f64 >= 0.6 * (n * timings.len()) as f64).then_some(middle)
}

type Closely<'a> = &'a dyn Fn(f64, f64) -> Result<([Emission; 4], f64)>;

const SHORTEST_WORD: f64 = 0.17;

// Timed as one phrase, the lead and its echo cannot both claim the same sound. Each source mistakes some lines, so they vote.
fn time_echo(line: &mut [Unit], lead: usize, limit: f64, heard: &Listened, listen: Closely) -> Result<bool> {
    let (start, end) = (line[0].start - 0.3, limit + 0.1);
    let (sides, offset) = listen(start, end)?;
    let roman: Vec<&str> = line.iter().map(|u| u.roman.as_str()).collect();
    let sources = [&heard.vocals, &heard.mix].into_iter().map(|em| (em, 0.)).chain(sides.iter().map(|em| (em, offset)));
    let mut timings: Vec<Vec<f64>> = sources.filter_map(|(em, by)| Some(align(em, start - by, end - by, &roman)?.iter().map(|x| x.0 + by).collect())).collect();
    if timings.len() < 3 {
        return Ok(false);
    }
    let mut found = middle(&timings);
    let ends_near = |t: &Vec<f64>, at: f64| (t[lead - 1] - at).abs() < 0.3;
    // Alone, the lead is timed more exactly, unless it has landed on its echo.
    let mut keep = if (line[lead - 1].start - found[lead - 1]).abs() > 0.5 { 0 } else { lead };
    if keep == 0 && timings.iter().filter(|t| ends_near(t, found[lead - 1])).count() < 3 {
        timings.retain(|t| ends_near(t, line[lead - 1].start));
        if timings.is_empty() {
            return Ok(false);
        }
        (found, keep) = (middle(&timings), lead);
    }
    for (u, t) in line.iter_mut().zip(found).skip(keep) {
        (u.start, u.fit) = (t, u.fit.max(0.1));
    }
    Ok(true)
}

// Backing vocals often start before the lead voice has finished.
fn time_backing(line: &mut [Unit], given: Option<f64>, limit: f64, level: &[f64], heard: &Listened, listen: Closely) -> Result<()> {
    let lead: Vec<String> = line.iter().filter(|u| !u.backing).map(|u| u.roman.clone()).collect();
    let mut i = 0;
    while i < line.len() {
        let mut j = i;
        while j < line.len() && line[j].backing {
            j += 1;
        }
        let echo = j > i && line[i..j].iter().all(|u| lead.contains(&u.roman));
        // One syllable, often "uh", is too little to match and would drag the lead away.
        if echo && j - i > 1 && i == lead.len() && j == line.len() && time_echo(line, i, limit, heard, listen)? {
            return Ok(());
        }
        if j > i {
            let end = line.get(j).map_or(limit, |u| u.start);
            let floor = if i > 0 { line[i - 1].start + 0.08 } else { 0. };
            let start = if i > 0 { floor - 0.4 } else { end - 0.25 * (j - i) as f64 };
            let end = voice_end(level, start, end).min(start + 7.);
            let run = &mut line[i..j];
            // Match scores are low for backing vocals, so trust depends on the stereo channels agreeing.
            let mut starts = None;
            // An echo of the lead's own words would lock onto the lead.
            if !echo {
                let (sides, offset) = listen(start, end)?;
                let roman: Vec<&str> = run.iter().map(|u| u.roman.as_str()).collect();
                let timings: Vec<Vec<f64>> = sides[..3].iter().filter_map(|em| align(em, start - offset, end - offset, &roman)).map(|t| t.iter().map(|x| x.0 + offset).collect()).collect();
                if timings.len() > 1 {
                    starts = agreed(&timings).filter(|t| t[0] > floor - 0.1);
                }
                // The lead is mixed in the middle, so what differs between left and right brings out a voice sung over it.
                if starts.is_none() && i > 0 && let Some(found) = align(&Emission::together([&sides[0], &sides[1], &sides[3]]), floor - 0.08 - offset, end - offset, &roman) {
                    let mut found: Vec<f64> = found.iter().map(|x| x.0 + offset).collect();
                    for k in (1..found.len()).rev() {
                        found[k - 1] = found[k - 1].min(found[k] - SHORTEST_WORD);
                    }
                    starts = Some(found);
                }
            }
            if let Some(starts) = starts {
                for (u, t) in run.iter_mut().zip(starts) {
                    (u.start, u.fit) = (t.max(floor), 0.1);
                }
            } else {
                // Echo carries on after the last word, so stop at the last strong sound.
                let heard = slice(level, step(start), step(end));
                let top = peak(heard, 0, heard.len());
                let first = floor.max(start);
                let stop = heard.iter().rposition(|&x| x > 0.3 * top).map_or(end, |s| start + (s + 1) as f64 / 100.);
                spread_out(run.iter_mut(), first, stop.max(first + 0.05));
            }
        }
        i = j + 1;
    }
    let first = line.iter().take_while(|u| u.backing).count();
    if let Some(given) = given && first > 0 && line.get(first).is_none_or(|u| given < u.start) && (line[0].start - given).abs() > 0.4 {
        let by = given - line[0].start;
        line[..first].iter_mut().for_each(|u| u.start += by);
    }
    Ok(())
}

struct Split {
    lead: Vec<f64>,
    soft: Vec<f64>,
    loud: f64,
}

impl Split {
    fn new(vocals: &[f32], lead: &[f32]) -> Self {
        let back: Vec<f32> = vocals.iter().zip(lead).map(|(v, l)| v - l).collect();
        let soft = loudness(&back);
        Self { lead: loudness(lead), loud: percentile(&soft, 95.) * 0.4, soft }
    }

    fn sounding(&self, a: f64, b: f64, longest: f64) -> Option<(f64, f64)> {
        let is = |i: &usize| self.soft.get(*i).is_some_and(|x| *x > self.loud);
        let (mut best, mut at) = (None, step(a));
        while let Some(first) = (at..step(b)).find(is) {
            let mut last = first;
            while let Some(next) = (last + 1..(last + 60).min(first + step(longest))).rev().find(is) {
                last = next;
            }
            let sum: f64 = slice(&self.soft, first, last).iter().sum();
            if last - first >= 10 && best.is_none_or(|(most, _, _)| sum > most) {
                best = Some((sum, first, last));
            }
            at = last + 1;
        }
        let (_, first, last) = best?;
        // The tail of the phrase before it can be loud enough to look like the start.
        let top = peak(&self.soft, first, last);
        let mut from = (first..last).find(|&i| self.soft[i] > 0.35 * top)?;
        while from > first && self.soft[from - 1] < self.soft[from] {
            from -= 1;
        }
        Some((from as f64 / 100., (last + 1) as f64 / 100.))
    }

    fn window(&self, lines: &[Line], n: usize, units: &Range<usize>, floor: f64, until: f64) -> (f64, f64) {
        let line = &lines[n].units;
        let following = || lines[n + 1..].iter().find(|l| !l.aside()).map_or(until, Line::first);
        let next = line.get(units.end).map_or_else(following, |u| u.start);
        let a = match units.start {
            0 if lines[n].aside() => line[0].start - 1.,
            0 => next - 1. - 0.25 * units.len() as f64,
            i => line[i - 1].start + 0.05,
        };
        (a.max(floor), (next + 0.2).min(until))
    }

    // Soft backing vocals are often too unclear to match by letters, but when they sound is clear.
    fn cover(&self, units: &mut [Unit], echo: bool, (a, b): (f64, f64), until: f64) -> Option<f64> {
        let first = units[0].start;
        let silent = peak(&self.soft, step(first - 0.05), step(first + 0.15)) < self.loud.max(0.4 * peak(&self.soft, step(first), step(first + 0.6)));
        // An echo is often the lead singer again, which the splitter leaves on the lead track.
        if !crammed(units) && (echo || units.len() < 2 || !silent) {
            return None;
        }
        let words: Vec<&mut [Unit]> = units.chunk_by_mut(|a, _| !a.text.ends_with(' ')).collect();
        let (begin, end) = self.sounding(a, (b + 0.3).min(until), 0.4 + 0.7 * words.len() as f64)?;
        let end = end.min(until);
        let bursts: Vec<f64> = std::iter::once(begin).chain(bursts(slice(&self.soft, step(begin), step(end))).into_iter().map(|i| begin + i as f64 / 100.)).collect();
        let each = bursts.len() == words.len();
        if each {
            for (word, (&from, to)) in words.into_iter().zip(bursts.iter().zip(bursts[1..].iter().copied().chain([end]))) {
                spread_out(word.iter_mut(), from, to);
            }
        } else {
            spread_out(units.iter_mut(), begin, end);
        }
        units.iter_mut().for_each(|u| u.whole = !each);
        Some(end)
    }
}

fn bursts(level: &[f64]) -> Vec<usize> {
    let top = peak(level, 0, level.len());
    let (mut out, mut low, mut high, mut at) = (vec![], f64::INFINITY, 0f64, 0);
    for (i, &x) in level.iter().enumerate() {
        if x < 0.5 * high && x < low {
            (low, at) = (x, i);
        }
        if x > 2. * low && x > 0.5 * top {
            out.push(at);
            (low, high) = (f64::INFINITY, 0.);
        }
        high = high.max(x);
    }
    out
}

fn crammed(units: &[Unit]) -> bool {
    let others = units[..units.len() - 1].iter().filter(|u| u.text.ends_with(' ')).count() as f64;
    units[units.len() - 1].start - units[0].start < 0.12 * others
}

// Echoes follow the beat, so within a song they trail the lead by about the same time.
fn steady_echoes(lines: &mut [Line]) {
    let echoes: Vec<(usize, usize, usize)> = lines.iter().enumerate().filter_map(|(n, l)| {
        if l.apart {
            return None;
        }
        let (at, size) = (l.units.iter().position(|u| u.backing)?, l.units.iter().filter(|u| u.backing).count());
        let same = |of: usize| at + size == l.units.len() && (0..size).all(|k| l.units[of + k].roman == l.units[at + k].roman);
        Some((n, (0..=at.checked_sub(size)?).rev().find(|&of| same(of))?, at))
    }).collect();
    let trail = |l: &Line, of: usize, at: usize| (at..l.units.len()).map(|k| l.units[k].start - l.units[of + k - at].start).collect::<Vec<_>>();
    let trails: Vec<f64> = echoes.iter().map(|&(n, of, at)| median(&trail(&lines[n], of, at))).collect();
    let near = |x: f64| trails.iter().copied().filter(|t| (t - x).abs() < 0.15).collect::<Vec<_>>();
    let Some(group) = trails.iter().map(|&x| near(x)).max_by_key(Vec::len) else { return };
    // shortcut: does nothing when most echoes of a song are misplaced, needs an aligner that hears echoes better.
    if group.len() < 3 || 2 * group.len() < trails.len() {
        return;
    }
    let usual = median(&group);
    for (n, of, at) in echoes {
        let limit = lines.get(n + 1).map_or(f64::INFINITY, |l| l.units[0].start);
        let units = &lines[n].units;
        if units[of + units.len() - at - 1].start + usual < limit && trail(&lines[n], of, at).iter().any(|t| (t - usual).abs() > 0.3) {
            for k in at..lines[n].units.len() {
                lines[n].units[k].start = lines[n].units[of + k - at].start + usual;
            }
        }
    }
}

// A distorted repeat fits badly, so it takes its rhythm from the clearest one. Needs trusted line starts.
fn borrow_rhythm(lines: &mut [Line], starts: &[f64], level: &[f64]) {
    let limit = percentile(level, 95.) * 0.1;
    let loud = |i: usize| level[i] > limit;
    let shape = |l: &Line| l.starts().iter().map(|t| t - l.first()).collect::<Vec<_>>();
    for same in repeats(lines) {
        for &n in &same {
            let model = same.iter().copied().reduce(|a, b| if lines[b].fit() > lines[a].fit() { b } else { a }).unwrap();
            let (l, model) = (&lines[n], &lines[model]);
            let length = shape(l).last().unwrap() / shape(model).last().unwrap().max(0.01);
            if l.fit() >= 0.1 || model.fit() <= l.fit() || 0.7 < length && length < 1.5 {
                continue;
            }
            let given = starts[l.source];
            let onsets = (step(given - 0.8).max(10)..step(given + 0.8).min(level.len())).filter(|&i| loud(i) && !(i - 10..i).any(loud)).map(|i| i as f64 / 100.);
            let start = onsets.reduce(|a, b| if (b - given).abs() < (a - given).abs() { b } else { a }).unwrap_or(given);
            let new: Vec<f64> = shape(model).iter().map(|o| start + o).collect();
            lines[n].set(new);
            lines[n].borrowed = true;
        }
    }
}

fn fix_strays(lines: &mut [Line]) {
    for same in repeats(lines) {
        if same.len() < 4 || lines[same[0]].roman().len() < 2 {
            continue;
        }
        let gaps: Vec<Vec<f64>> = same.iter().map(|&n| diff(&lines[n].starts())).collect();
        let usual: Vec<f64> = (0..gaps[0].len()).map(|k| median(&gaps.iter().map(|g| g[k]).collect::<Vec<_>>())).collect();
        for (&n, own) in same.iter().zip(&gaps) {
            let late: Vec<bool> = own.iter().zip(&usual).map(|(o, u)| *o > u + 2.).collect();
            let as_late: usize = (0..usual.len()).filter(|&k| late[k]).map(|k| gaps.iter().filter(|g| g[k] > usual[k] + 2.).count()).sum();
            if late.contains(&true) && (as_late as f64) < same.len() as f64 / 2. {
                let mut t = lines[n].first();
                let new: Vec<f64> = std::iter::once(t).chain((0..own.len()).map(|k| {
                    t += if late[k] { usual[k] } else { own[k] };
                    t
                })).collect();
                lines[n].set(new);
                lines[n].strayed = true;
            }
        }
    }
}

fn crowd(values: &[f64]) -> (f64, usize) {
    let near = |x: f64| values.iter().copied().filter(|v| (v - x).abs() < 0.1).collect::<Vec<_>>();
    let best = values.iter().map(|&x| near(x)).reduce(|a, b| if b.len() > a.len() { b } else { a }).unwrap();
    (median(&best), best.len())
}

// Repeats of a line are sung with nearly the same rhythm.
fn outvote(lines: &mut [Line]) {
    for same in repeats(lines) {
        let size = lines[same[0]].roman().len();
        if same.len() < 3 || size < 4 {
            continue;
        }
        let starts: Vec<Vec<f64>> = same.iter().map(|&n| lines[n].starts()).collect();
        let mut begin: Vec<f64> = starts.iter().map(|s| s[0]).collect();
        let (mut shape, mut fits) = (vec![], vec![]);
        for _ in 0..4 {
            shape = (0..size).map(|k| crowd(&starts.iter().zip(&begin).map(|(s, b)| s[k] - b).collect::<Vec<_>>())).collect::<Vec<_>>();
            fits = starts.iter().map(|s| crowd(&s.iter().zip(&shape).map(|(t, o)| t - o.0).collect::<Vec<_>>())).collect::<Vec<_>>();
            begin = fits.iter().map(|f| f.0).collect();
        }
        for (&n, (first, agree)) in same.iter().zip(fits) {
            if (agree as f64) < size as f64 / 2. {
                continue; // sung differently, or too badly placed to compare
            }
            for (u, &(offset, votes)) in lines[n].lead_mut().zip(&shape) {
                let usual = first + offset;
                if votes as f64 >= (0.4 * same.len() as f64).max(3.) && (u.start - usual).abs() > 0.15 && u.fit < 0.4 {
                    u.start = usual;
                }
            }
        }
    }
}

// The aligner often misses a soft word after a long note.
fn share_repeats(lines: &mut [Line]) {
    for same in repeats(lines) {
        let before: Vec<Vec<(f64, f64)>> = same.iter().map(|&n| lines[n].lead().map(|u| (u.start, u.fit)).collect()).collect();
        for (n, own) in before.iter().enumerate() {
            if mean(&own.iter().map(|x| x.1).collect::<Vec<_>>()) < 0.08 {
                continue; // Too faint to have fixed points. borrow_rhythm() handles the whole line.
            }
            for k in 1..own.len().saturating_sub(1) {
                let Some(donor) = before.iter().enumerate().filter(|(m, _)| *m != n).map(|x| x.1).reduce(|a, b| if b[k].1 > a[k].1 { b } else { a }) else { continue };
                if own[k].1 >= 0.1 || donor[k].1 < 0.2 {
                    continue;
                }
                let clear = |i: &usize| own[*i].1 >= 0.1 && donor[*i].1 >= 0.1;
                let (Some(a), Some(b)) = ((0..k).rev().find(clear), (k + 1..own.len()).find(clear)) else { continue };
                if donor[b].0 <= donor[a].0 {
                    continue;
                }
                let scale = (own[b].0 - own[a].0) / (donor[b].0 - donor[a].0);
                let moved = |i: usize| own[a].0 + (donor[i].0 - donor[a].0) * scale;
                if 0.8 < scale && scale < 1.25 && (moved(k) - own[k].0).abs() > 0.2 {
                    lines[same[n]].lead_mut().enumerate().filter(|(i, _)| a < *i && *i < b).for_each(|(i, u)| u.start = moved(i));
                }
            }
        }
    }
}

// A soft first word, often "I", gets placed late.
fn snap_starts(lines: &mut [Line], level: &[f64]) {
    let top = percentile(level, 95.);
    let quiet = |i: usize| level[i] < 0.06 * top;
    let mut before = 0.;
    for l in lines {
        let u = &mut l.units[0];
        let i = step(u.start).min(level.len());
        if u.fit < 0.05 && !u.backing {
            let onset = (i.saturating_sub(30).max(15)..=i.saturating_sub(4)).rev().find(|&j| (j - 15..j).all(quiet) && !quiet(j) && peak(level, j, j + 15) > 0.2 * top && j as f64 / 100. > before);
            if let Some(j) = onset {
                (u.start, u.snapped) = (j as f64 / 100., true);
            }
        }
        before = l.last();
    }
}

// Lines the aligner could not hear pile up at one end.
fn space_out(lines: &mut [Line], level: &[f64]) {
    let limit = percentile(level, 95.) * 0.1;
    let mut i = 0;
    while i < lines.len() {
        let mut j = i;
        while j < lines.len() && lines[j].fit() < 0.08 {
            j += 1;
        }
        if i > 0 && j - i >= 3 && j < lines.len() {
            let (start, end) = (lines[i - 1].last() + 0.3, lines[j].first());
            let sung: Vec<f64> = slice(level, step(start), step(end)).iter().enumerate().filter(|x| *x.1 > limit).map(|x| x.0 as f64 / 100. + start).collect();
            let sizes: Vec<usize> = lines[i..j].iter().map(|l| l.lead().map(|u| u.roman.len() + 1).sum()).collect();
            let total = sizes.iter().sum::<usize>() as f64;
            let mut sum = 0;
            let edges: Vec<f64> = std::iter::once(0.).chain(sizes.iter().map(|s| { sum += s; sum as f64 / total })).collect();
            let starts: Vec<f64> = lines[i..j].iter().map(Line::first).chain([end]).collect();
            let tightest = diff(&starts).iter().zip(diff(&edges)).map(|(a, b)| a / b).fold(f64::INFINITY, f64::min);
            if sung.len() > 100 && tightest < 0.4 * sung.len() as f64 / 100. {
                let at: Vec<f64> = edges.iter().map(|e| sung[((e * sung.len() as f64) as usize).min(sung.len() - 1)]).collect();
                for (l, w) in lines[i..j].iter_mut().zip(at.windows(2)) {
                    spread_out(l.lead_mut(), w[0], w[1]);
                    l.spaced = true;
                }
            }
        }
        i = j + 1;
    }
}

// The line times that came with the lyrics beat a guess, if they match the lines that were heard well.
fn return_to_given(lines: &mut [Line], starts: &[f64]) {
    let gap = |l: &Line| l.first() - starts[l.source];
    let clear: Vec<f64> = lines.iter().filter(|l| l.fit() > 0.2).map(gap).collect();
    if clear.len() < 5 {
        return;
    }
    let usual = median(&clear);
    if percentile(&clear.iter().map(|g| (g - usual).abs()).collect::<Vec<_>>(), 80.) > 0.25 {
        return;
    }
    for n in 0..lines.len() {
        let mut following = lines.get(n + 1).map_or(f64::INFINITY, Line::first);
        let line = &mut lines[n];
        let late = gap(line);
        if line.units[0].backing || line.fit() >= 0.1 || late.abs() <= 0.4 {
            continue;
        }
        line.moved = true;
        let words = if late > 0. { 1 } else { usize::MAX };
        line.lead_mut().take(words).for_each(|u| u.start -= late);
        for u in line.lead_mut().rev() {
            u.start = u.start.min(following - 0.1);
            following = u.start;
        }
    }
}

fn onsets(level: &[f64]) -> Vec<f64> {
    let loud = percentile(level, 95.) * 0.3;
    let rises = |i: usize| {
        let (low, high) = (slice(level, i.saturating_sub(15), i + 1).iter().copied().fold(f64::INFINITY, f64::min), peak(level, i, i + 20));
        low < 0.5 * high && high > loud && level[i] >= low + 0.25 * (high - low)
    };
    let mut last = None;
    (0..level.len()).filter(|&i| rises(i)).filter(|&i| last.replace(i).is_none_or(|l| i - l > 10)).map(|i| i as f64 / 100.).collect()
}

// The aligner hardly reacts to a held "oh" or "uh" and puts it right after the word before.
fn place_held(lines: &mut [Line], level: &[f64]) {
    let onsets = onsets(level);
    for n in 0..lines.len() {
        let end = lines.get(n + 1).map_or(level.len() as f64 / 100., Line::first);
        let moved = lines[n].moved;
        let mut words: Vec<&mut Unit> = lines[n].lead_mut().collect();
        for i in 1..words.len() {
            let (start, before) = (words[i].start, words[i - 1].start);
            if words[i].fit < 0.1 && has(re!(r"^(o+h|u+h|a+h|e+h|aw+|a+y+|he+y+)+$"), &words[i].roman) {
                let limit = words[i + 1..].iter().find(|u| u.fit >= 0.2).map_or(end, |u| u.start) - 0.1;
                let from = if moved { before + 0.3 } else { (before + 0.3).max(start - 0.1) };
                if let Some(&t) = onsets.iter().find(|&&t| from <= t && t < limit.min(from.max(start) + 1.3)) {
                    words[i].start = t;
                }
            }
            words[i].start = words[i].start.max(before + 0.05);
        }
    }
}

struct Timer<'a> {
    heard: &'a Listened,
    level: &'a [f64],
    listen: Closely<'a>,
    split: Option<&'a Split>,
    until: f64,
}

impl Timer<'_> {
    fn time(&self, texts: &[String], starts: &[f64], pads: &[(f64, f64)]) -> Result<Vec<Line>> {
        let (vocals, mix, level) = (&self.heard.vocals, &self.heard.mix, self.level);
        let duration = level.len() as f64 / 100.;
        let trusted = pads.len() > 1;
        let after = |i: usize| starts.get(i + 1).copied().unwrap_or(duration);
        let mut out: Vec<Line> = vec![];
        for (i, (text, &start)) in texts.iter().zip(starts).enumerate() {
            let mut line = Line { source: i, text: text.clone(), units: units(text, &self.heard.lang), ..Default::default() };
            if line.units.is_empty() {
                continue;
            }
            mark_backing(&mut line.units);
            let mut tries = vec![];
            for &(before, later) in pads {
                let (a, b) = ((start - before).max(0.), (after(i) + later).max(start + 2.).min(start + 14.).min(duration));
                let (voice, full) = (align(vocals, a, b, &line.roman()), align(mix, a, b, &line.roman()));
                let spread = match (&voice, &full) {
                    (Some(v), Some(m)) => median(&v.iter().zip(m).map(|(a, b)| (a.0 - b.0).abs()).collect::<Vec<_>>()),
                    _ => 0.,
                };
                if let Some(best) = voice.or(full) {
                    tries.push((mean(&best.iter().map(|t| t.2).collect::<Vec<_>>()), best, spread));
                }
            }
            if tries.is_empty() {
                spread_out(line.lead_mut(), start, after(i).min(start + 4.));
            } else {
                // The narrow window keeps a line off its own repeats, unless the wide one fits clearly better.
                let narrow = tries.last().unwrap().0 >= tries[0].0 - 0.05;
                let (_, best, spread) = tries.swap_remove(if narrow { tries.len() - 1 } else { 0 });
                line.timed(best);
                line.spread = spread;
            }
            out.push(line);
        }
        fix_strays(&mut out);
        share_repeats(&mut out);
        if trusted { borrow_rhythm(&mut out, starts, level) } else { space_out(&mut out, level) }
        // Two lines can claim the same stretch, for example around a repeated word. Timing them as one settles it.
        for n in 1..out.len() {
            let [a, b] = &mut out[n - 1..=n] else { unreachable!() };
            if a.last() >= b.first() && ![&*a, b].iter().any(|l| l.borrowed || l.strayed || l.spaced) {
                let begin = starts[a.source].min(a.first()) - 0.3;
                let end = (after(b.source) + pads.last().unwrap().1).min(starts[b.source] + 14.).min(duration);
                if let Some(mut joint) = align(vocals, begin, end, &[a.roman(), b.roman()].concat()) {
                    let second = joint.split_off(a.roman().len());
                    a.timed(joint);
                    b.timed(second);
                }
            }
        }
        for n in 1..out.len() {
            let following = out[n].first();
            let line = &mut out[n - 1];
            let stop = voice_end(level, line.first(), following);
            // A last word after that silence has been given the next line's first sound.
            if line.last() > stop && !line.spaced && let Some(again) = align(vocals, line.first() - 0.1, stop + 0.1, &line.roman()) {
                line.timed(again);
            }
        }
        outvote(&mut out);
        snap_starts(&mut out, level);
        if trusted {
            return_to_given(&mut out, starts);
        }
        place_held(&mut out, level);
        let mut floor = 0.;
        for n in 0..out.len() {
            let limit = out.get(n + 1).map_or(duration, Line::first);
            let given = trusted.then(|| starts[out[n].source]);
            let whole = out[n].aside();
            let bracketed: Vec<usize> = (0..out[n].units.len()).filter(|&i| whole || out[n].units[i].backing).collect();
            let runs: Vec<Range<usize>> = bracketed.chunk_by(|a, b| a + 1 == *b).map(|r| r[0]..r[r.len() - 1] + 1).collect();
            if !whole && !runs.is_empty() {
                time_backing(&mut out[n].units, given, limit, level, self.heard, self.listen)?;
            }
            for run in runs {
                let end = self.split.and_then(|s| {
                    let window = s.window(&out, n, &run, floor, self.until);
                    let echo = out[n].units[run.clone()].iter().all(|u| out[n].lead().any(|l| l.roman == u.roman));
                    s.cover(&mut out[n].units[run.clone()], echo, window, self.until)
                });
                floor = end.unwrap_or(floor).max(out[n].units[run.end - 1].start + 0.05);
                if end.is_some() {
                    out[n].apart = true;
                    out[n].aside_end = end.filter(|_| run.end == out[n].units.len());
                }
            }
        }
        steady_echoes(&mut out);
        for aside in [false, true] {
            let mut last = 0.;
            for u in out.iter_mut().flat_map(|l| l.layer(aside)) {
                u.start = u.start.max(last + 0.02);
                last = u.start;
            }
        }
        let mut next = [duration, self.until];
        let quiet = self.split.map_or(level, |s| &s.lead[..level.len().min(s.lead.len())]);
        for n in (0..out.len()).rev() {
            let line = &mut out[n];
            let (whole, apart, heard_end) = (line.aside(), line.apart, line.aside_end.take());
            let span = |l: &mut Line, aside| { let t: Vec<f64> = l.layer(aside).map(|u| u.start).collect(); Some((*t.first()?, *t.last()?)) };
            let (lead, back) = (span(line, false), span(line, true));
            let after = next[0];
            if let Some((first, last)) = lead {
                // An echo by the same singer is on the lead track too.
                let echo = back.filter(|b| !apart && b.1 > last).map_or(f64::INFINITY, |_| line.units.iter().find(|u| u.backing && u.start > last).map_or(f64::INFINITY, |u| u.start));
                line.end = fade(quiet, first, last, after.min(echo).min(last + 7.));
                next[0] = first;
            }
            if let Some((first, last)) = back {
                let end = heard_end.unwrap_or_else(|| fade(level, first, last, after.min(last + 7.))).min(next[1]).max(last + 0.05);
                if whole { line.end = end } else { line.aside_end = Some(end) }
                next[1] = first;
            }
        }
        Ok(out)
    }
}

fn rate(line: &mut Line) {
    let elsewhere = line.borrowed || line.spaced;
    for u in &mut line.units {
        u.doubt = !u.backing && !u.snapped && (elsewhere || u.fit < 0.05);
    }
    let (mut why, mut red) = (vec![], false);
    if let Some(agree) = line.agree {
        if agree < 0.6 {
            why.push(format!("the models heard different words ({:.0}% the same)", agree * 100.));
            red = agree < 0.2;
        }
    } else {
        let doubtful: Vec<String> = line.words.iter().filter(|w| w.share <= 0.5).map(|w| {
            let word = w.text.trim_matches(['.', ',', '?', '!']);
            if w.other.is_empty() { word.to_string() } else { format!("{word} (or {})", w.other.join(" / ")) }
        }).collect();
        if !doubtful.is_empty() {
            why.push(format!("unsure of: {}", doubtful.join(", ")));
            red = doubtful.len() as f64 > 0.4 * line.words.len() as f64;
        }
    }
    if line.borrowed {
        why.push("hard to hear, so the rhythm comes from a clearer repeat of this line".into());
    } else if line.spaced {
        why.push("could not be matched to the voice, so its timing is a guess".into());
        red = true;
    } else if line.strayed {
        why.push("one word was far later than in the other repeats, so it was moved".into());
    } else if line.fit() < 0.05 {
        why.push("weak match to the voice".into());
    }
    if line.spread > 0.5 {
        why.push("vocals and full mix disagree on the timing".into());
    }
    line.level = if red || why.len() > 1 { "red" } else if why.is_empty() { "green" } else { "yellow" }.into();
    line.reasons = why;
    let units = &line.units;
    let mut at = 0;
    line.highlights = units.chunk_by(|a, b| a.backing == b.backing).flat_map(|run| {
        at += run.len();
        let end = units[at..].iter().find(|u| u.backing == run[0].backing).map_or(if run[0].backing { line.aside_end } else { None }.unwrap_or(line.end), |u| u.start);
        if run[0].whole { vec![(run[0].start, run.iter().map(|u| u.text.as_str()).collect())] } else { group(run, end) }
    }).collect();
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Missing {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

fn uncovered(lines: &[Line], heard: &[Said]) -> Vec<Missing> {
    let mut runs: Vec<Vec<&Said>> = vec![vec![]];
    for w in heard {
        let middle = (w.start + w.end) / 2.;
        if w.share > 0.5 && !lines.iter().any(|l| l.units[0].start - 0.5 < middle && middle < l.end.max(l.aside_end.unwrap_or(0.)) + 0.5) {
            if runs.last().unwrap().last().is_some_and(|l| w.start - l.end > 5.) {
                runs.push(vec![]);
            }
            runs.last_mut().unwrap().push(w);
        }
    }
    runs.iter().filter(|r| r.len() >= 4).map(|r| Missing { start: r[0].start, end: r.last().unwrap().end, text: r.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ") }).collect()
}

fn hear_closely(vocals: &Path, start: f64, end: f64) -> Result<([Emission; 4], f64)> {
    let begin = (start - 2.).max(0.);
    let [a, b, c] = audio::load_sides(vocals, begin, end + 2. - begin)?;
    let apart: Vec<f32> = a.iter().zip(&b).map(|(l, r)| (l - r) / 2.).collect();
    Ok(([emission(&a)?, emission(&b)?, emission(&c)?, emission(&apart)?], begin))
}

pub fn suggest_readings(folder: &Path, word: &str, following: &str, start: f64, end: f64) -> Vec<String> {
    let found = readings(word, following);
    let Some(heard) = Listened::load(folder) else { return found };
    let fit = |kana: &str| {
        let letters = letters_with(word, kana);
        [&heard.vocals, &heard.mix].iter().map(|em| likeness(em, start, end, &letters).unwrap_or(f64::NEG_INFINITY)).sum::<f64>()
    };
    let mut ranked: Vec<(f64, String)> = found.into_iter().map(|k| (fit(&k), k)).collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<String> = ranked.into_iter().map(|r| r.1).collect();
    if let Some(own) = typed_reading(word, &heard_letters(&heard.vocals, start, end)) && !out.contains(&own) {
        out.insert(out.len().min(5), own);
    }
    out
}

pub fn retime(song: &Path, folder: &Path, lang: &str, text: &str, start: f64, end: f64, until: f64) -> Result<Option<Line>> {
    let in_use = audio::in_use()?;
    let (sound, heard, vocals) = listen(song, folder, Some(lang), &|_| {})?;
    let mut level = loudness(&sound.vocals);
    level.truncate(step(end));
    let split = split(folder, &sound, text, &|_| {})?;
    let timer = Timer { heard: &heard, level: &level, listen: &|a, b| hear_closely(&vocals, a, b), split: split.as_ref(), until };
    let mut line = timer.time(&[mark_readings(text)], &[start], &[(0., 0.)])?.pop();
    if let Some(l) = &mut line {
        l.agree = Some(1.);
        rate(l);
    }
    drop(in_use);
    audio::tidy();
    Ok(line)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    #[serde(default)]
    pub version: u32,
    pub song: PathBuf,
    pub language: String,
    pub source: String,
    pub notes: Vec<String>,
    pub missing: Vec<Missing>,
    pub lines: Vec<Line>,
}

impl Project {
    pub fn load(folder: &Path) -> Result<Self> {
        Ok(serde_json::from_slice(&fs::read(folder.join("project.json"))?)?)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub text: Option<String>,
    pub lang: Option<String>,
    pub offline: bool,
    pub from_audio: bool,
}

fn listen(song: &Path, folder: &Path, lang: Option<&str>, say: &dyn Fn(&str)) -> Result<(Sound, Listened, PathBuf)> {
    models::check()?;
    let (mix, vocals) = audio::prepare(song, folder, say)?;
    let sound = Sound { vocals: audio::load(&vocals)?, mix: audio::load(&mix)? };
    let heard = match Listened::load(folder).filter(|h| lang.is_none_or(|l| l == h.lang)) {
        Some(h) => h,
        None => Listened::listen(&sound, lang, folder, say)?,
    };
    Ok((sound, heard, vocals))
}

fn split(folder: &Path, sound: &Sound, text: &str, say: &dyn Fn(&str)) -> Result<Option<Split>> {
    if !text.contains(['(', '（']) {
        return Ok(None);
    }
    Ok(audio::lead_voice(folder, say)?.map(|lead| Split::new(&sound.vocals, &lead)))
}

pub fn draft(song: &Path, options: &Options, say: &dyn Fn(&str)) -> Result<(Project, PathBuf)> {
    let song = fs::canonicalize(song)?;
    let folder = audio::folder(&song)?;
    let in_use = audio::in_use()?;
    let (sound, heard, vocals) = listen(&song, &folder, options.lang.as_deref(), say)?;
    say("Timing the lines");
    let said = heard.merge(&sung(&sound, &heard.spans));
    let level = loudness(&sound.vocals);
    let mut notes = vec![];

    // Once a song is tagged, its own tag is our output. The backup still has the original lyrics.
    let backup = audio::backup(&song);
    let info = audio::tags(if backup.exists() { &backup } else { &song }).unwrap_or_default();
    let mut choices = vec![];
    if let Some(text) = &options.text {
        choices.push(("your text".to_string(), text.clone()));
    } else if !options.from_audio {
        if !info.lyrics.trim().is_empty() {
            choices.push(("the song's own tag".to_string(), info.lyrics.clone()));
        }
        if !options.offline {
            match lyrics::lookup(&info.title, &info.artist, sound.mix.len() as f64 / RATE as f64) {
                Ok(found) => choices.extend(found),
                Err(e) => notes.push(format!("LRCLIB did not answer ({e}), so its lyrics were not used.")),
            }
        }
    }
    let mut best: Option<(String, lyrics::Known, lyrics::Placed)> = None;
    for (name, words) in choices {
        let lines = lyrics::parse(&words);
        if lines.is_empty() {
            continue;
        }
        let placed = lyrics::place(&lines, &said, &heard.lang);
        // Lyrics with line times win close calls, because the times help place lines the models did not hear.
        let worth = |p: &lyrics::Placed| p.fit + 0.03 * p.on_time;
        if best.as_ref().is_none_or(|b| worth(&placed) > worth(&b.2)) {
            best = Some((name, lines, placed));
        }
    }
    let words = best.as_ref().map_or(String::new(), |b| b.1.iter().map(|l| l.1.as_str()).collect());
    let split = split(&folder, &sound, &words, say)?;
    let timer = Timer { heard: &heard, level: &level, listen: &|a, b| hear_closely(&vocals, a, b), split: split.as_ref(), until: level.len() as f64 / 100. };
    let (mut lines, source, missing);
    if let Some((name, known, placed)) = best.as_ref().filter(|b| (b.2.fit >= FITS || b.2.shift.is_some() || options.text.is_some()) && !b.2.starts.is_empty()) {
        let mut pads = vec![(1.2, 1.2)];
        if placed.shift.is_some() {
            pads.push((0.6, 0.3));
        }
        lines = timer.time(&known.iter().map(|x| x.1.clone()).collect::<Vec<_>>(), &placed.starts, &pads)?;
        for l in &mut lines {
            l.agree = Some(placed.share[l.source]);
        }
        source = format!("{name}, {:.0}% of it heard in the song", placed.fit * 100.);
        if placed.shift.is_some() && !lines.is_empty() {
            let shift = median(&lines.iter().map(|l| l.units[0].start - known[l.source].0.unwrap()).collect::<Vec<_>>());
            if placed.rate != 1. {
                notes.push(format!("The line times were made for a copy that runs {:.1}% {}. Corrected.", (placed.rate - 1.).abs() * 100., if placed.rate > 1. { "faster" } else { "slower" }));
            } else if shift.abs() > 0.5 {
                notes.push(format!("The line times that came with the lyrics are {:.1} s {} for this file. Corrected.", shift.abs(), if shift > 0. { "early" } else { "late" }));
            }
        }
        missing = uncovered(&lines, &said);
    } else {
        if let Some((name, _, placed)) = &best {
            notes.push(format!("Ignored lyrics from {name}: only {:.0}% of them were heard in the song", placed.fit * 100.));
        }
        let parts = split_lines(&said);
        let join = if ["ja", "zh", "yue", "th"].contains(&heard.lang.as_str()) { "" } else { " " };
        let texts: Vec<String> = parts.iter().map(|p| p.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(join)).collect();
        lines = timer.time(&texts, &parts.iter().map(|p| p[0].start).collect::<Vec<_>>(), &[(0.4, 0.1)])?;
        for l in &mut lines {
            l.words = parts[l.source].to_vec();
        }
        (source, missing) = ("written from the audio".to_string(), vec![]);
    }
    lines.iter_mut().for_each(rate);
    let project = Project { version: 1, song, language: heard.lang, source, notes, missing, lines };
    if folder.join("edits.json").exists() {
        editor::carry_edits(&folder, &Project::load(&folder)?.lines, &project.lines)?;
    }
    audio::replace(&folder.join("project.json"), &serde_json::to_vec_pretty(&project)?)?;
    drop(in_use);
    audio::tidy();
    Ok((project, folder))
}

fn stamp(hundredths: i64) -> String {
    format!("{:02}:{:02}.{:02}", hundredths / 6000, hundredths / 100 % 60, hundredths % 100)
}

pub fn lrc<'a>(lines: impl IntoIterator<Item = (Vec<(f64, &'a str)>, f64, Option<f64>)>) -> String {
    let (mut out, mut lasts) = (String::new(), [-1; 2]);
    for (highlights, end, aside_end) in lines {
        let inside = in_brackets(highlights.iter().map(|h| h.1));
        for (aside, last) in [false, true].into_iter().zip(&mut lasts) {
            let mut body = String::new();
            for ((t, text), _) in highlights.iter().zip(&inside).filter(|h| *h.1 == aside) {
                *last = ((t * 100.).round_ties_even() as i64).max(*last + !body.is_empty() as i64).max(0);
                if body.is_empty() && !aside {
                    body += &format!("[{}]", stamp(*last));
                }
                body += &format!("<{}>{text}", stamp(*last));
            }
            if body.is_empty() {
                continue;
            }
            let end = aside_end.filter(|_| aside).unwrap_or(end);
            *last = ((end * 100.).round_ties_even() as i64).max(*last + 1);
            let body = format!("{}<{}>", body.trim_end(), stamp(*last));
            out += &if aside { format!("[bg:{body}]\n") } else { format!("{body}\n") };
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;
    use crate::{audio::data, text::plain};

    fn line(starts: &[f64], fits: &[f64]) -> Line {
        let units = starts.iter().zip(fits).enumerate().map(|(i, (&start, &fit))| Unit { roman: ((b'a' + i as u8) as char).to_string(), start, fit, ..Default::default() }).collect();
        Line { units, ..Default::default() }
    }

    fn near(a: &[f64], b: &[f64]) {
        assert!(a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.021), "{a:?} is not {b:?}");
    }

    fn sound(size: usize, loud: &[std::ops::Range<usize>]) -> Vec<f64> {
        (0..size).map(|i| loud.iter().any(|r| r.contains(&i)) as u8 as f64).collect()
    }

    #[test]
    fn an_unclear_repeat_borrows_the_rhythm() {
        let mut lines = [line(&[1., 1.5, 2.], &[0.5; 3]), line(&[12., 12.1, 12.2], &[0.02; 3]), line(&[20., 20.5, 21.], &[0.02; 3])];
        for (i, l) in lines.iter_mut().enumerate() {
            l.source = i;
        }
        borrow_rhythm(&mut lines, &[1., 10., 20.], &sound(3000, &[1020..1300]));
        near(&lines[1].starts(), &[10.2, 10.7, 11.2]);
        assert!(!lines[2].borrowed);
    }

    #[test]
    fn the_voice_ends_at_the_silence_before_the_next_line() {
        near(&[voice_end(&sound(1000, &[100..300, 400..1000]), 1., 4.1)], &[3.]);
        assert_eq!(voice_end(&sound(1000, &[100..1000]), 1., 4.1), 4.1);
    }

    #[test]
    #[ignore = "takes minutes and needs the songs, their corrected lyrics and the models"]
    fn corrected_songs() {
        let check = std::env::temp_dir().join("lyricist-check");
        fs::create_dir_all(&check).unwrap();
        for d in ["models", "tools"] {
            let _ = std::os::unix::fs::symlink(std::env::home_dir().unwrap().join(".local/share/lyricist").join(d), check.join(d));
        }
        // Safety: `cargo test corrected_songs` runs no other test beside this one.
        unsafe { std::env::set_var("LYRICIST_DATA", &check) };
        assert_eq!(data(), check, "this would write to the real projects");
        // Held so that the separated voices stay for the next run.
        let _in_use = audio::in_use().unwrap();
        let only = std::env::var("ONLY").unwrap_or_default();
        // Words and adlibs off by more than 0.3 s. Each song has its own limit, so one cannot gain at the cost of another.
        const MOST_OFF: [(&str, [i32; 2]); 11] = [("binu", [0, 0]), ("brightside", [6, 8]), ("chammak-challo", [32, 2]), ("dark-circles", [3, 0]), ("girls", [5, 3]), ("guilty-crown", [0, 0]), ("hellboy", [10, 5]), ("lovers", [0, 0]), ("nose-ring", [7, 13]), ("romeo", [1, 0]), ("shining-star", [0, 0])];
        let mut total = [[0; 3]; 2];
        let mut worse = vec![];
        for song in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("reference")).unwrap().flatten().map(|f| f.path()).filter(|f| f.join("song.flac").exists() && f.to_string_lossy().contains(&only)) {
            let truth: serde_json::Value = serde_json::from_slice(&fs::read(song.join("corrected.json")).unwrap()).unwrap();
            // The song's own tag can have the corrected times, which would give the answer away.
            let text = Some(fs::read_to_string(song.join("original.lrc")).unwrap());
            let lines = draft(&song.join("song.flac"), &Options { text, ..Default::default() }, &|_| {}).unwrap().0.lines;
            let truth = truth["lines"].as_array().unwrap();
            assert_eq!(lines.len(), truth.len());
            let mut count = [[0; 3]; 2];
            println!("{}", song.file_name().unwrap().to_string_lossy());
            for (n, (mine, real)) in lines.iter().zip(truth).enumerate() {
                let mut at = 0;
                let starts: std::collections::HashMap<usize, &Unit> = mine.units.iter().map(|u| { at += plain(&u.text).len(); (at - plain(&u.text).len(), u) }).collect();
                at = 0;
                for h in real["highlights"].as_array().unwrap() {
                    let word = plain(&mark_readings(h[1].as_str().unwrap()));
                    if let Some(u) = starts.get(&at) {
                        let by = u.start - h[0].as_f64().unwrap();
                        let row = &mut count[u.backing as usize];
                        (row[0], row[1], row[2]) = (row[0] + 1, row[1] + (by.abs() > 0.1) as i32, row[2] + (by.abs() > 0.3) as i32);
                        if by.abs() > 0.1 {
                            println!("  line {:2} {word:12} {by:+.2}{}", n + 1, if u.backing { " adlib" } else { "" });
                        }
                    }
                    at += word.len();
                }
            }
            let name = song.file_name().unwrap().to_string_lossy();
            let (_, most) = MOST_OFF.iter().find(|m| m.0 == name).unwrap_or_else(|| panic!("add {name} to MOST_OFF"));
            if (0..2).any(|k| count[k][2] > most[k]) {
                worse.push(name.to_string());
            }
            for (k, name) in ["words", "adlibs"].iter().enumerate() {
                println!("= {} {name}: {}, off by more than 0.1 s: {}, 0.3 s: {}", song.file_name().unwrap().to_string_lossy(), count[k][0], count[k][1], count[k][2]);
                (0..3).for_each(|i| total[k][i] += count[k][i]);
            }
        }
        println!("= all: words {:?}, adlibs {:?}", total[0], total[1]);
        assert!(worse.is_empty(), "more words off by 0.3 s than on 2027-01-02: {worse:?}");
    }

    #[test]
    fn a_stray_word_follows_the_other_repeats() {
        let mut lines = [0., 10., 20., 30.].map(|t| line(&[t, t + 1., t + if t == 30. { 7. } else { 2. }], &[0.; 3]));
        fix_strays(&mut lines);
        near(&lines[3].starts(), &[30., 31., 32.]);
        near(&lines[2].starts(), &[20., 21., 22.]);
    }

    #[test]
    fn a_weak_word_follows_a_repeat_that_heard_it() {
        let mut lines = [line(&[0., 1., 2., 3.], &[0.5, 0.05, 0.4, 0.5]), line(&[10., 11.5, 12.8, 13.], &[0.5, 0.02, 0.01, 0.5])];
        share_repeats(&mut lines);
        near(&lines[1].starts(), &[10., 11., 12., 13.]);
        near(&lines[0].starts(), &[0., 1., 2., 3.]);
    }

    #[test]
    fn repeats_outvote_a_stray_word_but_leave_a_different_line_alone() {
        let usual = [0., 0.3, 0.6, 0.9, 1.2];
        let mut lines: Vec<Line> = [usual, usual, usual, [0., 0.3, 1.1, 0.9, 1.2], [0., 1., 2., 3., 4.]].iter().enumerate().map(|(i, g)| line(&g.map(|x| x + 10. * i as f64), &[0.1; 5])).collect();
        outvote(&mut lines);
        near(&lines[3].starts()[2..3], &[30.6]);
        near(&lines[4].starts(), &[40., 41., 42., 43., 44.]);
    }

    #[test]
    fn a_weak_first_word_moves_back_to_where_the_voice_comes_in() {
        let level = sound(400, &[190..300]);
        let mut lines = [line(&[2.1], &[0.01])];
        snap_starts(&mut lines, &level);
        near(&lines[0].starts(), &[1.9]);
        let mut lines = [line(&[2.1], &[0.5])];
        snap_starts(&mut lines, &level);
        near(&lines[0].starts(), &[2.1]);
    }

    #[test]
    fn unheard_lines_share_the_singing_between_their_neighbours() {
        let mut lines: Vec<Line> = [(0., 0.5), (12., 0.01), (12.5, 0.01), (13., 0.01), (13.6, 0.5)].iter().map(|&(t, fit)| line(&[t, t + 0.1, t + 0.2, t + 0.3], &[fit; 4])).collect();
        space_out(&mut lines, &sound(1500, &[0..1500]));
        let gaps = diff(&lines[1..].iter().map(Line::first).collect::<Vec<_>>());
        assert!(gaps.iter().all(|g| (g - gaps[0]).abs() < 0.1) && !lines[0].spaced && lines[1].spaced);
    }

    #[test]
    fn an_unheard_line_starts_at_its_given_time_if_the_others_do() {
        let starts = [0., 10., 20., 30., 40., 50.];
        let sung = |late: f64| starts.iter().enumerate().map(|(i, t)| {
            let (by, fit) = if i == 2 { (3., 0.01) } else { (0.1 + late * i as f64, 0.5) };
            Line { source: i, ..line(&[t + by, t + by + 1.], &[fit; 2]) }
        }).collect::<Vec<_>>();
        let (mut steady, mut loose) = (sung(0.), sung(0.3));
        return_to_given(&mut steady, &starts);
        near(&steady[2].starts(), &[20., 24.]);
        near(&steady[3].starts(), &[30.1, 31.1]);
        return_to_given(&mut loose, &starts);
        near(&loose[2].starts(), &[23., 24.]);
        return_to_given(&mut loose[2..3], &starts);
        near(&loose[2].starts(), &[23., 24.]);
    }

    #[test]
    fn held_words_wait_for_the_voice_to_come_back() {
        let level = sound(500, &[100..190, 210..290, 310..400]);
        let sung = |roman: &str, fit: f64| {
            let mut l = line(&[1., 1.1, 1.2], &[0.5, fit, fit]);
            l.units[1..].iter_mut().for_each(|u| u.roman = roman.into());
            [l]
        };
        for (roman, fit, expected) in [("uh", 0.01, [1., 2.1, 3.1]), ("uh", 0.5, [1., 1.1, 1.2]), ("i", 0.01, [1., 1.1, 1.2])] {
            let mut lines = sung(roman, fit);
            place_held(&mut lines, &level);
            near(&lines[0].starts(), &expected);
        }
    }

    #[test]
    fn a_lead_that_landed_on_its_echo_moves_back() {
        let size = Emission::row_bytes() / 4;
        let mut sung = Emission(vec![-9.; 250 * size]);
        for (frame, row) in sung.0.chunks_mut(size).enumerate() {
            let letter = match frame { 50..55 | 150..155 => 1, 75..80 | 175..180 => 2, _ => 0 };
            row[letter] = 0.;
        }
        let mut heard: Listened = serde_json::from_str(r#"{"version":1,"lang":"en","spans":[],"texts":[]}"#).unwrap();
        (heard.vocals, heard.mix) = (sung.clone(), sung.clone());
        let mut l = line(&[3., 3.5, 3.6, 3.7], &[0.1; 4]);
        for (u, roman) in l.units.iter_mut().zip(["a", "i", "a", "i"]) {
            u.roman = roman.into();
        }
        l.units[0].start = 1.;
        l.units[2..].iter_mut().for_each(|u| u.backing = true);
        time_backing(&mut l.units, None, 4.5, &sound(500, &[0..500]), &heard, &|_, _| Ok((std::array::from_fn(|_| sung.clone()), 0.))).unwrap();
        near(&l.units.iter().map(|u| u.start).collect::<Vec<_>>(), &[1., 1.5, 3., 3.5]);
    }

    #[test]
    fn a_lead_stays_when_the_sources_disagree_about_moving_it() {
        let size = Emission::row_bytes() / 4;
        let sung = |starts: [usize; 4]| {
            let mut em = Emission(vec![-9.; 250 * size]);
            for (frame, row) in em.0.chunks_mut(size).enumerate() {
                let letter = starts.iter().position(|s| (*s..s + 5).contains(&frame)).map_or(0, |n| 1 + n % 2);
                row[letter] = 0.;
            }
            em
        };
        let mut heard: Listened = serde_json::from_str(r#"{"version":1,"lang":"en","spans":[],"texts":[]}"#).unwrap();
        heard.vocals = sung([50, 75, 150, 175]);
        heard.mix = heard.vocals.clone();
        let mut l = line(&[1., 1.5, 1.6, 1.7], &[0.1; 4]);
        for (u, roman) in l.units.iter_mut().zip(["a", "i", "a", "i"]) {
            u.roman = roman.into();
        }
        l.units[2..].iter_mut().for_each(|u| u.backing = true);
        let confused = [110, 130, 150, 170].map(|end| sung([60, end, end + 15, end + 30]));
        time_backing(&mut l.units, None, 4.5, &sound(500, &[0..500]), &heard, &|_, _| Ok((confused.clone(), 0.))).unwrap();
        near(&l.units.iter().map(|u| u.start).collect::<Vec<_>>(), &[1., 1.5, 3., 3.5]);
    }

    #[test]
    fn a_stray_echo_trails_its_lead_like_the_others() {
        let song = |trails: [f64; 5]| trails.iter().enumerate().map(|(n, by)| {
            let t = 10. * n as f64;
            let mut l = line(&[t, t + 0.5, t + by, t + 0.5 + by], &[0.5; 4]);
            for (u, roman) in l.units.iter_mut().zip(["a", "i", "a", "i"]) {
                u.roman = roman.into();
            }
            l.units[2..].iter_mut().for_each(|u| u.backing = true);
            l
        }).collect::<Vec<_>>();
        let echo = |l: &Line| [l.units[2].start, l.units[3].start];
        let (mut steady, mut loose) = (song([1.7, 1.7, 1.75, 0.6, 1.5]), song([0.6, 1.7, 2.4, 3., 1.]));
        steady_echoes(&mut steady);
        near(&echo(&steady[3]), &[31.7, 32.2]);
        near(&echo(&steady[4]), &[41.5, 42.]);
        steady_echoes(&mut loose);
        near(&echo(&loose[0]), &[0.6, 1.1]);
    }

    #[test]
    fn channels_must_agree() {
        near(&agreed(&[vec![1., 2.], vec![1.05, 2.1], vec![1.1, 5.]]).unwrap(), &[1.05, 2.1]);
        assert_eq!(agreed(&[vec![1., 2.], vec![3., 4.], vec![5., 6.]]), None);
    }

    #[test]
    fn crammed_backing_vocals_spread_over_their_sound() {
        let back = |loud: &[Range<usize>]| Split { lead: sound(500, &[0..500]), soft: sound(500, loud), loud: 0.4 };
        let sung = || {
            let mut units = line(&[2., 2.01], &[0.; 2]).units;
            (units[0].text, units[1].text) = ("(yeah, ".into(), "yeah)".into());
            units
        };
        let (mut two, mut one, mut clear) = (sung(), sung(), sung());
        assert_eq!(back(&[210..240, 260..300]).cover(&mut two, false, (1.9, 2.5), 5.), Some(3.));
        assert!((two[0].start - 2.1).abs() < 0.02 && (two[1].start - 2.5).abs() < 0.11 && !two[0].whole);
        assert_eq!(back(&[210..300]).cover(&mut one, false, (1.9, 2.5), 5.), Some(3.));
        assert!((one[0].start - 2.1).abs() < 0.02 && one[0].whole);
        clear[1].start = 2.4;
        assert_eq!(back(&[200..300]).cover(&mut clear, false, (1.9, 2.5), 5.), None);
    }

    #[test]
    fn backing_vocals_get_a_row_of_their_own() {
        let text = lrc([(vec![(1., "Hold "), (1.5, "me "), (1.8, "(hold "), (2.2, "me)")], 1.9, Some(3.)), (vec![(2., "Now")], 2.5, None), (vec![(4., "(Hey)")], 4.5, None)]);
        assert_eq!(text, "[00:01.00]<00:01.00>Hold <00:01.50>me<00:01.90>\n[bg:<00:01.80>(hold <00:02.20>me)<00:03.00>]\n[00:02.00]<00:02.00>Now<00:02.50>\n[bg:<00:04.00>(Hey)<00:04.50>]\n");
        assert_eq!(lyrics::parse(&text), [(Some(1.), "Hold me (hold me)".into()), (Some(2.), "Now".into()), (Some(4.), "(Hey)".into())]);
    }

    #[test]
    fn lrc_never_runs_backwards() {
        let text = lrc([(vec![(1., "Hel"), (1., "lo "), (1.004, "you")], 1., None), (vec![(0.9, "Next")], 2., None)]);
        assert_eq!(text, "[00:01.00]<00:01.00>Hel<00:01.01>lo <00:01.02>you<00:01.03>\n[00:01.03]<00:01.03>Next<00:02.00>\n");
    }
}
