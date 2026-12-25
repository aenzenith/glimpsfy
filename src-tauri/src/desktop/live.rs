//! What a live view asks Windows besides the stream (`crate::live::Surroundings`), and going to
//! its source window. Linux has no live views (`Capabilities::live_pin`), so its half is empty.

#[cfg(target_os = "windows")]
mod platform {
    use glimpsfy_capture::WindowId;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, OpenInputDesktop, DESKTOP_READOBJECTS};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindow, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    /// Whether the lock screen (or a secure prompt) has the display: this session's processes
    /// cannot open the desktop that takes the input then.
    pub fn away() -> bool {
        // SAFETY: the call takes no pointers; a desktop it opens is closed again.
        unsafe {
            let desktop = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS);
            if desktop.is_null() {
                return true;
            }
            CloseDesktop(desktop);
            false
        }
    }

    pub fn on_battery() -> bool {
        // SAFETY: the struct is plain data, and the call fills it in.
        unsafe {
            let mut status: SYSTEM_POWER_STATUS = std::mem::zeroed();
            GetSystemPowerStatus(&mut status) != 0 && status.ACLineStatus == 0
        }
    }

    /// Brings the window forward, restored when it was minimised. The click in the pin that asks
    /// for it gives this app the right to do so. Answers whether the window is still there.
    pub fn bring_forward(window: WindowId) -> bool {
        // A handle is a 32-bit value the system sign-extends.
        let handle = window.0 as i32 as isize as HWND;
        // SAFETY: the calls check the handle themselves.
        unsafe {
            if IsWindow(handle) == 0 {
                return false;
            }
            if IsIconic(handle) != 0 {
                ShowWindow(handle, SW_RESTORE);
            }
            SetForegroundWindow(handle);
        }
        true
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use glimpsfy_capture::WindowId;

    pub fn away() -> bool {
        false
    }

    pub fn on_battery() -> bool {
        false
    }

    pub fn bring_forward(_window: WindowId) -> bool {
        false
    }
}

pub use platform::{away, bring_forward, on_battery};
