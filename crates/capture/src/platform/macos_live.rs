//! A window's own stream on macOS: an `SCStream` with a desktop-independent-window filter, for
//! live pins and the area watch.
//!
//! - The filter names the window and no display, so the stream goes on while other windows cover
//!   the window, while it moves, and on another display.
//! - Every sample says where the window lies in the surface (`contentRect`, `contentScale`,
//!   `scaleFactor`). A resized window is first drawn scaled into the old surface; the part is cut
//!   from there all the same, and the stream is asked for a surface of the new size.
//! - Only the part's rows are copied out of the pixel buffer, which is then released, so a stream
//!   holds no more than its small frame.
//! - A sample without a new picture carries a status, which is handed on: an idle window is not
//!   the same as one the system stopped drawing.
//! - The stream never asks for the screen recording permission. Without it, it fails.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, sel, AllocAnyThread, ClassType, DefinedClass};
use objc2_core_foundation::{CFRetained, CFString, CGRect, CGSize};
use objc2_core_graphics::{
    kCGColorSpaceSRGB, kCGWindowBounds, kCGWindowIsOnscreen, kCGWindowNumber, kCGWindowOwnerPID,
    CGPreflightScreenCaptureAccess, CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    kCVPixelFormatType_32BGRA, CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSNumber, NSObject, NSString};
use objc2_screen_capture_kit::{
    SCCaptureResolutionType, SCContentFilter, SCFrameStatus, SCStream, SCStreamConfiguration, SCStreamDelegate,
    SCStreamFrameInfoContentRect, SCStreamFrameInfoContentScale, SCStreamFrameInfoScaleFactor, SCStreamOutput,
    SCStreamOutputType,
};

use super::macos::{number, rect, windows_by_id};
use super::macos_stream::{fetch_content, frame_status, sc_error, wait_for, Shared};
use crate::display::WindowId;
use crate::error::{CaptureError, Result};
use crate::frame::{ColorInfo, Frame, PixelFormat};
use crate::geometry::{LogicalRect, LogicalSize, PhysicalRect, PhysicalSize, ScaleFactor};
use crate::live::{part_in, LiveConfig, LiveFrame, LiveSignal, LiveSink, LiveStream, WindowPresence};

/// How the window stands on the desktop now, from the window list, which needs no permission.
pub(super) fn presence(window: WindowId) -> Option<WindowPresence> {
    let list = CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, window.0)?;
    // SAFETY: a CFArray of CFDictionary is toll-free bridged to NSArray of NSDictionary.
    let list: &NSArray<NSDictionary<NSString, AnyObject>> = unsafe { &*(CFRetained::as_ptr(&list).as_ptr().cast()) };
    // SAFETY: the keys are Core Graphics' constant strings.
    unsafe {
        let dict = list.iter().find(|d| number(d, kCGWindowNumber).is_some_and(|n| n.as_u32() == window.0))?;
        let bounds = rect(&dict, kCGWindowBounds)?;
        Some(WindowPresence {
            pid: number(&dict, kCGWindowOwnerPID).map(|n| n.as_i32()).unwrap_or(0),
            bounds: LogicalRect::new(bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height),
            on_screen: number(&dict, kCGWindowIsOnscreen).is_some_and(|n| n.as_bool()),
            minimised: None,
        })
    }
}

struct LiveIvars {
    sink: Arc<dyn LiveSink>,
    config: LiveConfig,
    /// The surface size last asked for, so a resize asks once.
    asked: Mutex<PhysicalSize>,
    /// Set by whichever comes first, the stop or a failure. Nothing reaches the sink after it.
    ended: Arc<AtomicBool>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and `LiveOutput` has no `Drop`. The ivars
    // are `Send + Sync`, as ScreenCaptureKit calls this object on its own queue.
    #[unsafe(super(NSObject))]
    #[name = "GlimpsfyLiveStreamOutput"]
    #[ivars = LiveIvars]
    struct LiveOutput;

    unsafe impl NSObjectProtocol for LiveOutput {}

    unsafe impl SCStreamOutput for LiveOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(&self, stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind == SCStreamOutputType::Screen && !self.ivars().ended.load(Ordering::SeqCst) {
                deliver(self.ivars(), stream, sample);
            }
        }
    }

    unsafe impl SCStreamDelegate for LiveOutput {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, error: &NSError) {
            if !self.ivars().ended.swap(true, Ordering::SeqCst) {
                self.ivars().sink.failed(sc_error(Some(error)));
            }
        }
    }
);

impl LiveOutput {
    fn new(ivars: LiveIvars) -> Retained<LiveOutput> {
        let this = LiveOutput::alloc().set_ivars(ivars);
        // SAFETY: NSObject's `init` on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

/// Where the window lies in a delivered surface.
struct Content {
    /// The window's pixels in the surface.
    pixels: PhysicalRect,
    /// The window's size in points.
    window: LogicalSize,
    /// The surface size that holds the window at its own pixels.
    natural: PhysicalSize,
}

/// Reads a sample's content rectangle against the surface it came in. `contentRect` is in points
/// of the surface; a value that would not fit there is read as pixels, and a sample without one
/// is taken to be the whole window.
fn content(rect: Option<CGRect>, shrunk: f64, factor: f64, surface: PhysicalSize) -> Content {
    let factor = if factor.is_finite() && factor > 0.0 { factor } else { 1.0 };
    let shrunk = if shrunk.is_finite() && shrunk > 0.0 { shrunk } else { 1.0 };
    let (sw, sh) = (f64::from(surface.width), f64::from(surface.height));
    let rect = rect.filter(|r| r.size.width >= 1.0 && r.size.height >= 1.0);
    let to_pixels = match rect {
        Some(r)
            if (r.origin.x + r.size.width) * factor <= sw + 2.0
                && (r.origin.y + r.size.height) * factor <= sh + 2.0 =>
        {
            factor
        }
        _ => 1.0,
    };
    let (x, y, w, h) = match rect {
        Some(r) => {
            (r.origin.x * to_pixels, r.origin.y * to_pixels, r.size.width * to_pixels, r.size.height * to_pixels)
        }
        None => (0.0, 0.0, sw, sh),
    };
    let left = x.round().clamp(0.0, sw);
    let top = y.round().clamp(0.0, sh);
    let right = (x + w).round().clamp(left, sw);
    let bottom = (y + h).round().clamp(top, sh);
    // At `contentScale` 1 a pixel of the surface is a pixel of the window.
    let (full_w, full_h) = (w / shrunk, h / shrunk);
    Content {
        pixels: PhysicalRect::new(left as i32, top as i32, (right - left) as u32, (bottom - top) as u32),
        window: LogicalSize { width: full_w / factor, height: full_h / factor },
        natural: PhysicalSize::new(full_w.round().max(1.0) as u32, full_h.round().max(1.0) as u32),
    }
}

/// A number and the content rectangle of a sample's attachments.
fn attachments(sample: &CMSampleBuffer) -> (Option<CGRect>, f64, f64) {
    let none = (None, 1.0, 1.0);
    // SAFETY: `sample` is valid for the call; the array is retained.
    let Some(array) = (unsafe { sample.sample_attachments_array(false) }) else { return none };
    // SAFETY: CFArray is toll-free bridged with NSArray, and the array lives while `array` does.
    let array: &NSArray<NSObject> = unsafe { &*(CFRetained::as_ptr(&array).as_ptr() as *const NSArray<NSObject>) };
    let Some(first) = array.firstObject() else { return none };
    if !first.isKindOfClass(NSDictionary::<AnyObject, AnyObject>::class()) {
        return none;
    }
    // SAFETY: checked above to be a dictionary; its keys are strings (the attachment keys).
    let dict: &NSDictionary<NSString, AnyObject> =
        unsafe { &*(Retained::as_ptr(&first) as *const NSDictionary<NSString, AnyObject>) };
    let read = |key: &NSString| {
        dict.objectForKey(key).and_then(|v| v.downcast::<NSNumber>().ok()).map_or(1.0, |n| n.doubleValue())
    };
    // SAFETY: constant strings of ScreenCaptureKit that live for the whole process; an NSString is
    // toll-free bridged with a CFString.
    unsafe {
        let key: &NSString = SCStreamFrameInfoContentRect;
        let bounds = rect(dict, &*(key as *const NSString).cast::<CFString>());
        (bounds, read(SCStreamFrameInfoContentScale), read(SCStreamFrameInfoScaleFactor))
    }
}

fn deliver(ivars: &LiveIvars, stream: &SCStream, sample: &CMSampleBuffer) {
    let signal = match frame_status(sample) {
        None => None,
        Some(status) if status == SCFrameStatus::Complete => None,
        Some(status) if status == SCFrameStatus::Idle => Some(LiveSignal::Idle),
        Some(status) if status == SCFrameStatus::Blank => Some(LiveSignal::Blank),
        // The first sample of a stream; its picture follows.
        Some(status) if status == SCFrameStatus::Started => return,
        Some(_) => Some(LiveSignal::Suspended),
    };
    if let Some(signal) = signal {
        return ivars.sink.signal(signal);
    }
    // SAFETY: `sample` is valid for the duration of the callback; the image buffer is retained.
    let Some(image) = (unsafe { sample.image_buffer() }) else { return ivars.sink.signal(LiveSignal::Blank) };
    let surface = PhysicalSize::new(CVPixelBufferGetWidth(&image) as u32, CVPixelBufferGetHeight(&image) as u32);
    let (rect, shrunk, factor) = attachments(sample);
    let content = content(rect, shrunk, factor, surface);
    follow_size(ivars, stream, content.natural);
    let Some((crop, shown)) = part_in(ivars.config.part, content.window, content.pixels) else {
        return ivars.sink.signal(LiveSignal::Outside(content.window));
    };
    let Some(data) = copy_part(&image, crop) else { return ivars.sink.signal(LiveSignal::Blank) };
    let scale = ScaleFactor(f64::from(crop.width) / shown.width.max(1.0));
    let row = crop.width as usize * 4;
    let Ok(frame) = Frame::new(crop.size(), row, PixelFormat::Bgra8, ColorInfo::srgb(), scale, data) else { return };
    ivars.sink.frame(LiveFrame { frame, window: content.window, shown });
}

/// Asks for a surface of the window's own pixels after a resize, without waiting for the answer:
/// this runs on the queue the answer's frames arrive on.
fn follow_size(ivars: &LiveIvars, stream: &SCStream, natural: PhysicalSize) {
    let mut asked = ivars.asked.lock().unwrap_or_else(|p| p.into_inner());
    let near = |a: u32, b: u32| a.abs_diff(b) <= 1;
    if near(asked.width, natural.width) && near(asked.height, natural.height) {
        return;
    }
    *asked = natural;
    let sc = configuration(natural, ivars.config.fps);
    // SAFETY: a valid configuration; no handler is given.
    unsafe { stream.updateConfiguration_completionHandler(&sc, None) };
}

/// The rows of `crop`, copied out of the pixel buffer.
fn copy_part(buffer: &CVPixelBuffer, crop: PhysicalRect) -> Option<Vec<u8>> {
    if CVPixelBufferGetPixelFormatType(buffer) != kCVPixelFormatType_32BGRA {
        return None;
    }
    let (width, height) = (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer));
    let (x, y) = (usize::try_from(crop.x).ok()?, usize::try_from(crop.y).ok()?);
    let (w, h) = (crop.width as usize, crop.height as usize);
    if x + w > width || y + h > height {
        return None;
    }
    // SAFETY: the buffer is valid for the callback; the read-only lock is released below.
    if unsafe { CVPixelBufferLockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) } != 0 {
        return None;
    }
    let stride = CVPixelBufferGetBytesPerRow(buffer);
    let base = CVPixelBufferGetBaseAddress(buffer).cast::<u8>().cast_const();
    let mut data = Vec::with_capacity(w * h * 4);
    if !base.is_null() && stride >= width * 4 {
        for row in y..y + h {
            // SAFETY: the locked buffer holds `height` rows of `stride` bytes from `base`, and the
            // crop was checked to lie inside it.
            data.extend_from_slice(unsafe { std::slice::from_raw_parts(base.add(row * stride + x * 4), w * 4) });
        }
    }
    // SAFETY: the lock taken above, with the same flags.
    unsafe { CVPixelBufferUnlockBaseAddress(buffer, CVPixelBufferLockFlags::ReadOnly) };
    (data.len() == w * h * 4).then_some(data)
}

fn configuration(size: PhysicalSize, fps: u32) -> Retained<SCStreamConfiguration> {
    // SAFETY: plain property setters on a configuration this function owns, with constant strings
    // that live for the whole process; the one added after macOS 14.0 is guarded.
    unsafe {
        let sc = SCStreamConfiguration::new();
        sc.setWidth(size.width as usize);
        sc.setHeight(size.height as usize);
        sc.setScalesToFit(true);
        sc.setPreservesAspectRatio(true);
        sc.setCaptureResolution(SCCaptureResolutionType::Best);
        sc.setMinimumFrameInterval(CMTime::new(1, fps.clamp(1, 60) as i32));
        sc.setQueueDepth(3);
        sc.setShowsCursor(false);
        sc.setPixelFormat(kCVPixelFormatType_32BGRA);
        // The page draws the frames untagged, which means sRGB.
        sc.setColorSpaceName(kCGColorSpaceSRGB);
        sc.setCapturesAudio(false);
        // The content is the window's frame alone. A shadow or a child window that reaches past
        // the frame would move the window inside the surface, and the part with it.
        sc.setIgnoreShadowsSingleWindow(true);
        sc.setIgnoreGlobalClipSingleWindow(true);
        if sc.respondsToSelector(sel!(setIncludeChildWindows:)) {
            sc.setIncludeChildWindows(false);
        }
        sc
    }
}

struct MacLive {
    stream: Shared<Retained<SCStream>>,
    /// Kept alive here: ScreenCaptureKit holds its delegate weakly.
    _output: Shared<Retained<LiveOutput>>,
    _queue: DispatchRetained<DispatchQueue>,
    ended: Arc<AtomicBool>,
    running: bool,
}

pub(super) fn open(config: LiveConfig, sink: Arc<dyn LiveSink>) -> Result<Box<dyn LiveStream>> {
    // Fetching the content without the permission would make the system ask for it.
    if !CGPreflightScreenCaptureAccess() {
        return Err(CaptureError::PermissionDenied);
    }
    let content = fetch_content()?;
    let window = windows_by_id(&content, &[config.window])
        .into_iter()
        .next()
        .ok_or(CaptureError::WindowNotFound(config.window))?;
    // SAFETY: a fresh filter from a window of the content just fetched, and its own properties.
    let (filter, size, scale) = unsafe {
        let filter = SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window);
        let (size, scale): (CGSize, f64) = (filter.contentRect().size, f64::from(filter.pointPixelScale()));
        (filter, size, if scale > 0.0 { scale } else { 1.0 })
    };
    let pixels = |points: f64| (points * scale).round().max(1.0) as u32;
    let surface = PhysicalSize::new(pixels(size.width), pixels(size.height));
    let ended = Arc::new(AtomicBool::new(false));
    let output = LiveOutput::new(LiveIvars { sink, config, asked: Mutex::new(surface), ended: ended.clone() });
    let delegate: &ProtocolObject<dyn SCStreamDelegate> = ProtocolObject::from_ref(&*output);
    let sc = configuration(surface, config.fps);
    // SAFETY: the filter and the configuration are valid; the delegate is kept alive by the
    // returned stream object for as long as the SCStream.
    let stream =
        unsafe { SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), &filter, &sc, Some(delegate)) };
    let queue = DispatchQueue::new("app.glimpsfy.live.stream", None);
    let receiver: &ProtocolObject<dyn SCStreamOutput> = ProtocolObject::from_ref(&*output);
    let queue_ref: &DispatchQueue = &queue;
    // SAFETY: as in `macos_stream::open`: an output object, an NSInteger type and a serial queue,
    // through `msg_send!` because the typed binding needs a feature this crate does not enable.
    let added: std::result::Result<(), Retained<NSError>> = unsafe {
        msg_send![
            &*stream,
            addStreamOutput: receiver,
            type: SCStreamOutputType::Screen,
            sampleHandlerQueue: queue_ref,
            error: _
        ]
    };
    added.map_err(|error| sc_error(Some(&error)))?;
    Ok(Box::new(MacLive { stream: Shared(stream), _output: Shared(output), _queue: queue, ended, running: false }))
}

impl LiveStream for MacLive {
    fn start(&mut self) -> Result<()> {
        if self.running {
            return Ok(());
        }
        let stream = &self.stream.0;
        // Set before the answer: a start that times out may still begin, and must be stopped.
        self.running = true;
        // SAFETY: the handler is retained by ScreenCaptureKit until it runs.
        let started = wait_for(
            |handler| unsafe { stream.startCaptureWithCompletionHandler(Some(handler)) },
            "starting the live stream",
        );
        if started.is_err() {
            self.stop();
        }
        started
    }

    fn stop(&mut self) {
        let ended_on_its_own = self.ended.swap(true, Ordering::SeqCst);
        if std::mem::take(&mut self.running) && !ended_on_its_own {
            let stream = &self.stream.0;
            // SAFETY: the handler is retained by ScreenCaptureKit until it runs.
            let _ = wait_for(
                |handler| unsafe { stream.stopCaptureWithCompletionHandler(Some(handler)) },
                "stopping the live stream",
            );
        }
    }
}

impl Drop for MacLive {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::CGPoint;

    /// A part must keep showing the same place whatever the system answers about the surface: a
    /// wrong reading would show another part of the window without a word.
    #[test]
    fn a_part_stays_in_its_place_after_a_resize_and_with_odd_answers() {
        let part = LogicalRect::new(100.0, 50.0, 200.0, 100.0);
        let rect = |w: f64, h: f64| Some(CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w, h)));
        let crop = |c: Content| part_in(part, c.window, c.pixels).map(|(crop, _)| (crop.x, crop.y, crop.width));

        let surface = PhysicalSize::new(1600, 1200);
        assert_eq!(crop(content(rect(800.0, 600.0), 1.0, 2.0, surface)), Some((200, 100, 400)));
        // The window grew to 1600 × 1200 points and is drawn at half size into the old surface.
        let grown = content(rect(800.0, 600.0), 0.5, 2.0, surface);
        assert_eq!(grown.natural, PhysicalSize::new(3200, 2400));
        assert_eq!(crop(grown), Some((100, 50, 200)));
        // It shrank to 400 × 300 points: its top-left keeps the part's place, cut at its edge.
        assert_eq!(crop(content(rect(400.0, 300.0), 1.0, 2.0, surface)), Some((200, 100, 400)));
        // Pixels instead of points, and no rectangle at all.
        assert_eq!(crop(content(rect(1600.0, 1200.0), 1.0, 2.0, surface)), Some((200, 100, 400)));
        assert_eq!(crop(content(None, 1.0, 2.0, surface)), Some((200, 100, 400)));
        // Nothing of the part is left in a very small window.
        assert_eq!(crop(content(rect(90.0, 40.0), 1.0, 2.0, surface)), None);
    }
}
