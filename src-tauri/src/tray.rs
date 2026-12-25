//! The menu bar icon and its native menu. A left click opens the popover (`popover.rs`) on macOS
//! and Windows; the right button opens this menu, and Linux, whose AppIndicator reports no
//! clicks, opens it with either button.
//!
//! The menu holds every capture mode with its shortcut from Settings › Shortcuts, the clipboard's
//! image in the editor or on the screen, the one-shot delay, History, Settings and Quit, in the
//! language of Settings › General. It is built again
//! whenever the settings are saved (`settings://changed`) and when the delay changes, so its
//! words, its shortcuts and its check marks are never stale. During a countdown the icon shows
//! the seconds left and the menu offers to cancel; while an interval series runs, the icon shows
//! its count ("12/60") and the menu offers to stop it. On Linux, which has no popover, the menu also
//! holds the recording's controls, built again whenever the take's state changes.

#[cfg(target_os = "macos")]
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Listener, Manager, Wry};

use crate::commands::capture::CaptureMode;
use crate::commands::windows::WindowKind;
use crate::{events, i18n, session, trace, windows, AppState};

const TRAY_ID: &str = "glimpsfy";
const CAPTURE_AREA: &str = "capture-area";
const CAPTURE_WINDOW: &str = "capture-window";
const CAPTURE_DISPLAY: &str = "capture-display";
const CAPTURE_ALL: &str = "capture-all-displays";
const REPEAT_AREA: &str = "repeat-last-area";
const CAPTURE_DELAYED: &str = "capture-area-delayed";
const COPY_TEXT: &str = "copy-text";
const PICK_COLOR: &str = "pick-color";
const SCROLL_CAPTURE: &str = "scroll-capture";
const MARK_FOR_AGENT: &str = "mark-for-agent";
const INTERVAL: &str = "interval-capture";
const WATCH_AREA: &str = "watch-area";
const OPEN_CLIPBOARD: &str = "open-clipboard-in-editor";
const PIN_CLIPBOARD: &str = "pin-clipboard";
const PIN_LIVE: &str = "pin-live";
const OPEN_SHELF: &str = "open-shelf";
const CANCEL_DELAY: &str = "cancel-delay";
const DELAY_PREFIX: &str = "delay-";
const HISTORY: &str = "history";
const SETTINGS: &str = "settings";
const QUIT: &str = "quit";
// The recording's controls, which Linux's tray has instead of the popover.
#[cfg(target_os = "linux")]
const RECORD_SCREEN: &str = "record-screen";
#[cfg(target_os = "linux")]
const STOP_RECORDING: &str = "stop-recording";
#[cfg(target_os = "linux")]
const PAUSE_RECORDING: &str = "pause-recording";
#[cfg(target_os = "linux")]
const RESUME_RECORDING: &str = "resume-recording";
#[cfg(target_os = "linux")]
const DISCARD_RECORDING: &str = "discard-recording";

/// The kit's menu bar glyph, black on transparent: a template image, which macOS tints for a
/// light or dark menu bar. The other platforms tint nothing and get a glyph that shows on their
/// panel (`desktop::tray_image`).
#[cfg(target_os = "macos")]
const ICON: &[u8] = include_bytes!("../icons/tray.png");

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let menu = build_menu(app)?;
    #[cfg(target_os = "macos")]
    let glyph = Image::from_bytes(glyph())?;
    #[cfg(not(target_os = "macos"))]
    let glyph = crate::desktop::tray_image(false)
        .ok_or_else(|| tauri::Error::InvalidIcon(std::io::Error::other("the tray glyph")))?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(glyph)
        .icon_as_template(true)
        .tooltip("Glimpsfy")
        .menu(&menu)
        // A left click opens the popover (`popover.rs`); the right button keeps this menu. Linux
        // reports no clicks, so its menu opens with either button.
        .show_menu_on_left_click(cfg!(target_os = "linux"))
        .on_tray_icon_event(|tray, event| crate::popover::tray_event(tray.app_handle(), &event))
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
        .build(app)?;
    #[cfg(not(target_os = "macos"))]
    crate::desktop::watch_tray_theme(app);

    // The menu follows the settings: its language and its shortcuts.
    let handle = app.clone();
    app.listen_any(events::SETTINGS_CHANGED, move |_| refresh(&handle));
    Ok(())
}

/// Builds the menu again from the current settings and delay.
pub fn refresh(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    match build_menu(app) {
        Ok(menu) => {
            if let Err(error) = tray.set_menu(Some(menu)) {
                trace::log(format!("[glimpsfy] menu: {error}"));
            }
        }
        Err(error) => trace::log(format!("[glimpsfy] menu: {error}")),
    }
}

/// Shows the count of a running interval series beside the icon ("12/60"), or nothing.
pub fn show_series(app: &AppHandle, count: Option<String>) {
    *SERIES.lock().unwrap_or_else(|p| p.into_inner()) = count;
    show_title(app);
}

/// The menu bar's eye, drawn as the glyph is: a template image that macOS tints.
#[cfg(target_os = "macos")]
const EYE: &[u8] = include_bytes!("../icons/tray-eye.png");

/// What the icon is while no take records: the eye while an area is watched, or the glyph.
#[cfg(target_os = "macos")]
pub(crate) fn glyph() -> &'static [u8] {
    if session::watch::is_running() {
        EYE
    } else {
        ICON
    }
}

/// Shows an eye in the menu bar while an area is watched, and the glyph again afterwards. A take
/// keeps its red icon and shows the right one when it ends (`recording::tray`).
pub fn show_watch(app: &AppHandle, watching: bool) {
    #[cfg(target_os = "macos")]
    {
        let _ = watching;
        if crate::recording::is_recording(app) {
            return;
        }
        if let (Some(tray), Ok(image)) = (app.tray_by_id(TRAY_ID), Image::from_bytes(glyph())) {
            let _ = tray.set_icon_with_as_template(Some(image), true);
        }
    }
    #[cfg(not(target_os = "macos"))]
    crate::desktop::tray_watch(app, watching);
}

/// What the text beside the icon says: a countdown's seconds, an interval series' count, or the
/// minutes of an agent's timed permission (`agents`). Each owner sets its own part, so one never
/// wipes out another's.
static COUNTDOWN: std::sync::Mutex<Option<u32>> = std::sync::Mutex::new(None);
static SERIES: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static GRANT_MINUTES: std::sync::Mutex<Option<u32>> = std::sync::Mutex::new(None);

/// Shows the seconds left of a countdown beside the icon, or nothing.
pub fn show_countdown(app: &AppHandle, remaining: Option<u32>) {
    *COUNTDOWN.lock().unwrap_or_else(|p| p.into_inner()) = remaining;
    show_title(app);
}

/// Shows the minutes an agent's timed permission has left beside the icon, or nothing.
pub fn show_grant(app: &AppHandle, minutes: Option<u32>) {
    let mut held = GRANT_MINUTES.lock().unwrap_or_else(|p| p.into_inner());
    if *held == minutes {
        return;
    }
    *held = minutes;
    drop(held);
    show_title(app);
}

/// The text beside the icon. A countdown comes first: it ends within seconds and is what the user
/// is waiting for; a series' count comes next, and a timed permission, which goes on for minutes
/// and also shows in Settings, last.
fn show_title(app: &AppHandle) {
    let countdown = *COUNTDOWN.lock().unwrap_or_else(|p| p.into_inner());
    let series = SERIES.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let grant = *GRANT_MINUTES.lock().unwrap_or_else(|p| p.into_inner());
    let title = countdown.map(|s| format!("{s}")).or(series).or_else(|| {
        let language = app.state::<AppState>().settings.get().general.language;
        grant.map(|m| i18n::text(language, "tray.grantMinutes", &[("n", &m.to_string())]))
    });
    #[cfg(target_os = "macos")]
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_title(title);
    }
    #[cfg(not(target_os = "macos"))]
    crate::desktop::tray_text(app, title);
}

fn build_menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let settings = app.state::<AppState>().settings.get();
    let language = settings.general.language;
    let word = |key: &str| i18n::text(language, key, &[]);
    let keys = &settings.shortcuts;

    let mut items: Vec<Box<dyn tauri::menu::IsMenuItem<Wry>>> = Vec::new();
    let modes = [
        (CAPTURE_AREA, word("tray.area"), &keys.capture_area),
        (CAPTURE_WINDOW, word("tray.window"), &keys.capture_window),
        (CAPTURE_DISPLAY, word("tray.display"), &keys.capture_display),
        (CAPTURE_ALL, word("tray.all"), &keys.capture_all_displays),
        (REPEAT_AREA, word("tray.repeat"), &keys.repeat_last_area),
        (CAPTURE_DELAYED, word("tray.delayed"), &keys.capture_area_delayed),
        (COPY_TEXT, word("tray.copyText"), &keys.copy_text),
        (PICK_COLOR, word("tray.pickColor"), &keys.pick_color),
    ];
    for (id, text, key) in modes {
        items.push(Box::new(item(app, id, text, key.as_deref())?));
    }
    // Only the macOS build streams the selection and posts scroll events (`scroll.rs`).
    if cfg!(target_os = "macos") {
        items.push(Box::new(item(app, SCROLL_CAPTURE, word("tray.scroll"), keys.scroll_capture.as_deref())?));
        // Agents connect on macOS only.
        items.push(Box::new(item(app, MARK_FOR_AGENT, word("tray.mark"), keys.mark_for_agent.as_deref())?));
    }
    // One key starts and stops a series, so the item says which it does now.
    let interval = if session::interval::is_running() { word("tray.stopInterval") } else { word("tray.interval") };
    items.push(Box::new(item(app, INTERVAL, interval, keys.interval_capture.as_deref())?));
    if session::watch::offered() {
        let watch = if session::watch::is_running() { word("watch.tray.stop") } else { word("watch.tray.open") };
        items.push(Box::new(item(app, WATCH_AREA, watch, keys.watch_area.as_deref())?));
    }
    items.push(Box::new(PredefinedMenuItem::separator(app)?));

    // What stays on the screen: live pins, the clipboard's image and the shelf.
    if crate::pins::live::offered() {
        items.push(Box::new(item(app, PIN_LIVE, word("live.pin"), keys.pin_live.as_deref())?));
    }
    items.push(Box::new(item(app, PIN_CLIPBOARD, word("tray.pinClipboard"), keys.pin_clipboard.as_deref())?));
    items.push(Box::new(item(app, OPEN_SHELF, word("shelf.expand"), None)?));
    let open_clipboard = word("tray.openClipboard");
    items.push(Box::new(item(app, OPEN_CLIPBOARD, open_clipboard, keys.open_clipboard_in_editor.as_deref())?));
    items.push(Box::new(PredefinedMenuItem::separator(app)?));

    // AppIndicator reports no clicks, so Linux has no popover: the recording starts, pauses,
    // resumes, stops and is discarded from here, and the items follow the take's state.
    #[cfg(target_os = "linux")]
    {
        use glimpsfy_record::RecordingState;
        let now = app.try_state::<crate::recording::RecordingApp>().map(|r| r.recorder.state());
        let stop = (STOP_RECORDING, "tray.stopRecording", &keys.record_screen);
        let discard = (DISCARD_RECORDING, "tray.discardRecording", &keys.discard_recording);
        let controls = match now {
            Some(RecordingState::Idle) | None => vec![(RECORD_SCREEN, "tray.record", &keys.record_screen)],
            Some(RecordingState::Countdown { .. }) => vec![stop],
            Some(RecordingState::Recording { .. }) => {
                vec![(PAUSE_RECORDING, "tray.pauseRecording", &keys.pause_recording), stop, discard]
            }
            Some(RecordingState::Paused { .. }) => {
                vec![(RESUME_RECORDING, "tray.resumeRecording", &keys.pause_recording), stop, discard]
            }
            Some(RecordingState::Finishing { .. }) => Vec::new(),
        };
        for (id, key, accelerator) in controls {
            items.push(Box::new(item(app, id, word(key), accelerator.as_deref())?));
        }
        items.push(Box::new(PredefinedMenuItem::separator(app)?));
    }

    if session::delay::is_running() {
        items.push(Box::new(item(app, CANCEL_DELAY, word("tray.cancelDelay"), None)?));
    }
    let pending = session::delay::pending();
    let mut choices: Vec<CheckMenuItem<Wry>> = Vec::new();
    for seconds in session::delay::CHOICES {
        let text = if seconds == 0 {
            word("tray.off")
        } else {
            i18n::text(language, "tray.seconds", &[("n", &seconds.to_string())])
        };
        choices.push(CheckMenuItem::with_id(
            app,
            format!("{DELAY_PREFIX}{seconds}"),
            text,
            true,
            pending == seconds,
            None::<&str>,
        )?);
    }
    let choice_refs: Vec<&dyn tauri::menu::IsMenuItem<Wry>> =
        choices.iter().map(|c| c as &dyn tauri::menu::IsMenuItem<Wry>).collect();
    items.push(Box::new(Submenu::with_items(app, word("tray.delay"), true, &choice_refs)?));
    items.push(Box::new(PredefinedMenuItem::separator(app)?));

    items.push(Box::new(item(app, HISTORY, word("tray.history"), keys.open_history.as_deref())?));
    items.push(Box::new(item(app, SETTINGS, word("tray.settings"), Some("CommandOrControl+,"))?));
    items.push(Box::new(PredefinedMenuItem::separator(app)?));
    items.push(Box::new(item(app, QUIT, word("tray.quit"), Some("CommandOrControl+Q"))?));

    let refs: Vec<&dyn tauri::menu::IsMenuItem<Wry>> = items.iter().map(|i| i.as_ref()).collect();
    Menu::with_items(app, &refs)
}

/// A menu item with its shortcut, or without one when the shortcut does not parse as a menu
/// accelerator.
fn item(app: &AppHandle, id: &str, text: impl AsRef<str>, accelerator: Option<&str>) -> tauri::Result<MenuItem<Wry>> {
    let text = text.as_ref();
    let accelerator = accelerator.filter(|a| !a.is_empty());
    MenuItem::with_id(app, id, text, true, accelerator)
        .or_else(|_| MenuItem::with_id(app, id, text, true, None::<&str>))
}

pub(crate) fn on_menu(app: &AppHandle, id: &str) {
    let mode = match id {
        CAPTURE_AREA => Some(CaptureMode::Area),
        CAPTURE_WINDOW => Some(CaptureMode::Window),
        CAPTURE_DISPLAY => Some(CaptureMode::Display),
        CAPTURE_ALL => Some(CaptureMode::AllDisplays),
        REPEAT_AREA => Some(CaptureMode::RepeatLastArea),
        CAPTURE_DELAYED => Some(CaptureMode::AreaDelayed),
        COPY_TEXT => Some(CaptureMode::CopyText),
        PICK_COLOR => Some(CaptureMode::PickColor),
        SCROLL_CAPTURE => Some(CaptureMode::ScrollCapture),
        MARK_FOR_AGENT => Some(CaptureMode::Mark),
        _ => None,
    };
    if let Some(mode) = mode {
        session::start_from_menu(app, mode);
        return;
    }
    if let Some(seconds) = id.strip_prefix(DELAY_PREFIX).and_then(|s| s.parse::<u32>().ok()) {
        if let Err(error) = session::delay::set_pending(app, seconds) {
            trace::log(format!("[glimpsfy] delay from the menu: {error}"));
        }
        return;
    }
    #[cfg(target_os = "linux")]
    {
        use crate::shortcuts::Action;
        match id {
            RECORD_SCREEN => return crate::shortcuts::run(app, Action::RecordScreen, std::time::Instant::now()),
            STOP_RECORDING => {
                crate::recording::stop_from_tray(app);
                return;
            }
            // Pausing and resuming toggle, and Discard asks in the bar, which shows while paused.
            PAUSE_RECORDING | RESUME_RECORDING => return crate::recording::shortcut(app, Action::PauseRecording),
            DISCARD_RECORDING => return crate::recording::shortcut(app, Action::DiscardRecording),
            _ => {}
        }
    }
    match id {
        CANCEL_DELAY => {
            session::delay::cancel(app);
        }
        INTERVAL => {
            // The menu fades first, so the frontmost window is the user's again.
            let app = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                session::interval::toggle(&app);
            });
        }
        WATCH_AREA => {
            if !session::watch::stop(app) {
                // As the captures do, once the menu has faded.
                let app = app.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    if let Err(error) = session::watch::open(&app) {
                        trace::log(format!("[glimpsfy] area watch from the menu: {error}"));
                    }
                });
            }
        }
        PIN_LIVE => {
            // As the captures do, once the menu has faded.
            let app = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                if let Err(error) = crate::pins::live::choose(&app) {
                    trace::log(format!("[glimpsfy] live pin from the menu: {error}"));
                }
            });
        }
        OPEN_SHELF => {
            let app = app.clone();
            std::thread::spawn(move || crate::shelf::bring(&app));
        }
        OPEN_CLIPBOARD => crate::clipboard::open_in_editor(app),
        PIN_CLIPBOARD => crate::clipboard::pin(app),
        HISTORY => windows::open(app, WindowKind::History),
        SETTINGS => windows::open(app, WindowKind::Settings),
        QUIT => crate::commands::windows::app_quit(app.clone()),
        _ => {}
    }
}

// ------------------------------------------------------------- for the app shell (popover.rs)

/// Shows or hides the menu bar icon (Settings › General).
pub fn set_visible(app: &AppHandle, visible: bool) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_visible(visible);
    }
}

/// The menu bar icon, which the popover hangs from.
pub fn icon(app: &AppHandle) -> Option<tauri::tray::TrayIcon> {
    app.tray_by_id(TRAY_ID)
}

/// Builds the menu again when a take's state changes kind, since Linux's menu holds the
/// recording's controls. The ticks call it four times a second, so an unchanged kind costs
/// nothing.
#[cfg(target_os = "linux")]
pub fn follow_recording(app: &AppHandle, now: &glimpsfy_record::RecordingState) {
    use glimpsfy_record::RecordingState;
    use std::sync::atomic::{AtomicU8, Ordering};
    static SHOWN: AtomicU8 = AtomicU8::new(0);
    let kind = match now {
        RecordingState::Idle => 1,
        RecordingState::Countdown { .. } => 2,
        RecordingState::Recording { .. } => 3,
        RecordingState::Paused { .. } => 4,
        RecordingState::Finishing { .. } => 5,
    };
    if SHOWN.swap(kind, Ordering::SeqCst) != kind {
        refresh(app);
    }
}
