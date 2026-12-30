use std::{cell::{Cell, RefCell}, path::{Path, PathBuf}, rc::Rc};

use anyhow::{Result, anyhow};
use gtk::{gdk, gio, glib, prelude::*};

use crate::{align, audio::{self, data}, draft::Options, edit_page::EditPage, editor::Song, jobs::{Jobs, News, was_stopped}, look, models, models_page::ModelsPage, player::Sound, side_pages::{WordsPage, keys_page}, songs_page::{Ask, Progress, SongsPage}};

const ID: &str = "local.lyricist";

struct Main {
    window: gtk::ApplicationWindow,
    stack: gtk::Stack,
    songs: Rc<SongsPage>,
    models: Rc<ModelsPage>,
    words: Rc<WordsPage>,
    keys: gtk::Box,
    ready: Cell<usize>,
    edit: RefCell<Option<Rc<EditPage>>>,
    jobs: Jobs,
    working: Cell<bool>,
    awaited: RefCell<Option<PathBuf>>,
}

impl Main {
    fn new(app: &gtk::Application) -> Rc<Self> {
        let style = gtk::CssProvider::new();
        style.load_from_string(&look::css());
        gtk::style_context_add_provider_for_display(&gdk::Display::default().expect("no display"), &style, gtk::STYLE_PROVIDER_PRIORITY_USER);
        let window = gtk::ApplicationWindow::builder().application(app).title("Lyricist").default_width(1500).default_height(900).decorated(false).build();
        let stack = gtk::Stack::new();
        window.set_child(Some(&stack));
        let (send, news) = async_channel::unbounded();
        let main = Rc::new_cyclic(|weak: &std::rc::Weak<Self>| {
            let again = weak.clone();
            let songs = SongsPage::new(move |ask| if let Some(m) = again.upgrade() { m.asked(ask) });
            let leave = || { let weak = weak.clone(); move || if let Some(m) = weak.upgrade() { m.leave() } };
            let models = ModelsPage::new(leave());
            let done = weak.clone();
            let words = WordsPage::new(leave(), move |song, text| if let Some(m) = done.upgrade() { m.leave(); m.songs.make_with(song, text) });
            let keys = keys_page(leave());
            [&songs.root, &models.root, &words.root, &keys].iter().for_each(|p| { stack.add_child(*p); });
            Self { window, stack, songs, models, words, keys, ready: Cell::new(0), edit: RefCell::new(None), jobs: Jobs::start(send), working: Cell::new(false), awaited: RefCell::new(None) }
        });
        // Capture phase, so Tab, Space and the arrows reach the editor and not GTK's own focus handling.
        let keys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let m = Rc::downgrade(&main);
        keys.connect_key_pressed(move |_, key, _, state| m.upgrade().is_some_and(|m| m.key(key, state)).into());
        main.window.add_controller(keys);
        let drop = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        let m = Rc::downgrade(&main);
        drop.connect_drop(move |_, value, _, _| {
            let (Some(m), Ok(files)) = (m.upgrade(), value.get::<gdk::FileList>()) else { return false };
            m.dropped(files.files().iter().filter_map(|f| f.path()).filter(|p| crate::library::is_song(p)).collect());
            true
        });
        main.window.add_controller(drop);
        let m = main.clone();
        glib::spawn_future_local(async move {
            while let Ok(n) = news.recv().await {
                m.news(n);
            }
        });
        main.songs.scan();
        main.songs.enter_list();
        std::thread::spawn(audio::tidy);
        if !models::missing().is_empty() {
            main.show_models("Get these first. It is only needed once.");
        }
        main
    }

    fn key(self: &Rc<Self>, key: gdk::Key, state: gdk::ModifierType) -> bool {
        if state.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK) {
            return false;
        }
        let name = key.to_lower().name().unwrap_or_default();
        if name == "q" && state.contains(gdk::ModifierType::CONTROL_MASK) {
            self.window.close();
            return true;
        }
        let ctrl = state.contains(gdk::ModifierType::CONTROL_MASK);
        if self.on(&self.keys) || self.on(&self.models.root) || self.on(&self.words.root) {
            if name == "Escape" || name == "question" && self.on(&self.keys) {
                self.leave();
                return true;
            }
            let finish = ctrl && ["Return", "KP_Enter"].contains(&name.as_str()) && self.on(&self.words.root);
            if finish {
                self.words.finish();
            }
            return finish;
        }
        let page = self.edit.borrow().clone();
        match page {
            Some(p) if name == "question" && !p.typing() => { self.show(&self.keys); true }
            Some(p) if p.key(&name, state) => true,
            Some(_) if name == "Escape" => { self.back(); true }
            Some(_) => false,
            None => self.songs.key(&name, state),
        }
    }

    fn asked(self: &Rc<Self>, ask: Ask) {
        match ask {
            Ask::Models => self.show_models(""),
            Ask::Keys => self.show(&self.keys),
            Ask::Stop => self.jobs.stop(),
            Ask::Words(song, name) => {
                let known = audio::tags(&song).map(|t| t.lyrics).unwrap_or_default();
                self.words.show(song, &name, &known);
                self.show(&self.words.root);
            }
            _ if !models::missing().is_empty() => self.show_models("Making and correcting lyrics needs these models."),
            Ask::Open(song, folder) => self.open(song, folder),
            Ask::Make(songs, options) => {
                let alone = !self.working.get() && songs.len() == 1;
                self.awaited.replace(songs.first().filter(|_| alone).cloned());
                self.songs.say(if alone { "It opens when it is ready." } else { "Enter opens a song once it is ready." }, false);
                songs.into_iter().for_each(|s| self.make(s, options.clone()));
            }
        }
    }

    fn on(&self, page: &gtk::Box) -> bool {
        self.stack.visible_child().as_ref() == Some(page.upcast_ref())
    }

    fn show(&self, page: &gtk::Box) {
        self.stack.set_visible_child(page);
    }

    fn show_models(&self, why: &str) {
        self.models.show(why);
        self.show(&self.models.root);
    }

    fn leave(&self) {
        match &*self.edit.borrow() {
            Some(p) => self.show(&p.root),
            None => { self.show(&self.songs.root); self.songs.enter_list() }
        }
    }

    fn dropped(self: &Rc<Self>, mut songs: Vec<PathBuf>) {
        self.back();
        self.leave();
        match songs.len() {
            0 => {}
            1 => self.open_file(songs.remove(0)),
            _ => self.asked(Ask::Make(songs, Options::default())),
        }
    }

    fn tell_when_away(&self) {
        let ready = self.ready.take();
        if ready > 0 && !self.window.is_active() && let Some(app) = self.window.application() {
            app.send_notification(Some("ready"), &gio::Notification::new(&if ready == 1 { "Lyrics are ready".to_string() } else { format!("Lyrics for {ready} songs are ready") }));
        }
    }

    fn make(&self, song: PathBuf, options: Options) {
        self.working.set(true);
        self.songs.progress(&song, Some(Progress::Waiting));
        self.jobs.add(song, options);
    }

    fn news(self: &Rc<Self>, news: News) {
        match news {
            News::Step(song, s) => self.songs.progress(&song, Some(Progress::Step(s))),
            News::Done(song, result) => {
                self.songs.progress(&song, result.as_ref().err().filter(|e| !was_stopped(e)).map(|e| Progress::Failed(format!("{e:#}"))));
                let awaited = self.awaited.borrow_mut().take_if(|a| *a == song).is_some();
                self.ready.set(self.ready.get() + result.is_ok() as usize);
                match result {
                    Ok(folder) if awaited && self.edit.borrow().is_none() && self.on(&self.songs.root) => self.open(song, folder),
                    Ok(_) => self.songs.say("", false),
                    Err(e) if was_stopped(&e) => self.songs.say("stopped", false),
                    Err(e) => {
                        eprintln!("{}: {e:#}", song.display());
                        self.songs.say(&format!("{}: {}", song.file_name().unwrap_or_default().to_string_lossy(), format!("{e:#}").lines().next().unwrap_or("")), true);
                    }
                }
                self.songs.scan();
            }
            News::Idle => { self.working.set(false); self.tell_when_away() }
        }
    }

    fn open(self: &Rc<Self>, song: PathBuf, folder: PathBuf) {
        self.songs.say(if folder.join("vocals.flac").exists() { "opening" } else { "Isolating the voice again. About half a minute." }, false);
        let main = self.clone();
        glib::spawn_future_local(async move {
            let load = move || -> Result<(Song, Sound)> {
                let in_use = audio::in_use()?;
                let (mix, vocals) = audio::prepare(&song, &folder, &|_| {})?;
                let sound = Sound::load(&vocals, &mix)?;
                drop(in_use);
                audio::tidy();
                Ok((Song::open(&song, &folder, sound.duration)?, sound))
            };
            let loaded = gio::spawn_blocking(load).await.unwrap_or_else(|_| Err(anyhow!("it crashed. The terminal says why.")));
            let m = Rc::downgrade(&main);
            let title = loaded.as_ref().map_or(String::new(), |l| format!("{} - Lyricist", l.0.info.title));
            match loaded.and_then(|(song, sound)| EditPage::new(song, sound, move || if let Some(m) = m.upgrade() { m.back() })) {
                Ok(page) => {
                    main.back();
                    main.songs.say("", false);
                    main.stack.add_child(&page.root);
                    main.stack.set_visible_child(&page.root);
                    main.window.set_title(Some(&title));
                    main.edit.replace(Some(page));
                }
                Err(e) => main.songs.say(&format!("Could not open it: {e:#}"), true),
            }
        });
    }

    fn back(self: &Rc<Self>) {
        let Some(page) = self.edit.take() else { return };
        page.stop();
        self.stack.set_visible_child(&self.songs.root);
        self.stack.remove(&page.root);
        self.window.set_title(Some("Lyricist"));
        self.songs.scan();
        self.songs.enter_list();
        if !self.working.get() {
            // On another thread, because a line may still be timed with it.
            std::thread::spawn(align::unload);
        }
    }

    fn open_file(self: &Rc<Self>, song: PathBuf) {
        self.songs.say("opening", false);
        let main = self.clone();
        glib::spawn_future_local(async move {
            let path = song.clone();
            let find = move || -> Result<PathBuf> { Ok(data().join("projects").join(audio::hash(&path)?)) };
            match gio::spawn_blocking(find).await.unwrap_or_else(|_| Err(anyhow!("it crashed"))) {
                Ok(folder) if folder.join("project.json").exists() => main.asked(Ask::Open(song, folder)),
                Ok(_) => main.asked(Ask::Make(vec![song], Options::default())),
                Err(e) => main.songs.say(&format!("Could not open it: {e:#}"), true),
            }
        });
    }
}

pub fn run(song: Option<&Path>) -> glib::ExitCode {
    let app = gtk::Application::builder().application_id(ID).flags(gio::ApplicationFlags::HANDLES_OPEN).build();
    let main: Rc<RefCell<Option<Rc<Main>>>> = Rc::default();
    let m = main.clone();
    let shown = move |app: &gtk::Application| {
        let main = m.borrow_mut().get_or_insert_with(|| Main::new(app)).clone();
        main.window.present();
        main
    };
    let show = Rc::new(shown);
    let s = show.clone();
    app.connect_activate(move |app| { s(app); });
    app.connect_open(move |app, files, _| {
        let main = show(app);
        if let Some(path) = files.first().and_then(|f| f.path()) {
            main.open_file(std::fs::canonicalize(&path).unwrap_or(path));
        }
    });
    let song = song.map(|s| s.as_os_str().to_os_string());
    let args: Vec<std::ffi::OsString> = std::iter::once("lyricist".into()).chain(song).collect();
    app.run_with_args_os(&args)
}
