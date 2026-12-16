//! What is playing, from Windows' own media session: any player or browser that shows up in the
//! Windows volume flyout. Everything is event-driven and read on one background thread.

use crate::notify::Listeners;
use crate::Pixels;
use std::sync::mpsc::{channel, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::{Interface, Result};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::MediaPlaybackAutoRepeatMode;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
};
use windows::Storage::Streams::{IRandomAccessStream, IRandomAccessStreamReference};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, IStream, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::WinRT::CreateStreamOverRandomAccessStream;

#[derive(Clone, Default)]
pub struct Media {
    pub title: String,
    pub artist: String,
    /// The program's AppUserModelID, often just its exe.
    pub source: String,
    pub playing: bool,
    pub can_previous: bool,
    pub can_next: bool,
    pub can_seek: bool,
    pub album: String,
    /// `None` when the player does not let others change it.
    pub shuffle: Option<bool>,
    pub repeat: Option<Repeat>,
    pub length: Duration,
    /// Position when it was read, and when that was.
    position: Duration,
    read_at: Option<Instant>,
    pub art: Option<Pixels>,
    /// Changes whenever `art` does.
    pub art_revision: u32,
}

impl Media {
    /// For those who already have the picture on the graphics card.
    pub fn without_art(&self) -> Self {
        Media {
            art: None,
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            source: self.source.clone(),
            ..*self
        }
    }

    /// Show a position just asked for, until the player confirms it.
    pub fn jump(&mut self, to: Duration) {
        (self.position, self.read_at) = (to, Some(Instant::now()));
    }

    /// Programs report their position only now and then: the rest is arithmetic.
    pub fn position(&self) -> Duration {
        let since = self.read_at.filter(|_| self.playing).map_or(Duration::ZERO, |t| t.elapsed());
        (self.position + since).min(self.length)
    }
}

static STATE: Mutex<Option<Media>> = Mutex::new(None);
static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static WORKER: Mutex<Option<Sender<Work>>> = Mutex::new(None);
static LISTENERS: Listeners = Listeners::new();

#[derive(Clone, Copy, PartialEq)]
enum Work {
    /// Another program plays, or one came or went.
    Sessions,
    /// The song, its state or its position changed.
    Song,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Repeat {
    Off,
    /// The whole list, again and again.
    List,
    /// This song, again and again.
    Track,
}

impl Repeat {
    /// What a click on the button changes it to, as in the players themselves.
    pub fn next(self) -> Repeat {
        match self {
            Repeat::Off => Repeat::List,
            Repeat::List => Repeat::Track,
            Repeat::Track => Repeat::Off,
        }
    }
}

#[derive(Clone, Copy)]
pub enum Command {
    Toggle,
    Previous,
    Next,
    Seek(Duration),
    Shuffle(bool),
    Repeat(Repeat),
}

/// `None` when nothing is loaded in any player.
pub fn state() -> Option<Media> {
    STATE.lock().unwrap().clone()
}

/// `listener` gets `message` on every change. Starts reading with the first listener.
pub fn listen(listener: HWND, message: u32) {
    LISTENERS.add(listener, message);
    let mut worker = WORKER.lock().unwrap();
    if worker.is_none() {
        let (send, receive) = channel();
        let events = send.clone();
        *worker = Some(send);
        std::thread::Builder::new()
            .name("media".into())
            .spawn(move || {
                unsafe { _ = CoInitializeEx(None, COINIT_MULTITHREADED) };
                let manager = match Manager::RequestAsync().and_then(|a| a.join()) {
                    Ok(m) => m,
                    Err(e) => return cornisa_config::note!("cornisa: no media session: {e}"),
                };
                let on = events.clone();
                let _ = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                    let _ = on.send(Work::Sessions);
                    Ok(())
                }));
                let on = events.clone();
                let _ = manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
                    let _ = on.send(Work::Sessions);
                    Ok(())
                }));
                let _ = events.send(Work::Sessions);
                let mut art = (String::new(), 0u32);
                while let Ok(mut work) = receive.recv() {
                    // Programs announce a new song in several steps: read it once.
                    std::thread::sleep(Duration::from_millis(60));
                    while let Ok(more) = receive.try_recv() {
                        if more == Work::Sessions {
                            work = more;
                        }
                    }
                    if work == Work::Sessions {
                        choose(&manager, &events);
                    }
                    read(&mut art);
                    LISTENERS.tell(0);
                }
            })
            .expect("thread");
    } else {
        LISTENERS.tell(0);
    }
}

fn status(s: &Session) -> Option<Status> {
    s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).ok()
}

/// Follow what is playing; with everything paused, what Windows considers current.
fn choose(manager: &Manager, events: &Sender<Work>) {
    let all: Vec<Session> = manager.GetSessions().map(|v| v.into_iter().collect()).unwrap_or_default();
    let current = manager.GetCurrentSession().ok();
    let playing = |s: &&Session| status(s) == Some(Status::Playing);
    let next = current
        .as_ref()
        .filter(playing)
        .or_else(|| all.iter().find(playing))
        .or(current.as_ref())
        .or(all.first())
        .cloned();
    // Every session is watched, so that one that starts playing takes over.
    for s in &all {
        watch(s, events);
    }
    *SESSION.lock().unwrap() = next;
}

/// Sessions already watched, by identity.
static WATCHED: Mutex<Vec<(usize, [i64; 3])>> = Mutex::new(Vec::new());

fn watch(s: &Session, events: &Sender<Work>) {
    let id = s.as_raw() as usize;
    let mut watched = WATCHED.lock().unwrap();
    if watched.iter().any(|(w, _)| *w == id) {
        return;
    }
    let (a, b, c) = (events.clone(), events.clone(), events.clone());
    let tokens = [
        s.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = a.send(Work::Song);
            Ok(())
        })),
        s.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = b.send(Work::Sessions);
            Ok(())
        })),
        s.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| {
            let _ = c.send(Work::Song);
            Ok(())
        })),
    ];
    watched.push((id, tokens.map(|t| t.unwrap_or_default())));
    // Keep the object alive for as long as its address identifies it.
    std::mem::forget(s.clone());
}

fn read(art: &mut (String, u32)) {
    let session = SESSION.lock().unwrap().clone();
    let media = session.and_then(|s| {
        let p = s.TryGetMediaPropertiesAsync().and_then(|a| a.join()).ok()?;
        let title = p.Title().ok()?.to_string();
        if title.is_empty() {
            return None;
        }
        let artist = p.Artist().unwrap_or_default().to_string();
        let album = p.AlbumTitle().unwrap_or_default().to_string();
        let info = s.GetPlaybackInfo().ok();
        let controls = info.as_ref().and_then(|i| i.Controls().ok());
        let enabled = |f: fn(&_) -> Result<bool>| controls.as_ref().is_some_and(|c| f(c).unwrap_or(false));
        let shuffle = info
            .as_ref()
            .filter(|_| enabled(|c: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackControls| c.IsShuffleEnabled()))
            .and_then(|i| i.IsShuffleActive().ok()?.Value().ok());
        let repeat = info
            .as_ref()
            .filter(|_| enabled(|c| c.IsRepeatEnabled()))
            .and_then(|i| i.AutoRepeatMode().ok()?.Value().ok())
            .map(|m| match m {
                MediaPlaybackAutoRepeatMode::Track => Repeat::Track,
                MediaPlaybackAutoRepeatMode::List => Repeat::List,
                _ => Repeat::Off,
            });
        let can = |f: fn(&_) -> Result<bool>| controls.as_ref().is_some_and(|c| f(c).unwrap_or(false));
        let mut m = Media {
            source: s.SourceAppUserModelId().unwrap_or_default().to_string(),
            playing: status(&s) == Some(Status::Playing),
            can_previous: can(|c: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackControls| c.IsPreviousEnabled()),
            can_next: can(|c| c.IsNextEnabled()),
            can_seek: can(|c| c.IsPlaybackPositionEnabled()),
            title,
            album,
            shuffle,
            repeat,
            artist,
            ..Media::default()
        };
        if let Ok(t) = s.GetTimelineProperties() {
            let span = |v: Result<TimeSpan>| Duration::from_nanos(v.unwrap_or_default().Duration.max(0) as u64 * 100);
            m.length = span(t.EndTime()).saturating_sub(span(t.StartTime()));
            m.position = span(t.Position());
            // The report may be old: count from when the program made it.
            let age = t.LastUpdatedTime().ok().and_then(|u| age_of(u.UniversalTime)).unwrap_or_default();
            m.read_at = Instant::now().checked_sub(age);
        }
        // The cover often arrives after the title, so it is read again until there is one.
        let song = format!("{}|{}|{}", m.source, m.title, m.artist);
        let old = STATE.lock().unwrap().as_ref().and_then(|o| o.art.clone());
        if art.0 != song || old.is_none() {
            m.art = p.Thumbnail().and_then(|t| cover(&t)).ok();
            if m.art.is_some() || art.0 != song {
                art.1 += 1;
            }
            art.0 = song;
        } else {
            m.art = old;
        }
        m.art_revision = art.1;
        Some(m)
    });
    *STATE.lock().unwrap() = media;
}

/// Time since a moment given in 100 ns units from 1601. Nonsense (players that never set it) is ignored.
fn age_of(universal: i64) -> Option<Duration> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() as i64 / 100;
    let age = now + 116_444_736_000_000_000 - universal;
    (0..36_000_000_000 * 12).contains(&age).then(|| Duration::from_nanos(age as u64 * 100))
}

/// A picture reduced to at most `side` px on its longest side.
pub(crate) fn picture(stream: &IRandomAccessStream, side: u32) -> Result<Pixels> {
    unsafe {
        let stream: IStream = CreateStreamOverRandomAccessStream(stream)?;
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let frame =
            wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let k = (side as f32 / w.max(h).max(1) as f32).min(1.0);
        let (w, h) = (((w as f32 * k) as u32).max(1), ((h as f32 * k) as u32).max(1));
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
        let conv = wic.CreateFormatConverter()?;
        let fmt = &GUID_WICPixelFormat32bppPBGRA;
        conv.Initialize(&scaler, fmt, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let mut data = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut data)?;
        Ok(Pixels { width: w, height: h, data })
    }
}

/// Album cover, cropped to a square.
fn cover(reference: &IRandomAccessStreamReference) -> Result<Pixels> {
    const SIDE: u32 = 420;
    unsafe {
        let stream: IStream = CreateStreamOverRandomAccessStream(&reference.OpenReadAsync()?.join()?)?;
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let frame =
            wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let k = SIDE as f32 / w.min(h).max(1) as f32;
        let (sw, sh) = (((w as f32 * k) as u32).max(SIDE), ((h as f32 * k) as u32).max(SIDE));
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&frame, sw, sh, WICBitmapInterpolationModeFant)?;
        let conv = wic.CreateFormatConverter()?;
        let fmt = &GUID_WICPixelFormat32bppPBGRA;
        conv.Initialize(&scaler, fmt, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        let part = WICRect {
            X: ((sw - SIDE) / 2) as i32,
            Y: ((sh - SIDE) / 2) as i32,
            Width: SIDE as i32,
            Height: SIDE as i32,
        };
        let mut data = vec![0u8; (SIDE * SIDE * 4) as usize];
        conv.CopyPixels(&part, SIDE * 4, &mut data)?;
        Ok(Pixels { width: SIDE, height: SIDE, data })
    }
}

pub fn command(c: Command) {
    let Some(s) = SESSION.lock().unwrap().clone() else { return };
    std::thread::spawn(move || {
        let done = match c {
            Command::Toggle => s.TryTogglePlayPauseAsync(),
            Command::Previous => s.TrySkipPreviousAsync(),
            Command::Next => s.TrySkipNextAsync(),
            Command::Seek(to) => s.TryChangePlaybackPositionAsync(to.as_nanos() as i64 / 100),
            Command::Shuffle(on) => s.TryChangeShuffleActiveAsync(on),
            Command::Repeat(r) => s.TryChangeAutoRepeatModeAsync(match r {
                Repeat::Off => MediaPlaybackAutoRepeatMode::None,
                Repeat::List => MediaPlaybackAutoRepeatMode::List,
                Repeat::Track => MediaPlaybackAutoRepeatMode::Track,
            }),
        };
        if let Err(e) = done.and_then(|a| a.join()) {
            cornisa_config::note!("cornisa: the player did not answer: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_advances_only_while_playing() {
        let m = Media {
            playing: true,
            length: Duration::from_secs(200),
            position: Duration::from_secs(10),
            read_at: Instant::now().checked_sub(Duration::from_secs(5)),
            ..Media::default()
        };
        assert_eq!(m.position().as_secs(), 15);
        assert_eq!(Media { playing: false, ..m.clone() }.position().as_secs(), 10);
        assert_eq!(Media { position: Duration::from_secs(198), ..m }.position().as_secs(), 200);
    }
}
