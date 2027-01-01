//! Marking for an agent, from the open overlay to the answer: whose question the user marks for,
//! the proof that the user pressed Send, the set that goes to the waiting agent or into the box
//! an agent collects from, and everything that ends a marking without sending.

use std::time::{Duration, Instant};

use glimpsfy_capture::{DisplayId, Frame};
use glimpsfy_mcp::gate::RequestId;
use glimpsfy_mcp::tools::{Ask, Content, ToolError, DEFAULT_EDGE};
use glimpsfy_ocr::Bounds;
use tauri::{AppHandle, Manager};

use super::marks::{DrawnMark, MarkSet};
use super::{agents, changed, emit_state, host};
use crate::commands::agents::{AgentAskKind, AgentToast, MarksNews};
use crate::commands::capture::{CaptureId, CaptureMode, CloseReason};
use crate::commands::error::{CommandError, CommandResult, ErrorCode};
use crate::commands::marks::{MarkingFor, WaitingMarks};
use crate::session::CaptureSession;
use crate::{output, trace, windows, AppState};

/// How long the page may take to render and hand over the image after the user pressed Send.
const HAND_OVER_WITHIN: Duration = Duration::from_secs(30);
/// How long a marking an agent asked for may be without an open capture before it counts as never
/// opened.
const OPENS_WITHIN: Duration = Duration::from_secs(10);

/// One marking, from its overlay's opening (or the agent's allowed request) to its answer.
pub(super) struct Marking {
    /// The request it answers; `None` when the user started it.
    request: Option<RequestId>,
    /// The capture it runs in, once open.
    capture: Option<CaptureId>,
    agent: Option<String>,
    question: Option<String>,
    max_edge: u32,
    since: Instant,
    /// The user pressed Send at this time; the image that follows is taken once.
    confirmed: Option<Instant>,
    /// The agent stopped waiting, so what the user sends waits to be collected.
    abandoned: bool,
    /// Its image arrived and the text under its boxes is being read.
    sending: bool,
}

impl Marking {
    /// The marking of an allowed `ask_user_to_mark`.
    pub(super) fn asked(request: RequestId, agent: Option<String>, ask: &Ask) -> Option<Marking> {
        let Ask::Mark { question, max_edge } = ask else {
            return None;
        };
        Some(Marking {
            request: Some(request),
            agent,
            question: Some(question.clone()),
            max_edge: *max_edge,
            ..Marking::own(None)
        })
    }

    /// A marking the user started.
    fn own(capture: Option<CaptureId>) -> Marking {
        Marking {
            request: None,
            capture,
            agent: None,
            question: None,
            max_edge: DEFAULT_EDGE,
            since: Instant::now(),
            confirmed: None,
            abandoned: false,
            sending: false,
        }
    }

    pub(super) fn answers(&self, request: RequestId) -> bool {
        self.request == Some(request)
    }
}

fn not_marking() -> CommandError {
    CommandError::not_found("no marking is open in this capture")
}

/// Runs `with` on the marking of `capture`.
fn of_capture<T>(app: &AppHandle, capture: CaptureId, with: impl FnOnce(&mut Marking) -> T) -> CommandResult<T> {
    let state = agents(app);
    let mut inner = state.locked();
    inner.markings.iter_mut().find(|m| m.capture == Some(capture)).map(with).ok_or_else(not_marking)
}

/// Whether a marking is open, so the input watch stays on.
pub(super) fn is_open(app: &AppHandle) -> bool {
    !agents(app).locked().markings.is_empty()
}

/// A capture that lets the user select for an agent, or mark, opened on the screen. One whose
/// request ended while it opened, or that opened onto a locked screen, closes again.
pub fn opened(app: &AppHandle, session: &CaptureSession) {
    if session.agent.is_none() && session.mode != CaptureMode::Mark {
        return;
    }
    let state = agents(app);
    let wanted = {
        let mut inner = state.locked();
        let now = Instant::now();
        // A marking whose capture never opened would keep the input watch on.
        inner.markings.retain(|m| m.capture.is_some() || now.duration_since(m.since) < OPENS_WITHIN);
        match session.agent {
            None => {
                inner.markings.push(Marking::own(Some(session.id)));
                true
            }
            Some(request) => {
                let marking = inner.markings.iter_mut().find(|m| m.answers(request));
                let marks = marking.map(|m| m.capture = Some(session.id)).is_some();
                marks || inner.picking.as_ref().is_some_and(|p| p.request == request)
            }
        }
    };
    if !wanted || state.gate.is_locked() {
        forget(app, session.id);
        crate::session::close(app, session.id, CloseReason::Cancelled);
    }
    changed(app);
}

/// Whom the marking of `capture` is for, for the panel's title and question.
pub fn info(app: &AppHandle, capture: CaptureId) -> CommandResult<MarkingFor> {
    of_capture(app, capture, |m| MarkingFor {
        asked: m.request.is_some(),
        agent: m.agent.clone(),
        question: m.question.clone(),
    })
}

fn forget(app: &AppHandle, capture: CaptureId) {
    agents(app).locked().markings.retain(|m| m.capture != Some(capture));
}

/// The marking's capture closed without a Send (Esc, Cancel, a failure): nothing of it stays.
pub fn closed(app: &AppHandle, capture: CaptureId) {
    if app.try_state::<super::Agents>().is_none() {
        return;
    }
    let ended = {
        let state = agents(app);
        let mut inner = state.locked();
        let before = inner.markings.len();
        inner.markings.retain(|m| m.capture != Some(capture) || m.sending);
        before != inner.markings.len()
    };
    if ended {
        changed(app);
    }
}

/// The request of a marking ended before its overlay opened.
pub(super) fn drop_unopened(app: &AppHandle, request: RequestId) {
    agents(app).locked().markings.retain(|m| !m.answers(request) || m.capture.is_some());
}

/// The user pressed Send: the click or the key itself is checked here, before the page renders
/// anything, and the image that follows is taken once. Runs on the main thread.
pub fn confirm(
    app: &AppHandle,
    window: &tauri::WebviewWindow,
    capture: CaptureId,
    button: Bounds,
) -> CommandResult<()> {
    if agents(app).gate.is_locked() || !pressed_send(window, button) {
        return Err(CommandError::new(ErrorCode::NotConfirmed, "Send was not pressed by the user's own hand"));
    }
    of_capture(app, capture, |m| m.confirmed = Some(Instant::now()))
}

#[cfg(target_os = "macos")]
fn pressed_send(window: &tauri::WebviewWindow, button: Bounds) -> bool {
    use super::marks::{is_send, Act, Press};
    use crate::macos::approval;

    let Some(input) = approval::take_input() else {
        return false;
    };
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return false;
    };
    let act = if input.click {
        Act::Click { x: input.point.0, y: input.point.1 }
    } else {
        Act::Key { enter: matches!(input.key, approval::KEY_RETURN | approval::KEY_ENTER), command: input.command }
    };
    let own_window = approval::window_number(window, mtm) == Some(input.window);
    let press = Press { hardware: input.hardware, age: input.at.elapsed(), own_window, act };
    is_send(press, button, super::CLICK_FRESH)
}

#[cfg(not(target_os = "macos"))]
fn pressed_send(_: &tauri::WebviewWindow, _: Bounds) -> bool {
    false
}

/// Whether the image of `capture`'s Send may be taken now; the confirmation is used up.
pub fn take_confirmation(app: &AppHandle, capture: CaptureId) -> CommandResult<()> {
    let confirmed = of_capture(app, capture, |m| {
        let fresh = m.confirmed.take().is_some_and(|at| at.elapsed() <= HAND_OVER_WITHIN) && !m.sending;
        m.sending |= fresh;
        fresh
    })?;
    if confirmed {
        Ok(())
    } else {
        Err(CommandError::new(ErrorCode::NotConfirmed, "Send was not pressed"))
    }
}

/// The image could not be taken after all, and its capture is still open: Send works again.
pub fn hand_over_failed(app: &AppHandle, capture: CaptureId) {
    let _ = of_capture(app, capture, |m| m.sending = false);
    if app.state::<AppState>().sessions.get(capture).is_none() {
        forget(app, capture);
        changed(app);
    }
}

/// Delivers what the user sent: the drawn image and its boxes. The overlay is closed by now, so
/// whatever fails here still keeps the notes.
pub fn deliver(app: &AppHandle, capture: CaptureId, display: DisplayId, frame: Frame, drawn: &[DrawnMark]) {
    let Ok((question, max_edge)) = of_capture(app, capture, |m| (m.question.clone(), m.max_edge)) else {
        return;
    };
    let thumbnail = output::thumbnail(&frame);
    let set = compose(app, question, max_edge, frame, drawn).map(|mut set| {
        set.thumbnail = thumbnail;
        set
    });
    // A lock that came while the text was read has taken the marking away, and with it the set.
    let (marking, answered) = {
        let state = agents(app);
        let mut inner = state.locked();
        let Some(at) = inner.markings.iter().position(|m| m.capture == Some(capture)) else {
            return;
        };
        if state.gate.is_locked() {
            return;
        }
        let marking = inner.markings.remove(at);
        if let (Some(request), Ok(set)) = (marking.request, &set) {
            picture(&mut inner, request, set);
        }
        let picking = inner.picking.as_ref().filter(|p| !marking.abandoned && marking.request == Some(p.request));
        let answer = || set.as_ref().map(MarkSet::content).map_err(Clone::clone);
        let answered = picking.is_some_and(|p| p.done.send(answer()).is_ok());
        (marking, answered)
    };
    changed(app);
    if answered {
        return;
    }
    match set {
        Ok(set) => {
            let news = match marking.request {
                Some(_) => MarksNews::Kept,
                None if someone_listens(app) => MarksNews::Ready,
                None => MarksNews::Alone,
            };
            keep(app, set, marking.agent, news, Some(display));
        }
        Err(error) => windows::toast_failure(app, Some(display), &CommandError::internal(error.message())),
    }
}

/// Gives the request's card the picture of what was sent, for its toast and its history entry.
fn picture(inner: &mut super::Inner, request: RequestId, set: &MarkSet) {
    if let Some(card) = inner.cards.get_mut(&request) {
        show_on(card, set);
    }
    let connection = inner.picking.as_ref().filter(|p| p.request == request).map(|p| p.connection);
    if let Some(connection) = connection.and_then(|id| inner.connections.get_mut(&id)) {
        let mut card = host::Card::empty(AgentAskKind::Mark);
        show_on(&mut card, set);
        connection.marks = Some(card);
    }
}

fn show_on(card: &mut host::Card, set: &MarkSet) {
    let (width, height) = set.size();
    (card.width, card.height, card.thumbnail) = (Some(width), Some(height), set.thumbnail.clone());
}

fn compose(
    app: &AppHandle,
    question: Option<String>,
    max_edge: u32,
    frame: Frame,
    drawn: &[DrawnMark],
) -> Result<MarkSet, ToolError> {
    let png = |frame: &Frame| host::png(frame, max_edge).map(|(png, size)| (png, (size.width, size.height)));
    // A recognition that fails costs the text under the boxes, never the notes.
    let read = |frame| {
        crate::commands::ocr::recognize(app, frame, None, None)
            .inspect_err(|e| trace::log(format!("[glimpsfy] agents: the marks' text was not read: {}", e.message)))
            .ok()
    };
    MarkSet::of_drawn(question, frame, drawn, png, read)
}

/// An agent that may collect marks is connected.
fn someone_listens(app: &AppHandle) -> bool {
    allowed(app) && agents(app).locked().connections.iter().any(|(id, c)| *id != 0 && c.connected)
}

/// Whether Settings lets agents ask for marks and collect them.
pub(super) fn allowed(app: &AppHandle) -> bool {
    app.state::<AppState>().settings.get().agents.marking
}

/// Puts `set` where an agent collects it, for 10 minutes, and says so.
pub(super) fn keep(app: &AppHandle, set: MarkSet, agent: Option<String>, news: MarksNews, display: Option<DisplayId>) {
    let count = set.count();
    let thumbnail = set.thumbnail.clone();
    {
        let state = agents(app);
        // Read again under the lock that `ended_by_lock` takes: the screen may have locked since.
        let mut inner = state.locked();
        if state.gate.is_locked() {
            return;
        }
        let until = inner.waiting.put(set, agent.clone(), Instant::now());
        drop(inner);
        expire_at(app, until);
    }
    emit_state(app);
    tell(app, news, agent, count, thumbnail, display);
}

/// Takes the set out of the memory once its time is up, whether or not anyone looks.
fn expire_at(app: &AppHandle, until: Instant) {
    let app = app.clone();
    let spawned = std::thread::Builder::new().name("glimpsfy-marks-expire".into()).spawn(move || {
        std::thread::sleep(until.saturating_duration_since(Instant::now()));
        agents(&app).locked().waiting.expire(Instant::now());
        emit_state(&app);
    });
    if let Err(error) = spawned {
        // Every read checks the time as well, so an expired set is never handed out.
        trace::log(format!("[glimpsfy] agents: the marks' expiry: {error}"));
    }
}

/// `get_marks`: hands the waiting set to the agent of `connection`, once.
pub(super) fn collect(app: &AppHandle, connection: u64) -> Result<Vec<Content>, ToolError> {
    let set = {
        let state = agents(app);
        let mut inner = state.locked();
        if state.gate.is_locked() {
            return Err(ToolError::ScreenLocked);
        }
        let agent = inner.connections.get(&connection).and_then(|c| c.agent.clone());
        let set = inner.waiting.take(agent.as_deref(), Instant::now());
        if let (Some(set), Some(connection)) = (&set, inner.connections.get_mut(&connection)) {
            let mut card = host::Card::empty(AgentAskKind::Mark);
            show_on(&mut card, set);
            connection.marks = Some(card);
        }
        set
    };
    emit_state(app);
    set.map(|set| set.content()).ok_or(ToolError::NoMarks)
}

/// The marks that wait, for Settings.
pub(super) fn waiting(inner: &super::Inner) -> Option<WaitingMarks> {
    inner
        .waiting
        .peek(Instant::now())
        .map(|(set, left)| WaitingMarks { count: set.count(), left_ms: left.as_millis() as u64 })
}

/// Settings' Delete: the waiting marks are gone.
pub fn delete(app: &AppHandle) {
    agents(app).locked().waiting.clear();
    emit_state(app);
}

/// Puts the waiting marks on the clipboard as text, with the path of their image, which is
/// written into the inbox like the file of a copied path. They stay for an agent to collect.
pub fn copy(app: &AppHandle) -> CommandResult<()> {
    let set = agents(app).locked().waiting.peek(Instant::now()).map(|(set, _)| set.clone());
    let set = set.ok_or_else(|| CommandError::not_found("no marks wait"))?;
    let origin = output::Origin::unknown(CaptureId(0));
    let path = output::write_inbox_named(app, &origin, set.size(), set.png())?;
    output::copy_text(&set.as_text(Some(&crate::send::quote_path(&path.to_string_lossy()))))
}

/// The agent stopped waiting for `request` while the user selects or marks. Its call ends now; a
/// marking goes on, and what the user sends then waits for the agent to collect it.
pub(super) fn abandoned(app: &AppHandle, request: RequestId) {
    let state = agents(app);
    let mut inner = state.locked();
    if let Some(marking) = inner.markings.iter_mut().find(|m| m.answers(request)) {
        marking.abandoned = true;
    }
    if let Some(picking) = inner.picking.as_ref().filter(|p| p.request == request && p.ask.is_marking()) {
        let _ = picking.done.send(Err(ToolError::Gone));
    }
}

/// Whether the marking of `request` is still open when its call ends for having waited too long.
/// It goes on without the agent, and what the user sends then waits to be collected.
pub(super) fn outlasts(app: &AppHandle, request: RequestId) -> bool {
    let state = agents(app);
    let mut inner = state.locked();
    let open = inner.markings.iter_mut().find(|m| m.answers(request) && m.capture.is_some());
    open.map(|m| m.abandoned = true).is_some()
}

/// The screen locked, the Mac went to sleep or another user took the screen: an open selection
/// or marking closes, its agent is told, and the marks that wait are deleted.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) fn ended_by_lock(app: &AppHandle) {
    let ended = {
        let state = agents(app);
        let mut inner = state.locked();
        inner.waiting.clear();
        // The capture may already be closed and its text being read, so the markings themselves
        // are taken away: `deliver` finds nothing left to send.
        let marking = inner.markings.drain(..).next_back();
        let picking = inner.picking.as_ref();
        let asked = picking.is_some();
        if let Some(picking) = picking {
            let _ = picking.done.send(Err(ToolError::ScreenLocked));
        }
        (marking.is_some() || asked)
            .then(|| (asked || marking.as_ref().is_some_and(|m| m.request.is_some()), marking.and_then(|m| m.agent)))
    };
    if let Some(open) = app.state::<AppState>().sessions.current() {
        if open.agent.is_some() || open.mode == CaptureMode::Mark {
            crate::session::close(app, open.id, CloseReason::Cancelled);
        }
    }
    emit_state(app);
    if let Some((asked, agent)) = ended {
        tell(app, if asked { MarksNews::Locked } else { MarksNews::LockedOwn }, agent, 0, None, None);
    }
}

/// A toast about marks.
pub(super) fn tell(
    app: &AppHandle,
    news: MarksNews,
    agent: Option<String>,
    count: u32,
    thumbnail: Option<String>,
    display: Option<DisplayId>,
) {
    let mut toast = windows::Toast::new(windows::ToastKind::AgentMarks);
    toast.thumbnail = thumbnail;
    toast.agent = Some(AgentToast {
        agent,
        connection: 0,
        kind: AgentAskKind::Mark,
        minutes_left: None,
        always: false,
        count,
        agents: Vec::new(),
        marks: Some(news),
    });
    windows::toast(app, display, toast);
}

/// Whether the image of `request`'s marks is on its way, when its capture is closed already.
pub(super) fn is_sending(app: &AppHandle, request: RequestId) -> bool {
    agents(app).locked().markings.iter().any(|m| m.answers(request) && m.sending)
}
