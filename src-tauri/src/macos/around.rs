//! What a live view asks macOS besides the stream (`live.rs`, `Surroundings`): whether the screen
//! is locked, whether an app is hidden, when the user last changed Spaces, and whether the Mac
//! runs on its battery. None of it needs a permission.

use std::cell::Cell;
use std::ptr::NonNull;
use std::sync::Mutex;
use std::time::Instant;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSRunningApplication, NSWorkspace, NSWorkspaceActiveSpaceDidChangeNotification};
use objc2_core_foundation::{CFBoolean, CFRetained, CFString, CFType};
use objc2_core_graphics::CGSessionCopyCurrentDictionary;
use objc2_foundation::{NSNotification, NSOperationQueue};

/// Whether nobody can look at this session now: the screen is locked, or another user's session
/// has the display.
pub fn away() -> bool {
    let Some(session) = CGSessionCopyCurrentDictionary() else { return true };
    let read = |name: &'static str| {
        let key = CFString::from_static_str(name);
        // SAFETY: the key is a CFString and the dictionary holds CF objects, which live while the
        // dictionary does.
        unsafe { session.value((&*key as *const CFString).cast()).cast::<CFType>().as_ref() }
            .and_then(|value| value.downcast_ref::<CFBoolean>())
            .map(|value| value.as_bool())
    };
    read("CGSSessionScreenIsLocked") == Some(true) || read("kCGSSessionOnConsoleKey") == Some(false)
}

/// Whether the app of `pid` is hidden (⌘H).
pub fn app_hidden(pid: i32) -> bool {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid).is_some_and(|app| app.isHidden())
}

static SPACE_CHANGED: Mutex<Option<Instant>> = Mutex::new(None);

/// When the user last went to another Space, since the first live view started.
pub fn space_changed() -> Option<Instant> {
    *SPACE_CHANGED.lock().unwrap_or_else(|p| p.into_inner())
}

/// Listens for changes of Space, from the first live view on. The observer lives as long as the
/// app.
pub fn watch_spaces(_mtm: MainThreadMarker) {
    thread_local! {
        static WATCHING: Cell<bool> = const { Cell::new(false) };
    }
    if WATCHING.replace(true) {
        return;
    }
    let block = RcBlock::new(|_: NonNull<NSNotification>| {
        *SPACE_CHANGED.lock().unwrap_or_else(|p| p.into_inner()) = Some(Instant::now());
    });
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: the name is AppKit's own constant, and the block lives as long as the observer,
    // which is kept for good.
    let token = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSWorkspaceActiveSpaceDidChangeNotification),
            None,
            Some(&NSOperationQueue::mainQueue()),
            &block,
        )
    };
    std::mem::forget(token);
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> *mut CFType;
    fn IOPSGetProvidingPowerSourceType(snapshot: *const CFType) -> *const CFString;
}

/// Whether the Mac draws its power from its battery now.
pub fn on_battery() -> bool {
    // SAFETY: the first call returns a retained snapshot, which is released here. The second
    // answers one of IOKit's constant strings, which is not owned by the caller.
    unsafe {
        let Some(snapshot) = NonNull::new(IOPSCopyPowerSourcesInfo()) else { return false };
        let snapshot: CFRetained<CFType> = CFRetained::from_raw(snapshot);
        IOPSGetProvidingPowerSourceType(&*snapshot).as_ref().is_some_and(|kind| kind.to_string() == "Battery Power")
    }
}
