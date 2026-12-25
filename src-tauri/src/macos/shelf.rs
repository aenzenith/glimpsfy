//! The macOS side of the capture shelf's panel: its level, its native blur and its place. The
//! panel is a pin's kind: above other apps' windows, on every Space and beside full-screen apps,
//! and it never brings Glimpsfy to the front.

use std::cell::RefCell;

use glimpsfy_capture::LogicalRect;
use objc2::rc::Retained;
use objc2::{AllocAnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSTrackingArea, NSTrackingAreaOptions, NSVisualEffectView, NSWindowCollectionBehavior,
    NSWindowOrderingMode,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use tauri::WebviewWindow;

use super::{glass, join_every_space, make_panel, ns_window, to_cocoa};

thread_local! {
    /// The blur under the shelf and the corner radius it was cut to.
    static GLASS: RefCell<Option<(Retained<NSVisualEffectView>, f64)>> = const { RefCell::new(None) };
}

/// Makes the shelf's window a panel. Once, when the window is made.
pub fn setup(window: &WebviewWindow, mtm: MainThreadMarker) {
    make_panel(window, true, mtm);
    let Some(ns_window) = ns_window(window, mtm) else {
        return;
    };
    ns_window.setLevel(objc2_app_kit::NSFloatingWindowLevel);
    ns_window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    ns_window.setHasShadow(false);
    ns_window.setAcceptsMouseMovedEvents(true);
    follow_pointer(window);
}

/// WebKit follows the pointer only while its window has the keyboard, which the shelf seldom
/// has. A second tracking area on the web view that is always active sends it the moves, so the
/// buttons light up under the pointer.
fn follow_pointer(window: &WebviewWindow) {
    let _ = window.with_webview(|webview| {
        // SAFETY: wry hands out this window's live WKWebView, an NSView, on the main thread.
        let Some(view) = (unsafe { webview.inner().cast::<objc2_app_kit::NSView>().as_ref() }) else {
            return;
        };
        let options = NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::ActiveAlways
            | NSTrackingAreaOptions::InVisibleRect;
        // SAFETY: the owner is the view itself, which answers the mouse events and outlives its
        // own tracking areas.
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::ZERO,
                options,
                Some(view),
                None,
            )
        };
        view.addTrackingArea(&area);
    });
}

/// Puts the shelf at `frame` (global top-left points, `margin` of it on every side for the shadow)
/// with its blur cut to `radius` corners, and orders it in without the keyboard when it is hidden.
pub fn show(window: &WebviewWindow, frame: LogicalRect, margin: f64, radius: f64, mtm: MainThreadMarker) {
    let Some(ns_window) = ns_window(window, mtm) else {
        return;
    };
    ns_window.setFrame_display(to_cocoa(frame), true);
    if let Some(content) = ns_window.contentView() {
        GLASS.with_borrow_mut(|glass| {
            let inner = NSRect::new(
                NSPoint::new(margin, margin),
                NSSize::new(frame.width - 2.0 * margin, frame.height - 2.0 * margin),
            );
            if let Some((view, cut)) = glass.as_ref() {
                if *cut == radius {
                    view.setFrame(inner);
                    return;
                }
                view.removeFromSuperview();
            }
            let view = glass::blur(inner, radius, content.isFlipped(), mtm);
            view.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            content.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Below, None);
            *glass = Some((view, radius));
        });
    }
    if ns_window.isVisible() {
        return;
    }
    join_every_space(ns_window);
    if crate::dev::options().quiet {
        super::show_quietly(window, mtm);
    } else {
        ns_window.orderFrontRegardless();
    }
}

pub fn hide(window: &WebviewWindow, mtm: MainThreadMarker) {
    if let Some(ns_window) = ns_window(window, mtm) {
        ns_window.orderOut(None);
    }
}
