//! The dev-only stage: a capture backend that reads its windows from a folder, so the flows that
//! need the screen recording permission run in a scripted dev app without it. Debug builds compile
//! it; it takes the place of the system's backend only when `GLIMPSFY_STAGE=<folder>` is set.
//!
//! `<folder>/stage.json` lists the windows, the frontmost first:
//! `[{"id": 9001, "app": "Northwind", "title": "Keys", "bounds": [200, 200, 700, 480], "image": "keys.png"}]`.
//! It is read again for every call, so a script moves, covers, changes or closes a window by
//! writing it. The displays are the real ones, over a grey desktop.
//!
//! A window's `"state"` plays what a live view has to notice (`live.rs`): `"minimised"` and
//! `"away"` (another Space) take it off the screen, `"blank"` and `"suspended"` make its stream
//! send frames without a picture, `"broken"` ends its stream with an error, and `"denied"` takes
//! the permission away. A window that left the list is closed.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use glimpsfy_capture::{
    CaptureBackend, CaptureError, CaptureOptions, CaptureStream, ColorInfo, Display, DisplayId, Frame, LiveConfig,
    LiveFrame, LiveSignal, LiveSink, LiveStream, LogicalRect, PermissionState, PhysicalSize, PixelFormat, StreamConfig,
    StreamPixelFormat, StreamSink, StreamTarget, VideoBuffer, VideoFrame, WindowCaptureOptions, WindowId, WindowInfo,
    WindowListOptions, WindowPresence,
};
use serde::Deserialize;

type Result<T> = std::result::Result<T, CaptureError>;

#[derive(Clone, Debug, Deserialize)]
struct StageWindow {
    id: u32,
    app: String,
    title: Option<String>,
    /// x, y, width and height in global points.
    bounds: [f64; 4],
    image: PathBuf,
    #[serde(default)]
    state: Option<WindowState>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum WindowState {
    Minimised,
    Away,
    Blank,
    Suspended,
    Broken,
    Denied,
}

impl StageWindow {
    fn rect(&self) -> LogicalRect {
        let [x, y, w, h] = self.bounds;
        LogicalRect::new(x, y, w, h)
    }

    fn off_screen(&self) -> bool {
        matches!(self.state, Some(WindowState::Minimised | WindowState::Away))
    }
}

pub struct Stage {
    folder: PathBuf,
    system: Arc<dyn CaptureBackend>,
}

/// The stage of `GLIMPSFY_STAGE`, or `system` as it is.
pub fn wrap(system: Arc<dyn CaptureBackend>) -> Arc<dyn CaptureBackend> {
    match std::env::var_os("GLIMPSFY_STAGE") {
        Some(folder) if !folder.is_empty() => Arc::new(Stage { folder: folder.into(), system }),
        _ => system,
    }
}

impl Stage {
    #[cfg(test)]
    pub fn at(folder: PathBuf, system: Arc<dyn CaptureBackend>) -> Stage {
        Stage { folder, system }
    }

    fn list(&self) -> Result<Vec<StageWindow>> {
        let text = std::fs::read_to_string(self.folder.join("stage.json"))
            .map_err(|e| CaptureError::Backend(format!("stage.json: {e}")))?;
        serde_json::from_str(&text).map_err(|e| CaptureError::Backend(format!("stage.json: {e}")))
    }

    fn scale_at(&self, rect: LogicalRect) -> f64 {
        let displays = self.system.displays().unwrap_or_default();
        displays.iter().find(|d| d.frame.intersection(&rect).is_some()).map_or(1.0, |d| d.scale.0)
    }

    /// A window's picture at `scale`, nearest neighbour: a stage needs sharp text, not smooth.
    fn window(&self, window: &StageWindow, scale: f64) -> Result<Frame> {
        let image = glimpsfy_ocr::load_image(&self.folder.join(&window.image))
            .map_err(|e| CaptureError::Backend(e.to_string()))?;
        let (w, h) = ((window.bounds[2] * scale).round() as u32, (window.bounds[3] * scale).round() as u32);
        let rgba = image.to_rgba();
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let sy = (u64::from(y) * u64::from(image.size.height) / u64::from(h)) as usize;
            for x in 0..w {
                let sx = (u64::from(x) * u64::from(image.size.width) / u64::from(w)) as usize;
                let at = (sy * image.size.width as usize + sx) * 4;
                data.extend_from_slice(&[rgba[at + 2], rgba[at + 1], rgba[at], 255]);
            }
        }
        Ok(bgra(w, h, scale, data))
    }

    fn display(&self, display: &Display) -> Result<Frame> {
        let scale = display.scale.0;
        let (w, h) = (display.pixel_size.width, display.pixel_size.height);
        let mut screen = bgra(w, h, scale, [96, 88, 84, 255].repeat((w * h) as usize));
        for window in self.list()?.iter().rev().filter(|w| !w.off_screen()) {
            let picture = self.window(window, scale)?;
            let at = window.rect().relative_to(display.frame.origin());
            let (left, top) = ((at.x * scale).round() as i64, (at.y * scale).round() as i64);
            for y in 0..i64::from(picture.size.height) {
                let to = top + y;
                if to < 0 || to >= i64::from(h) {
                    continue;
                }
                let from = (-left).max(0);
                let until = i64::from(picture.size.width).min(i64::from(w) - left);
                if from >= until {
                    continue;
                }
                let src = (y as usize) * picture.bytes_per_row;
                let dst = (to as usize) * screen.bytes_per_row;
                let row = &picture.data[src + from as usize * 4..src + until as usize * 4];
                let start = dst + (left + from) as usize * 4;
                screen.data[start..start + row.len()].copy_from_slice(row);
            }
        }
        Ok(screen)
    }
}

fn bgra(width: u32, height: u32, scale: f64, data: Vec<u8>) -> Frame {
    Frame {
        size: PhysicalSize::new(width, height),
        bytes_per_row: width as usize * 4,
        format: PixelFormat::Bgra8,
        color: ColorInfo::srgb(),
        scale: glimpsfy_capture::ScaleFactor(scale),
        data,
    }
}

impl CaptureBackend for Stage {
    fn displays(&self) -> Result<Vec<Display>> {
        self.system.displays()
    }

    fn windows(&self, _options: WindowListOptions) -> Result<Vec<WindowInfo>> {
        let list = self.list()?.into_iter().filter(|w| !w.off_screen()).enumerate();
        Ok(list
            .map(|(i, w)| WindowInfo {
                id: WindowId(w.id),
                title: w.title.clone(),
                app_name: w.app.clone(),
                bundle_id: Some(format!("test.stage.{}", w.app.to_lowercase())),
                pid: 1,
                bounds: w.rect(),
                layer: 0,
                z_index: i as u32,
                alpha: 1.0,
                is_on_screen: true,
                corner_radius: None,
                capture_blocked: false,
            })
            .collect())
    }

    fn capture_displays(&self, displays: &[DisplayId], _options: &CaptureOptions) -> Result<Vec<(DisplayId, Frame)>> {
        let known = self.system.displays()?;
        displays
            .iter()
            .map(|id| {
                let display = known.iter().find(|d| d.id == *id).ok_or(CaptureError::DisplayNotFound(*id))?;
                Ok((*id, self.display(display)?))
            })
            .collect()
    }

    fn capture_window(&self, window: WindowId, _options: &WindowCaptureOptions) -> Result<Frame> {
        let list = self.list()?;
        let found = list.iter().find(|w| w.id == window.0).ok_or(CaptureError::WindowNotFound(window))?;
        self.window(found, self.scale_at(found.rect()))
    }

    fn permission(&self) -> PermissionState {
        PermissionState::Granted
    }

    fn request_permission(&self) -> PermissionState {
        PermissionState::Granted
    }

    fn open_stream(&self, config: StreamConfig, sink: Box<dyn StreamSink>) -> Result<Box<dyn CaptureStream>> {
        let stage = Stage { folder: self.folder.clone(), system: self.system.clone() };
        Ok(Box::new(StageStream {
            stage: Arc::new(stage),
            config: Arc::new(Mutex::new(config)),
            sink: Arc::from(sink),
            running: Arc::new(AtomicBool::new(false)),
        }))
    }

    fn open_live(&self, config: LiveConfig, sink: Arc<dyn LiveSink>) -> Result<Box<dyn LiveStream>> {
        let stage = Arc::new(Stage { folder: self.folder.clone(), system: self.system.clone() });
        Ok(Box::new(StageLive { stage, config, sink, running: Arc::new(AtomicBool::new(false)) }))
    }

    fn window_presence(&self, window: WindowId) -> Result<Option<WindowPresence>> {
        Ok(self.list()?.iter().find(|w| w.id == window.0).map(|w| WindowPresence {
            pid: 1,
            bounds: w.rect(),
            on_screen: !w.off_screen(),
            minimised: w.off_screen().then_some(w.state == Some(WindowState::Minimised)),
        }))
    }
}

/// The stage's stream of a window: a frame when the picture changed, and the signals of the
/// window's `state`.
struct StageLive {
    stage: Arc<Stage>,
    config: LiveConfig,
    sink: Arc<dyn LiveSink>,
    running: Arc<AtomicBool>,
}

impl Stage {
    /// What a live stream of `config` sends now; `None` when nothing changed since `last`.
    fn live(&self, config: &LiveConfig, last: &mut Vec<u8>, sink: &dyn LiveSink) -> Result<()> {
        let list = self.list()?;
        let window = list.iter().find(|w| w.id == config.window.0);
        let window = window.ok_or(CaptureError::WindowNotFound(config.window))?;
        match window.state {
            Some(WindowState::Minimised | WindowState::Away) => return Ok(()),
            Some(WindowState::Blank) => sink.signal(LiveSignal::Blank),
            Some(WindowState::Suspended) => sink.signal(LiveSignal::Suspended),
            Some(WindowState::Broken) => return Err(CaptureError::Backend("the stage broke the stream".into())),
            Some(WindowState::Denied) => return Err(CaptureError::PermissionDenied),
            None => {
                let whole = self.window(window, self.scale_at(window.rect()))?;
                let size = window.rect().size();
                let content = glimpsfy_capture::PhysicalRect::new(0, 0, whole.size.width, whole.size.height);
                match glimpsfy_capture::live::part_in(config.part, size, content) {
                    None => sink.signal(LiveSignal::Outside(size)),
                    Some((pixels, shown)) => {
                        let frame = whole.crop(pixels)?;
                        if *last == frame.data {
                            sink.signal(LiveSignal::Idle);
                        } else {
                            *last = frame.data.clone();
                            sink.frame(LiveFrame { frame, window: size, shown });
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

impl LiveStream for StageLive {
    fn start(&mut self) -> Result<()> {
        if self.running.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let (stage, config, sink, running) = (self.stage.clone(), self.config, self.sink.clone(), self.running.clone());
        thread::spawn(move || {
            let mut last = Vec::new();
            while running.load(Ordering::SeqCst) {
                if let Err(error) = stage.live(&config, &mut last, &*sink) {
                    running.store(false, Ordering::SeqCst);
                    return sink.failed(error);
                }
                thread::sleep(Duration::from_millis(1000 / u64::from(config.fps.clamp(1, 60))));
            }
        });
        Ok(())
    }

    fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
    }
}

impl Drop for StageLive {
    fn drop(&mut self) {
        self.stop();
    }
}

struct StageStream {
    stage: Arc<Stage>,
    config: Arc<Mutex<StreamConfig>>,
    sink: Arc<dyn StreamSink>,
    running: Arc<AtomicBool>,
}

impl Stage {
    fn target(&self, target: &StreamTarget) -> Result<Frame> {
        match target {
            StreamTarget::Window { window } => self.capture_window(*window, &WindowCaptureOptions::default()),
            StreamTarget::Display { display } => self.capture_display(*display, &CaptureOptions::default()),
            StreamTarget::Area { display, rect } => {
                let found = self.displays()?.into_iter().find(|d| d.id == *display);
                let found = found.ok_or(CaptureError::DisplayNotFound(*display))?;
                let frame = self.display(&found)?;
                let crop = glimpsfy_capture::selection_to_frame(*rect, found.frame.size(), frame.size)
                    .ok_or_else(|| CaptureError::InvalidArgument("the area is empty".into()))?;
                frame.crop(crop)
            }
        }
    }
}

impl CaptureStream for StageStream {
    fn start(&mut self) -> Result<()> {
        if self.running.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let (stage, config, sink, running) =
            (self.stage.clone(), self.config.clone(), self.sink.clone(), self.running.clone());
        thread::spawn(move || {
            let mut last: Option<Vec<u8>> = None;
            while running.load(Ordering::SeqCst) {
                let now = config.lock().unwrap_or_else(|p| p.into_inner()).clone();
                match stage.target(&now.target) {
                    // As the system's stream does, a picture that did not change sends nothing.
                    Ok(frame) if last.as_ref() != Some(&frame.data) => {
                        last = Some(frame.data.clone());
                        sink.video(VideoFrame {
                            timestamp: glimpsfy_capture::host_now(),
                            size: frame.size,
                            format: StreamPixelFormat::Bgra,
                            color_space: frame.color.space,
                            buffer: VideoBuffer::Cpu(Arc::new(frame)),
                        });
                    }
                    Ok(_) => {}
                    Err(error) => {
                        running.store(false, Ordering::SeqCst);
                        sink.stopped(Some(error));
                        return;
                    }
                }
                thread::sleep(Duration::from_millis(1000 / u64::from(now.fps.clamp(1, 60))));
            }
            sink.stopped(None);
        });
        Ok(())
    }

    fn stop(&mut self) -> Result<()> {
        self.running.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn update(&mut self, config: StreamConfig) -> Result<()> {
        *self.config.lock().unwrap_or_else(|p| p.into_inner()) = config;
        Ok(())
    }
}

impl Drop for StageStream {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
    }
}
