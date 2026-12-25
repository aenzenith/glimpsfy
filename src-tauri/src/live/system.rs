//! What the running system answers a live view (`Surroundings`), and the nudge that makes every
//! view look at once when the screen locks. Live pins and the area watch share it.

use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use super::Surroundings;
use crate::AppState;

/// How long an answer about the power source holds; asking costs more than the other questions.
const POWER_FOR: Duration = Duration::from_secs(5);

/// The frames per second a view takes.
#[derive(Clone, Copy, Debug)]
pub enum Rate {
    /// Settings › General › Live pins, slower on the battery when that is set.
    LivePins,
    /// Always this many (the area watch).
    Fixed(u32),
}

pub struct System {
    app: AppHandle,
    rate: Rate,
    power: Mutex<Option<(Instant, bool)>>,
}

impl System {
    pub fn new(app: &AppHandle, rate: Rate) -> System {
        listen(app);
        System { app: app.clone(), rate, power: Mutex::new(None) }
    }

    fn on_battery(&self) -> bool {
        let mut power = self.power.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((_, battery)) = power.filter(|(at, _)| at.elapsed() < POWER_FOR) {
            return battery;
        }
        #[cfg(target_os = "macos")]
        let battery = crate::macos::around::on_battery();
        #[cfg(not(target_os = "macos"))]
        let battery = crate::desktop::live::on_battery();
        *power = Some((Instant::now(), battery));
        battery
    }
}

/// Whether nobody can look at this session now: it is locked, or another user's is in front.
pub fn away() -> bool {
    #[cfg(target_os = "macos")]
    return crate::macos::around::away();
    #[cfg(not(target_os = "macos"))]
    crate::desktop::live::away()
}

/// Whether the app of `pid` is hidden (⌘H). Only macOS hides apps.
pub fn app_hidden(pid: i32) -> bool {
    #[cfg(target_os = "macos")]
    return crate::macos::around::app_hidden(pid);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        false
    }
}

impl Surroundings for System {
    fn locked(&self) -> bool {
        away()
    }

    fn app_hidden(&self, pid: i32) -> bool {
        app_hidden(pid)
    }

    fn space_changed(&self) -> Option<Instant> {
        #[cfg(target_os = "macos")]
        return crate::macos::around::space_changed();
        #[cfg(not(target_os = "macos"))]
        None
    }

    fn fps(&self) -> u32 {
        match self.rate {
            Rate::Fixed(fps) => fps,
            Rate::LivePins => {
                let live = self.app.state::<AppState>().settings.read(|s| s.general.live_pins);
                live.rate(live.slow_on_battery && self.on_battery())
            }
        }
    }
}

/// Listens for Spaces and for the lock, from the first live view on. The views look for
/// themselves too; this only spares the frames of the last part of a second.
fn listen(app: &AppHandle) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        #[cfg(target_os = "macos")]
        {
            let handle = app.clone();
            crate::macos::on_main(app, move |mtm| {
                crate::macos::around::watch_spaces(mtm);
                crate::macos::approval::watch_session(
                    &handle,
                    |_, _| {
                        crate::pins::live::look_all();
                        crate::session::watch::look();
                    },
                    mtm,
                );
            });
        }
        #[cfg(not(target_os = "macos"))]
        let _ = app;
    });
}
