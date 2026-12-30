use std::{path::PathBuf, sync::{Arc, Mutex, mpsc}};

use anyhow::{Result, anyhow};

use crate::{align, audio::{STOPPED, Task}, draft::{self, Options}};

pub enum News {
    Step(PathBuf, String),
    Done(PathBuf, Result<PathBuf>),
    Idle,
}

pub struct Jobs {
    send: mpsc::Sender<(PathBuf, Options, Arc<Task>)>,
    task: Mutex<Arc<Task>>,
}

impl Jobs {
    pub fn start(news: async_channel::Sender<News>) -> Self {
        let (send, receive) = mpsc::channel::<(PathBuf, Options, Arc<Task>)>();
        std::thread::spawn(move || {
            // On Linux this is per thread and passes on to the programs it starts, so the desktop stays quick meanwhile.
            unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 19) };
            let tell = |n| { let _ = news.send_blocking(n); };
            let mut waiting = None;
            loop {
                let Some((song, options, task)) = waiting.take().or_else(|| receive.recv().ok()) else { return };
                task.begin();
                let say = |s: &str| tell(News::Step(song.clone(), s.to_string()));
                let work = std::panic::AssertUnwindSafe(|| draft::draft(&song, &options, &say));
                let result = std::panic::catch_unwind(work).unwrap_or_else(|_| Err(anyhow!("The engine crashed on this song. The terminal says why.")));
                tell(News::Done(song.clone(), result.and_then(|(p, folder)| if p.lines.is_empty() { Err(anyhow!("No singing was found.")) } else { Ok(folder) })));
                waiting = receive.try_recv().ok();
                if waiting.is_none() {
                    align::unload();
                    tell(News::Idle);
                }
            }
        });
        Self { send, task: Mutex::default() }
    }

    pub fn add(&self, song: PathBuf, options: Options) {
        let _ = self.send.send((song, options, self.task.lock().unwrap().clone()));
    }

    pub fn stop(&self) {
        std::mem::take(&mut *self.task.lock().unwrap()).stop();
    }
}

pub fn was_stopped(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.to_string() == STOPPED)
}
