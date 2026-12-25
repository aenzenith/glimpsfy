//! Going to the window a live pin shows, or a watch looks at: its app comes forward, and the
//! window itself too when Accessibility was granted already. The permission is read and never
//! asked for: without it, the app in front is still the right answer.

use std::ffi::c_void;
use std::ptr::NonNull;

use glimpsfy_capture::{LogicalRect, PermissionState};
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
use objc2_core_foundation::{CFArray, CFBoolean, CFRetained, CFString, CFType, CGPoint, CGSize};

type Element = CFType;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> *mut Element;
    fn AXUIElementCopyAttributeValue(element: *const Element, name: *const CFString, value: *mut *mut CFType) -> i32;
    fn AXUIElementSetAttributeValue(element: *const Element, name: *const CFString, value: *const CFType) -> i32;
    fn AXUIElementPerformAction(element: *const Element, action: *const CFString) -> i32;
    fn AXUIElementSetMessagingTimeout(element: *const Element, seconds: f32) -> i32;
    fn AXValueGetValue(value: *const CFType, kind: u32, out: *mut c_void) -> bool;
}

/// `kAXValueCGPointType` and `kAXValueCGSizeType`.
const POINT: u32 = 1;
const SIZE: u32 = 2;
/// An app that hangs is not waited for longer than this, in seconds.
const TIMEOUT: f32 = 0.5;

/// Brings the app of `pid` forward and, when Accessibility is granted, its window at `bounds`,
/// out of the Dock if it was minimised. Answers whether the app is still there. Blocks for up to
/// a few seconds when the app hangs: never on the main thread.
pub fn bring_forward(pid: i32, bounds: LogicalRect, title: Option<&str>) -> bool {
    let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid).filter(|a| !a.isTerminated())
    else {
        return false;
    };
    // The window first, so the app comes forward with it on top.
    if crate::permissions::accessibility() == PermissionState::Granted {
        raise(pid, bounds, title);
    }
    if app.isHidden() {
        app.unhide();
    }
    app.activateWithOptions(NSApplicationActivationOptions::empty());
    true
}

fn attribute(element: &Element, name: &'static str) -> Option<CFRetained<CFType>> {
    let name = CFString::from_static_str(name);
    let mut value: *mut CFType = std::ptr::null_mut();
    // SAFETY: a valid element and name; the value comes back retained, or not at all.
    let status = unsafe { AXUIElementCopyAttributeValue(element, &*name, &mut value) };
    // SAFETY: as above; a value of a failed call is null.
    NonNull::new(value).filter(|_| status == 0).map(|value| unsafe { CFRetained::from_raw(value) })
}

fn frame(window: &Element) -> Option<(CGPoint, CGSize)> {
    let (at, size) = (attribute(window, "AXPosition")?, attribute(window, "AXSize")?);
    let (mut point, mut extent) = (CGPoint::default(), CGSize::default());
    // SAFETY: the out pointers fit the kinds named; a value of another kind answers false.
    let read = unsafe {
        AXValueGetValue(&*at, POINT, (&raw mut point).cast()) && AXValueGetValue(&*size, SIZE, (&raw mut extent).cast())
    };
    read.then_some((point, extent))
}

/// The app's window that stands at `bounds`; of two at one place, the one with `title`.
fn raise(pid: i32, bounds: LogicalRect, title: Option<&str>) {
    // SAFETY: creates an element for a process number; no process of that number is an element
    // whose calls fail.
    let Some(app) = NonNull::new(unsafe { AXUIElementCreateApplication(pid) }) else { return };
    // SAFETY: the element came back retained.
    let app: CFRetained<Element> = unsafe { CFRetained::from_raw(app) };
    // SAFETY: a plain setting of a valid element.
    unsafe { AXUIElementSetMessagingTimeout(&*app, TIMEOUT) };
    let Some(windows) = attribute(&app, "AXWindows").and_then(|v| v.downcast::<CFArray>().ok()) else { return };
    // SAFETY: AXWindows is an array of elements, which are CF objects.
    let windows: &CFArray<CFType> = unsafe { &*(&raw const *windows).cast() };
    let near = |a: f64, b: f64| (a - b).abs() <= 2.0;
    let mut found: Option<CFRetained<Element>> = None;
    for window in windows.iter() {
        let Some((at, size)) = frame(&window) else { continue };
        if !(near(at.x, bounds.x)
            && near(at.y, bounds.y)
            && near(size.width, bounds.width)
            && near(size.height, bounds.height))
        {
            continue;
        }
        let named = attribute(&window, "AXTitle").and_then(|v| v.downcast::<CFString>().ok()).map(|t| t.to_string());
        let same_title = title.is_some() && named.as_deref() == title;
        if found.is_none() || same_title {
            found = Some(window);
        }
        if same_title {
            break;
        }
    }
    let Some(window) = found else { return };
    let (minimised, raise) = (CFString::from_static_str("AXMinimized"), CFString::from_static_str("AXRaise"));
    // SAFETY: valid elements, names and values; a window that refuses answers with an error.
    unsafe {
        AXUIElementSetAttributeValue(&*window, &*minimised, (CFBoolean::new(false) as *const CFBoolean).cast());
        AXUIElementPerformAction(&*window, &*raise);
    }
}
