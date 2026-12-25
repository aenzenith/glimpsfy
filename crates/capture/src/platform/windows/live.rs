//! A window's own live stream on Windows, for live pins and the area watch: a
//! Windows.Graphics.Capture session of the window on a thread of its own, of which only the asked
//! part is read back from the graphics card.
//!
//! There is no way around the session here: GDI reads the screen, where a covering window would
//! take the source's place, so a session that cannot be made ends the stream instead.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Graphics::Capture::Direct3D11CaptureFrame;
use windows::Win32::Foundation::HWND;

use super::sys::{self, Apartment, DpiScope};
use super::wgc::{self, Wake};
use super::{monitors, window_list};
use crate::display::{Display, WindowId};
use crate::error::{CaptureError, Result};
use crate::frame::{ColorInfo, Frame, PixelFormat};
use crate::geometry::{LogicalSize, PhysicalRect, PhysicalSize, ScaleFactor};
use crate::live::{part_in, LiveConfig, LiveFrame, LiveSignal, LiveSink, LiveStream, WindowPresence};
use crate::platform::windows_convert::{self as convert, Pacer};

const START_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the thread sleeps at most while no frame waits.
const IDLE_WAIT: Duration = Duration::from_millis(250);
const ALIVE_CHECK: Duration = Duration::from_secs(1);
/// The frame being read, the one waiting for its slot, and a spare.
const POOL_BUFFERS: i32 = 3;

/// How `window` stands on the desktop now.
pub(super) fn presence(window: WindowId) -> Result<Option<WindowPresence>> {
    let _dpi = DpiScope::per_monitor();
    let handle = sys::hwnd(window);
    if !window_list::exists(handle) {
        return Ok(None);
    }
    let minimised = window_list::is_minimised(handle);
    let displays: Vec<Display> = monitors::layout()?.into_iter().map(|monitor| monitor.display).collect();
    let bounds = window_list::visible_frame(handle)
        .and_then(sys::physical)
        .and_then(|rect| crate::desktop::physical_to_logical_rect(&displays, rect))
        .unwrap_or_default();
    Ok(Some(WindowPresence {
        pid: window_list::owner(handle),
        bounds,
        on_screen: !minimised && window_list::is_drawn(handle),
        minimised: Some(minimised),
    }))
}

/// Pixels per point of the display that shows most of the window. Read for every frame, because
/// the window may have moved to a display with another scale.
fn scale_of(handle: HWND) -> f64 {
    let Ok(monitors) = monitors::layout() else { return 1.0 };
    let displays: Vec<Display> = monitors.into_iter().map(|monitor| monitor.display).collect();
    window_list::visible_frame(handle)
        .and_then(sys::physical)
        .and_then(|rect| crate::desktop::display_of_physical_rect(&displays, rect).map(|d| d.scale.0))
        .filter(|scale| *scale > 0.0)
        .unwrap_or(1.0)
}

struct Shared {
    config: LiveConfig,
    sink: Arc<dyn LiveSink>,
    stop: AtomicBool,
    wake: Arc<Wake>,
}

type Ready = Option<mpsc::SyncSender<Result<()>>>;

struct WindowsLive {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

pub(super) fn open(config: LiveConfig, sink: Arc<dyn LiveSink>) -> Result<Box<dyn LiveStream>> {
    if !window_list::exists(sys::hwnd(config.window)) {
        return Err(CaptureError::WindowNotFound(config.window));
    }
    let shared = Shared { config, sink, stop: AtomicBool::new(false), wake: Arc::new(Wake::default()) };
    Ok(Box::new(WindowsLive { shared: Arc::new(shared), thread: None }))
}

impl LiveStream for WindowsLive {
    fn start(&mut self) -> Result<()> {
        if self.thread.is_some() {
            return Ok(());
        }
        let shared = self.shared.clone();
        let (tx, rx) = mpsc::sync_channel::<Result<()>>(1);
        let thread = std::thread::Builder::new()
            .name("glimpsfy-live".into())
            .spawn(move || {
                let _dpi = DpiScope::per_monitor();
                // Declared before every COM object of this thread, so it is dropped after them.
                let _apartment = Apartment::enter();
                let mut ready: Ready = Some(tx);
                if let Err(error) = run(&shared, &mut ready) {
                    match ready.take() {
                        Some(ready) => drop(ready.send(Err(error))),
                        None if !shared.stop.load(Ordering::SeqCst) => shared.sink.failed(error),
                        None => {}
                    }
                }
            })
            .map_err(|error| CaptureError::Backend(format!("could not start the live thread: {error}")))?;
        self.thread = Some(thread);
        match rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => {
                self.stop();
                Err(error)
            }
            Err(_) => {
                // Stuck inside the system: told to stop and left behind, as a join would hang too.
                self.shared.stop.store(true, Ordering::SeqCst);
                self.shared.wake.poke();
                self.thread = None;
                Err(CaptureError::Timeout(START_TIMEOUT.as_millis() as u64))
            }
        }
    }

    fn stop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.shared.wake.poke();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for WindowsLive {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Delivers the window's frames until the stream stops. An error is why it ended by itself.
fn run(shared: &Shared, ready: &mut Ready) -> Result<()> {
    let window = shared.config.window;
    let handle = sys::hwnd(window);
    if !wgc::supported() {
        return Err(CaptureError::NotImplemented("a live view of a window on this Windows"));
    }
    let device = wgc::Device::create()?;
    let item = wgc::Item::Window(handle.0 as isize);
    let mut session = wgc::Session::start(&device, item, false, POOL_BUFFERS, shared.wake.clone())?;
    if let Some(ready) = ready.take() {
        let _ = ready.send(Ok(()));
    }
    let mut pacer = Pacer::new(shared.config.fps);
    let mut waiting: Option<Direct3D11CaptureFrame> = None;
    let mut checked = Instant::now();
    loop {
        let limit = match (&waiting, pacer.due()) {
            (Some(_), Some(due)) => Duration::from_nanos(due.saturating_sub(sys::host_now().0)).min(IDLE_WAIT),
            _ => IDLE_WAIT,
        };
        let woken = shared.wake.wait(limit);
        if shared.stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        if woken.closed {
            return Err(CaptureError::WindowNotFound(window));
        }
        if checked.elapsed() >= ALIVE_CHECK {
            checked = Instant::now();
            if !window_list::exists(handle) {
                return Err(CaptureError::WindowNotFound(window));
            }
            if session.device_lost() {
                return Err(CaptureError::Backend("the graphics device was removed".into()));
            }
            // A session says nothing while the window is unchanged; the window list says the rest.
            if waiting.is_none() {
                shared.sink.signal(LiveSignal::Idle);
            }
        }
        while let Some(frame) = session.next_frame()? {
            if let Some(older) = waiting.replace(frame) {
                let _ = older.Close();
            }
        }
        let Some(frame) = waiting.as_ref() else { continue };
        let timestamp = match frame.SystemRelativeTime() {
            Ok(time) if time.Duration > 0 => sys::host_time_of(time.Duration),
            _ => sys::host_now().0,
        };
        if !pacer.accept(timestamp, sys::host_now().0) {
            continue;
        }
        let result = match frame.ContentSize() {
            Ok(content) if content.Width > 0 && content.Height > 0 => {
                let size = PhysicalSize::new(content.Width as u32, content.Height as u32);
                let scale = scale_of(handle);
                let points =
                    LogicalSize { width: f64::from(size.width) / scale, height: f64::from(size.height) / scale };
                match part_in(shared.config.part, points, PhysicalRect::new(0, 0, size.width, size.height)) {
                    None => {
                        shared.sink.signal(LiveSignal::Outside(points));
                        Ok(None)
                    }
                    Some((crop, shown)) => session
                        .read(frame, Some(crop), |pixels, stride, available| {
                            // Frames that arrive before the pool grew with the window hold less
                            // than the crop; the next one, from the grown pool, is whole.
                            (available == crop.size())
                                .then(|| convert::stream_pixels(pixels, stride, available, available, available, true))
                        })
                        .map(|data| data.map(|data| (data, crop, shown, points, scale))),
                }
                .map(|read| (read, content))
            }
            _ => {
                shared.sink.signal(LiveSignal::Blank);
                Err(CaptureError::Backend("a frame without a size".into()))
            }
        };
        if let Some(frame) = waiting.take() {
            let _ = frame.Close();
        }
        match result {
            Ok((read, content)) => {
                session.fit_pool(content);
                if let Some((data, crop, shown, window, scale)) = read {
                    let row = crop.width as usize * 4;
                    let frame =
                        Frame::new(crop.size(), row, PixelFormat::Bgra8, ColorInfo::srgb(), ScaleFactor(scale), data)?;
                    shared.sink.frame(LiveFrame { frame, window, shown });
                }
            }
            // One frame that cannot be read says so and is passed over; a lost device or a closed
            // window ends the stream above.
            Err(_) => shared.sink.signal(LiveSignal::Blank),
        }
    }
}
