//! What must not go wrong silently: a watch that looks at a locked screen, one that goes on
//! looking after it was stopped, and a picture between two looks that is kept anywhere.

use std::sync::atomic::AtomicUsize;
use std::sync::Weak;
use std::thread::JoinHandle;

use glimpsfy_capture::{
    CaptureBackend, CaptureError, CaptureOptions, CaptureStream, ColorInfo, ColorSpace, Display, PermissionState,
    PhysicalSize, PixelFormat, ScaleFactor, StreamConfig, StreamSink, WindowCaptureOptions, WindowId, WindowInfo,
    WindowListOptions,
};
use glimpsfy_ocr::{BlockKind, EngineId, OcrLine, OcrResult};

use super::*;
use crate::live::played::{until, Played, SOURCE};

type Result<T> = std::result::Result<T, CaptureError>;

const DISPLAY: LogicalRect = LogicalRect { x: 0.0, y: 0.0, width: 200.0, height: 100.0 };

/// A display that shows another grey in every capture, and counts them.
#[derive(Default)]
struct Screen {
    taken: AtomicUsize,
}

impl CaptureBackend for Screen {
    fn displays(&self) -> Result<Vec<Display>> {
        Ok(vec![Display {
            id: DisplayId(1),
            name: "Test".into(),
            frame: DISPLAY,
            scale: ScaleFactor(1.0),
            pixel_size: PhysicalSize::new(200, 100),
            is_primary: true,
            is_builtin: true,
            color_space: ColorSpace::Srgb,
            refresh_rate: None,
        }])
    }
    fn windows(&self, _: WindowListOptions) -> Result<Vec<WindowInfo>> {
        Ok(Vec::new())
    }
    fn capture_displays(&self, _: &[DisplayId], _: &CaptureOptions) -> Result<Vec<(DisplayId, Frame)>> {
        let grey = self.taken.fetch_add(1, Ordering::SeqCst) as u8 * 40;
        let frame = Frame {
            size: PhysicalSize::new(200, 100),
            bytes_per_row: 200 * 4,
            format: PixelFormat::Bgra8,
            color: ColorInfo::srgb(),
            scale: ScaleFactor(1.0),
            data: [grey, grey, grey, 255].repeat(200 * 100),
        };
        Ok(vec![(DisplayId(1), frame)])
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
        Err(CaptureError::NotImplemented("streams of the test's display"))
    }
}

struct Running {
    stop: Arc<Stop>,
    events: Arc<Mutex<Vec<Event>>>,
    /// Every picture that was read, held by nothing here.
    pictures: Arc<Mutex<Vec<Weak<Frame>>>>,
    thread: JoinHandle<()>,
}

/// Watches for a text that the `found`th reading finds.
fn watch(played: &Played, eyes: Eyes, found: usize) -> Running {
    let stop = Arc::new(Stop::new(&eyes));
    let (events, pictures) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
    let (told, seen) = (events.clone(), pictures.clone());
    let engine = Engine {
        eyes,
        judge: Judge::Text(TextWait::new("Finished").unwrap()),
        around: played.around.clone(),
        read: Box::new(move |frame, _| {
            let mut seen = lock(&seen);
            seen.push(Arc::downgrade(&frame));
            Ok(reading(if seen.len() == found { "Finished" } else { "Working" }))
        }),
        in_front: Box::new(|| false),
        tell: Box::new(move |event| lock(&told).push(event)),
        stop: stop.clone(),
        until: SystemTime::now() + LIMIT,
        pace: [Duration::from_millis(20); 2],
    };
    Running { stop, events, pictures, thread: std::thread::spawn(move || engine.run()) }
}

fn reading(text: &str) -> OcrResult {
    let bounds = Bounds { x: 10.0, y: 10.0, width: 60.0, height: 12.0 };
    let line =
        OcrLine { text: text.into(), bounds, confidence: 1.0, words: Vec::new(), block: 0, kind: BlockKind::Prose };
    OcrResult {
        engine: EngineId::Vision,
        text: text.into(),
        lines: vec![line],
        language: None,
        image_size: PhysicalSize::new(100, 50),
    }
}

fn window(played: &Played) -> Eyes {
    Eyes::Window(Arc::new(LiveView::start(played.backend(), played.around.clone(), SOURCE, |_| {}).unwrap()))
}

fn screen(backend: &Arc<Screen>) -> Eyes {
    Eyes::Screen {
        backend: backend.clone(),
        display: DisplayId(1),
        size: DISPLAY,
        rect: LogicalRect::new(20.0, 20.0, 100.0, 50.0),
        clean: false,
    }
}

/// Whether no picture is taken for many looks.
fn still(backend: &Screen) -> bool {
    std::thread::sleep(Duration::from_millis(100));
    let before = backend.taken.load(Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(400));
    backend.taken.load(Ordering::SeqCst) == before
}

#[test]
fn a_locked_screen_is_not_looked_at() {
    let played = Played::new();
    let running = watch(&played, window(&played), usize::MAX);
    until("the window is read", || !lock(&running.pictures).is_empty());
    played.around.locked.store(true, Ordering::SeqCst);
    running.stop.look();
    until("the stream ends", || played.running() == 0);
    let read = lock(&running.pictures).len();
    played.paint(90);
    assert!(played.silent());
    assert_eq!(lock(&running.pictures).len(), read);
    assert!(lock(&running.events).iter().any(|event| matches!(event, Event::Blind(Blind::Locked))));
    // The unlock brings the watch back.
    played.around.locked.store(false, Ordering::SeqCst);
    until("the window is read again", || lock(&running.pictures).len() > read);
    running.stop.stop();
    running.thread.join().unwrap();

    let backend = Arc::new(Screen::default());
    played.around.locked.store(true, Ordering::SeqCst);
    let running = watch(&played, screen(&backend), usize::MAX);
    assert!(still(&backend));
    assert_eq!(backend.taken.load(Ordering::SeqCst), 0);
    played.around.locked.store(false, Ordering::SeqCst);
    until("the screen is looked at", || backend.taken.load(Ordering::SeqCst) > 0);
    played.around.locked.store(true, Ordering::SeqCst);
    assert!(still(&backend));
    running.stop.stop();
    running.thread.join().unwrap();
}

#[test]
fn stopping_the_watch_ends_its_capture() {
    let played = Played::new();
    let running = watch(&played, window(&played), usize::MAX);
    until("the window is read", || !lock(&running.pictures).is_empty());
    running.stop.stop();
    until("the stream ends", || played.running() == 0);
    running.thread.join().unwrap();
    assert!(played.silent());

    let backend = Arc::new(Screen::default());
    let running = watch(&played, screen(&backend), usize::MAX);
    until("the screen is looked at", || backend.taken.load(Ordering::SeqCst) > 2);
    running.stop.stop();
    running.thread.join().unwrap();
    assert!(still(&backend));
    // A watch that was stopped tells of no end, so no notice comes.
    assert!(!lock(&running.events).iter().any(|event| matches!(event, Event::Met { .. } | Event::Ended(_))));

    // One that found its text ends its capture by itself.
    let running = watch(&played, window(&played), 2);
    until("the window is read", || !lock(&running.pictures).is_empty());
    played.paint(200);
    running.thread.join().unwrap();
    until("the stream ends", || played.running() == 0);
    assert!(played.silent());
}

/// The engine has no disk to write to, and what it hands out is the only picture that lives on.
#[test]
fn only_the_picture_of_the_moment_is_kept() {
    let played = Played::new();
    let backend = Arc::new(Screen::default());
    let running = watch(&played, screen(&backend), 4);
    running.thread.join().unwrap();
    let events = lock(&running.events);
    let met: Vec<&Arc<Frame>> = events
        .iter()
        .filter_map(|event| match event {
            Event::Met { frame, .. } => Some(frame),
            _ => None,
        })
        .collect();
    let pictures = lock(&running.pictures);
    assert_eq!((met.len(), pictures.len()), (1, 4));
    let alive: Vec<Arc<Frame>> = pictures.iter().filter_map(Weak::upgrade).collect();
    assert!(alive.len() == 1 && Arc::ptr_eq(&alive[0], met[0]));
}
