//! Voice notes: the microphone while V is held in the overlay or the editor, and the queue that
//! turns what was said into the text of a note.
//!
//! - **Listening.** One note listens at a time. The microphone opens when V goes down and closes
//!   on whatever comes first: the key's release, the window's loss of the keyboard, the end of the
//!   capture or of the editor's image, the lock of the screen, or [`LIMIT`]. A release can be lost
//!   (another app takes the keyboard while the key is down), so the core asks the system whether
//!   the key is still held and does not rely on the page alone.
//! - **Reading.** One thread, `glimpsfy-voice-read`, holds the speech model and reads the notes in
//!   the order they were spoken. It starts to load when V goes down, because a cold load takes
//!   seconds, stays for [`WARM`] after the last note, and then gives its memory back. A
//!   recording's transcription waits at its next window while a note is read ([`give_way`]).
//! - **Privacy.** The sound lives in [`Ear`] and in one [`Note`], both in memory, and is dropped
//!   once read. Nothing here opens a file, and the log holds lengths and times only, never a word.
//!
//! The page owns a note's place and its undo step; it hears the core through `voice://state` and
//! `voice://level`, sent to its window alone.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use glimpsfy_capture::{
    AudioBuffer, CaptureError, CaptureStream, MicrophoneSource, PermissionState, StreamSink, VideoFrame,
};
use glimpsfy_speech::audio::Downsampler;
use glimpsfy_speech::note::{note, NoteOptions};
use glimpsfy_speech::whisper::WhisperEngine;
use glimpsfy_speech::{CancelToken, SpeechError};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, EventTarget, Manager, WebviewWindow};

use crate::commands::error::{CommandError, CommandResult, ErrorCode};
use crate::commands::voice::voice_events;
use crate::recording::transcript::model_store;
use crate::{i18n, trace, AppState};

/// The longest note; what was said until then is read as if the key had been released.
const LIMIT: Duration = Duration::from_secs(60);
/// How long the model stays in memory after the last note.
const WARM: Duration = Duration::from_secs(120);
/// How often the level is sent and the end of the press is looked for.
const TICK: Duration = Duration::from_millis(50);
/// How long an exit waits for a reading that was cancelled, and for a load, which cannot be cut
/// short and must not outlive the process (see [`end_for_exit`]).
const EXIT_WAIT: Duration = Duration::from_secs(3);
const LOAD_WAIT: Duration = Duration::from_secs(15);

/// What the user holds down to speak.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Held {
    Key,
    /// The microphone button of the tool bar.
    Pointer,
}

/// The answer to a press.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum VoiceStart {
    Listening,
    /// The speech model has to be downloaded first.
    #[serde(rename_all = "camelCase")]
    NoModel {
        bytes: u64,
        /// Its download runs already.
        downloading: bool,
        /// Settings › General keeps the app offline, so it cannot be downloaded.
        offline: bool,
    },
    #[serde(rename_all = "camelCase")]
    NoPermission {
        /// The system can still ask; a refusal is taken back in the system's settings only.
        can_ask: bool,
        /// The history keeps new captures, so closing this one loses nothing.
        keeps: bool,
    },
}

/// Where a note is; `voice://state`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    /// The microphone is closed and the model is being loaded for this note.
    Preparing,
    Reading,
    /// Read; the event holds the text.
    Written,
    /// Nothing was understood.
    Unclear,
    /// The microphone, the model or the reading failed; the event holds the code.
    Failed,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoiceState {
    pub id: u64,
    pub phase: Phase,
    pub text: Option<String>,
    pub error: Option<ErrorCode>,
}

/// `voice://level`: how loud the microphone is, from 0 to 1.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct VoiceLevel {
    pub id: u64,
    pub level: f32,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ------------------------------------------------------------------------------ the microphone

/// What the microphone hears, brought to the model's rate as it arrives. It takes nothing more
/// once its sound was taken.
#[derive(Default)]
struct Ear {
    tape: Mutex<Tape>,
    level: AtomicU32,
    /// The stream ended on its own: the microphone was unplugged or the permission withdrawn.
    broken: AtomicBool,
}

#[derive(Default)]
struct Tape {
    samples: Vec<f32>,
    /// The converter for the format of the last buffer.
    converter: Option<(u32, u16, Downsampler)>,
    closed: bool,
}

impl Ear {
    fn take(&self) -> Vec<f32> {
        let mut tape = lock(&self.tape);
        tape.closed = true;
        let mut samples = std::mem::take(&mut tape.samples);
        if let Some((_, _, mut converter)) = tape.converter.take() {
            converter.finish(&mut samples);
        }
        samples
    }
}

struct EarSink(Arc<Ear>);

impl StreamSink for EarSink {
    fn video(&self, _: VideoFrame) {}

    fn audio(&self, buffer: AudioBuffer) {
        let mut tape = lock(&self.0.tape);
        if tape.closed {
            return;
        }
        self.0.level.store(glimpsfy_record::audio::level(&buffer.samples).to_bits(), Ordering::Relaxed);
        let Tape { samples, converter, .. } = &mut *tape;
        let format = (buffer.sample_rate, buffer.channels);
        if converter.as_ref().is_some_and(|(rate, channels, _)| (*rate, *channels) != format) {
            // The device changed its rate in the middle; what came before it stays.
            if let Some((_, _, mut old)) = converter.take() {
                old.finish(samples);
            }
        }
        let (_, _, converter) =
            converter.get_or_insert_with(|| (format.0, format.1, Downsampler::with_input(format.0, format.1)));
        converter.push(&buffer.samples, samples);
    }

    fn stopped(&self, error: Option<CaptureError>) {
        if error.is_some() {
            self.0.broken.store(true, Ordering::SeqCst);
        }
    }
}

/// One press of V: the microphone it opened and what was heard.
struct Listening {
    id: u64,
    /// The window's label; its events go there, and the note ends with it.
    owner: String,
    ear: Arc<Ear>,
    ended: AtomicBool,
    stream: Mutex<Option<Box<dyn CaptureStream>>>,
}

impl Listening {
    fn new(id: u64, owner: &str) -> Arc<Listening> {
        Arc::new(Listening {
            id,
            owner: owner.to_string(),
            ear: Arc::default(),
            ended: AtomicBool::new(false),
            stream: Mutex::new(None),
        })
    }

    /// Opens the microphone, which blocks until it runs. A press that ended meanwhile closes it
    /// again at once.
    fn open(&self, open: impl Fn(Box<dyn StreamSink>) -> OpenResult) -> Result<(), CaptureError> {
        if self.ended.load(Ordering::SeqCst) {
            return Ok(());
        }
        let mut stream = open(Box::new(EarSink(self.ear.clone())))?;
        stream.start()?;
        let mut slot = lock(&self.stream);
        // Read under the slot's lock: `close` sets it first and empties the slot after.
        if self.ended.load(Ordering::SeqCst) {
            drop(slot);
            let _ = stream.stop();
            return Ok(());
        }
        *slot = Some(stream);
        Ok(())
    }

    /// Closes the microphone; returns once it is closed.
    fn close(&self) {
        self.ended.store(true, Ordering::SeqCst);
        let stream = lock(&self.stream).take();
        if let Some(mut stream) = stream {
            let _ = stream.stop();
        }
    }
}

type OpenResult = Result<Box<dyn CaptureStream>, CaptureError>;

/// What the watch of a press sees.
#[derive(Clone, Copy, Debug)]
struct Signs {
    /// The window has the keyboard.
    focused: bool,
    /// The key or the button is down.
    held: bool,
    /// The stream ended on its own.
    broken: bool,
    elapsed: Duration,
}

/// Whether the press goes on.
fn goes_on(signs: Signs) -> bool {
    signs.focused && signs.held && !signs.broken && signs.elapsed < LIMIT
}

// ----------------------------------------------------------------------------------- the state

/// The sound of a finished press, on its way to the model.
struct Note {
    id: u64,
    owner: String,
    audio: Vec<f32>,
}

/// The note the model reads now.
struct Current {
    id: u64,
    owner: String,
    cancel: CancelToken,
}

#[derive(Default)]
struct Reader {
    notes: VecDeque<Note>,
    current: Option<Current>,
    /// The reading thread runs, so the model is loaded or being loaded.
    running: bool,
    loaded: bool,
    /// The reading thread drops the model as soon as it can.
    leave: bool,
    /// Until when the model stays without a note.
    warm_until: Option<Instant>,
}

/// The state of the voice notes, managed by Tauri.
#[derive(Default)]
pub struct VoiceNotes {
    listening: Mutex<Option<Arc<Listening>>>,
    reader: Mutex<Reader>,
    /// Told on every change of `reader`.
    changed: Condvar,
}

impl VoiceNotes {
    /// Ends the press if `which` says so, and hands it over for its microphone to be closed.
    fn end_if(&self, which: impl FnOnce(&Listening) -> bool) -> Option<Arc<Listening>> {
        let mut slot = lock(&self.listening);
        if !slot.as_deref().is_some_and(which) {
            return None;
        }
        let listening = slot.take()?;
        // Set here and not only in `close`, so a microphone that is still opening never stays on.
        listening.ended.store(true, Ordering::SeqCst);
        Some(listening)
    }

    /// Forgets the notes of `owner` (or only `id`) that are not written yet.
    fn drop_notes(&self, owner: &dyn Fn(&str) -> bool, id: Option<u64>) {
        let mut reader = lock(&self.reader);
        let ours = |o: &str, i: u64| owner(o) && id.is_none_or(|id| id == i);
        reader.notes.retain(|n| !ours(&n.owner, n.id));
        if let Some(current) = reader.current.as_ref().filter(|c| ours(&c.owner, c.id)) {
            current.cancel.cancel();
        }
        self.changed.notify_all();
    }

    fn reading(&self) -> bool {
        let reader = lock(&self.reader);
        reader.current.is_some() || !reader.notes.is_empty()
    }
}

/// Makes the state. Once, at start.
pub fn setup(app: &AppHandle) {
    app.manage(VoiceNotes::default());
}

fn notes(app: &AppHandle) -> &VoiceNotes {
    app.state::<VoiceNotes>().inner()
}

fn tell(app: &AppHandle, owner: &str, state: VoiceState) {
    let _ = app.emit_to(EventTarget::webview_window(owner), voice_events::STATE, state);
}

fn tell_phase(app: &AppHandle, owner: &str, id: u64, phase: Phase) {
    tell(app, owner, VoiceState { id, phase, text: None, error: None });
}

fn tell_failed(app: &AppHandle, owner: &str, id: u64, code: ErrorCode) {
    tell(app, owner, VoiceState { id, phase: Phase::Failed, text: None, error: Some(code) });
}

// ----------------------------------------------------------------------------------- listening

/// V went down in `window`: opens the microphone and starts to load the model, or says what is
/// missing. `id` is the page's own name for the note.
pub fn start(app: &AppHandle, window: &WebviewWindow, id: u64, held: Held) -> CommandResult<VoiceStart> {
    let settings = app.state::<AppState>().settings.get();
    if !settings.recording.voice_notes {
        return Err(CommandError::invalid("voice notes are off"));
    }
    let model = model_store(app)?.info();
    if !model.installed {
        return Ok(VoiceStart::NoModel {
            bytes: model.bytes,
            downloading: crate::recording::transcript::downloading(app),
            offline: settings.general.offline,
        });
    }
    match crate::permissions::status(app).microphone {
        PermissionState::Granted | PermissionState::NotRequired => {}
        state => {
            return Ok(VoiceStart::NoPermission {
                can_ask: state == PermissionState::NotDetermined,
                keeps: crate::commands::history::records(app),
            })
        }
    }

    let state = notes(app);
    // A press whose end was lost is over once another one begins.
    if let Some(earlier) = state.end_if(|_| true) {
        finish_later(app, earlier);
    }
    let owner = window.label().to_string();
    let listening = Listening::new(id, &owner);
    *lock(&state.listening) = Some(listening.clone());
    warm_up(app);

    let device = settings.recording.microphone_device.clone();
    let press = system::Press::now(held);
    let (handle, window) = (app.clone(), window.clone());
    let spawned = std::thread::Builder::new()
        .name("glimpsfy-voice".into())
        .spawn(move || listen(&handle, &window, &listening, device, press));
    if let Err(error) = spawned {
        state.end_if(|l| l.id == id && l.owner == owner);
        return Err(CommandError::internal(error.to_string()));
    }
    Ok(VoiceStart::Listening)
}

/// The microphone of Settings › Recording, or the system's own while that one is not connected,
/// as the setting says.
fn open_microphone(device: &Option<String>, sink: Box<dyn StreamSink>) -> OpenResult {
    let connected =
        device.clone().filter(|id| glimpsfy_record::devices::list().microphones.iter().any(|m| m.id == *id));
    glimpsfy_capture::open_microphone(MicrophoneSource { device_id: connected }, sink)
}

/// The thread of one press: opens the microphone, sends its level and looks for the press' end.
fn listen(
    app: &AppHandle,
    window: &WebviewWindow,
    listening: &Arc<Listening>,
    device: Option<String>,
    press: system::Press,
) {
    let state = notes(app);
    let this = |l: &Listening| l.id == listening.id && l.owner == listening.owner;
    if let Err(error) = listening.open(|sink| open_microphone(&device, sink)) {
        trace::log(format!("[glimpsfy] voice note: the microphone did not open: {error}"));
        if state.end_if(this).is_some() {
            tell_failed(app, &listening.owner, listening.id, CommandError::from(error).code);
        }
        return;
    }
    let since = Instant::now();
    // Whether the window has the keyboard is worth asking only once it had it: a press on the
    // button may come before the window's turn.
    let mut had_focus = false;
    while !listening.ended.load(Ordering::SeqCst) {
        std::thread::sleep(TICK);
        let focused = window.is_focused().unwrap_or(false);
        had_focus |= focused;
        let signs = Signs {
            focused: focused || !had_focus,
            held: press.held(),
            broken: listening.ear.broken.load(Ordering::SeqCst),
            elapsed: since.elapsed(),
        };
        if !goes_on(signs) {
            if let Some(over) = state.end_if(this) {
                finish(app, &over);
            }
            return;
        }
        let level = f32::from_bits(listening.ear.level.load(Ordering::Relaxed));
        let payload = VoiceLevel { id: listening.id, level };
        let _ = app.emit_to(EventTarget::webview_window(&listening.owner), voice_events::LEVEL, payload);
    }
}

/// V was released: the microphone closes and what was said is read. Blocks until it is closed.
pub fn stop(app: &AppHandle, owner: &str, id: u64) {
    if let Some(listening) = notes(app).end_if(|l| l.id == id && l.owner == owner) {
        finish(app, &listening);
    }
}

fn finish(app: &AppHandle, listening: &Listening) {
    listening.close();
    let audio = listening.ear.take();
    let state = notes(app);
    let loaded = {
        let mut reader = lock(&state.reader);
        reader.notes.push_back(Note { id: listening.id, owner: listening.owner.clone(), audio });
        state.changed.notify_all();
        reader.loaded
    };
    tell_phase(app, &listening.owner, listening.id, if loaded { Phase::Reading } else { Phase::Preparing });
    // The thread may have given up meanwhile (the load failed), so it is asked for again.
    warm_up(app);
}

/// `finish` off this thread, for the callers that cannot wait for the microphone.
fn finish_later(app: &AppHandle, listening: Arc<Listening>) {
    let app = app.clone();
    std::thread::spawn(move || finish(&app, &listening));
}

/// Ends the press if `which` says so and forgets its sound. The microphone closes on a thread of
/// its own, because the callers (the main thread among them) cannot wait for it.
fn discard(app: &AppHandle, which: impl FnOnce(&Listening) -> bool) {
    if let Some(listening) = notes(app).end_if(which) {
        std::thread::spawn(move || {
            listening.close();
            drop(listening.ear.take());
        });
    }
}

/// Esc, or a press too short to mean anything: `id`, or with `None` every note of the window, is
/// neither listened to nor read any more.
pub fn cancel(app: &AppHandle, owner: &str, id: Option<u64>) {
    discard(app, |l| l.owner == owner && id.is_none_or(|id| id == l.id));
    notes(app).drop_notes(&|o| o == owner, id);
}

/// The capture closed: the notes of its overlays go with it.
pub fn capture_closed(app: &AppHandle) {
    let Some(state) = app.try_state::<VoiceNotes>() else { return };
    let overlay = |owner: &str| crate::windows::overlay_display(owner).is_some();
    discard(app, |l| overlay(&l.owner));
    state.drop_notes(&overlay, None);
}

/// The screen locked, the Mac goes to sleep or another user's session came forward: nobody speaks
/// to a window any more. What was said until then is still read.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn screen_gone(app: &AppHandle) {
    let Some(state) = app.try_state::<VoiceNotes>() else { return };
    if let Some(listening) = state.end_if(|_| true) {
        finish_later(app, listening);
    }
}

// ------------------------------------------------------------------------------------- reading

/// Starts the reading thread, and the load of the model with it, or keeps the one that runs.
fn warm_up(app: &AppHandle) {
    let state = notes(app);
    let mut reader = lock(&state.reader);
    reader.warm_until = Some(Instant::now() + WARM);
    state.changed.notify_all();
    if reader.running {
        return;
    }
    reader.running = true;
    let handle = app.clone();
    if let Err(error) = std::thread::Builder::new().name("glimpsfy-voice-read".into()).spawn(move || read(&handle)) {
        reader.running = false;
        let waiting = std::mem::take(&mut reader.notes);
        drop(reader);
        trace::log(format!("[glimpsfy] voice note: the reading thread did not start: {error}"));
        waiting.iter().for_each(|n| tell_failed(app, &n.owner, n.id, ErrorCode::Internal));
    }
}

/// The reading thread.
fn read(app: &AppHandle) {
    let state = notes(app);
    loop {
        let started = Instant::now();
        let loaded = model_store(app).and_then(|store| WhisperEngine::load(&store).map_err(CommandError::from));
        let failure = match loaded {
            Ok(engine) => {
                trace::log(format!("[glimpsfy] voice note: the model loaded in {} ms", started.elapsed().as_millis()));
                let waiting: Vec<(String, u64)> = {
                    let mut reader = lock(&state.reader);
                    reader.loaded = true;
                    reader.notes.iter().map(|n| (n.owner.clone(), n.id)).collect()
                };
                waiting.iter().for_each(|(owner, id)| tell_phase(app, owner, *id, Phase::Reading));
                serve(app, &engine);
                ErrorCode::Cancelled
            }
            Err(error) => {
                trace::log(format!("[glimpsfy] voice note: the model did not load: {}", error.message));
                error.code
            }
        };
        // The engine is dropped here, before anyone is told that the thread is over.
        let mut reader = lock(&state.reader);
        let again = failure == ErrorCode::Cancelled && !reader.leave && !reader.notes.is_empty();
        reader.loaded = false;
        if again {
            continue;
        }
        let waiting = std::mem::take(&mut reader.notes);
        reader.running = false;
        reader.leave = false;
        state.changed.notify_all();
        drop(reader);
        waiting.iter().for_each(|n| tell_failed(app, &n.owner, n.id, failure));
        return;
    }
}

/// Reads the notes as they come, until the model was idle for [`WARM`] or has to leave.
fn serve(app: &AppHandle, engine: &WhisperEngine) {
    let state = notes(app);
    loop {
        let cancel = CancelToken::new();
        let next = {
            let mut reader = lock(&state.reader);
            loop {
                if reader.leave {
                    return;
                }
                if let Some(next) = reader.notes.pop_front() {
                    reader.current = Some(Current { id: next.id, owner: next.owner.clone(), cancel: cancel.clone() });
                    break next;
                }
                let left = reader.warm_until.map_or(Duration::ZERO, |t| t.saturating_duration_since(Instant::now()));
                if left.is_zero() {
                    return;
                }
                reader = state.changed.wait_timeout(reader, left).unwrap_or_else(|e| e.into_inner()).0;
            }
        };
        let settings = app.state::<AppState>().settings.get();
        let language = Some(settings.recording.transcript_language.as_str()).filter(|l| !l.is_empty() && *l != "auto");
        let options = NoteOptions { language, likely: Some(i18n::resolve(settings.general.language)) };
        let started = Instant::now();
        let outcome = note(engine, &next.audio, options, &cancel);
        let spoken_ms = next.audio.len() as u64 * 1000 / u64::from(glimpsfy_speech::SAMPLE_RATE);
        let (owner, id) = (next.owner.clone(), next.id);
        drop(next);
        {
            let mut reader = lock(&state.reader);
            reader.current = None;
            reader.warm_until = Some(Instant::now() + WARM);
            state.changed.notify_all();
        }
        let took = started.elapsed().as_millis();
        match outcome {
            // Cancelled after the last step: the page forgot the note already.
            _ if cancel.is_cancelled() => {}
            Err(SpeechError::Cancelled) => {}
            Ok(Some(text)) => {
                trace::log(format!("[glimpsfy] voice note: {spoken_ms} ms read in {took} ms"));
                tell(app, &owner, VoiceState { id, phase: Phase::Written, text: Some(text), error: None });
            }
            Ok(None) => {
                trace::log(format!("[glimpsfy] voice note: {spoken_ms} ms not understood, in {took} ms"));
                tell_phase(app, &owner, id, Phase::Unclear);
            }
            Err(error) => {
                trace::log(format!("[glimpsfy] voice note: the reading failed: {error}"));
                tell_failed(app, &owner, id, CommandError::from(error).code);
            }
        }
    }
}

/// Holds a recording's transcription while a note is read, so the note, which somebody waits for,
/// has the processor to itself. Called between the windows of 30 s the transcription reads, which
/// is the only place it can wait without being cancelled.
pub fn give_way(app: &AppHandle, cancel: &CancelToken) {
    let Some(state) = app.try_state::<VoiceNotes>() else { return };
    let mut reader = lock(&state.reader);
    while (reader.current.is_some() || !reader.notes.is_empty()) && !cancel.is_cancelled() {
        reader = state.changed.wait_timeout(reader, Duration::from_millis(100)).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// Drops the warm model before its file is removed, or fails with `busy` while a note is spoken
/// or read. Blocks until the memory is free.
pub fn let_go(app: &AppHandle) -> CommandResult<()> {
    let state = notes(app);
    let busy = || CommandError::new(ErrorCode::Busy, "the speech model is in use");
    if lock(&state.listening).is_some() || state.reading() {
        return Err(busy());
    }
    if leave(state, LOAD_WAIT) {
        Ok(())
    } else {
        Err(busy())
    }
}

/// Asks the reading thread to drop the model and waits for it, for `limit` at most.
fn leave(state: &VoiceNotes, limit: Duration) -> bool {
    let deadline = Instant::now() + limit;
    let mut reader = lock(&state.reader);
    if reader.running {
        reader.leave = true;
        state.changed.notify_all();
    }
    while reader.running {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        reader = state.changed.wait_timeout(reader, left).unwrap_or_else(|e| e.into_inner()).0;
    }
    true
}

/// Asked when the app is about to exit or to install an update: the microphone closes and the
/// model is dropped before the process ends. ggml's Metal device asserts at exit while a model
/// still holds GPU memory, which would end the quit in a crash report, so a load that is under
/// way is waited for as well.
pub fn end_for_exit(app: &AppHandle) {
    let Some(state) = app.try_state::<VoiceNotes>() else { return };
    discard(app, |_| true);
    state.drop_notes(&|_| true, None);
    let loading = {
        let reader = lock(&state.reader);
        reader.running && !reader.loaded
    };
    if !leave(&state, if loading { LOAD_WAIT } else { EXIT_WAIT }) {
        trace::log("[glimpsfy] quit: the speech model did not leave in time");
    }
}

// -------------------------------------------------------------------------------- the held key

/// Whether the key or the button that opened the microphone is still down, asked of the system.
/// macOS answers for the hardware, whatever window has the keyboard; elsewhere the page's events
/// and the loss of the keyboard say it.
#[cfg(target_os = "macos")]
mod system {
    use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGMouseButton};

    use super::Held;

    const HARDWARE: CGEventSourceStateID = CGEventSourceStateID::HIDSystemState;
    /// The modifiers' key codes, which say nothing about V.
    const MODIFIERS: std::ops::RangeInclusive<u16> = 54..=63;

    pub enum Press {
        /// The keys that were down when the press began: V among them, wherever the layout has it.
        Keys(Vec<u16>),
        Pointer,
        /// The hardware knew of no key (another device typed it), so there is nothing to ask.
        Unknown,
    }

    fn down(key: u16) -> bool {
        CGEventSource::key_state(HARDWARE, key)
    }

    fn button() -> bool {
        CGEventSource::button_state(HARDWARE, CGMouseButton::Left)
    }

    impl Press {
        pub fn now(held: Held) -> Press {
            match held {
                Held::Key => {
                    let keys: Vec<u16> = (0..128).filter(|k| !MODIFIERS.contains(k) && down(*k)).collect();
                    if keys.is_empty() {
                        Press::Unknown
                    } else {
                        Press::Keys(keys)
                    }
                }
                Held::Pointer if button() => Press::Pointer,
                Held::Pointer => Press::Unknown,
            }
        }

        pub fn held(&self) -> bool {
            match self {
                Press::Keys(keys) => keys.iter().any(|k| down(*k)),
                Press::Pointer => button(),
                Press::Unknown => true,
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod system {
    pub struct Press;

    impl Press {
        pub fn now(_: super::Held) -> Press {
            Press
        }

        pub fn held(&self) -> bool {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use glimpsfy_capture::StreamConfig;

    use super::*;

    /// A microphone that counts as open from `start` to `stop`.
    struct Fake(Arc<AtomicBool>);

    impl CaptureStream for Fake {
        fn start(&mut self) -> Result<(), CaptureError> {
            self.0.store(true, Ordering::SeqCst);
            Ok(())
        }
        fn stop(&mut self) -> Result<(), CaptureError> {
            self.0.store(false, Ordering::SeqCst);
            Ok(())
        }
        fn update(&mut self, _: StreamConfig) -> Result<(), CaptureError> {
            Ok(())
        }
    }

    const OVERLAY: &str = "overlay-1";

    /// Every way a press ends finds it and closes its microphone, also when the end comes while
    /// the microphone is still opening. A microphone left open would record the room unseen.
    #[test]
    fn the_microphone_closes_on_release_on_close_and_on_lost_focus() {
        let open = Signs { focused: true, held: true, broken: false, elapsed: Duration::ZERO };
        assert!(goes_on(open));
        for over in [
            Signs { focused: false, ..open },
            Signs { held: false, ..open },
            Signs { broken: true, ..open },
            Signs { elapsed: LIMIT, ..open },
        ] {
            assert!(!goes_on(over), "{over:?}");
        }

        type End = (&'static str, fn(&VoiceNotes) -> Option<Arc<Listening>>);
        let ends: [End; 3] = [
            ("release", |s| s.end_if(|l| l.id == 7 && l.owner == OVERLAY)),
            ("close", |s| s.end_if(|l| crate::windows::overlay_display(&l.owner).is_some())),
            ("lost focus, lock and limit", |s| s.end_if(|_| true)),
        ];
        for (name, end) in ends {
            for while_opening in [false, true] {
                let state = VoiceNotes::default();
                let listening = Listening::new(7, OVERLAY);
                *lock(&state.listening) = Some(listening.clone());
                let on = Arc::new(AtomicBool::new(false));
                let (opening, opened) = mpsc::channel();
                let (go, wait) = mpsc::channel::<()>();
                let thread = {
                    let (listening, on) = (listening.clone(), on.clone());
                    let wait = Mutex::new(wait);
                    std::thread::spawn(move || {
                        listening.open(|_| {
                            opening.send(()).unwrap();
                            lock(&wait).recv().unwrap();
                            Ok(Box::new(Fake(on.clone())))
                        })
                    })
                };
                opened.recv().unwrap();
                if !while_opening {
                    go.send(()).unwrap();
                    while !on.load(Ordering::SeqCst) || lock(&listening.stream).is_none() {
                        std::thread::yield_now();
                    }
                }
                let over = end(&state).unwrap_or_else(|| panic!("{name} did not end the press"));
                over.close();
                if while_opening {
                    go.send(()).unwrap();
                }
                thread.join().unwrap().unwrap();
                assert!(!on.load(Ordering::SeqCst), "{name} left the microphone open (while opening: {while_opening})");
                assert!(lock(&listening.stream).is_none() && lock(&state.listening).is_none());
            }
        }
    }

    /// The sound leaves the ear once, and nothing on its way can write it: no line of the modules
    /// it passes through opens a file, keeps it in a serialised type or logs it.
    #[test]
    fn the_sound_is_never_written() {
        let ear = Arc::new(Ear::default());
        let buffer = || AudioBuffer {
            timestamp: glimpsfy_capture::HostTime(0),
            source: glimpsfy_capture::AudioSource::Microphone,
            sample_rate: 48_000,
            channels: 1,
            samples: vec![0.25; 4_800],
        };
        let sink = EarSink(ear.clone());
        sink.audio(buffer());
        assert!(!ear.take().is_empty());
        sink.audio(buffer());
        assert!(ear.take().is_empty(), "the ear went on listening after its sound was taken");

        let sources = [
            ("voice_note.rs", include_str!("voice_note.rs")),
            ("note.rs", include_str!("../../crates/speech/src/note.rs")),
        ];
        for (name, source) in sources {
            let code = source.split("#[cfg(test)]").next().unwrap_or_default();
            for line in code.lines().map(str::trim).filter(|l| !l.starts_with("//")) {
                for word in ["std::fs", "File::", "write_atomically", "hound", "OpenOptions", "println!", "dbg!"] {
                    assert!(!line.contains(word), "{name} may write the sound: {line}");
                }
                let logs = line.contains("trace::log");
                assert!(!(logs && (line.contains("audio") || line.contains("text"))), "{name} logs a note: {line}");
            }
        }
    }
}
