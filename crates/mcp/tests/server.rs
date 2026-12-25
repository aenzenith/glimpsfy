//! What reaches the agent's side of the socket: nothing a request would send goes out before the
//! user answers it, and nothing goes out after a denial, a timeout or a lock. Marks go out only
//! once the user sent them, and to an agent that still waits.

use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use glimpsfy_mcp::gate::{Answer, Clock, ConnectionId, Evidence, Gate, RequestId, ARM_AFTER};
use glimpsfy_mcp::server::{self, ClientInfo, Host, Outcome, ServerInfo};
use glimpsfy_mcp::tools::{Ask, Content, ToolError};
use serde_json::{json, Value};

/// What the fake capture and the fake recognition hold; neither may reach the output early.
const PIXELS: [u8; 6] = [0x89, b'P', b'N', b'G', 0xde, 0xad];
const SECRET: &str = "the quarterly numbers";

struct FakeClock {
    base: Instant,
    offset: Mutex<Duration>,
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.base + *self.offset.lock().unwrap()
    }
}

struct FakeHost {
    offered: mpsc::Sender<RequestId>,
    /// The marking that is open: the test plays the user, who sends, cancels or locks the screen.
    marking: Mutex<Receiver<Result<Vec<Content>, ToolError>>>,
    opened: mpsc::Sender<RequestId>,
    abandoned: mpsc::Sender<RequestId>,
    kept: Mutex<Option<Vec<Content>>>,
}

impl Host for FakeHost {
    type Card = ();
    fn hello(&self, _: ConnectionId, _: &ClientInfo) {}
    fn bye(&self, _: ConnectionId) {}
    fn displays(&self) -> Result<Value, ToolError> {
        Ok(json!([]))
    }
    fn prepare(&self, _: ConnectionId, ask: &Ask) -> Result<(Vec<Content>, ()), ToolError> {
        Ok(match ask {
            Ask::Text { .. } => (vec![Content::Text(SECRET.into())], ()),
            _ => (vec![Content::Png(PIXELS.to_vec())], ()),
        })
    }
    fn offer(&self, id: RequestId, _: ConnectionId, _: ()) {
        let _ = self.offered.send(id);
    }
    fn select(&self, id: RequestId, _: ConnectionId, ask: &Ask) -> Result<Vec<Content>, ToolError> {
        if !ask.is_marking() {
            return Err(ToolError::UserDenied);
        }
        let _ = self.opened.send(id);
        self.marking.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap_or(Err(ToolError::UserDenied))
    }
    fn marking(&self) -> bool {
        true
    }
    fn marks(&self, _: ConnectionId) -> Result<Vec<Content>, ToolError> {
        self.kept.lock().unwrap().take().ok_or(ToolError::NoMarks)
    }
    fn abandoned(&self, id: RequestId) {
        let _ = self.abandoned.send(id);
    }
    fn undelivered(&self, _: ConnectionId, content: Vec<Content>) {
        *self.kept.lock().unwrap() = Some(content);
    }
    fn finish(&self, _: Option<RequestId>, _: ConnectionId, _: &Ask, _: &Outcome, _: &[Content]) {}
}

struct Session {
    gate: Arc<Gate>,
    clock: Arc<FakeClock>,
    input: std::io::PipeWriter,
    lines: Receiver<String>,
    offered: Receiver<RequestId>,
    /// Ends the open marking as the user would.
    user: mpsc::Sender<Result<Vec<Content>, ToolError>>,
    opened: Receiver<RequestId>,
    abandoned: Receiver<RequestId>,
}

impl Session {
    fn start() -> Session {
        let clock = Arc::new(FakeClock { base: Instant::now(), offset: Mutex::new(Duration::ZERO) });
        let gate = Arc::new(Gate::new(clock.clone(), || {}));
        let (offer_tx, offered) = mpsc::channel();
        let (user, marking) = mpsc::channel();
        let (opened_tx, opened) = mpsc::channel();
        let (abandoned_tx, abandoned) = mpsc::channel();
        let host = Arc::new(FakeHost {
            offered: offer_tx,
            marking: Mutex::new(marking),
            opened: opened_tx,
            abandoned: abandoned_tx,
            kept: Mutex::new(None),
        });
        let (to_server, input) = std::io::pipe().unwrap();
        let (from_server, output) = std::io::pipe().unwrap();
        let served = gate.clone();
        std::thread::spawn(move || {
            let info = ServerInfo { version: "test".into(), progress_every: server::PROGRESS_EVERY };
            server::serve(host, served, 1, info, to_server, output)
        });
        let (line_tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(from_server).lines() {
                let Ok(line) = line else { break };
                if line_tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut session = Session { gate, clock, input, lines, offered, user, opened, abandoned };
        session.send(json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "Claude Code", "version": "2" }
        }}));
        let hello = session.next();
        assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
        session
    }

    fn send(&mut self, message: Value) {
        writeln!(self.input, "{message}").unwrap();
        self.input.flush().unwrap();
    }

    fn next(&self) -> Value {
        let line = self.lines.recv_timeout(Duration::from_secs(5)).expect("a response");
        serde_json::from_str(&line).unwrap()
    }

    /// Everything the server wrote so far, without waiting for more.
    fn written(&self) -> String {
        let mut all = String::new();
        while let Ok(line) = self.lines.recv_timeout(Duration::from_millis(150)) {
            all.push_str(&line);
        }
        all
    }

    fn call(&mut self, id: u64, tool: &str, arguments: Value) -> RequestId {
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": tool, "arguments": arguments } }));
        let id = self.offered.recv_timeout(Duration::from_secs(5)).expect("the card");
        // The server offers the card a moment before it opens the request; a user's answer always
        // comes later than that, so the test waits for the gate to hold the request open.
        let until = Instant::now() + Duration::from_secs(5);
        while !self.gate.view().queue.iter().any(|p| p.id == id) {
            assert!(Instant::now() < until, "the request was never opened");
            std::thread::sleep(Duration::from_millis(1));
        }
        id
    }

    /// The card shows the request long enough for an answer to count.
    fn arm(&self, request: RequestId) {
        self.gate.show(request);
        self.gate.visible(Some(request));
        *self.clock.offset.lock().unwrap() += ARM_AFTER;
    }
}

fn leaks(text: &str) -> bool {
    text.contains("\"image\"")
        || text.contains("iVBO")
        || text.contains(SECRET)
        || text.contains(&glimpsfy_mcp::rpc::base64(&PIXELS))
}

#[test]
fn nothing_leaves_before_the_answer_or_after_a_denial() {
    let mut session = Session::start();
    let image = session.call(1, "capture_window", json!({ "app": "Terminal" }));
    let text = session.call(2, "read_text", json!({ "rect": { "x": 0, "y": 0, "width": 100, "height": 40 } }));
    assert!(!leaks(&session.written()), "the requests wait with nothing written");

    session.arm(image);
    session
        .gate
        .answer(image, Answer::Deny, Evidence::Click { input: 1, pressed: session.clock.now(), hardware: true })
        .unwrap();
    let denied = session.next();
    assert_eq!(denied["id"], 1);
    assert_eq!(denied["result"]["isError"], true);
    assert!(denied["result"]["content"][0]["text"].as_str().unwrap().starts_with("user_denied"));
    assert!(!leaks(&denied.to_string()));

    // A posted click answers nothing, so the text stays in the core.
    session.arm(text);
    assert!(session
        .gate
        .answer(text, Answer::Allow, Evidence::Click { input: 2, pressed: session.clock.now(), hardware: false })
        .is_err());
    assert!(!leaks(&session.written()));
    session.gate.answer(text, Answer::Deny, Evidence::Key { held: true }).unwrap();
    let denied = session.next();
    assert_eq!(denied["id"], 2);
    assert!(!leaks(&denied.to_string()));
}

#[test]
fn a_timeout_and_a_lock_send_nothing() {
    let mut session = Session::start();
    let late = session.call(1, "capture_display", json!({}));
    *session.clock.offset.lock().unwrap() += glimpsfy_mcp::gate::ANSWER_WITHIN;
    let timed_out = session.next();
    assert!(timed_out["result"]["content"][0]["text"].as_str().unwrap().starts_with("timeout"));
    assert!(!leaks(&timed_out.to_string()));
    assert!(session
        .gate
        .answer(late, Answer::Allow, Evidence::Click { input: 3, pressed: session.clock.now(), hardware: true })
        .is_err());

    let _waiting = session.call(2, "read_text", json!({ "rect": { "x": 0, "y": 0, "width": 10, "height": 10 } }));
    session.gate.lock_screen();
    let locked = session.next();
    assert!(locked["result"]["content"][0]["text"].as_str().unwrap().starts_with("screen_locked"));
    assert!(!leaks(&locked.to_string()));
}

#[test]
fn an_allowed_request_sends_what_the_card_showed() {
    let mut session = Session::start();
    let request = session.call(1, "capture_window", json!({ "app": "Terminal" }));
    session.arm(request);
    session
        .gate
        .answer(request, Answer::Allow, Evidence::Click { input: 4, pressed: session.clock.now(), hardware: true })
        .unwrap();
    let sent = session.next();
    assert_eq!(sent["result"]["isError"], false);
    assert_eq!(sent["result"]["content"][0]["type"], "image");
    assert_eq!(sent["result"]["content"][0]["data"], glimpsfy_mcp::rpc::base64(&PIXELS));
}

fn drawn() -> Vec<Content> {
    vec![Content::Png(PIXELS.to_vec()), Content::Text(json!({ "marks": [{ "text": SECRET }] }).to_string())]
}

impl Session {
    /// Asks for marks and lets the user allow it; the overlay is open when this returns.
    fn mark(&mut self, id: u64, input: u64) -> RequestId {
        let request = self.call(id, "ask_user_to_mark", json!({ "question": "Which parts should change?" }));
        self.arm(request);
        let pressed = self.clock.now();
        self.gate.answer(request, Answer::Allow, Evidence::Click { input, pressed, hardware: true }).unwrap();
        assert_eq!(self.opened.recv_timeout(Duration::from_secs(5)), Ok(request));
        request
    }
}

#[test]
fn marks_leave_only_once_the_user_sent_them() {
    let mut session = Session::start();
    let denied = session.call(1, "ask_user_to_mark", json!({ "question": "Which one?" }));
    session.arm(denied);
    session.gate.answer(denied, Answer::Deny, Evidence::Key { held: true }).unwrap();
    let answer = session.next();
    assert_eq!(answer["result"]["isError"], true);
    assert!(!leaks(&answer.to_string()));

    // The user cancels, and the screen locks, while the marks are being drawn.
    for (id, ended, code) in [(2, ToolError::UserDenied, "user_denied"), (3, ToolError::ScreenLocked, "screen_locked")]
    {
        session.mark(id, id);
        assert!(!leaks(&session.written()), "the marks wait for Send");
        session.user.send(Err(ended)).unwrap();
        let answer = session.next();
        assert_eq!(answer["id"], id);
        assert!(answer["result"]["content"][0]["text"].as_str().unwrap().starts_with(code), "{answer}");
        assert!(!leaks(&answer.to_string()));
    }

    session.mark(4, 4);
    session.user.send(Ok(drawn())).unwrap();
    let sent = session.next();
    assert_eq!(sent["id"], 4);
    assert!(leaks(&sent.to_string()), "the sent marks reach the agent: {sent}");
}

#[test]
fn marks_sent_after_the_agent_stopped_waiting_are_collected_once() {
    let mut session = Session::start();
    let request = session.mark(7, 1);
    session.send(json!({ "jsonrpc": "2.0", "method": "notifications/cancelled", "params": { "requestId": 7 } }));
    assert_eq!(session.abandoned.recv_timeout(Duration::from_secs(5)), Ok(request));
    session.user.send(Ok(drawn())).unwrap();
    assert!(session.written().is_empty(), "a cancelled call gets no response");

    let collect = |session: &mut Session, id: u64| {
        session.send(json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": "get_marks" } }));
        session.next()
    };
    session.gate.lock_screen();
    assert!(!leaks(&collect(&mut session, 8).to_string()), "a locked screen hands nothing out");
    session.gate.unlock_screen();
    assert!(leaks(&collect(&mut session, 9).to_string()));
    let again = collect(&mut session, 10);
    assert!(again["result"]["content"][0]["text"].as_str().unwrap().starts_with("no_marks"), "{again}");
}
