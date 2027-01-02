use std::{fs, path::{Path, PathBuf}};

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::{audio::{self, Tags, replace}, draft::{self, Missing, Project, lrc}, text::{bracketed_at, ends_in_kanji, in_brackets, mark_readings, plain, sounds, with_reading}};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Highlight(pub f64, pub String, pub bool);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub text: String,
    pub end: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aside_end: Option<f64>,
    pub level: String,
    pub reasons: Vec<String>,
    pub approved: bool,
    pub units: Vec<(f64, String)>,
    pub highlights: Vec<Highlight>,
}

impl From<&draft::Line> for Line {
    fn from(line: &draft::Line) -> Self {
        let mut at = 0;
        let highlights = line.highlights.iter().map(|(t, text)| {
            let mut from = 0;
            let first = line.units.iter().find(|u| { from += u.text.len(); from > at });
            at += text.len();
            Highlight(*t, text.clone(), first.is_some_and(|u| u.doubt))
        }).collect();
        Self { text: line.text.clone(), end: line.end, aside_end: line.aside_end, level: line.level.clone(), reasons: line.reasons.clone(), approved: false, units: line.units.iter().map(|u| (u.start, u.text.clone())).collect(), highlights }
    }
}

impl Line {
    fn mark_readings(&mut self) {
        let whole: String = self.highlights.iter().map(|h| h.1.as_str()).collect();
        let found = bracketed_at(&whole);
        if found.is_empty() {
            return;
        }
        let mut at = 0;
        let mut joined: Vec<Highlight> = vec![];
        for h in self.highlights.drain(..) {
            let inside = found.iter().any(|r| r.start < at && at < r.end);
            at += h.1.len();
            if inside { joined.last_mut().unwrap().1 += &h.1 } else { joined.push(h) }
        }
        joined.iter_mut().for_each(|h| h.1 = mark_readings(&h.1));
        self.highlights = joined;
        self.text = mark_readings(&whole).trim().to_string();
    }

    fn layer(&self, aside: bool) -> Vec<f64> {
        self.highlights.iter().zip(self.backing()).filter(|(_, b)| *b == aside).map(|(h, _)| h.0).collect()
    }
    pub fn range(&self, aside: bool) -> Option<(f64, f64)> {
        let times = self.layer(aside);
        Some((*times.first()?, *times.last()?))
    }
    fn only_aside(&self) -> bool {
        !self.backing().contains(&false)
    }
    pub fn layer_end(&self, aside: bool) -> f64 {
        self.aside_end.filter(|_| aside).unwrap_or(self.end)
    }
    fn set_end(&mut self, aside: bool, t: f64) {
        if aside && !self.only_aside() { self.aside_end = Some(t) } else { self.end = t }
    }
    pub fn begin(&self) -> f64 {
        self.range(self.only_aside()).unwrap().0
    }
    pub fn span(&self) -> (f64, f64) {
        (self.highlights.iter().map(|h| h.0).fold(f64::INFINITY, f64::min), self.end.max(self.aside_end.unwrap_or(0.)))
    }
    pub fn needs_check(&self) -> bool {
        self.level != "green" && !self.approved
    }
    pub fn word_end(&self, i: usize) -> f64 {
        let inside = self.backing();
        (i + 1..self.highlights.len()).find(|&j| inside[j] == inside[i]).map_or(self.layer_end(inside[i]), |j| self.highlights[j].0)
    }

    pub fn joins(&self, i: usize) -> bool {
        let inside = self.backing();
        inside.get(i + 1).is_some_and(|b| *b == inside[i])
    }

    pub fn backing(&self) -> Vec<bool> {
        in_brackets(self.highlights.iter().map(|h| h.1.as_str()))
    }

    pub fn reading(&self, lang: &str) -> Option<Vec<String>> {
        let mut letters = sounds(&self.highlights.iter().map(|h| h.1.as_str()).collect::<String>(), lang)?.into_iter();
        Some(self.highlights.iter().map(|h| letters.by_ref().take(h.1.chars().count()).collect::<String>().trim().to_string()).collect())
    }
}

fn check(lines: &[Line]) -> Result<()> {
    for l in lines {
        let sound = |aside| {
            let times: Vec<f64> = l.layer(aside).into_iter().chain([l.layer_end(aside)]).collect();
            times.iter().all(|t| t.is_finite() && *t >= 0.) && (times.len() == 1 || times.is_sorted())
        };
        ensure!(!l.highlights.is_empty() && sound(false) && sound(true), "The times in “{}” are out of order.", l.text);
        ensure!(!l.highlights.iter().any(|h| h.1.contains(['<', '>', '\n'])), "Lyrics cannot contain <, > or line breaks.");
    }
    Ok(())
}

fn before(lines: &[Line], n: usize, aside: bool) -> Option<usize> {
    (0..n).rev().find(|&p| lines[p].range(aside).is_some())
}

fn floor(lines: &[Line], n: usize, aside: bool) -> f64 {
    before(lines, n, aside).map_or(0., |p| lines[p].range(aside).unwrap().1 + 0.05)
}

fn ceiling(lines: &[Line], n: usize, aside: bool) -> Option<f64> {
    lines.iter().skip(n + 1).find_map(|l| l.range(aside)).map(|r| r.0)
}

fn trim(lines: &mut [Line], n: usize) {
    for aside in [false, true] {
        if let Some((first, _)) = lines[n].range(aside) && let Some(p) = before(lines, n, aside) {
            let end = lines[p].layer_end(aside).min(first);
            lines[p].set_end(aside, end);
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    revision: u64,
    lines: Vec<Line>,
}

impl Saved {
    fn read(folder: &Path) -> Result<Option<Self>> {
        let path = folder.join("edits.json");
        Ok(if path.exists() { Some(serde_json::from_slice(&fs::read(path)?)?) } else { None })
    }
    fn write(&self, folder: &Path) -> Result<()> {
        check(&self.lines)?;
        replace(&folder.join("edits.json"), &serde_json::to_vec_pretty(self)?)
    }
}

pub fn carry_edits(folder: &Path, old: &[draft::Line], new: &[draft::Line]) -> Result<()> {
    let Some(mut edits) = Saved::read(folder)? else { return Ok(()) };
    let lines = &mut edits.lines;
    if lines.len() != old.len() || old.len() != new.len() {
        return Ok(());
    }
    for n in 0..lines.len() {
        let (was, now, l) = (Line::from(&old[n]), Line::from(&new[n]), &lines[n]);
        // The end alone also moves when the next line is moved, so it does not count as touched.
        let same = l.text == now.text && !l.approved && l.highlights.iter().map(|h| (h.0, &h.1)).eq(was.highlights.iter().map(|h| (h.0, &h.1)));
        let fits = |aside| now.range(aside).is_none_or(|(first, last)| first > floor(lines, n, aside) - 0.03 && ceiling(lines, n, aside).is_none_or(|c| last + 0.05 < c));
        if same && fits(false) && fits(true) {
            lines[n] = now;
        }
    }
    for n in 1..lines.len() {
        trim(lines, n);
    }
    edits.revision += 1;
    edits.write(folder)
}

pub fn left_to_check(folder: &Path, project: &Project) -> (usize, bool) {
    match Saved::read(folder) {
        Ok(Some(s)) => (s.lines.iter().filter(|l| l.needs_check()).count(), true),
        _ => (project.lines.iter().filter(|l| l.level != "green").count(), false),
    }
}

fn cents(t: f64) -> f64 {
    (t * 100.).round() / 100.
}

pub struct Song {
    pub path: PathBuf,
    pub folder: PathBuf,
    pub info: Tags,
    pub language: String,
    pub missing: Vec<Missing>,
    pub duration: f64,
    pub lines: Vec<Line>,
    revision: u64,
    past: Vec<Vec<Line>>,
    future: Vec<Vec<Line>>,
}

impl Song {
    pub fn open(path: &Path, folder: &Path, duration: f64) -> Result<Self> {
        let project = Project::load(folder)?;
        let mut info = audio::tags(path).unwrap_or_default();
        if info.title.is_empty() {
            info.title = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        }
        let mut saved = Saved::read(folder)?.unwrap_or_else(|| Saved { revision: 0, lines: project.lines.iter().map(Line::from).collect() });
        if project.language == "ja" {
            saved.lines.iter_mut().for_each(Line::mark_readings);
        }
        Ok(Self { path: path.into(), folder: folder.into(), info, language: project.language, missing: project.missing, duration, lines: saved.lines, revision: saved.revision, past: vec![], future: vec![] })
    }

    fn save(&mut self) -> Result<()> {
        if Saved::read(&self.folder)?.map_or(0, |s| s.revision) != self.revision {
            bail!("This song was changed in another window. Close this one and open it again.");
        }
        Saved { revision: self.revision + 1, lines: self.lines.clone() }.write(&self.folder)?;
        self.revision += 1;
        Ok(())
    }

    pub fn commit(&mut self, before: Vec<Line>) -> Result<()> {
        if let Err(e) = self.save() {
            self.lines = before;
            return Err(e);
        }
        self.past.push(before);
        if self.past.len() > 300 {
            self.past.remove(0);
        }
        self.future.clear();
        Ok(())
    }

    pub fn change(&mut self, edit: impl FnOnce(&mut Self)) -> Result<()> {
        let before = self.lines.clone();
        edit(self);
        self.commit(before)
    }

    pub fn undoable(&self) -> (bool, bool) {
        (!self.past.is_empty(), !self.future.is_empty())
    }

    pub fn undo(&mut self, redo: bool) -> Result<()> {
        let Some(lines) = (if redo { &mut self.future } else { &mut self.past }).pop() else { return Ok(()) };
        let before = std::mem::replace(&mut self.lines, lines);
        let saved = self.save();
        let (back, forth) = if redo { (&mut self.future, &mut self.past) } else { (&mut self.past, &mut self.future) };
        if saved.is_ok() { forth.push(before) } else { back.push(std::mem::replace(&mut self.lines, before)) }
        saved
    }

    pub fn line_at(&self, t: f64) -> usize {
        self.lines.iter().rposition(|l| l.begin() <= t + 0.001).unwrap_or(0)
    }

    fn ceiling(&self, n: usize, aside: bool) -> f64 {
        ceiling(&self.lines, n, aside).unwrap_or(self.duration)
    }

    pub fn move_word(&mut self, n: usize, i: usize, t: f64) {
        let inside = self.lines[n].backing();
        let low = (0..i).rev().find(|&j| inside[j] == inside[i]).map_or_else(|| floor(&self.lines, n, inside[i]), |j| self.lines[n].highlights[j].0 + 0.02);
        let high = self.lines[n].word_end(i) - 0.02;
        let h = &mut self.lines[n].highlights[i];
        (h.0, h.2) = (cents(t.min(high).max(low)), false);
        trim(&mut self.lines, n);
    }

    pub fn move_line(&mut self, n: usize, by: f64) {
        let (mut low, mut high) = (f64::NEG_INFINITY, f64::INFINITY);
        for aside in [false, true] {
            if let Some((first, _)) = self.lines[n].range(aside) {
                low = low.max(floor(&self.lines, n, aside) - first);
                high = high.min((self.ceiling(n, aside) - self.lines[n].layer_end(aside)).max(0.));
            }
        }
        let by = by.min(high).max(low);
        if by.abs() < 0.005 {
            return;
        }
        let l = &mut self.lines[n];
        for h in &mut l.highlights {
            (h.0, h.2) = (cents(h.0 + by), false);
        }
        l.end = cents(l.end + by);
        l.aside_end = l.aside_end.map(|t| cents(t + by));
        trim(&mut self.lines, n);
    }

    pub fn move_end(&mut self, n: usize, aside: bool, t: f64) {
        if let Some((_, last)) = self.lines[n].range(aside) {
            let t = cents(t.min(self.ceiling(n, aside)).max(last + 0.05));
            self.lines[n].set_end(aside, t);
        }
    }

    pub fn cut(&self, n: usize, i: usize) -> Option<(usize, f64)> {
        let l = &self.lines[n];
        let (Highlight(t, text, _), end) = (&l.highlights[i], l.word_end(i));
        let core = text.trim_end();
        if plain(core) != core {
            return None;
        }
        let first: usize = l.highlights[..i].iter().map(|h| plain(&h.1).len()).sum();
        let whole = |parts: &mut dyn Iterator<Item = &str>| plain(&parts.collect::<String>());
        if whole(&mut l.units.iter().map(|u| u.1.as_str())) == whole(&mut l.highlights.iter().map(|h| h.1.as_str())) {
            let mut at = 0;
            for (start, unit) in &l.units {
                if first < at && at < first + core.len() && t + 0.02 < *start && *start < end - 0.02 {
                    return Some((at - first, *start));
                }
                at += plain(unit).len();
            }
        }
        let size = core.chars().count();
        let middle = core.char_indices().nth(size.div_ceil(2)).map(|x| x.0)?;
        (size > 1 && end - t > 0.06).then(|| (middle, cents((t + end) / 2.)))
    }

    pub fn split(&mut self, n: usize, i: usize) -> Result<()> {
        let Some((at, start)) = self.cut(n, i) else { return Ok(()) };
        self.change(|s| {
            let h = &mut s.lines[n].highlights;
            let rest = h[i].1.split_off(at);
            h.insert(i + 1, Highlight(start, rest, false));
        })
    }

    pub fn join(&mut self, n: usize, i: usize) -> Result<()> {
        if !self.lines[n].joins(i) {
            return Ok(());
        }
        self.change(|s| {
            let next = s.lines[n].highlights.remove(i + 1);
            s.lines[n].highlights[i].1 += &next.1;
        })
    }

    pub fn set_reading(&mut self, n: usize, i: usize, kana: &str, everywhere: bool) -> Result<()> {
        let word = plain(&self.lines[n].highlights[i].1).trim().to_string();
        self.change(|s| for (m, l) in s.lines.iter_mut().enumerate() {
            let mut after_kanji = false;
            let mut changed = false;
            for (j, h) in l.highlights.iter_mut().enumerate() {
                let after = std::mem::replace(&mut after_kanji, ends_in_kanji(&h.1));
                if (m, j) == (n, i) || everywhere && plain(&h.1).trim() == word {
                    h.1 = with_reading(&h.1, kana, after);
                    changed = true;
                }
            }
            if changed {
                l.text = l.highlights.iter().map(|h| h.1.as_str()).collect::<String>().trim().to_string();
            }
        })
    }

    pub fn approve(&mut self, n: usize) -> Result<()> {
        self.change(|s| s.lines[n].approved = !s.lines[n].approved)
    }

    pub fn room(&self, n: usize) -> (f64, f64) {
        let aside = self.lines[n].only_aside();
        let start = (self.lines[n].span().0 - 0.3).max(floor(&self.lines, n, aside));
        (start, self.ceiling(n, aside).min(start + 14.))
    }

    pub fn gap(&self, t: f64) -> (usize, f64, f64) {
        let n = self.lines.iter().rposition(|l| l.begin() <= t).map_or(0, |n| n + 1);
        (n, t.max(floor(&self.lines, n, false)), self.lines[n..].iter().find_map(|l| l.range(false)).map_or(self.duration, |r| r.0).min(t + 14.))
    }

    pub fn aside_room(&self, n: usize, new: bool) -> f64 {
        self.lines.iter().skip(n + !new as usize).find_map(|l| l.range(true)).map_or(self.duration, |r| r.0)
    }

    pub fn put(&mut self, n: usize, line: Line, new: bool) -> Result<()> {
        self.change(|s| {
            if new { s.lines.insert(n, line) } else { s.lines[n] = line }
            (1..s.lines.len()).for_each(|n| trim(&mut s.lines, n));
        })
    }

    pub fn delete(&mut self, n: usize) -> Result<()> {
        self.change(|s| { s.lines.remove(n); })
    }

    pub fn lrc(&self) -> String {
        written(&self.lines)
    }
}

pub fn written(lines: &[Line]) -> String {
    lrc(lines.iter().map(|l| (l.highlights.iter().map(|h| (h.0, h.1.as_str())).collect(), l.end, l.aside_end)))
}

pub fn write_to_song(path: &Path, text: &str) -> Result<String> {
    let backup = audio::write_lyrics(path, text)?;
    Ok(format!("Written to {}. The original is kept as {}.", path.file_name().unwrap_or_default().to_string_lossy(), backup.file_name().unwrap_or_default().to_string_lossy()))
}

pub fn write_beside(path: &Path, folder: &Path, text: &str) -> Result<String> {
    let (beside, ours) = (path.with_extension("lrc"), folder.join("exported.lrc"));
    let name = beside.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if beside.exists() && fs::read(&beside)? != fs::read(&ours).unwrap_or_default() {
        bail!("{name} already exists and was not made here. Move it away first.");
    }
    replace(&beside, text.as_bytes())?;
    replace(&ours, text.as_bytes())?;
    Ok(format!("Saved {name} next to the song."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(units: &[(f64, &str)], end: f64) -> Line {
        Line { text: String::new(), end, aside_end: None, level: "green".into(), reasons: vec![], approved: false, units: units.iter().map(|u| (u.0, u.1.into())).collect(), highlights: units.iter().map(|u| Highlight(u.0, u.1.into(), true)).collect() }
    }

    fn song(folder: &Path) -> Song {
        Song { path: "".into(), folder: folder.into(), info: Tags::default(), language: "en".into(), missing: vec![], duration: 10., lines: vec![line(&[(1., "so "), (2., "long")], 3.), line(&[(4., "bye")], 5.)], revision: 0, past: vec![], future: vec![] }
    }

    #[test]
    fn editing_keeps_lines_in_order_and_can_be_undone() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = song(dir.path());
        let first = s.lines.clone();
        s.change(|s| s.move_word(1, 0, 0.)).unwrap();
        assert_eq!((s.lines[1].begin(), s.lines[0].end), (2.05, 2.05));
        s.undo(false).unwrap();
        s.split(0, 1).unwrap();
        s.join(0, 0).unwrap();
        assert_eq!(s.lines[0].highlights.iter().map(|h| h.1.as_str()).collect::<Vec<_>>(), ["so lo", "ng"]);
        s.undo(false).unwrap();
        s.undo(false).unwrap();
        assert_eq!(s.lines, first);
        assert_eq!(Saved::read(dir.path()).unwrap().unwrap().lines, first);
        let mut other = song(dir.path());
        assert!(other.delete(0).is_err() && other.lines == first);
        s.delete(0).unwrap();
        assert_eq!(s.lines.len(), 1);
        other.revision = s.revision;
        other.change(|o| o.lines[0].approved = true).unwrap();
        assert!(s.undo(false).is_err() && s.lines.len() == 1 && s.undoable() == (true, false));
    }

    #[test]
    fn backing_vocals_move_past_the_next_line() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = song(dir.path());
        s.lines = vec![line(&[(1., "so "), (2., "(oh "), (2.5, "yeah)")], 2.2), line(&[(3., "bye")], 5.), line(&[(6., "a "), (7., "(la)")], 6.5)];
        (s.lines[0].aside_end, s.lines[2].aside_end) = (Some(2.9), Some(8.));
        s.change(|s| s.move_end(0, true, 4.)).unwrap();
        s.change(|s| s.move_word(0, 2, 3.5)).unwrap();
        assert_eq!((s.lines[0].highlights[2].0, s.lines[0].aside_end, s.lines[0].end, s.lines[0].word_end(0)), (3.5, Some(4.), 2.2, 2.2));
        s.change(|s| s.move_end(0, true, 9.)).unwrap();
        s.change(|s| s.move_word(2, 1, 1.)).unwrap();
        assert_eq!((s.lines[2].highlights[1].0, s.lines[0].aside_end), (3.55, Some(3.55)));
        s.join(0, 0).unwrap();
        assert_eq!(s.lines[0].highlights.len(), 3);
    }

    #[test]
    fn refuses_broken_lines() {
        assert!(check(&[line(&[(1., "a"), (2., "b")], 3.)]).is_ok());
        for bad in [line(&[(3., "a"), (2., "b")], 4.), line(&[(1., "a<b")], 2.), line(&[(f64::NAN, "a")], 2.), line(&[], 2.)] {
            assert!(check(&[bad]).is_err());
        }
    }

    #[test]
    fn running_the_engine_again_keeps_edited_lines() {
        let dir = tempfile::tempdir().unwrap();
        let made = |t: f64| draft::Line { text: "a".into(), end: t + 1., level: "green".into(), units: vec![crate::text::Unit { text: "a".into(), start: t, ..Default::default() }], highlights: vec![(t, "a".into())], ..Default::default() };
        let (old, new) = ([made(1.), made(5.)], [made(1.2), made(5.2)]);
        let mut mine: Vec<Line> = old.iter().map(Line::from).collect();
        mine[0].highlights[0].0 = 0.9;
        Saved { revision: 3, lines: mine }.write(dir.path()).unwrap();
        carry_edits(dir.path(), &old, &new).unwrap();
        let after = Saved::read(dir.path()).unwrap().unwrap();
        assert_eq!((after.lines[0].begin(), after.lines[1].begin(), after.revision), (0.9, 5.2, 4));
    }

    #[test]
    fn lines_saved_with_bracketed_readings_are_fixed() {
        let mut l = line(&[(1., "もし"), (2., "未来《すが》(あす)が"), (3., "時間"), (4., "(とき)"), (5., "も (ララ)")], 6.);
        l.mark_readings();
        assert_eq!(l.highlights.iter().map(|h| h.1.as_str()).collect::<Vec<_>>(), ["もし", "未来《あす》が", "時間《とき》", "も (ララ)"]);
        assert_eq!(l.reading("ja").unwrap()[1], "asuga");
    }

    #[test]
    fn a_reading_is_chosen_for_one_word_or_all() {
        let dir = tempfile::tempdir().unwrap();
        let lines = vec![line(&[(1., "交響"), (2., "曲 "), (3., "が")], 4.), line(&[(5., "曲"), (6., "も")], 7.)];
        let mut s = Song { path: "x".into(), folder: dir.path().into(), info: Tags::default(), language: "ja".into(), missing: vec![], duration: 9., lines, revision: 0, past: vec![], future: vec![] };
        s.set_reading(0, 1, "うた", false).unwrap();
        assert_eq!((s.lines[0].text.as_str(), s.lines[1].highlights[0].1.as_str()), ("交響｜曲《うた》 が", "曲"));
        assert!(s.cut(0, 1).is_none() && s.cut(0, 0).is_some());
        s.set_reading(0, 1, "うた", true).unwrap();
        assert_eq!(s.lines[1].text, "曲《うた》も");
        s.set_reading(0, 1, "", true).unwrap();
        assert_eq!((s.lines[0].text.as_str(), s.lines[1].text.as_str()), ("交響曲 が", "曲も"));
    }
}
