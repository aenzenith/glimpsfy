//! The area watch's side of AppKit: the level of its tag, and the sound of its notice.

use objc2::MainThreadMarker;
use tauri::WebviewWindow;

/// Makes the tag a panel over ordinary windows that never takes the keyboard. It stays under the
/// capture overlay, unlike the recorder's bars, so it never stands in the way of a capture.
pub fn setup(window: &WebviewWindow, mtm: MainThreadMarker) {
    super::recording::setup_panel(window, super::recording::Panel::BubbleControls, mtm);
    if let Some(window) = super::ns_window(window, mtm) {
        window.setLevel(objc2_app_kit::NSFloatingWindowLevel);
    }
}

/// Plays the system's "Glass" as an alert: at the alert volume, and heard where user interface
/// sounds are off, because the user asked to be told.
pub fn chime() {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    #[link(name = "AudioToolbox", kind = "framework")]
    extern "C" {
        fn AudioServicesCreateSystemSoundID(url: *const c_void, sound: *mut u32) -> i32;
        fn AudioServicesPlayAlertSound(sound: u32);
    }

    static SOUND: OnceLock<Option<u32>> = OnceLock::new();
    let sound = *SOUND.get_or_init(|| {
        let path = objc2_foundation::NSString::from_str("/System/Library/Sounds/Glass.aiff");
        let url = objc2_foundation::NSURL::fileURLWithPath(&path);
        let mut id = 0u32;
        // SAFETY: an NSURL is toll-free bridged to the CFURL the call takes, it outlives the
        // call, and `id` is a valid place for the answer.
        let status = unsafe { AudioServicesCreateSystemSoundID(objc2::rc::Retained::as_ptr(&url).cast(), &mut id) };
        (status == 0 && id != 0).then_some(id)
    });
    if let Some(sound) = sound {
        // SAFETY: a sound made above; playing it is asynchronous and never fails loudly.
        unsafe { AudioServicesPlayAlertSound(sound) };
    }
}
