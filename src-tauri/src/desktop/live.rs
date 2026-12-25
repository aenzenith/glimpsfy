//! What a live view asks the desktop besides the stream (`crate::live::Surroundings`), and going
//! to its source window. Linux has no live views (`Capabilities::live_pin`), so its half only
//! answers whether the session is locked, which an area watch asks.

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

    use gtk::gio::{BusType, Cancellable, DBusCallFlags};
    use gtk::glib::{ToVariant, Variant};

    /// The screen savers that lock and do not all tell logind of it; they share one call.
    const SAVERS: [(&str, &str); 5] = [
        ("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver"),
        ("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver"),
        ("org.cinnamon.ScreenSaver", "/org/cinnamon/ScreenSaver"),
        ("org.mate.ScreenSaver", "/org/mate/ScreenSaver"),
        ("org.xfce.ScreenSaver", "/org/xfce/ScreenSaver"),
    ];
    /// Local answers take well under a millisecond; a service that hangs is not waited for long.
    const ANSWER_MS: i32 = 300;

    fn ask(
        bus: BusType,
        name: &str,
        path: &str,
        interface: &str,
        method: &str,
        with: Option<&Variant>,
    ) -> Option<Variant> {
        let connection = gtk::gio::bus_get_sync(bus, None::<&Cancellable>).ok()?;
        let flags = DBusCallFlags::NO_AUTO_START;
        connection
            .call_sync(Some(name), path, interface, method, with, None, flags, ANSWER_MS, None::<&Cancellable>)
            .ok()
    }

    /// A yes or no of this login session, from logind.
    fn session(property: &str) -> Option<bool> {
        let with = ("org.freedesktop.login1.Session", property).to_variant();
        let path = "/org/freedesktop/login1/session/auto";
        let answer = ask(
            BusType::System,
            "org.freedesktop.login1",
            path,
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&with),
        )?;
        answer.child_value(0).as_variant()?.get::<bool>()
    }

    /// Whether the session is locked or another one is in front, as far as the desktop tells:
    /// logind's hint, or an active screen saver. A bare locker (i3lock) tells nobody.
    pub fn away() -> bool {
        session("LockedHint") == Some(true)
            || session("Active") == Some(false)
            || SAVERS.iter().any(|(name, path)| {
                ask(BusType::Session, name, path, name, "GetActive", None)
                    .is_some_and(|answer| answer.child_value(0).get::<bool>() == Some(true))
            })
    }

    pub fn on_battery() -> bool {
        false
    }

    pub fn bring_forward(_window: WindowId) -> bool {
        false
    }
}

pub use platform::{away, bring_forward, on_battery};
