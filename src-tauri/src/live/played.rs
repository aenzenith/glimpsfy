//! For the tests of what a live view feeds: a window played by the stage (`stage.rs`), the
//! answers of the system as switches, and a count of the streams that run.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use glimpsfy_capture::{
    CaptureBackend, CaptureError, CaptureOptions, CaptureStream, ColorInfo, Display, DisplayId, Frame, LiveConfig,
    LiveFrame, LiveSignal, LiveSink, LiveStream, LogicalRect, LogicalSize, PermissionState, PhysicalSize, PixelFormat,
    PngEffort, ScaleFactor, StreamConfig, StreamSink, WindowCaptureOptions, WindowId, WindowInfo, WindowListOptions,
    WindowPresence,
};

use super::{LiveSource, Surroundings};
use crate::stage::Stage;

type Result<T> = std::result::Result<T, CaptureError>;

/// A system with no display and no window; the stage lays its own over it.
struct Bare;

impl CaptureBackend for Bare {
    fn displays(&self) -> Result<Vec<Display>> {
        Ok(Vec::new())
    }
    fn windows(&self, _: WindowListOptions) -> Result<Vec<WindowInfo>> {
        Ok(Vec::new())
    }
    fn capture_displays(&self, _: &[DisplayId], _: &CaptureOptions) -> Result<Vec<(DisplayId, Frame)>> {
        Ok(Vec::new())
    }
    fn capture_window(&self, window: WindowId, _: &WindowCaptureOptions) -> Result<Frame> {
        Err(CaptureError::WindowNotFound(window))
    }
    fn permission(&self) -> PermissionState {
        PermissionState::Granted
    }
    fn request_permission(&self) -> PermissionState {
        PermissionState::Granted
    }
    fn open_stream(&self, _: StreamConfig, _: Box<dyn StreamSink>) -> Result<Box<dyn CaptureStream>> {
        Err(CaptureError::NotImplemented("streams of the bare system"))
    }
}

#[derive(Default)]
pub struct Counts {
    /// Streams that run now.
    pub running: AtomicUsize,
    /// Pictures and signals the streams sent since the start.
    pub sent: AtomicUsize,
}

pub struct Played {
    folder: tempfile::TempDir,
    pub counts: Arc<Counts>,
    pub around: Arc<Around>,
}

#[derive(Default)]
pub struct Around {
    pub locked: AtomicBool,
}

impl Surroundings for Around {
    fn locked(&self) -> bool {
        self.locked.load(Ordering::SeqCst)
    }
    fn app_hidden(&self, _: i32) -> bool {
        false
    }
    fn space_changed(&self) -> Option<Instant> {
        None
    }
    fn fps(&self) -> u32 {
        30
    }
}

/// The part of the played window (400 × 300 at the origin) that the tests follow.
pub const SOURCE: LiveSource = LiveSource {
    window: WindowId(7),
    part: LogicalRect { x: 100.0, y: 50.0, width: 200.0, height: 100.0 },
    size: LogicalSize { width: 400.0, height: 300.0 },
};

impl Played {
    pub fn new() -> Played {
        let folder = tempfile::tempdir().unwrap();
        let played = Played { folder, counts: Arc::default(), around: Arc::default() };
        played.paint(40);
        played.window(400.0, None);
        played
    }

    pub fn folder(&self) -> &Path {
        self.folder.path()
    }

    /// Fills the window with a grey. Written aside first, so the stage never reads half a file.
    pub fn paint(&self, grey: u8) {
        let size = PhysicalSize::new(400, 300);
        self.picture(&Frame {
            size,
            bytes_per_row: 400 * 4,
            format: PixelFormat::Bgra8,
            color: ColorInfo::srgb(),
            scale: ScaleFactor(1.0),
            data: [grey, grey, grey, 255].repeat((size.width * size.height) as usize),
        });
    }

    pub fn picture(&self, frame: &Frame) {
        let aside = self.folder().join("aside.png");
        std::fs::write(&aside, frame.encode_png(PngEffort::Fastest).unwrap()).unwrap();
        std::fs::rename(aside, self.folder().join("window.png")).unwrap();
    }

    pub fn window(&self, width: f64, state: Option<&str>) {
        self.stage(serde_json::json!([{ "id": 7, "app": "Terminal", "title": "make", "bounds": [0, 0, width, 300],
            "image": "window.png", "state": state }]));
    }

    pub fn close(&self) {
        self.stage(serde_json::json!([]));
    }

    fn stage(&self, windows: serde_json::Value) {
        let aside = self.folder().join("aside.json");
        std::fs::write(&aside, windows.to_string()).unwrap();
        std::fs::rename(aside, self.folder().join("stage.json")).unwrap();
    }

    pub fn backend(&self) -> Arc<dyn CaptureBackend> {
        Arc::new(Counting {
            stage: Stage::at(self.folder().to_path_buf(), Arc::new(Bare)),
            counts: self.counts.clone(),
        })
    }

    pub fn running(&self) -> usize {
        self.counts.running.load(Ordering::SeqCst)
    }

    /// Whether the streams stay silent for a while, which is many frames at the played rate.
    pub fn silent(&self) -> bool {
        // A frame that was on its way when the stream ended may still arrive.
        std::thread::sleep(Duration::from_millis(100));
        let before = self.counts.sent.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(500));
        self.running() == 0 && self.counts.sent.load(Ordering::SeqCst) == before
    }
}

/// Waits until `done`, or fails.
pub fn until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "never happened: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

struct Counting {
    stage: Stage,
    counts: Arc<Counts>,
}

impl CaptureBackend for Counting {
    fn displays(&self) -> Result<Vec<Display>> {
        self.stage.displays()
    }
    fn windows(&self, options: WindowListOptions) -> Result<Vec<WindowInfo>> {
        self.stage.windows(options)
    }
    fn capture_displays(&self, ids: &[DisplayId], options: &CaptureOptions) -> Result<Vec<(DisplayId, Frame)>> {
        self.stage.capture_displays(ids, options)
    }
    fn capture_window(&self, window: WindowId, options: &WindowCaptureOptions) -> Result<Frame> {
        self.stage.capture_window(window, options)
    }
    fn permission(&self) -> PermissionState {
        PermissionState::Granted
    }
    fn request_permission(&self) -> PermissionState {
        PermissionState::Granted
    }
    fn open_stream(&self, config: StreamConfig, sink: Box<dyn StreamSink>) -> Result<Box<dyn CaptureStream>> {
        self.stage.open_stream(config, sink)
    }
    fn open_live(&self, config: LiveConfig, sink: Arc<dyn LiveSink>) -> Result<Box<dyn LiveStream>> {
        let sink = Arc::new(CountingSink { sink, counts: self.counts.clone() });
        let stream = self.stage.open_live(config, sink)?;
        Ok(Box::new(CountingStream { stream, counts: self.counts.clone(), started: false }))
    }
    fn window_presence(&self, window: WindowId) -> Result<Option<WindowPresence>> {
        self.stage.window_presence(window)
    }
}

struct CountingSink {
    sink: Arc<dyn LiveSink>,
    counts: Arc<Counts>,
}

impl LiveSink for CountingSink {
    fn frame(&self, frame: LiveFrame) {
        self.counts.sent.fetch_add(1, Ordering::SeqCst);
        self.sink.frame(frame);
    }
    fn signal(&self, signal: LiveSignal) {
        self.counts.sent.fetch_add(1, Ordering::SeqCst);
        self.sink.signal(signal);
    }
    fn failed(&self, error: CaptureError) {
        self.sink.failed(error);
    }
}

struct CountingStream {
    stream: Box<dyn LiveStream>,
    counts: Arc<Counts>,
    started: bool,
}

impl LiveStream for CountingStream {
    fn start(&mut self) -> Result<()> {
        self.stream.start()?;
        self.started = true;
        self.counts.running.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn stop(&mut self) {
        self.stream.stop();
        if std::mem::take(&mut self.started) {
            self.counts.running.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Drop for CountingStream {
    fn drop(&mut self) {
        self.stop();
    }
}
