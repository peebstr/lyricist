use std::{cell::{Cell, RefCell}, path::Path, process::Command, rc::Rc, time::Instant};

use anyhow::{Context, Result};
use gst::{ClockTime, SeekFlags, SeekType, State, glib, prelude::*};
use gtk::gio;

use crate::audio::run;

// The position read back is only as good as this buffer is short.
const SINK: &str = "pulsesink buffer-time=60000 latency-time=10000";
const RATE: usize = 44100;
const HOP: usize = 110;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Source {
    Voice,
    Song,
}

fn matrix(source: Source) -> &'static str {
    match source {
        Source::Voice => "<<1.0,0.0,0.0,0.0>,<0.0,1.0,0.0,0.0>>",
        Source::Song => "<<0.0,0.0,1.0,0.0>,<0.0,0.0,0.0,1.0>>",
    }
}

pub struct Sound {
    wav: Vec<u8>,
    pub peaks: Vec<f32>,
    pub duration: f64,
}

pub const PEAK_RATE: f64 = RATE as f64 / HOP as f64;

impl Sound {
    pub fn load(vocals: &Path, mix: &Path) -> Result<Self> {
        let read = |p: &Path| run(Command::new("ffmpeg").args(["-v", "error", "-nostdin", "-i"]).arg(p).args(["-ar", "44100", "-ac", "2", "-f", "s16le", "-"]));
        let (voice, song) = (read(vocals)?, read(mix)?);
        let frames = voice.len().min(song.len()) / 4;
        // WAV, because FLAC without a seek table cannot be entered at an exact sample.
        let size = (frames * 8) as u32;
        let mut wav = Vec::with_capacity(size as usize + 44);
        wav.extend(b"RIFF");
        wav.extend((size + 36).to_le_bytes());
        wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x04\0");
        wav.extend((RATE as u32).to_le_bytes());
        wav.extend((RATE as u32 * 8).to_le_bytes());
        wav.extend(b"\x08\0\x10\0data");
        wav.extend(size.to_le_bytes());
        for (a, b) in voice.chunks_exact(4).zip(song.chunks_exact(4)) {
            wav.extend(a);
            wav.extend(b);
        }
        let mut peaks: Vec<f32> = voice[..frames * 4].chunks(HOP * 4).map(|c| c.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs()).max().unwrap_or(0) as f32).collect();
        let top = peaks.iter().fold(1f32, |a, b| a.max(*b));
        peaks.iter_mut().for_each(|p| *p /= top);
        Ok(Self { wav, peaks, duration: frames as f64 / RATE as f64 })
    }
}

struct Inner {
    pipe: gst::Pipeline,
    duration: f64,
    source: Cell<Source>,
    speed: Cell<f64>,
    playing: Cell<bool>,
    span: Cell<Option<(f64, f64)>>,
    looping: Cell<bool>,
    at: Cell<f64>,
    read: Cell<Instant>,
    ended: Box<dyn Fn(Option<String>)>,
    watch: RefCell<Option<gst::bus::BusWatchGuard>>,
}

pub struct Player(Rc<Inner>);

fn time(t: f64) -> ClockTime {
    ClockTime::from_nseconds((t.max(0.) * 1e9).round() as u64)
}

impl Player {
    pub fn new(sound: &mut Sound, ended: impl Fn(Option<String>) + 'static) -> Result<Self> {
        Self::with_sink(sound, ended, &std::env::var("LYRICIST_SINK").unwrap_or(SINK.into()))
    }

    fn with_sink(sound: &mut Sound, ended: impl Fn(Option<String>) + 'static, sink: &str) -> Result<Self> {
        gst::init()?;
        // One stream carries both sounds. As two streams they drifted up to 25 ms apart on Bluetooth, while GStreamer reported 0.
        let pipe = gst::parse::launch(&format!("giostreamsrc name=in ! wavparse ! audioconvert ! audio/x-raw,format=F32LE ! audiomixmatrix name=pick in-channels=4 out-channels=2 channel-mask=3 matrix={} ! scaletempo ! audioconvert ! audioresample ! {sink}", matrix(Source::Voice)))?
            .downcast::<gst::Pipeline>().ok().context("no pipeline")?;
        pipe.by_name("in").context("no input")?.set_property("stream", gio::MemoryInputStream::from_bytes(&glib::Bytes::from_owned(std::mem::take(&mut sound.wav))));
        let inner = Rc::new(Inner {
            pipe, duration: sound.duration, source: Cell::new(Source::Voice), speed: Cell::new(1.), playing: Cell::new(false), span: Cell::new(None), looping: Cell::new(false),
            at: Cell::new(0.), read: Cell::new(Instant::now()), ended: Box::new(ended), watch: RefCell::new(None),
        });
        let weak = Rc::downgrade(&inner);
        let watch = inner.pipe.bus().context("no bus")?.add_watch_local(move |_, m| {
            if let Some(p) = weak.upgrade() {
                Player(p).message(m);
            }
            glib::ControlFlow::Continue
        })?;
        inner.watch.replace(Some(watch));
        inner.pipe.set_state(State::Paused)?;
        let _ = inner.pipe.state(ClockTime::from_seconds(5));
        Ok(Self(inner))
    }

    pub fn source(&self) -> Source {
        self.0.source.get()
    }
    pub fn speed(&self) -> f64 {
        self.0.speed.get()
    }
    pub fn playing(&self) -> bool {
        self.0.playing.get()
    }
    pub fn span(&self) -> Option<(f64, f64)> {
        self.0.span.get()
    }
    pub fn at(&self) -> f64 {
        self.0.at.get()
    }

    pub fn choose(&self, source: Source) {
        self.0.source.set(source);
        let pick = self.0.pipe.by_name("pick").unwrap();
        let weak = pick.downgrade();
        // audiomixmatrix crashes if its matrix changes while it works. This runs on its own thread, just before the next buffer.
        pick.static_pad("sink").unwrap().add_probe(gst::PadProbeType::BUFFER, move |_, _| {
            if let Some(pick) = weak.upgrade() {
                pick.set_property_from_str("matrix", matrix(source));
            }
            gst::PadProbeReturn::Remove
        });
    }

    fn jump(&self, t: f64, flush: bool) {
        let p = &self.0;
        let mut flags = SeekFlags::ACCURATE;
        flags.set(SeekFlags::FLUSH, flush);
        flags.set(SeekFlags::SEGMENT, p.looping.get());
        if let Err(e) = p.pipe.seek(p.speed.get(), flags, SeekType::Set, time(t), SeekType::Set, p.span.get().map(|s| time(s.1))) {
            eprintln!("The player could not move to {t:.2} s: {e}");
        }
        if flush {
            p.at.set(t);
        }
    }

    fn message(&self, m: &gst::Message) {
        let p = &self.0;
        match m.view() {
            gst::MessageView::SegmentDone(done) => {
                let gst::GenericFormattedValue::Time(Some(t)) = done.get() else { return };
                // One from before the latest seek would throw a new loop back to its start.
                if let Some((start, end)) = p.span.get() && p.looping.get() && (t.nseconds() as f64 / 1e9 - end).abs() < 0.001 {
                    self.jump(start, false);
                }
            }
            gst::MessageView::Eos(_) => {
                let back = p.span.get().map_or(p.duration - 0.01, |s| s.0);
                self.pause();
                self.seek(back);
                (p.ended)(None);
            }
            gst::MessageView::Error(e) => {
                self.pause();
                (p.ended)(Some(e.error().to_string()));
            }
            _ => {}
        }
    }

    pub fn now(&self) -> f64 {
        let p = &self.0;
        if let Some(t) = p.playing.get().then(|| p.pipe.query_position::<ClockTime>()).flatten() {
            let (mut t, clock) = (t.nseconds() as f64 / 1e9, Instant::now());
            let span = p.span.get();
            if p.looping.get() && span.is_some_and(|s| t <= s.0 + 0.001) && p.at.get() > t + 0.05 {
                // GStreamer reports the next lap as soon as it is queued. Bluetooth still has over 0.1 s of this lap to play.
                t = p.at.get() + (clock - p.read.get()).as_secs_f64() * p.speed.get();
            } else if p.speed.get() < 1. {
                // Measured: slow scaletempo output is 34 to 41 ms of song ahead of the time it is labelled with.
                t += 0.038;
            }
            p.at.set(span.map_or(t, |s| t.min(s.1)));
            p.read.set(clock);
        }
        p.at.get()
    }

    pub fn seek(&self, t: f64) {
        self.0.span.set(None);
        self.0.looping.set(false);
        self.jump(t.min(self.0.duration - 0.01).max(0.), true);
    }

    pub fn play(&self, span: Option<(f64, f64)>, looping: bool) {
        let t = span.map_or_else(|| self.now(), |s| s.0);
        self.0.span.set(span);
        self.0.looping.set(looping);
        self.jump(t, true);
        self.0.playing.set(true);
        self.set(State::Playing);
    }

    pub fn pause(&self) {
        self.now();
        self.0.playing.set(false);
        self.set(State::Paused);
    }

    fn set(&self, state: State) {
        if let Err(e) = self.0.pipe.set_state(state) {
            eprintln!("The player did not respond: {e}");
        }
    }

    pub fn set_speed(&self, speed: f64) {
        let t = self.now();
        self.0.speed.set(speed);
        self.jump(self.0.span.get().map_or(t, |s| t.min(s.1 - 0.02)), true);
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.watch.take();
        let _ = self.pipe.set_state(State::Null);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn loops_and_switches_sound_in_one_stream() {
        let frames = RATE;
        let dir = tempfile::tempdir().unwrap();
        for (name, level) in [("voice", 0.25), ("song", 0.5)] {
            run(Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", &format!("aevalsrc={level}|{level}:s=44100:d=1"), "-c:a", "pcm_s16le"]).arg(dir.path().join(format!("{name}.wav")))).unwrap();
        }
        let mut sound = Sound::load(&dir.path().join("voice.wav"), &dir.path().join("song.wav")).unwrap();
        assert!((sound.duration - 1.).abs() < 0.001 && sound.peaks[5] == 1.);
        let main = glib::MainLoop::new(None, false);
        let player = Player::with_sink(&mut sound, |e| assert_eq!(e, None), "audio/x-raw,format=F32LE ! identity name=out ! fakesink sync=true").unwrap();
        let heard = Arc::new(Mutex::new(vec![]));
        let keep = heard.clone();
        player.0.pipe.by_name("out").unwrap().static_pad("src").unwrap().add_probe(gst::PadProbeType::BUFFER, move |_, info| {
            if let Some(b) = info.buffer() {
                keep.lock().unwrap().extend(b.map_readable().unwrap().chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())));
            }
            gst::PadProbeReturn::Ok
        });
        player.play(Some((0.2, 0.4)), true);
        let player = Rc::new(player);
        let p = player.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || p.choose(Source::Song));
        let quit = main.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1000), move || quit.quit());
        main.run();
        let heard = heard.lock().unwrap();
        assert!(heard.len() as f64 / 2. / frames as f64 > 0.7, "looped for {} samples", heard.len());
        assert!((heard[0] - 0.25).abs() < 0.01 && (heard.last().unwrap() - 0.5).abs() < 0.01);
    }
}
