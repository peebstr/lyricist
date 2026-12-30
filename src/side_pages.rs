use std::{cell::RefCell, path::PathBuf, rc::Rc};

use gtk::{glib, prelude::*};

use crate::look::*;

const KEYS: [(&str, &[(&str, &str)]); 4] = [
    ("Songs", &[("Enter", "open the song, or make its lyrics"), ("Ctrl Enter", "make lyrics for every selected song"), ("Ctrl or Shift click", "select more songs"), ("Ctrl F or /", "search"), ("Esc", "clear the search")]),
    ("Listen", &[("Space", "play or pause"), ("L", "loop the line"), ("W", "loop the word"), ("[ and ]", "slower and faster"), ("V", "voice alone or full song"), ("Left, Right", "move 0.01 s, with Shift 0.1 s, with Ctrl 1 s")]),
    ("Correct", &[("Up, Down", "previous and next line"), ("Tab", "next word, with Shift the one before"), (", and .", "word 0.01 s earlier or later"), ("S", "split a word in two"), ("J", "join a word with the next"), ("R", "choose how a kanji is read"), ("Enter", "change the words of a line, empty deletes it"), ("I", "add a line here"), ("A", "mark the line as right"), ("N", "next line to check"), ("Ctrl Z", "undo, with Shift redo")]),
    ("Finish", &[("Ctrl S", "write the lyrics into the song"), ("Esc", "back to the songs"), ("Ctrl Q", "quit")]),
];

const MOUSE: &str = "Drag a word to move it, the bar above the words to move the line, its end to change where the line ends, and the wave to scroll. Ctrl and the wheel zoom. You can also drop songs on the window.";

pub fn keys_page(back: impl Fn() + 'static) -> gtk::Box {
    let close = button("back", "Esc");
    close.connect_clicked(move |_| back());
    let title = line(&["title"]);
    title.set_label("Keys");
    let top = row(12, &[&close, &title]);
    margins(&top, 4, 8, 6, 6);
    let grid = gtk::Grid::builder().column_spacing(24).row_spacing(5).build();
    let mut at = 0;
    for (part, keys) in KEYS {
        let head = line(&["quiet"]);
        head.set_label(part);
        head.set_margin_top(if at == 0 { 0 } else { 14 });
        grid.attach(&head, 0, at, 2, 1);
        at += 1;
        for (key, what) in keys {
            let (k, w) = (line(&[]), label(&["quiet"]));
            k.set_label(key);
            w.set_label(what);
            grid.attach(&k, 0, at, 1, 1);
            grid.attach(&w, 1, at, 1, 1);
            at += 1;
        }
    }
    let mouse = label(&["quiet"]);
    mouse.set_label(MOUSE);
    mouse.set_max_width_chars(80);
    let body = column(20, &[&grid, &mouse]);
    margins(&body, 12, 12, 8, 14);
    let scroll = gtk::ScrolledWindow::builder().child(&body).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
    column(0, &[&top, &scroll])
}

pub struct WordsPage {
    pub root: gtk::Box,
    title: gtk::Label,
    text: gtk::TextView,
    song: RefCell<Option<PathBuf>>,
    done: Box<dyn Fn(PathBuf, String)>,
}

impl WordsPage {
    pub fn new(back: impl Fn() + 'static, done: impl Fn(PathBuf, String) + 'static) -> Rc<Self> {
        let (close, make) = (button("songs", "Esc"), button("make lyrics", "^Enter"));
        close.connect_clicked(move |_| back());
        let title = line(&["title"]);
        title.set_hexpand(true);
        let top = row(12, &[&close, &title, &make]);
        margins(&top, 4, 8, 6, 6);
        let hint = label(&["quiet"]);
        hint.set_label("Paste the lyrics here, one sung line per row. Line times are used if there are any.");
        margins(&hint, 12, 12, 0, 8);
        let text = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false).css_classes(["paper"]).top_margin(10).bottom_margin(10).left_margin(12).right_margin(12).build();
        let scroll = gtk::ScrolledWindow::builder().child(&text).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
        let page = Rc::new(Self { root: column(0, &[&top, &hint, &scroll]), title, text, song: RefCell::default(), done: Box::new(done) });
        let p = Rc::downgrade(&page);
        make.connect_clicked(move |_| if let Some(p) = p.upgrade() { p.finish() });
        page
    }

    pub fn show(&self, song: PathBuf, name: &str, text: &str) {
        self.title.set_label(&format!("Lyrics for {name}"));
        self.text.buffer().set_text(text);
        self.song.replace(Some(song));
        let view = self.text.clone();
        glib::idle_add_local_once(move || { view.grab_focus(); });
    }

    pub fn finish(&self) {
        let buffer = self.text.buffer();
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false).to_string();
        if crate::lyrics::parse(&text).is_empty() {
            self.text.grab_focus();
            return;
        }
        if let Some(song) = self.song.take() {
            (self.done)(song, text);
        }
    }
}
