use std::{cell::{Cell, RefCell}, collections::HashMap, rc::Rc, sync::{Arc, atomic::Ordering::Relaxed}, time::{Duration, Instant}};

use gtk::{gio, glib, prelude::*};

use crate::{look::*, models::{self, ITEMS, Progress}};

struct Row {
    state: gtk::Label,
    act: gtk::Button,
}

pub struct ModelsPage {
    pub root: gtk::Box,
    rows: Vec<Row>,
    status: gtk::Label,
    all: gtk::Button,
    programs: gtk::Label,
    queue: RefCell<Vec<usize>>,
    running: RefCell<Option<Arc<Progress>>>,
    failed: RefCell<HashMap<usize, String>>,
    sure: Cell<Option<usize>>,
}

fn size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 { format!("{:.1} GB", bytes as f64 / 1e9) } else { format!("{} MB", bytes.div_ceil(1_000_000)) }
}

fn name(b: &gtk::Button, text: &str) {
    if let Some(l) = b.child().and_downcast::<gtk::Label>() {
        l.set_label(text);
    }
}

impl ModelsPage {
    pub fn new(back: impl Fn() + 'static) -> Rc<Self> {
        let songs = button("songs", "Esc");
        songs.connect_clicked(move |_| back());
        let title = line(&["title"]);
        title.set_label("Models");
        let status = line(&["quiet"]);
        status.set_hexpand(true);
        let all = button("get all", "");
        all.set_focusable(true);
        let top = row(12, &[&songs, &title, &status, &all]);
        margins(&top, 4, 8, 6, 6);
        let list = column(0, &[]);
        let rows = ITEMS.iter().map(|item| {
            let (title, what, about, state, act) = (line(&[]), label(&["quiet"]), line(&["quiet"]), line(&["quiet"]), button("", ""));
            title.set_label(item.name);
            what.set_label(&format!("{}{}", item.what, if item.needed { "." } else { ". Optional." }));
            about.set_label(&format!("{}, {}", size(item.disk), item.license));
            state.set_width_chars(26);
            state.set_xalign(1.);
            act.set_focusable(true);
            act.set_width_request(130);
            let text = column(2, &[&title, &what, &about]);
            text.set_hexpand(true);
            let r = row(16, &[&text, &state, &act]);
            margins(&r, 12, 8, 10, 10);
            list.append(&r);
            Row { state, act }
        }).collect();
        let programs = label(&["quiet"]);
        margins(&programs, 12, 12, 14, 14);
        let note = label(&["quiet"]);
        note.set_label("Models run on this computer. Your songs are never uploaded.");
        margins(&note, 12, 12, 6, 6);
        let body = column(0, &[&note, &list, &programs]);
        let scroll = gtk::ScrolledWindow::builder().child(&body).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
        let page = Rc::new(Self { root: column(0, &[&top, &scroll]), rows, status, all, programs, queue: RefCell::default(), running: RefCell::default(), failed: RefCell::default(), sure: Cell::new(None) });
        for (i, r) in page.rows.iter().enumerate() {
            let p = Rc::downgrade(&page);
            r.act.connect_clicked(move |_| if let Some(p) = p.upgrade() { p.act(i) });
        }
        let p = Rc::downgrade(&page);
        page.all.connect_clicked(move |_| if let Some(p) = p.upgrade() {
            (0..ITEMS.len()).filter(|&i| !ITEMS[i].here()).for_each(|i| p.want(i));
        });
        page.show("");
        page
    }

    pub fn show(&self, say: &str) {
        self.sure.set(None);
        self.status.set_label(say.lines().next().unwrap_or(""));
        let left: u64 = ITEMS.iter().filter(|i| !i.here()).map(|i| i.download().saturating_sub(i.begun())).sum();
        self.all.set_visible(left > 0);
        name(&self.all, &format!("get all, {}", size(left)));
        let absent = models::absent_programs();
        lit(&self.programs, "wrong", !absent.is_empty());
        self.programs.set_label(&if absent.is_empty() {
            format!("Other programs it uses, all found: {}.", models::PROGRAMS.map(|p| p.0).join(", "))
        } else {
            let list: Vec<String> = absent.iter().map(|(command, _, what)| format!("{command}, {what}")).collect();
            format!("Not installed:\n{}\n\nOn Arch: sudo pacman -S {}", list.join("\n"), absent.iter().map(|p| p.1).collect::<Vec<_>>().join(" "))
        });
        (0..ITEMS.len()).for_each(|i| self.fill(i, None));
    }

    fn fill(&self, i: usize, now: Option<&str>) {
        let (item, queue, failed, r) = (&ITEMS[i], self.queue.borrow(), self.failed.borrow(), &self.rows[i]);
        let (state, class, act) = match (now, queue.iter().position(|&q| q == i), failed.get(&i)) {
            (Some(s), ..) => (s.to_string(), "now", "stop"),
            (_, Some(0), _) => ("starting".into(), "now", "stop"),
            (_, Some(_), _) => ("waiting".into(), "quiet", "stop"),
            _ if item.here() => ("installed".into(), "checked", if self.sure.get() == Some(i) { "really remove?" } else { "remove" }),
            (.., Some(e)) => (e.clone(), "wrong", "try again"),
            _ if item.begun() > 0 => (format!("{} of {}", size(item.begun()), size(item.download())), "unsure", "go on"),
            _ => ("not installed".into(), if item.needed { "unsure" } else { "quiet" }, "get"),
        };
        ["quiet", "now", "wrong", "unsure", "checked"].iter().for_each(|c| lit(&r.state, c, *c == class));
        r.state.set_label(state.lines().next().unwrap_or(""));
        r.state.set_tooltip_text(Some(&state));
        name(&r.act, act);
    }

    fn act(self: &Rc<Self>, i: usize) {
        let at = self.queue.borrow().iter().position(|&q| q == i);
        match at {
            Some(0) => if let Some(p) = &*self.running.borrow() { p.stop.store(true, Relaxed) },
            Some(k) => { self.queue.borrow_mut().remove(k); self.fill(i, None) }
            None if !ITEMS[i].here() => self.want(i),
            None if self.sure.replace(Some(i)) == Some(i) => {
                let page = self.clone();
                self.status.set_label("removing");
                // Off the main thread, because it waits when the timing model is at work.
                glib::spawn_future_local(async move {
                    let done = gio::spawn_blocking(move || ITEMS[i].remove()).await;
                    page.show(&match done { Ok(Ok(())) => format!("{} removed", ITEMS[i].name), Ok(Err(e)) => format!("{e:#}"), Err(_) => "It could not be removed. The terminal says why.".into() });
                });
            }
            None => (0..ITEMS.len()).filter(|k| !self.queue.borrow().contains(k)).for_each(|k| self.fill(k, None)),
        }
    }

    fn want(self: &Rc<Self>, i: usize) {
        if self.queue.borrow().contains(&i) {
            return;
        }
        let need: u64 = self.queue.borrow().iter().chain([&i]).map(|&k| ITEMS[k].disk + ITEMS[k].download() - ITEMS[k].begun().min(ITEMS[k].download())).sum();
        if models::free_space().is_some_and(|free| free < need) {
            self.status.set_label(&format!("Not enough room. This needs {} free.", size(need)));
            return;
        }
        self.failed.borrow_mut().remove(&i);
        self.queue.borrow_mut().push(i);
        self.fill(i, None);
        if self.queue.borrow().len() == 1 {
            let page = self.clone();
            glib::spawn_future_local(async move { page.work().await });
        }
    }

    async fn work(self: Rc<Self>) {
        loop {
            let Some(i) = self.queue.borrow().first().copied() else { break };
            let progress = Arc::new(Progress::default());
            self.running.replace(Some(progress.clone()));
            let (item, p) = (&ITEMS[i], progress.clone());
            let job = gio::spawn_blocking(move || item.get(&p));
            let (page, began) = (self.clone(), RefCell::new(None::<(Instant, u64)>));
            let timer = glib::timeout_add_local(Duration::from_millis(250), move || {
                let bytes = progress.bytes.load(Relaxed);
                if bytes == 0 {
                    return glib::ControlFlow::Continue;
                }
                let (from, start) = *began.borrow_mut().get_or_insert((Instant::now(), bytes));
                let speed = (bytes - start.min(bytes)) as f64 / from.elapsed().as_secs_f64().max(0.5) / 1e6;
                page.fill(i, Some(&if progress.checking.load(Relaxed) { "checking the file".into() } else { format!("{}% of {}, {speed:.0} MB/s", bytes * 100 / item.download(), size(item.download())) }));
                glib::ControlFlow::Continue
            });
            let done = job.await;
            timer.remove();
            self.running.replace(None);
            self.queue.borrow_mut().remove(0);
            let stopped = matches!(&done, Ok(Err(e)) if e.to_string().starts_with("Stopped"));
            let say = match done {
                Ok(Ok(())) => format!("{} installed", item.name),
                Ok(Err(e)) if stopped => e.to_string(),
                Ok(Err(e)) => { self.failed.borrow_mut().insert(i, format!("{e:#}")); eprintln!("{}: {e:#}", item.name); format!("{}: {e:#}", item.name) }
                Err(_) => { self.failed.borrow_mut().insert(i, "it crashed".into()); "The download crashed. The terminal says why.".into() }
            };
            self.show(&say);
        }
    }
}
