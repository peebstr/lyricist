use std::{cell::{Cell, RefCell}, collections::HashMap, rc::{Rc, Weak}};

use anyhow::{Result, anyhow, ensure};
use gtk::{Align, cairo, gdk, gio, glib, pango, prelude::*};

use crate::{draft, editor::{self, Line, Song}, look::*, player::{PEAK_RATE, Player, Sound, Source}, text};

const BAR: f64 = 34.;
const WAVE: f64 = 96.;
const REACH: i32 = 52;
const WORDS: f64 = 178.;
const SPEEDS: [f64; 4] = [0.25, 0.5, 0.75, 1.];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Song,
    Once,
    Word,
    Line,
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    Word(usize, usize),
    Line(usize),
    End(usize, bool),
}

struct Drag {
    hit: Option<Hit>,
    x: f64,
    left: f64,
    before: Vec<Line>,
    moved: bool,
}

struct Look {
    aside: Vec<bool>,
    reading: Option<Vec<String>>,
}

struct Editing {
    n: usize,
    start: f64,
    end: f64,
    until: f64,
    new: bool,
    word: Option<usize>,
}

struct Widgets {
    status: gtk::Label,
    undo: gtk::Button,
    redo: gtk::Button,
    count: gtk::Label,
    next: gtk::Button,
    list: gtk::ListBox,
    side: gtk::ScrolledWindow,
    before: gtk::Label,
    stage: gtk::Label,
    sound: gtk::Label,
    after: gtk::Label,
    why: gtk::Label,
    entry: gtk::Entry,
    hint: gtk::Label,
    choices: gtk::Box,
    form: gtk::Box,
    line_tools: gtk::Box,
    loop_line: gtk::Button,
    approve: gtk::Button,
    about: gtk::Label,
    word_tools: gtk::Box,
    loop_word: gtk::Button,
    split: gtk::Button,
    join: gtk::Button,
    read: gtk::Button,
    overview: gtk::DrawingArea,
    score: gtk::DrawingArea,
    play: gtk::Button,
    clock: gtk::Label,
    speeds: Vec<gtk::Button>,
    sources: [(Source, gtk::Button); 2],
}

type Laid = (pango::Layout, f64, f64);

pub struct EditPage {
    pub root: gtk::Box,
    w: Widgets,
    song: RefCell<Song>,
    looks: RefCell<Vec<Look>>,
    peaks: Vec<f32>,
    player: Player,
    line: Cell<usize>,
    word: Cell<Option<usize>>,
    left: Cell<f64>,
    scale: Cell<f64>,
    follow: Cell<bool>,
    kind: Cell<Kind>,
    editing: RefCell<Option<Editing>>,
    drag: RefCell<Option<Drag>>,
    drawn: Cell<i64>,
    staged: Cell<Option<(usize, usize)>>,
    base: RefCell<Option<(i32, cairo::ImageSurface)>>,
    busy: Cell<bool>,
    found: RefCell<Vec<String>>,
    layouts: RefCell<HashMap<(String, i32), Laid>>,
    mouse: Cell<f64>,
    row: f64,
    height: f64,
    aside: f64,
}

fn tint(l: &Line) -> &'static str {
    if l.approved { CHECKED } else { match l.level.as_str() { "red" => WRONG, "yellow" => UNSURE, _ => QUIET } }
}

fn ink(l: &Line, i: usize, aside: &[bool]) -> &'static str {
    if l.highlights[i].2 { UNSURE } else if aside.get(i) == Some(&true) { BACKING } else { TEXT }
}

fn paint(g: &cairo::Context, color: &str) {
    let (r, gr, b) = rgb(color);
    g.set_source_rgb(r, gr, b);
}

fn bar(g: &cairo::Context, x: f64, y: f64, w: f64, h: f64) {
    g.rectangle(x, y, w, h);
    let _ = g.fill();
}

impl EditPage {
    pub fn new(song: Song, mut sound: Sound, back: impl Fn() + 'static) -> Result<Rc<Self>> {
        let reads = song.lines.iter().any(|l| l.reading(&song.language).is_some());
        let (row_height, height) = if reads { (36., 364.) } else { (21., 296.) };

        let status = line(&["quiet"]);
        status.set_hexpand(true);
        status.set_xalign(1.);
        let title = line(&["title"]);
        title.set_label(&song.info.title);
        let artist = line(&["quiet"]);
        artist.set_label(&song.info.artist);
        let (songs, undo, redo, lrc, tag) = (button("songs", "Esc"), button("undo", "^Z"), button("redo", "^⇧Z"), button("save .lrc", ""), button("write to song", "^S"));
        let top = row(8, &[&songs, &title, &artist, &status, &undo, &redo, &lrc, &tag]);
        margins(&top, 4, 8, 6, 6);

        let count = label(&["quiet"]);
        count.set_hexpand(true);
        let next = button("next", "N");
        let list = gtk::ListBox::builder().focusable(false).build();
        let side = scroller(&list);
        side.set_focusable(false);
        let head = row(4, &[&count, &next]);
        margins(&head, 12, 8, 0, 0);
        let left = column(4, &[&head, &side]);
        left.set_size_request(340, -1);
        left.set_hexpand(false);

        let (before, stage, reading, after, why) = (label(&["near"]), label(&["stage"]), label(&["reading"]), label(&["near"]), label(&["quiet"]));
        stage.set_cursor_from_name(Some("pointer"));
        let (entry, hint) = (gtk::Entry::builder().css_classes(["words"]).build(), label(&["quiet"]));
        let choices = row(4, &[]);
        let form = column(8, &[&entry, &choices, &hint]);
        let (loop_line, approve, change, add) = (button("loop line", "L"), button("looks right", "A"), button("change words", "Enter"), button("add line here", "I"));
        let line_tools = row(4, &[&loop_line, &approve, &change, &add]);
        let about = label(&["quiet"]);
        let (loop_word, earlier, later, split, join, read) = (button("loop word", "W"), button("-10 ms", ","), button("+10 ms", "."), button("split", "S"), button("join next", "J"), button("reading", "R"));
        let word_tools = row(4, &[&loop_word, &earlier, &later, &split, &join, &read]);
        let middle = column(12, &[&before, &stage, &reading, &form, &after, &why, &line_tools, &about, &word_tools]);
        middle.set_valign(Align::Center);
        middle.set_hexpand(true);
        margins(&middle, 20, 20, 0, 0);

        let overview = gtk::DrawingArea::builder().content_height(46).build();
        let score = gtk::DrawingArea::builder().content_height(height as i32).build();
        let (play, clock_label) = (button("play", "Space"), label(&["clock"]));
        clock_label.set_width_chars(8);
        let speeds: Vec<_> = SPEEDS.iter().map(|s| button(&format!("{s}x"), "")).collect();
        let sources = [(Source::Voice, button("voice", "")), (Source::Song, button("full song", ""))];
        let (speed_box, source_box) = (row(0, &[]), row(0, &[]));
        speeds.iter().for_each(|b| speed_box.append(b));
        sources.iter().for_each(|b| source_box.append(&b.1));
        let help = line(&["quiet"]);
        help.set_label("Space play   ↑↓ line   Tab word   ? all keys");
        help.set_hexpand(true);
        help.set_xalign(1.);
        let bottom = row(16, &[&play, &clock_label, &speed_box, &source_box, &help]);
        margins(&bottom, 8, 12, 4, 6);
        let paned = gtk::Paned::builder().start_child(&left).end_child(&middle).position(500).resize_start_child(false).shrink_start_child(false).shrink_end_child(false).vexpand(true).build();
        let root = column(0, &[&top, &paned, &overview, &score, &bottom]);

        // The player reports back to a page that does not exist yet.
        let slot: Rc<RefCell<Weak<Self>>> = Rc::default();
        let ended = slot.clone();
        let player = Player::new(&mut sound, move |e| { let page = ended.borrow().upgrade(); if let Some(p) = page { p.ended(e) } })?;
        let page = Rc::new(Self {
                player,
                peaks: sound.peaks,
                root,
                w: Widgets { status, undo, redo, count, next, list, side, before, stage, sound: reading, after, why, entry, hint, choices, form, line_tools, loop_line, approve, about, word_tools, loop_word, split, join, read, overview, score, play, clock: clock_label, speeds, sources },
                song: RefCell::new(song),
                looks: RefCell::default(),
                line: Cell::new(0),
                word: Cell::new(None),
                left: Cell::new(0.),
                scale: Cell::new(210.),
                follow: Cell::new(true),
                kind: Cell::new(Kind::Song),
                editing: RefCell::new(None),
                drag: RefCell::new(None),
                drawn: Cell::new(0),
                staged: Cell::new(None),
                base: RefCell::new(None),
                busy: Cell::new(false),
                found: RefCell::default(),
                layouts: RefCell::default(),
                mouse: Cell::new(0.),
                row: row_height,
                height,
                aside: height - if reads { 58. } else { 50. },
        });
        slot.replace(Rc::downgrade(&page));

        let click = |b: &gtk::Button, act: fn(&Rc<Self>)| { b.connect_clicked(on!(&page, p, |_| act(&p))); };
        songs.connect_clicked(move |_| back());
        let w = &page.w;
        click(&w.undo, |p| p.undo(false));
        click(&w.redo, |p| p.undo(true));
        click(&lrc, |p| p.export(false));
        click(&tag, |p| p.export(true));
        click(&w.next, |p| p.next_check());
        click(&w.loop_line, |p| p.play_loop(Kind::Line, false));
        click(&w.approve, |p| p.approve());
        click(&change, |p| p.edit(false));
        click(&add, |p| p.edit(true));
        click(&w.loop_word, |p| p.play_loop(Kind::Word, false));
        click(&earlier, |p| p.nudge(-0.01));
        click(&later, |p| p.nudge(0.01));
        click(&w.split, |p| p.split());
        click(&w.join, |p| p.join());
        click(&w.read, |p| p.edit_reading());
        click(&w.play, |p| p.toggle());
        for (i, b) in w.speeds.iter().enumerate() {
            b.connect_clicked(on!(&page, p, |_| p.set_speed(i)));
        }
        click(&w.sources[0].1, |p| p.choose(Source::Voice));
        click(&w.sources[1].1, |p| p.choose(Source::Song));

        w.list.connect_row_activated(on!(&page, p, |_, r| p.pick(r.index() as usize, None, true)));
        w.entry.connect_activate(on!(&page, p, |_| p.submit()));
        w.entry.connect_changed(on!(&page, p, |_| p.show_choices()));
        w.overview.set_draw_func(on!(&page, p, |_, g, w, h| p.draw_overview(g, w, h)));
        w.score.set_draw_func(on!(&page, p, |_, g, w, h| p.draw_score(g, w, h)));
        let press = gtk::GestureClick::new();
        press.connect_pressed(on!(&page, p, |_, _, x, y| p.stage_pressed(x, y)));
        w.stage.add_controller(press);
        let jump = gtk::GestureDrag::new();
        jump.connect_drag_begin(on!(&page, p, |_, x, _| p.jump(x)));
        jump.connect_drag_update(on!(&page, p, |g, x, _| p.jump(g.start_point().map_or(0., |s| s.0) + x)));
        w.overview.add_controller(jump);
        let drag = gtk::GestureDrag::new();
        drag.connect_drag_begin(on!(&page, p, |_, x, y| p.drag_begin(x, y)));
        drag.connect_drag_update(on!(&page, p, |_, x, _| p.drag_update(x)));
        drag.connect_drag_end(on!(&page, p, |_, _, _| p.drag_end()));
        w.score.add_controller(drag);
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let weak = Rc::downgrade(&page);
        wheel.connect_scroll(move |c, dx, dy| {
            if let Some(p) = weak.upgrade() {
                p.scroll(c.current_event_state().contains(gdk::ModifierType::CONTROL_MASK), dx, dy);
            }
            glib::Propagation::Stop
        });
        w.score.add_controller(wheel);
        let hover = gtk::EventControllerMotion::new();
        hover.connect_motion(on!(&page, p, |_, x, y| p.hover(x, y)));
        w.score.add_controller(hover);
        let weak = Rc::downgrade(&page);
        page.root.add_tick_callback(move |_, clock| weak.upgrade().map_or(glib::ControlFlow::Break, |p| {
            p.tick(clock);
            glib::ControlFlow::Continue
        }));
        page.set_speed(3);
        page.choose(Source::Voice);
        page.refresh();
        Ok(page)
    }

    fn say(&self, text: &str, bad: bool) {
        self.w.status.set_label(text);
        self.w.status.set_tooltip_text(Some(text));
        lit(&self.w.status, "wrong", bad);
    }

    fn shown(&self) -> usize {
        if self.player.playing() && self.kind.get() == Kind::Song { self.song.borrow().line_at(self.player.now()) } else { self.line.get() }
    }

    fn empty(&self) -> bool {
        self.song.borrow().lines.is_empty()
    }

    fn toggle(&self) {
        if self.player.playing() {
            self.player.pause();
            if self.kind.get() == Kind::Song && self.word.get().is_none() {
                self.line.set(self.song.borrow().line_at(self.player.at()));
            }
            self.kind.set(Kind::Song);
        } else {
            self.kind.set(Kind::Song);
            self.follow.set(true);
            self.player.play(None, false);
        }
        self.update();
    }

    pub fn stop(&self) {
        self.player.pause();
    }

    fn ended(&self, error: Option<String>) {
        self.kind.set(Kind::Song);
        if let Some(e) = error {
            self.say(&format!("Playback stopped: {e}"), true);
        }
        self.update();
    }

    fn hear(&self, n: usize, i: usize) {
        if self.player.playing() && self.kind.get() == Kind::Song {
            return;
        }
        let span = {
            let song = self.song.borrow();
            let t = song.lines[n].highlights[i].0;
            (t, song.lines[n].word_end(i).max(t + 0.35))
        };
        self.kind.set(Kind::Once);
        self.player.play(Some(span), false);
    }

    fn play_loop(&self, kind: Kind, again: bool) {
        if self.empty() || kind == Kind::Word && self.word.get().is_none() {
            return;
        }
        if self.kind.get() == kind && !again {
            self.stop_loop();
        } else {
            self.line.set(self.shown());
            let span = {
                let song = self.song.borrow();
                let l = &song.lines[self.line.get()];
                match self.word.get() {
                    Some(i) if kind == Kind::Word => ((l.highlights[i].0 - 0.15).max(0.), l.word_end(i)),
                    _ => ((l.span().0 - 0.3).max(0.), l.span().1),
                }
            };
            self.kind.set(kind);
            self.player.play(Some(span), true);
            self.reveal(span.0, span.1);
        }
        self.update();
    }

    fn stop_loop(&self) {
        if self.kind.get() != Kind::Song {
            self.player.pause();
            self.kind.set(Kind::Song);
        }
    }

    fn seek(&self, t: f64) {
        let was = self.player.playing();
        self.kind.set(Kind::Song);
        self.player.seek(t);
        if !was && !self.empty() {
            let at = self.player.at();
            self.line.set(self.song.borrow().line_at(at));
            self.word.set(None);
            self.reveal(at, at);
        }
        self.update();
    }

    fn set_speed(&self, i: usize) {
        self.player.set_speed(SPEEDS[i]);
        self.w.speeds.iter().enumerate().for_each(|(k, b)| lit(b, "on", k == i));
    }

    fn change_speed(&self, by: isize) {
        let now = SPEEDS.iter().position(|s| *s == self.player.speed()).unwrap_or(3);
        self.set_speed(now.saturating_add_signed(by).min(SPEEDS.len() - 1));
    }

    fn choose(&self, source: Source) {
        self.player.choose(source);
        self.w.sources.iter().for_each(|(s, b)| lit(b, "on", *s == source));
    }

    fn pick(&self, n: usize, i: Option<usize>, go: bool) {
        self.stop_loop();
        self.line.set(n);
        self.word.set(i);
        let (t, end) = {
            let song = self.song.borrow();
            let l = &song.lines[n];
            i.map_or(l.span(), |i| (l.highlights[i].0, l.highlights[i].0))
        };
        if go && (!self.player.playing() || i.is_none()) {
            self.player.seek(t);
        }
        if !self.player.playing() {
            self.reveal(t, end);
        }
        self.update();
    }

    fn view(&self) -> f64 {
        self.w.score.width().max(1) as f64 / self.scale.get()
    }

    fn reveal(&self, a: f64, b: f64) {
        if a < self.left.get() || b > self.left.get() + self.view() {
            self.left.set((a - self.view() * 0.12).max(0.));
        }
    }

    fn step_word(&self, by: isize) {
        let (n, i) = {
            let song = self.song.borrow();
            if song.lines.is_empty() {
                return;
            }
            let n = self.shown();
            let size = |n: usize| song.lines[n].highlights.len();
            let i = match self.word.get().filter(|_| n == self.line.get()) {
                Some(i) => i.checked_add_signed(by).filter(|i| *i < size(n)),
                None => Some(if by > 0 { 0 } else { size(n) - 1 }),
            };
            match i {
                Some(i) => (n, i),
                None => {
                    let Some(n) = n.checked_add_signed(by).filter(|n| *n < song.lines.len()) else { return };
                    (n, if by > 0 { 0 } else { size(n) - 1 })
                }
            }
        };
        self.pick(n, Some(i), true);
        self.hear(n, i);
    }

    fn step_line(&self, by: isize) {
        if !self.empty() {
            let size = self.song.borrow().lines.len();
            self.pick(self.shown().saturating_add_signed(by).min(size - 1), None, true);
        }
    }

    fn next_check(&self) {
        let n = self.shown();
        let found = {
            let song = self.song.borrow();
            let size = song.lines.len();
            (1..=size).map(|j| (n + j) % size).find(|&k| song.lines[k].needs_check())
        };
        if let Some(k) = found {
            self.pick(k, None, true);
        }
    }

    fn attempt(&self, act: impl FnOnce(&mut Song) -> Result<()>) {
        let done = act(&mut self.song.borrow_mut());
        match done {
            Ok(()) => self.say("edits saved", false),
            Err(e) => self.say(&format!("Not saved: {e}"), true),
        }
        self.refresh();
    }

    fn undo(&self, redo: bool) {
        self.stop_loop();
        self.attempt(|s| s.undo(redo));
    }

    fn nudge(&self, by: f64) {
        let (n, kind) = (self.line.get(), self.kind.get());
        if let Some(i) = self.word.get() {
            self.attempt(|s| s.change(|s| s.move_word(n, i, s.lines[n].highlights[i].0 + by)));
            if matches!(kind, Kind::Word | Kind::Line) { self.play_loop(kind, true) } else { self.hear(n, i) }
        }
    }

    fn split(&self) {
        if let Some(i) = self.word.get() {
            self.stop_loop();
            self.attempt(|s| s.split(self.line.get(), i));
        }
    }

    fn join(&self) {
        if let Some(i) = self.word.get() {
            self.stop_loop();
            self.attempt(|s| s.join(self.line.get(), i));
        }
    }

    fn approve(&self) {
        if self.empty() {
            return;
        }
        let n = self.shown();
        self.line.set(n);
        self.attempt(|s| s.approve(n));
    }

    fn edit(&self, new: bool) {
        if self.player.playing() {
            self.toggle();
        }
        if !new && self.empty() {
            return;
        }
        let (n, start, end, until, text) = {
            let song = self.song.borrow();
            if new {
                let (n, start, end) = song.gap(self.player.at());
                (n, start, end, song.aside_room(n, new), String::new())
            } else {
                let n = self.line.get();
                let (start, end) = song.room(n);
                (n, start, end, song.aside_room(n, new), song.lines[n].text.clone())
            }
        };
        if end - start < 0.3 {
            return self.say("There is no room for a line here.", true);
        }
        self.editing.replace(Some(Editing { n, start, end, until, new, word: None }));
        self.w.entry.set_text(&text);
        let what = if new { format!("New line, sung between {} and {}.", clock(start, 2), clock(end, 2)) } else { "Empty deletes the line.".into() };
        self.w.hint.set_label(&format!("{what} Enter times the words, Esc cancels."));
        self.update();
        self.w.entry.grab_focus();
    }

    fn close_edit(&self) {
        self.editing.replace(None);
        self.leave_entry();
        self.update();
    }

    fn edit_reading(self: &Rc<Self>) {
        let (n, Some(i)) = (self.line.get(), self.word.get()) else { return };
        let found = {
            let song = self.song.borrow();
            let l = &song.lines[n];
            let word = &l.highlights[i].1;
            if song.language != "ja" || !text::has_kanji(word) {
                drop(song);
                return self.say("Only words with kanji have a reading to choose.", false);
            }
            let following: String = l.highlights[i + 1..].iter().map(|h| h.1.as_str()).collect();
            self.w.entry.set_text(&text::chosen_reading(word).unwrap_or_default());
            draft::suggest_readings(&song.folder, word, &following, l.highlights[i].0, l.word_end(i))
        };
        self.stop_loop();
        if self.player.playing() {
            self.player.pause();
        }
        self.found.replace(found);
        self.editing.replace(Some(Editing { n, start: 0., end: 0., until: 0., new: false, word: Some(i) }));
        self.w.hint.set_label("Type how it is sung, in kana or Latin letters. Tab takes the first one, Enter saves, Ctrl Enter saves it for this word in the whole song. Empty goes back to the usual reading.");
        self.show_choices();
        self.update();
        self.w.entry.grab_focus();
    }

    fn matching(&self) -> Vec<String> {
        let typed = self.w.entry.text();
        let (kana, latin) = (text::kana_from(&typed).unwrap_or_default(), typed.trim().to_lowercase());
        let saved = self.editing.borrow().as_ref().and_then(|e| text::chosen_reading(&self.song.borrow().lines[e.n].highlights[e.word?].1));
        let all = latin.is_empty() || saved.is_some_and(|s| s == typed.as_str());
        self.found.borrow().iter().filter(|k| all || k.starts_with(&kana) && !kana.is_empty() || text::latin(k).starts_with(&latin)).take(6).cloned().collect()
    }

    fn show_choices(self: &Rc<Self>) {
        while let Some(old) = self.w.choices.first_child() {
            self.w.choices.remove(&old);
        }
        let Some(i) = self.editing.borrow().as_ref().map(|e| e.word) else { return };
        if i.is_none() {
            return;
        }
        for kana in self.matching() {
            let b = button(&kana, &text::latin(&kana));
            b.connect_clicked(on!(self, p, |_| p.save_reading(&kana, false)));
            self.w.choices.append(&b);
        }
    }

    fn save_reading(&self, kana: &str, everywhere: bool) {
        let Some((n, i)) = self.editing.borrow().as_ref().and_then(|e| Some((e.n, e.word?))) else { return };
        self.editing.replace(None);
        self.leave_entry();
        self.attempt(|s| s.set_reading(n, i, kana, everywhere));
    }

    fn submit_reading(&self, everywhere: bool) {
        let typed = self.w.entry.text();
        let Some((n, i)) = self.editing.borrow().as_ref().and_then(|e| Some((e.n, e.word?))) else { return };
        let word = self.song.borrow().lines[n].highlights[i].1.clone();
        match text::typed_reading(&word, &typed) {
            _ if typed.trim().is_empty() => self.save_reading("", everywhere),
            Some(kana) => self.save_reading(&kana, everywhere),
            None => self.say("That is not kana, or Latin letters that spell kana.", true),
        }
    }

    fn leave_entry(&self) {
        if let Some(w) = self.root.root().and_downcast::<gtk::Window>() {
            gtk::prelude::GtkWindowExt::set_focus(&w, gtk::Widget::NONE);
        }
    }

    fn submit(self: &Rc<Self>) {
        if self.editing.borrow().as_ref().is_some_and(|e| e.word.is_some()) {
            return self.submit_reading(false);
        }
        let Some((n, start, end, until, new)) = self.editing.borrow().as_ref().map(|e| (e.n, e.start, e.end, e.until, e.new)) else { return };
        let text = self.w.entry.text().trim().replace(['<', '>'], "");
        if self.busy.get() {
            return;
        }
        if new && text.is_empty() {
            return self.close_edit();
        }
        let (before, path, folder, lang) = { let s = self.song.borrow(); (s.lines.clone(), s.path.clone(), s.folder.clone(), s.language.clone()) };
        let job = move || -> Result<Option<Line>> {
            if text.is_empty() {
                return Ok(None);
            }
            let line = draft::retime(&path, &folder, &lang, &text, start, end, until)?.ok_or_else(|| anyhow!("There is nothing to sing in that text."))?;
            Ok(Some(Line::from(&line)))
        };
        self.work("timing the words", job, move |p, line| {
            // Undo stays live while the engine works, and then n may be another line.
            ensure!(p.song.borrow().lines == before, "The lyrics changed meanwhile. Try again.");
            p.editing.replace(None);
            p.leave_entry();
            {
                let mut song = p.song.borrow_mut();
                match line {
                    Some(l) => song.put(n, l, new)?,
                    None => song.delete(n)?,
                }
            }
            p.line.set(n);
            p.word.set(None);
            p.say("edits saved", false);
            Ok(())
        });
    }

    fn export(self: &Rc<Self>, tag: bool) {
        let (path, folder, text) = { let s = self.song.borrow(); (s.path.clone(), s.folder.clone(), s.lrc()) };
        let job = move || if tag { editor::write_to_song(&path, &text) } else { editor::write_beside(&path, &folder, &text) };
        self.work("writing", job, |p, said| { p.say(&said, false); Ok(()) });
    }

    fn work<T: Send + 'static>(self: &Rc<Self>, name: &str, job: impl FnOnce() -> Result<T> + Send + 'static, done: impl FnOnce(&Rc<Self>, T) -> Result<()> + 'static) {
        if self.busy.replace(true) {
            return;
        }
        self.say(name, false);
        let page = self.clone();
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(job).await.unwrap_or_else(|_| Err(anyhow!("The engine crashed. The terminal says why.")));
            page.busy.set(false);
            if let Err(e) = result.and_then(|r| done(&page, r)) {
                page.say(&format!("{e:#}"), true);
            }
            page.refresh();
        });
    }

    fn refresh(&self) {
        {
            let song = self.song.borrow();
            let ls = &song.lines;
            self.looks.replace(ls.iter().map(|l| Look { aside: l.backing(), reading: l.reading(&song.language) }).collect());
            self.line.set(self.line.get().min(ls.len().saturating_sub(1)));
            if self.word.get().is_some_and(|i| ls.get(self.line.get()).is_none_or(|l| i >= l.highlights.len())) {
                self.word.set(None);
            }
            while let Some(r) = self.w.list.row_at_index(ls.len() as i32) {
                self.w.list.remove(&r);
            }
            for (n, (l, look)) in ls.iter().zip(&*self.looks.borrow()).enumerate() {
                let r = self.w.list.row_at_index(n as i32).unwrap_or_else(|| {
                    let words = label(&[]);
                    words.set_hexpand(true);
                    words.set_max_width_chars(1);
                    let r = gtk::ListBoxRow::builder().focusable(false).child(&row(10, &[&gtk::Label::builder().yalign(0.).build(), &words])).build();
                    self.w.list.append(&r);
                    r
                });
                let words: String = l.highlights.iter().enumerate().map(|(i, h)| format!("<span color='{}'>{}</span>", ink(l, i, &look.aside), escape(&text::plain(&h.1)))).collect();
                let mark = if l.approved { "✓" } else { match l.level.as_str() { "red" => "!", "yellow" => "?", _ => " " } };
                let text = format!("<span color='{}'>{mark} {:>3}</span> <span color='{QUIET}'>{}</span>", tint(l), n + 1, clock(l.begin(), 0));
                let (first, second) = (r.child().and_then(|b| b.first_child()), r.child().and_then(|b| b.last_child()));
                for (part, new) in [(first, text), (second, words)] {
                    if let Some(part) = part.and_downcast::<gtk::Label>() && part.label() != new {
                        part.set_markup(&new);
                    }
                }
            }
            let left = ls.iter().filter(|l| l.needs_check()).count();
            self.w.count.set_label(&if left > 0 { format!("{left} of {} lines to check", ls.len()) } else { format!("{} lines, none left to check", ls.len()) });
            self.w.next.set_sensitive(left > 0);
            let (undo, redo) = song.undoable();
            self.w.undo.set_sensitive(undo);
            self.w.redo.set_sensitive(redo);
        }
        self.base.replace(None);
        self.update();
    }

    fn update(&self) {
        self.staged.set(None);
        if let Some(l) = self.w.play.child().and_downcast::<gtk::Label>() {
            l.set_markup(&format!("{}  <span alpha='55%'>Space</span>", if self.player.playing() { "pause" } else { "play " }));
        }
        lit(&self.w.loop_line, "on", self.kind.get() == Kind::Line);
        lit(&self.w.loop_word, "on", self.kind.get() == Kind::Word);
        self.draw_all();
    }

    fn draw_all(&self) {
        let (t, n) = (self.player.now(), self.shown());
        self.w.clock.set_label(&clock(t, 2));
        let song = self.song.borrow();
        let old = self.staged.get();
        if let Some(l) = song.lines.get(n) {
            let heard = l.highlights.iter().filter(|h| h.0 <= t).count();
            if old != Some((n, heard)) {
                self.staged.set(Some((n, heard)));
                self.paint_stage(&song, n, heard);
                if old.is_none_or(|o| o.0 != n) {
                    self.describe(&song, n);
                }
            }
        } else if old.is_none() {
            self.staged.set(Some((0, 0)));
            let editing = self.editing.borrow().is_some();
            self.w.stage.set_label("No lines yet. Go to where the singing starts and press I.");
            self.w.stage.set_visible(!editing);
            self.w.form.set_visible(editing);
            self.w.sound.set_visible(false);
            self.w.about.set_visible(false);
            self.w.word_tools.set_visible(false);
            [&self.w.before, &self.w.after, &self.w.why].iter().for_each(|l| l.set_label(""));
        }
        self.w.score.queue_draw();
        self.w.overview.queue_draw();
    }

    fn paint_stage(&self, song: &Song, n: usize, heard: usize) {
        let (l, looks) = (&song.lines[n], self.looks.borrow());
        let look = &looks[n];
        let (mut out, mut spoken) = (String::new(), String::new());
        for (i, h) in l.highlights.iter().enumerate() {
            let shown = text::plain(&h.1);
            let core = shown.trim_end();
            let own = ink(l, i, &look.aside);
            let style = if n == self.line.get() && Some(i) == self.word.get() {
                format!("color='#000000' background='{own}'")
            } else {
                format!("color='{}' alpha='{}'", if i + 1 == heard { NOW } else { own }, if i < heard { "100%" } else { "50%" })
            };
            out += &format!("<span {style}>{}</span>{}", escape(core), &shown[core.len()..]);
            if let Some(read) = &look.reading {
                let joined = song.language == "ko" && shown.len() == core.len();
                spoken += &format!("<span {style}>{}</span>{}", escape(&read[i]), if joined { "" } else { " " });
            }
        }
        self.w.stage.set_markup(&out);
        self.w.sound.set_markup(&spoken);
        self.w.sound.set_visible(look.reading.is_some() && self.editing.borrow().is_none());
    }

    fn describe(&self, song: &Song, n: usize) {
        let (l, w) = (&song.lines[n], &self.w);
        let near = |n: Option<usize>| n.and_then(|n| song.lines.get(n)).map_or(String::new(), |l| text::plain(&l.text));
        w.before.set_label(&near(n.checked_sub(1)));
        w.after.set_label(&near(Some(n + 1)));
        let editing = self.editing.borrow().is_some();
        w.stage.set_visible(!editing);
        w.form.set_visible(editing);
        w.line_tools.set_visible(!editing);
        w.why.set_label(&if l.approved { String::new() } else { l.reasons.join("\n") });
        lit(&w.why, "wrong", l.level == "red");
        lit(&w.why, "unsure", l.level != "red");
        lit(&w.approve, "on", l.approved);
        let word = self.word.get().filter(|_| n == self.line.get() && !editing);
        w.about.set_visible(word.is_some());
        w.word_tools.set_visible(word.is_some());
        if let Some(i) = word {
            let h = &l.highlights[i];
            w.about.set_markup(&format!("<span color='{TEXT}'>{}</span>  {}  {:.2} s{}", escape(text::plain(&h.1).trim()), clock(h.0, 2), l.word_end(i) - h.0, if h.2 { format!("  <span color='{UNSURE}'>doubtful</span>") } else { String::new() }));
            w.split.set_sensitive(song.cut(n, i).is_some());
            w.join.set_sensitive(l.joins(i));
            w.read.set_visible(song.language == "ja" && text::has_kanji(&h.1));
        }
        if let Some(r) = w.list.row_at_index(n as i32) && w.list.selected_row().as_ref() != Some(&r) {
            w.list.select_row(Some(&r));
            if let Some(spot) = r.compute_bounds(&w.list) {
                w.side.vadjustment().clamp_page(spot.y() as f64, (spot.y() + spot.height()) as f64);
            }
        }
    }

    fn tick(&self, clock: &gdk::FrameClock) {
        let (now, screen) = (clock.frame_time(), clock.refresh_info(clock.frame_time()).0.max(8333));
        // At most 120 a second. Full screen on Hyprland, nothing else holds frames back, and this drew 690.
        if !self.player.playing() || now - self.drawn.get() < screen * 4 / 5 {
            return;
        }
        self.drawn.set(now);
        let t = self.player.now();
        if self.kind.get() == Kind::Song && self.drag.borrow().is_none() {
            if self.follow.get() {
                self.left.set((t - self.view() * 0.3).max(0.));
            }
            let n = self.song.borrow().line_at(t);
            if n != self.line.get() {
                self.line.set(n);
                self.word.set(None);
            }
        }
        self.draw_all();
    }

    fn laid(&self, text: &str, size: i32) -> Laid {
        let mut kept = self.layouts.borrow_mut();
        if kept.len() > 3000 {
            kept.clear();
        }
        kept.entry((text.to_string(), size)).or_insert_with(|| {
            let l = self.w.score.create_pango_layout(Some(text));
            l.set_font_description(Some(&pango::FontDescription::from_string(&format!("{FONT} {size}"))));
            let (base, width) = (l.baseline() as f64 / pango::SCALE as f64, l.pixel_size().0 as f64);
            (l, base, width)
        }).clone()
    }

    fn write(&self, g: &cairo::Context, text: &str, x: f64, y: f64, color: &str, size: i32) {
        let (l, base, _) = self.laid(text, size);
        paint(g, color);
        g.move_to(x, y - base);
        pangocairo::functions::show_layout(g, &l);
    }

    fn loudest(&self, a: usize, b: usize) -> f64 {
        let a = a.min(self.peaks.len());
        self.peaks[a..b.max(a + 1).min(self.peaks.len()).max(a)].iter().fold(0f32, |x, y| x.max(*y)) as f64
    }

    fn draw_overview(&self, g: &cairo::Context, w: i32, h: i32) {
        let song = self.song.borrow();
        let k = w as f64 / song.duration;
        let mut base = self.base.borrow_mut();
        if base.as_ref().is_none_or(|b| b.0 != w) {
            let Ok(image) = cairo::ImageSurface::create(cairo::Format::Rgb24, w, h) else { return };
            let Ok(b) = cairo::Context::new(&image) else { return };
            paint(&b, DIM);
            let edge = |x: i32| x as usize * self.peaks.len() / w.max(1) as usize;
            for x in 0..w {
                let p = self.loudest(edge(x), edge(x + 1)) * 15.;
                b.rectangle(x as f64, 18. - p, 1., 2. * p + 1.);
            }
            let _ = b.fill();
            for l in &song.lines {
                paint(&b, tint(l));
                let (first, end) = l.span();
                bar(&b, first * k, 37., ((end - first) * k - 1.5).max(2.), 5.);
            }
            *base = Some((w, image));
        }
        let _ = g.set_source_surface(&base.as_ref().unwrap().1, 0., 0.);
        let _ = g.paint();
        g.set_line_width(1.);
        paint(g, QUIET);
        g.rectangle(self.left.get() * k + 0.5, 0.5, (self.view() * k).max(3.), h as f64 - 1.);
        let _ = g.stroke();
        paint(g, NOW);
        bar(g, self.player.at() * k - 0.75, 0., 1.5, h as f64);
    }

    fn draw_score(&self, g: &cairo::Context, w: i32, h: i32) {
        let (song, looks, s, t) = (self.song.borrow(), self.looks.borrow(), self.scale.get(), self.player.at());
        let wide = w as f64;
        // The wave sits on a fixed grid of pixels, or its outline shimmers while it scrolls.
        let first = (self.left.get() * s).round();
        let left = first / s;
        let (x_of, until) = (|u: f64| (u - left) * s, left + wide / s);
        g.set_source_rgb(0., 0., 0.);
        let _ = g.paint();
        let every = [0.1, 0.5, 1., 2., 5., 10.].into_iter().find(|e| e * s > 70.).unwrap_or(30.);
        for i in (left / every).ceil() as i64..=(until / every) as i64 {
            let u = i as f64 * every;
            paint(g, DIM);
            bar(g, x_of(u), 0., 1., 5.);
            self.write(g, &clock(u, (every < 1.) as usize), x_of(u) + 4., 13., QUIET, 8);
        }

        let Ok(mut mask) = cairo::ImageSurface::create(cairo::Format::A8, w, 2 * REACH + 1) else { return };
        let stride = mask.stride() as usize;
        if let Ok(mut pixels) = mask.data() {
            let step = |x: f64| ((first + x) * PEAK_RATE / s) as usize;
            for x in 0..w as usize {
                let tall = if step(x as f64) + 1 < self.peaks.len() { self.loudest(step(x as f64), step(x as f64 + 1.)) * REACH as f64 } else { 0. };
                for y in 0..=2 * REACH {
                    pixels[y as usize * stride + x] = ((tall - (y - REACH).abs() as f64 + 1.) * 255.).clamp(0., 255.) as u8;
                }
            }
        }
        let wave = |a: f64, b: f64, color: &str| {
            let _ = g.save();
            g.rectangle(a, WAVE - REACH as f64, b - a, (2 * REACH + 1) as f64);
            g.clip();
            paint(g, color);
            let _ = g.mask_surface(&mask, 0., WAVE - REACH as f64);
            let _ = g.restore();
        };
        wave(0., wide, DIM);

        for (n, (l, look)) in song.lines.iter().zip(&*looks).enumerate() {
            let (first, last) = l.span();
            if last < left - 0.1 || first > until {
                continue;
            }
            for aside in [false, true] {
                let Some((first, _)) = l.range(aside) else { continue };
                let (a, z, y) = (x_of(first), x_of(l.layer_end(aside)), if aside { self.aside } else { BAR });
                paint(g, if aside { BACKING } else { tint(l) });
                bar(g, a, y, z - a, 3.);
                bar(g, a, y, 2., 8.);
                bar(g, z - 2., y, 2., 8.);
                self.write(g, &(n + 1).to_string(), a + 1., y - 4., tint(l), 8);
            }
            let mut busy = [f64::NEG_INFINITY; 4];
            for (i, h) in l.highlights.iter().enumerate() {
                let end = l.word_end(i);
                let x = x_of(h.0);
                let room = x_of(end) - x;
                if x > wide || x + room < 0. {
                    continue;
                }
                let (on, chosen, own) = (h.0 <= t && t < end, n == self.line.get() && Some(i) == self.word.get(), ink(l, i, &look.aside));
                let color = if on { NOW } else { own };
                if look.aside[i] {
                    let base = self.aside + 22.;
                    if chosen {
                        paint(g, RAISED);
                        bar(g, x, base - 14., room, 20.);
                    }
                    paint(g, if h.2 || on || chosen { color } else { DIM });
                    bar(g, x, self.aside + 8., if chosen { 2. } else { 1. }, 20.);
                    let _ = g.save();
                    g.rectangle(x, self.aside, if l.joins(i) { room } else { wide }, 60.);
                    g.clip();
                    self.write(g, text::plain(&h.1).trim_end(), x + 5., base, color, 11);
                    if let Some(sound) = look.reading.as_ref().map(|r| &r[i]) {
                        self.write(g, sound, x + 5., base + 15., if on || chosen { color } else { QUIET }, 9);
                    }
                    let _ = g.restore();
                    continue;
                }
                if chosen {
                    paint(g, RAISED);
                    bar(g, x, WORDS - 18., room, 26.);
                }
                wave(x, x + room, if on { NOW } else if own == TEXT { QUIET } else { own });
                paint(g, if h.2 || on || chosen { color } else { DIM });
                bar(g, x, BAR + 8., if chosen { 2. } else { 1. }, WORDS - BAR);
                if h.2 {
                    self.write(g, "?", x + 4., BAR + 20., UNSURE, 10);
                }
                // A word with too little room goes on a lower row, so the cramped ones stay readable.
                let shown = text::plain(&h.1);
                let core = shown.trim_end();
                let sound = look.reading.as_ref().map(|r| r[i].as_str()).filter(|r| *r != core && !r.is_empty());
                let own_size = self.laid(core, 11).2;
                let size = own_size.max(sound.map_or(0., |s| self.laid(s, 9).2));
                let r = if size > room - 5. || busy[1..].iter().any(|b| b.is_finite()) && x < busy[0] { (1..4).find(|&r| x >= busy[r]).unwrap_or(3) } else { 0 };
                let down = r as f64 * self.row;
                if r > 0 {
                    paint(g, if h.2 || on || chosen { color } else { DIM });
                    bar(g, x, WORDS + 8., 1., down - 8.);
                }
                self.write(g, core, x + 5., WORDS + down, color, 11);
                if let Some(sound) = sound {
                    self.write(g, sound, x + 5., WORDS + 15. + down, if on || chosen { color } else { QUIET }, 9);
                }
                busy[r] = x + size + 12.;
                let at = x + 9. + own_size;
                let rest = x + room - 5. - at;
                if r == 0 && rest > 5. {
                    paint(g, color);
                    if core.len() == shown.len() && l.joins(i) {
                        bar(g, at + rest / 2. - 3., WORDS - 5., 6., 1.5);
                    } else if rest > 24. {
                        bar(g, at, WORDS, rest, 1.);
                    }
                }
            }
        }
        for m in song.missing.iter().filter(|m| m.end > left && m.start < until) {
            self.write(g, &format!("no words here, heard: {}", m.text), x_of(m.start).max(4.), self.aside - 14., WRONG, 9);
        }
        if let Some((a, b)) = self.player.span().filter(|_| matches!(self.kind.get(), Kind::Word | Kind::Line)) {
            paint(g, NOW);
            bar(g, x_of(a), self.height - 3., (b - a) * s, 3.);
        }
        paint(g, NOW);
        bar(g, x_of(t) - 0.75, 0., 1.5, h as f64);
    }

    fn hit(&self, x: f64, y: f64) -> Option<Hit> {
        let (t, near) = (self.left.get() + x / self.scale.get(), 7. / self.scale.get());
        if y < 20. {
            return None;
        }
        let (song, looks) = (self.song.borrow(), self.looks.borrow());
        let aside = y > self.aside - 12.;
        for (n, l) in song.lines.iter().enumerate() {
            let (Some((first, last)), end) = (l.range(aside), l.layer_end(aside)) else { continue };
            let following = song.lines[n + 1..].iter().find_map(|l| l.range(aside)).map_or(1e9, |r| r.0);
            if t < first - near || t > (end + near).min(end.max(following - near)) {
                continue;
            }
            if (t - end).abs() < near && t > last + near {
                return Some(Hit::End(n, aside));
            }
            if y < 48. {
                return Some(Hit::Line(n));
            }
            let off = |i: usize| (l.highlights[i].0 - t).abs();
            let own = || (0..l.highlights.len()).filter(|&i| looks[n].aside[i] == aside);
            let i = own().reduce(|a, b| if off(b) < off(a) { b } else { a })?;
            if off(i) < near {
                return Some(Hit::Word(n, i));
            }
            if y > WORDS - 24. {
                return own().rfind(|&i| l.highlights[i].0 <= t).or_else(|| own().next()).map(|i| Hit::Word(n, i));
            }
        }
        None
    }

    fn drag_begin(&self, x: f64, y: f64) {
        let hit = if self.editing.borrow().is_some() { None } else { self.hit(x, y) };
        match hit {
            None => self.w.score.set_cursor_from_name(Some("grabbing")),
            Some(Hit::Word(n, i)) => self.pick(n, Some(i), true),
            Some(Hit::Line(n) | Hit::End(n, _)) => self.pick(n, None, false),
        }
        self.drag.replace(Some(Drag { hit, x, left: self.left.get(), before: self.song.borrow().lines.clone(), moved: false }));
    }

    fn drag_update(&self, dx: f64) {
        {
            let mut drag = self.drag.borrow_mut();
            let Some(d) = drag.as_mut().filter(|d| d.moved || dx.abs() >= 3.) else { return };
            d.moved = true;
            let by = dx / self.scale.get();
            let mut song = self.song.borrow_mut();
            match d.hit {
                None => {
                    self.follow.set(false);
                    self.left.set((d.left - by).min(song.duration - 1.).max(0.));
                }
                Some(hit) => {
                    song.lines.clone_from(&d.before);
                    match hit {
                        Hit::Word(n, i) => { let t = song.lines[n].highlights[i].0 + by; song.move_word(n, i, t) }
                        Hit::Line(n) => song.move_line(n, by),
                        Hit::End(n, aside) => { let t = song.lines[n].layer_end(aside) + by; song.move_end(n, aside, t) }
                    }
                    self.staged.set(None);
                }
            }
        }
        self.draw_all();
    }

    fn drag_end(&self) {
        let Some(d) = self.drag.take() else { return };
        match d.hit {
            None => {
                self.w.score.set_cursor_from_name(Some("grab"));
                if !d.moved {
                    self.seek(d.left + d.x / self.scale.get());
                }
            }
            Some(hit) => {
                if d.moved {
                    self.attempt(|s| s.commit(d.before));
                }
                if let Hit::Word(n, i) = hit {
                    self.hear(n, i);
                }
            }
        }
    }

    fn hover(&self, x: f64, y: f64) {
        self.mouse.set(x);
        if self.drag.borrow().is_none() {
            self.w.score.set_cursor_from_name(Some(match self.hit(x, y) { None => "grab", Some(Hit::Line(_)) => "move", _ => "ew-resize" }));
        }
    }

    fn scroll(&self, zoom: bool, dx: f64, dy: f64) {
        if zoom {
            let at = self.left.get() + self.mouse.get() / self.scale.get();
            self.scale.set((self.scale.get() * 0.85f64.powf(dy)).clamp(40., 1200.));
            self.left.set((at - self.mouse.get() / self.scale.get()).max(0.));
        } else {
            self.follow.set(false);
            let by = if dx != 0. { dx } else { dy } * 80. / self.scale.get();
            self.left.set((self.left.get() + by).min(self.song.borrow().duration - 1.).max(0.));
        }
        self.draw_all();
    }

    fn jump(&self, x: f64) {
        let t = x / self.w.overview.width().max(1) as f64 * self.song.borrow().duration;
        self.follow.set(true);
        self.seek(t);
        self.left.set((t - self.view() * 0.3).max(0.));
    }

    fn stage_pressed(&self, x: f64, y: f64) {
        if self.empty() {
            return;
        }
        let (ox, oy) = self.w.stage.layout_offsets();
        let (inside, index, _) = self.w.stage.layout().xy_to_index(((x - ox as f64) * pango::SCALE as f64) as i32, ((y - oy as f64) * pango::SCALE as f64) as i32);
        let n = self.shown();
        let mut at = 0;
        let word = self.song.borrow().lines[n].highlights.iter().position(|h| { at += text::plain(&h.1).len(); (index as usize) < at });
        if let Some(i) = word.filter(|_| inside) {
            self.pick(n, Some(i), true);
            self.hear(n, i);
        }
    }

    pub fn typing(&self) -> bool {
        self.editing.borrow().is_some()
    }

    pub fn key(self: &Rc<Self>, name: &str, state: gdk::ModifierType) -> bool {
        let (ctrl, shift) = (state.contains(gdk::ModifierType::CONTROL_MASK), state.contains(gdk::ModifierType::SHIFT_MASK));
        if self.editing.borrow().is_some() {
            let reading = self.editing.borrow().as_ref().is_some_and(|e| e.word.is_some());
            match name {
                "Tab" if reading => {
                    if let Some(first) = self.matching().first() {
                        self.w.entry.set_text(first);
                        self.w.entry.set_position(-1);
                    }
                    return true;
                }
                "Return" | "KP_Enter" if reading && ctrl => { self.submit_reading(true); return true }
                "Escape" => {}
                _ => return false,
            }
            if !self.busy.get() {
                self.close_edit();
            }
            return true;
        }
        let far = if ctrl { 1. } else if shift { 0.1 } else { 0.01 };
        match (name, ctrl) {
            ("Left", _) => self.seek(self.player.now() - far),
            ("Right", _) => self.seek(self.player.now() + far),
            ("z", true) => self.undo(shift),
            ("s", true) => self.export(true),
            (_, true) => return false,
            ("space", _) => self.toggle(),
            ("l", _) => self.play_loop(Kind::Line, false),
            ("w", _) => self.play_loop(Kind::Word, false),
            ("n", _) => self.next_check(),
            ("a", _) => self.approve(),
            ("s", _) => self.split(),
            ("j", _) => self.join(),
            ("r", _) => self.edit_reading(),
            ("v", _) => self.choose(if self.player.source() == Source::Song { Source::Voice } else { Source::Song }),
            ("i", _) => self.edit(true),
            ("Return" | "KP_Enter", _) => self.edit(false),
            ("comma", _) => self.nudge(-0.01),
            ("period", _) => self.nudge(0.01),
            ("Tab", _) => self.step_word(1),
            ("ISO_Left_Tab", _) => self.step_word(-1),
            ("bracketleft", _) => self.change_speed(-1),
            ("bracketright", _) => self.change_speed(1),
            ("Up", _) => self.step_line(-1),
            ("Down", _) => self.step_line(1),
            _ => return false,
        }
        true
    }
}
