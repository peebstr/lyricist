use std::{cell::{Cell, RefCell}, collections::HashMap, path::{Path, PathBuf}, rc::Rc};

use gtk::{gdk, gio, glib::{self, BoxedAnyObject}, prelude::*};

use crate::{draft::Options, library::{self, Entry, Lyrics}, look::*};

const LANGUAGES: [(&str, &str); 13] = [("detect language", ""), ("English", "en"), ("Korean", "ko"), ("Japanese", "ja"), ("Chinese", "zh"), ("Spanish", "es"), ("French", "fr"), ("German", "de"), ("Italian", "it"), ("Portuguese", "pt"), ("Russian", "ru"), ("Hindi", "hi"), ("Arabic", "ar")];

#[derive(Clone, PartialEq)]
pub enum Progress {
    Waiting,
    Step(String),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Show {
    All,
    Untimed,
    ToCheck,
}

pub enum Ask {
    Open(PathBuf, PathBuf),
    Make(Vec<PathBuf>, Options),
    Models,
    Words(PathBuf, String),
    Stop,
    Keys,
}

pub struct SongsPage {
    pub root: gtk::Box,
    search: gtk::SearchEntry,
    status: gtk::Label,
    count: gtk::Label,
    filters: [(Show, gtk::Button); 3],
    language: gtk::DropDown,
    ignore: gtk::Button,
    make: gtk::Button,
    words: gtk::Button,
    stop: gtk::Button,
    list: gtk::ListView,
    store: gio::ListStore,
    selection: gtk::MultiSelection,
    entries: RefCell<Vec<Entry>>,
    progress: RefCell<HashMap<PathBuf, Progress>>,
    bound: RefCell<HashMap<usize, gtk::Box>>,
    show: Cell<Show>,
    from_audio: Cell<bool>,
    scanning: Cell<bool>,
    ask: Box<dyn Fn(Ask)>,
}

fn index(item: Option<glib::Object>) -> Option<usize> {
    item.and_downcast::<BoxedAnyObject>().map(|o| *o.borrow::<usize>())
}

impl SongsPage {
    pub fn new(ask: impl Fn(Ask) + 'static) -> Rc<Self> {
        let title = line(&["title"]);
        title.set_label("Songs");
        let search = gtk::SearchEntry::builder().placeholder_text("title, artist or album").width_request(240).css_classes(["search"]).build();
        let filters = [(Show::All, button("all", "")), (Show::Untimed, button("no word times", "")), (Show::ToCheck, button("to check", ""))];
        let choose = row(0, &[]);
        filters.iter().for_each(|f| choose.append(&f.1));
        let status = line(&["quiet"]);
        status.set_visible(false);
        margins(&status, 12, 12, 6, 2);
        let space = row(0, &[]);
        space.set_hexpand(true);
        let (folder, models, quit) = (button("music folder", ""), button("models", ""), button("quit", "^Q"));
        let keys = button("keys", "?");
        let top = row(12, &[&title, &search, &choose, &space, &folder, &models, &keys, &quit]);
        margins(&top, 12, 8, 6, 6);

        let store = gio::ListStore::new::<BoxedAnyObject>();
        let selection = gtk::MultiSelection::new(Some(store.clone()));
        let factory = gtk::SignalListItemFactory::new();
        let list = gtk::ListView::new(Some(selection.clone()), Some(factory.clone()));
        let scroll = gtk::ScrolledWindow::builder().child(&list).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();

        let count = line(&["quiet"]);
        count.set_hexpand(true);
        let language = gtk::DropDown::from_strings(&LANGUAGES.map(|l| l.0));
        language.set_can_focus(false);
        let (ignore, words, stop, make, open) = (button("ignore existing lyrics", ""), button("paste lyrics", ""), button("stop", ""), button("make lyrics", "^Enter"), button("open", "Enter"));
        words.set_tooltip_text(Some("Use your own lyrics for this song"));
        stop.set_visible(false);
        ignore.set_tooltip_text(Some("Write the words from the audio, even when the file or LRCLIB has lyrics"));
        let bottom = row(8, &[&count, &stop, &language, &ignore, &words, &make, &open]);
        margins(&bottom, 12, 8, 4, 6);

        let page = Rc::new(Self {
            root: column(0, &[&top, &scroll, &status, &bottom]), search, status, count, filters, language, ignore, make, words, stop, list, store, selection, entries: RefCell::default(), progress: RefCell::default(), bound: RefCell::default(),
            show: Cell::new(Show::All), from_audio: Cell::new(false), scanning: Cell::new(false), ask: Box::new(ask),
        });

        factory.connect_setup(|_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            let (title, artist, album, length, lyrics, state) = (line(&[]), line(&["quiet"]), line(&["quiet"]), line(&["dim"]), line(&["quiet"]), line(&["quiet"]));
            for (l, wide, grows) in [(&title, 20, true), (&artist, 18, false), (&album, 16, false), (&length, 6, false), (&lyrics, 11, false), (&state, 26, false)] {
                l.set_width_chars(wide);
                l.set_max_width_chars(wide);
                l.set_hexpand(grows);
            }
            item.set_child(Some(&row(16, &[&title, &artist, &album, &length, &lyrics, &state])));
        });
        let p = Rc::downgrade(&page);
        factory.connect_bind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            if let (Some(p), Some(i), Some(b)) = (p.upgrade(), index(item.item()), item.child().and_downcast::<gtk::Box>()) {
                p.fill(i, &b);
                p.bound.borrow_mut().insert(i, b);
            }
        });
        let p = Rc::downgrade(&page);
        factory.connect_unbind(move |_, item| {
            let item = item.downcast_ref::<gtk::ListItem>().unwrap();
            if let (Some(p), Some(i)) = (p.upgrade(), index(item.item())) {
                // The same song may already be on screen in another row.
                let mut bound = p.bound.borrow_mut();
                if bound.get(&i).map(|b| b.upcast_ref::<gtk::Widget>()) == item.child().as_ref() {
                    bound.remove(&i);
                }
            }
        });
        macro_rules! on {
            ($p:ident, |$($a:pat_param),*| $body:expr) => {{
                let weak = Rc::downgrade(&page);
                move |$($a),*| if let Some($p) = weak.upgrade() { $body }
            }};
        }
        page.search.connect_search_changed(on!(p, |_| p.refill()));
        page.search.connect_activate(on!(p, |_| p.enter_list()));
        page.list.connect_activate(on!(p, |_, at| p.open(index(p.store.item(at)))));
        page.selection.connect_selection_changed(on!(p, |_, _, _| p.describe()));
        for (show, b) in &page.filters {
            let show = *show;
            b.connect_clicked(on!(p, |_| { p.show.set(show); p.refill() }));
        }
        page.ignore.connect_clicked(on!(p, |b| { p.from_audio.set(!p.from_audio.get()); lit(b, "on", p.from_audio.get()) }));
        page.make.connect_clicked(on!(p, |_| p.make(p.selected())));
        page.words.connect_clicked(on!(p, |_| p.own_words()));
        page.stop.connect_clicked(on!(p, |_| (p.ask)(Ask::Stop)));
        keys.connect_clicked(on!(p, |_| (p.ask)(Ask::Keys)));
        open.connect_clicked(on!(p, |_| p.open(p.selected().first().copied())));
        folder.connect_clicked(on!(p, |b| p.choose_folder(b)));
        models.connect_clicked(on!(p, |_| (p.ask)(Ask::Models)));
        quit.connect_clicked(|b| if let Some(w) = b.root().and_downcast::<gtk::Window>() { w.close() });
        page.refill();
        page
    }

    pub fn say(&self, text: &str, bad: bool) {
        self.status.set_label(text);
        self.status.set_visible(!text.is_empty());
        self.status.set_tooltip_text(Some(text));
        lit(&self.status, "wrong", bad);
    }

    pub fn scan(self: &Rc<Self>) {
        if self.scanning.replace(true) {
            return;
        }
        if self.entries.borrow().is_empty() {
            self.say("reading your music", false);
        }
        let page = self.clone();
        glib::spawn_future_local(async move {
            let found = gio::spawn_blocking(|| library::scan(&library::folders())).await;
            page.scanning.set(false);
            match found {
                Ok(found) => {
                    if found.is_empty() {
                        let folders: Vec<_> = library::folders().iter().map(|f| f.display().to_string()).collect();
                        page.say(&format!("No songs in {}. Choose your music folder.", folders.join(", ")), true);
                    } else if page.status.label() == "reading your music" || page.status.label().starts_with("No songs in") {
                        page.say("", false);
                    }
                    if *page.entries.borrow() != found {
                        let old = page.entries.replace(found);
                        let first = old.is_empty();
                        if page.show.get() == Show::All && old.iter().map(|e| &e.path).eq(page.entries.borrow().iter().map(|e| &e.path)) {
                            page.bound.borrow().iter().for_each(|(i, b)| page.fill(*i, b));
                        } else {
                            page.refill();
                        }
                        if first && page.search.text().is_empty() && page.root.is_mapped() {
                            page.enter_list();
                        }
                    }
                }
                Err(_) => page.say("The music folder could not be read. The terminal says why.", true),
            }
        });
    }

    fn choose_folder(self: &Rc<Self>, b: &gtk::Button) {
        let page = self.clone();
        let window = b.root().and_downcast::<gtk::Window>();
        let dialog = gtk::FileDialog::builder().title("Music folder").build();
        if let Some(f) = library::folders().first() {
            dialog.set_initial_folder(Some(&gio::File::for_path(f)));
        }
        glib::spawn_future_local(async move {
            if let Some(folder) = dialog.select_folder_future(window.as_ref()).await.ok().and_then(|f| f.path()) {
                match library::set_folder(folder) {
                    Ok(()) => page.scan(),
                    Err(e) => page.say(&format!("Not saved: {e}"), true),
                }
            }
        });
    }

    fn refill(&self) {
        let (search, show) = (self.search.text(), self.show.get());
        self.filters.iter().for_each(|(s, b)| lit(b, "on", *s == show));
        let items: Vec<BoxedAnyObject> = self.entries.borrow().iter().enumerate().filter(|(_, e)| match show {
            Show::All => true,
            Show::Untimed => e.lyrics != Lyrics::Words,
            Show::ToCheck => e.work.as_ref().is_some_and(|w| w.left > 0),
        } && e.matches(&search)).map(|(i, _)| BoxedAnyObject::new(i)).collect();
        self.bound.borrow_mut().clear();
        self.store.splice(0, self.store.n_items(), &items);
        if !items.is_empty() {
            self.selection.select_item(0, true);
        }
        self.describe();
    }

    fn selected(&self) -> Vec<usize> {
        let set = self.selection.selection();
        (0..set.size()).filter_map(|k| index(self.store.item(set.nth(k as u32)))).collect()
    }

    fn describe(&self) {
        let (chosen, shown) = (self.selected().len(), self.store.n_items());
        let what = if shown == 1 { "1 song".into() } else { format!("{shown} songs") };
        self.count.set_label(&if chosen > 1 { format!("{what}, {chosen} selected") } else { what });
        self.make.set_sensitive(chosen > 0);
        self.words.set_sensitive(chosen == 1);
    }

    fn fill(&self, i: usize, b: &gtk::Box) {
        let (entries, progress) = (self.entries.borrow(), self.progress.borrow());
        let Some(e) = entries.get(i) else { return };
        let lyrics = match e.lyrics { Lyrics::None => "no lyrics", Lyrics::Plain => "no times", Lyrics::Lines => "line times", Lyrics::Words => "word times" };
        let (state, class) = match (progress.get(&e.path), &e.work) {
            (Some(Progress::Waiting), _) => ("waiting".to_string(), "quiet"),
            (Some(Progress::Step(s)), _) => (s.clone(), "now"),
            (Some(Progress::Failed(s)), _) => (s.clone(), "wrong"),
            (None, Some(w)) if w.left > 0 => (format!("{} line{} to check", w.left, if w.left == 1 { "" } else { "s" }), "unsure"),
            (None, Some(_)) => ("ready".into(), "checked"),
            (None, None) => (String::new(), "quiet"),
        };
        let texts = [e.title.clone(), e.artist.clone(), e.album.clone(), clock(e.seconds, 0), lyrics.into(), state.lines().next().unwrap_or("").to_string()];
        let mut child = b.first_child();
        for (k, text) in texts.iter().enumerate() {
            let Some(l) = child.and_downcast::<gtk::Label>() else { return };
            l.set_label(text);
            match k {
                4 => { lit(&l, "dim", e.lyrics == Lyrics::None); lit(&l, "quiet", matches!(e.lyrics, Lyrics::Plain | Lyrics::Lines)) }
                5 => { ["quiet", "now", "wrong", "unsure", "checked"].iter().for_each(|c| lit(&l, c, *c == class)); l.set_tooltip_text(Some(&state)) }
                _ => {}
            }
            child = l.next_sibling();
        }
    }

    pub fn progress(&self, song: &Path, now: Option<Progress>) {
        match now {
            Some(p) => { self.progress.borrow_mut().insert(song.into(), p); }
            None => { self.progress.borrow_mut().remove(song); }
        }
        self.stop.set_visible(self.progress.borrow().values().any(|p| matches!(p, Progress::Waiting | Progress::Step(_))));
        let at = self.entries.borrow().iter().position(|e| e.path == song);
        if let Some(i) = at && let Some(b) = self.bound.borrow().get(&i) {
            self.fill(i, b);
        }
    }

    fn options(&self) -> Options {
        let code = LANGUAGES[self.language.selected() as usize % LANGUAGES.len()].1;
        Options { lang: (!code.is_empty()).then(|| code.to_string()), from_audio: self.from_audio.get(), ..Default::default() }
    }

    fn own_words(&self) {
        let Some(e) = self.selected().first().and_then(|&i| self.entries.borrow().get(i).cloned()) else { return };
        if e.work.is_some_and(|w| w.edited) {
            return self.say("You have edited this song. Change its lines in the editor.", false);
        }
        (self.ask)(Ask::Words(e.path, e.title));
    }

    pub fn make_with(&self, song: PathBuf, text: String) {
        (self.ask)(Ask::Make(vec![song], Options { text: Some(text), from_audio: false, ..self.options() }));
    }

    fn open(&self, i: Option<usize>) {
        let Some(e) = i.and_then(|i| self.entries.borrow().get(i).cloned()) else { return };
        match e.work {
            Some(w) => (self.ask)(Ask::Open(e.path, w.folder)),
            None => self.make(i.into_iter().collect()),
        }
    }

    fn make(&self, chosen: Vec<usize>) {
        let (mut songs, mut edited) = (vec![], 0);
        for i in chosen {
            let entries = self.entries.borrow();
            let Some(e) = entries.get(i) else { continue };
            if e.work.as_ref().is_some_and(|w| w.edited) {
                edited += 1;
            } else if !matches!(self.progress.borrow().get(&e.path), Some(Progress::Waiting | Progress::Step(_))) {
                songs.push(e.path.clone());
            }
        }
        if edited > 0 {
            self.say(&format!("{edited} left alone, because you have edited {}", if edited == 1 { "it" } else { "them" }), false);
        }
        if !songs.is_empty() {
            (self.ask)(Ask::Make(songs, self.options()));
        }
    }

    pub fn enter_list(&self) {
        if self.store.n_items() == 0 {
            self.search.grab_focus();
            return;
        }
        let at = self.selection.selection();
        let first = if at.is_empty() { 0 } else { at.nth(0) };
        let list = self.list.clone();
        // New rows can only take the focus once GTK has laid them out.
        glib::idle_add_local_once(move || {
            list.grab_focus();
            list.scroll_to(first, gtk::ListScrollFlags::FOCUS, None);
        });
    }

    pub fn key(&self, name: &str, state: gdk::ModifierType) -> bool {
        let typing = self.root.root().and_then(|r| gtk::prelude::RootExt::focus(&r)).is_some_and(|f| f.is_ancestor(&self.search));
        match (name, state.contains(gdk::ModifierType::CONTROL_MASK)) {
            ("Return" | "KP_Enter", true) => self.make(self.selected()),
            ("question", _) if !typing => (self.ask)(Ask::Keys),
            ("f", true) => { self.search.grab_focus(); }
            ("slash", _) if !typing || self.search.text().is_empty() => { self.search.grab_focus(); }
            ("Escape", _) if typing || !self.search.text().is_empty() => { self.search.set_text(""); self.enter_list(); }
            ("Down", false) if typing => self.enter_list(),
            _ => return false,
        }
        true
    }
}
