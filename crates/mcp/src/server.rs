//! One connection's MCP session: `initialize`, `ping`, `tools/list`, `tools/call` and the
//! notifications, with every call that reads the screen sent through the gate.
//!
//! The app is the [`Host`]: it lists the displays, prepares what a request would send (the
//! capture is taken when the request arrives, so the card shows exactly what goes), puts the card
//! up, lets the user select an area, and records the outcome. What a request would send stays on
//! the thread that serves it and is written to the socket only after the gate allowed it.

use std::collections::HashMap;
use std::io::{BufReader, Read, Write};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use crate::gate::{Admission, ConnectionId, Decision, Gate, RequestId};
use crate::rpc::{self, Incoming, Line, RpcError};
use crate::tools::{self, Ask, Content, ToolError};

/// How many calls of one connection run at once; more wait for nothing and are refused.
const IN_FLIGHT: usize = 8;

/// What the agent says about itself in `initialize`, cleaned up for the card.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientInfo {
    pub name: Option<String>,
    pub version: Option<String>,
}

/// What became of a request, for the log, the history and the toasts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Sent to the agent; `granted` when it went without a card, by a timed permission (`timed`) or
    /// by the permanent one.
    Sent {
        granted: bool,
        timed: bool,
    },
    Denied,
    TimedOut,
    Locked,
    QueueFull,
    /// The agent cancelled it, or its connection closed.
    Gone,
    Failed(ToolError),
}

/// The app behind the server.
pub trait Host: Send + Sync + 'static {
    /// What the card shows of one request; it never holds what would be sent.
    type Card: Send;

    /// The agent introduced itself.
    fn hello(&self, connection: ConnectionId, client: &ClientInfo);
    /// The connection closed.
    fn bye(&self, connection: ConnectionId);
    /// The displays as JSON, for `list_displays`.
    fn displays(&self) -> Result<Value, ToolError>;
    /// Takes now what `ask` would send, and the card's picture of it. A request whose area the
    /// user selects takes nothing yet.
    fn prepare(&self, connection: ConnectionId, ask: &Ask) -> Result<(Vec<Content>, Self::Card), ToolError>;
    /// Keeps the card of request `id` until it ends, before the gate shows it when it is asked.
    fn offer(&self, id: RequestId, connection: ConnectionId, card: Self::Card);
    /// Lets the user select the area of an allowed request and takes what it asks there; the
    /// user's cancel denies it.
    fn select(&self, id: RequestId, connection: ConnectionId, ask: &Ask) -> Result<Vec<Content>, ToolError>;
    /// Whether Settings lets agents ask the user to mark the screen.
    fn marking(&self) -> bool;
    /// Hands out the marks that wait for an agent, once.
    fn marks(&self, connection: ConnectionId) -> Result<Vec<Content>, ToolError>;
    /// The agent cancelled request `id` after the gate let it go, while the user selects or marks.
    /// Marks the user finishes later wait for the agent to collect them.
    fn abandoned(&self, id: RequestId);
    /// Marks the user sent found no agent at the other end; they wait to be collected.
    fn undelivered(&self, connection: ConnectionId, content: Vec<Content>);
    /// A request ended; `content` is what went to the agent (empty unless it was sent).
    fn finish(
        &self,
        id: Option<RequestId>,
        connection: ConnectionId,
        ask: &Ask,
        outcome: &Outcome,
        content: &[Content],
    );
}

/// This server's name and version for `initialize`.
#[derive(Clone, Debug)]
pub struct ServerInfo {
    pub version: String,
    /// How often a call that waits for the user tells a client that asked for progress that it is
    /// still running. Some clients start their timeout over at each of these.
    pub progress_every: Duration,
}

/// The pause between two progress notifications, well under the shortest timeout clients document.
pub const PROGRESS_EVERY: Duration = Duration::from_secs(10);

const INSTRUCTIONS: &str = "Glimpsfy takes screenshots and reads text on this Mac for you. Every capture waits for the user's approval in a card in the corner of the screen, so a call may take up to a minute; a denied, timed-out or locked request returns an error and should not be retried at once. Call list_displays first to learn the displays' frames when you pass a rectangle.";
/// Added to either text while Settings lets agents ask for marks.
const INSTRUCTIONS_MARKING: &str = " To learn which part of the screen the user means, call ask_user_to_mark with a short question instead of asking them to describe the place: they draw numbered boxes with notes on their screen, which can take minutes. If that call times out, or the user says they marked something for you, call get_marks.";
/// The same while the permanent permission is on. A client reads this once, so it also says what
/// happens when the user turns the permission off while the agent is connected.
const INSTRUCTIONS_ALWAYS: &str = "Glimpsfy takes screenshots and reads text on this Mac for you. The user lets captures go without asking, so a call answers at once, unless you leave `rect` out and the user selects the area. If the user turns that permission off, a call waits up to a minute for their approval. A denied, timed-out or locked request returns an error and should not be retried at once. Call list_displays first to learn the displays' frames when you pass a rectangle.";

type Writer = Arc<Mutex<Box<dyn Write + Send>>>;

/// Writes one message; `false` when the socket no longer takes it.
fn send(writer: &Writer, message: &Value) -> bool {
    let mut line = serde_json::to_vec(message).unwrap_or_default();
    line.push(b'\n');
    let mut writer = writer.lock().unwrap_or_else(|p| p.into_inner());
    // A closed socket ends the session through the reader; only marks care that it was closed.
    writer.write_all(&line).and_then(|()| writer.flush()).is_ok()
}

fn clean(text: Option<&str>, max: usize) -> Option<String> {
    let text: String = text?.chars().filter(|c| !c.is_control()).take(max).collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// A call that is still running.
#[derive(Clone, Copy, Debug, Default)]
struct Flight {
    /// The gate's request once the call has one, so a cancel can withdraw it.
    request: Option<RequestId>,
    /// The agent no longer waits for the response.
    cancelled: bool,
}

/// The calls of one connection that are still running, by their JSON-RPC id.
type Flights = Arc<Mutex<HashMap<String, Flight>>>;

fn cancelled(flights: &Flights, key: &str) -> bool {
    flights.lock().unwrap_or_else(|p| p.into_inner()).get(key).is_some_and(|f| f.cancelled)
}

fn cancel(flights: &Flights, key: &str) -> Option<RequestId> {
    let mut flights = flights.lock().unwrap_or_else(|p| p.into_inner());
    let flight = flights.get_mut(key)?;
    flight.cancelled = true;
    flight.request
}

/// Tells the client that a call still runs, every `every`, until it is dropped. The thread is
/// joined there, so no notification follows the call's response.
struct Progress {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Progress {
    fn start(writer: Writer, token: Value, every: Duration, message: &'static str) -> Progress {
        let (stop, stopped) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new().name("glimpsfy-agent-progress".into()).spawn(move || {
            let mut progress = 0u64;
            while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(every) {
                progress += 1;
                let note = json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/progress",
                    "params": { "progressToken": token, "progress": progress, "message": message },
                });
                if !send(&writer, &note) {
                    return;
                }
            }
        });
        Progress { stop: Some(stop), thread: thread.ok() }
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Serves one connection until the client closes it. Blocks the calling thread; each call runs on
/// a thread of its own, since one may wait a minute for the user.
pub fn serve<H: Host>(
    host: Arc<H>,
    gate: Arc<Gate>,
    connection: ConnectionId,
    info: ServerInfo,
    reader: impl Read,
    writer: impl Write + Send + 'static,
) {
    let writer: Writer = Arc::new(Mutex::new(Box::new(writer)));
    let flights: Flights = Arc::new(Mutex::new(HashMap::new()));
    let mut reader = BufReader::new(reader);
    let mut initialized = false;

    loop {
        let line = match rpc::read_line(&mut reader) {
            Ok(Line::Message(line)) => line,
            Ok(Line::TooLong) => {
                send(
                    &writer,
                    &rpc::error(&Value::Null, &RpcError::new(rpc::INVALID_REQUEST, "the message is too long")),
                );
                continue;
            }
            Ok(Line::End) | Err(_) => break,
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let (id, method, params) = match rpc::parse(&line) {
            Ok(Incoming::Request { id, method, params }) => (id, method, params),
            Ok(Incoming::Notification { method, params }) => {
                if method == "notifications/cancelled" {
                    let key = params.get("requestId").map(Value::to_string);
                    if let Some(request) = key.and_then(|key| cancel(&flights, &key)) {
                        gate.withdraw(request);
                        host.abandoned(request);
                    }
                }
                continue;
            }
            Ok(Incoming::Response) => continue,
            Err((id, error)) => {
                send(&writer, &rpc::error(&id, &error));
                continue;
            }
        };
        match method.as_str() {
            "initialize" => {
                let client = params.get("clientInfo");
                let client = ClientInfo {
                    name: clean(client.and_then(|c| c.get("name")).and_then(Value::as_str), 64),
                    version: clean(client.and_then(|c| c.get("version")).and_then(Value::as_str), 32),
                };
                host.hello(connection, &client);
                initialized = true;
                let mut instructions = if gate.always() { INSTRUCTIONS_ALWAYS } else { INSTRUCTIONS }.to_string();
                if host.marking() {
                    instructions.push_str(INSTRUCTIONS_MARKING);
                }
                let version = rpc::negotiate(params.get("protocolVersion").and_then(Value::as_str));
                send(
                    &writer,
                    &rpc::result(
                        &id,
                        json!({
                            "protocolVersion": version,
                            "capabilities": { "tools": { "listChanged": false } },
                            "serverInfo": { "name": "glimpsfy", "title": "Glimpsfy", "version": info.version },
                            "instructions": instructions,
                        }),
                    ),
                );
            }
            "ping" => {
                send(&writer, &rpc::result(&id, json!({})));
            }
            _ if !initialized => {
                send(&writer, &rpc::error(&id, &RpcError::new(rpc::NOT_INITIALIZED, "initialize comes first")));
            }
            "tools/list" => {
                send(&writer, &rpc::result(&id, tools::list(gate.always(), host.marking())));
            }
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
                let arguments = params.get("arguments").cloned().unwrap_or(Value::Null);
                let ask = match tools::parse(name, &arguments) {
                    Ok(ask) => ask,
                    Err(error) if matches!(error, ToolError::InvalidArguments(ref m) if m.starts_with("no tool")) => {
                        send(&writer, &rpc::error(&id, &RpcError::new(rpc::INVALID_PARAMS, error.message())));
                        continue;
                    }
                    Err(error) => {
                        send(&writer, &rpc::result(&id, tools::failure(&error)));
                        continue;
                    }
                };
                let key = id.to_string();
                {
                    let mut flights = flights.lock().unwrap_or_else(|p| p.into_inner());
                    if flights.len() >= IN_FLIGHT || flights.contains_key(&key) {
                        drop(flights);
                        send(&writer, &rpc::result(&id, tools::failure(&ToolError::QueueFull)));
                        continue;
                    }
                    flights.insert(key.clone(), Flight::default());
                }
                // MCP lets a client ask for progress with a token, a string or an integer.
                let token = params
                    .pointer("/_meta/progressToken")
                    .filter(|token| ask.needs_approval() && (token.is_string() || token.is_number()))
                    .cloned();
                let every = info.progress_every;
                let worker = {
                    let (host, gate, writer, flights, id) =
                        (host.clone(), gate.clone(), writer.clone(), flights.clone(), id.clone());
                    std::thread::Builder::new().name("glimpsfy-agent-call".into()).spawn(move || {
                        let progress = token.map(|token| {
                            let message = if ask.is_marking() {
                                "The user is asked to mark the screen in Glimpsfy."
                            } else {
                                "Glimpsfy waits for the user."
                            };
                            Progress::start(writer.clone(), token, every, message)
                        });
                        let answer = call(&*host, &gate, connection, &ask, &flights, &key);
                        drop(progress);
                        flights.lock().unwrap_or_else(|p| p.into_inner()).remove(&key);
                        // A cancelled request gets no response, as MCP asks.
                        if let Some(answer) = answer {
                            let sent = send(&writer, &rpc::result(&id, answer.result));
                            if let (false, Some(marks)) = (sent, answer.marks) {
                                host.undelivered(connection, marks);
                            }
                        }
                    })
                };
                if let Err(error) = worker {
                    flights.lock().unwrap_or_else(|p| p.into_inner()).remove(&id.to_string());
                    send(&writer, &rpc::error(&id, &RpcError::new(rpc::INTERNAL_ERROR, error.to_string())));
                }
            }
            other => {
                send(&writer, &rpc::error(&id, &RpcError::new(rpc::METHOD_NOT_FOUND, format!("no method `{other}`"))));
            }
        }
    }

    // The client is gone: its requests leave the card and its timed permission ends. A call that
    // is still running (the user selecting an area) finishes on its own thread.
    gate.disconnect(connection);
    host.bye(connection);
}

/// What a call answers with.
struct Reply {
    result: Value,
    /// The marks in it, which the user drew by hand: when the socket turns out to be closed, they
    /// wait to be collected instead of being lost.
    marks: Option<Vec<Content>>,
}

/// Runs one tool call; `None` when it was cancelled.
fn call<H: Host>(
    host: &H,
    gate: &Gate,
    connection: ConnectionId,
    ask: &Ask,
    flights: &Flights,
    key: &str,
) -> Option<Reply> {
    let plain = |result| Some(Reply { result, marks: None });
    if ask.is_marking() && !host.marking() {
        return plain(tools::failure(&ToolError::MarkingOff));
    }
    if *ask == Ask::ListDisplays {
        return plain(match host.displays() {
            Ok(displays) => tools::success(&[Content::Text(displays.to_string())]),
            Err(error) => tools::failure(&error),
        });
    }
    let end = |id: Option<RequestId>, outcome: Outcome, content: &[Content]| {
        host.finish(id, connection, ask, &outcome, content);
        plain(match outcome {
            Outcome::Sent { .. } => {
                let marks = ask.is_marking().then(|| content.to_vec());
                return Some(Reply { result: tools::success(content), marks });
            }
            Outcome::Denied => tools::failure(&ToolError::UserDenied),
            Outcome::TimedOut => tools::failure(&ToolError::Timeout),
            Outcome::Locked => tools::failure(&ToolError::ScreenLocked),
            Outcome::QueueFull => tools::failure(&ToolError::QueueFull),
            Outcome::Gone => return None,
            Outcome::Failed(error) => tools::failure(&error),
        })
    };

    // How a call ends whose capture or selection gave nothing.
    let failed = |id: Option<RequestId>, error: ToolError| match error {
        ToolError::UserDenied => end(id, Outcome::Denied, &[]),
        ToolError::ScreenLocked => end(id, Outcome::Locked, &[]),
        ToolError::Gone => end(id, Outcome::Gone, &[]),
        error => end(id, Outcome::Failed(error), &[]),
    };
    // Lets the user select. The agent may have cancelled between the user's Allow and the
    // selection opening, or while the marks were on their way; those marks are kept.
    let select = |id: RequestId| {
        if cancelled(flights, key) {
            return Err(ToolError::Gone);
        }
        let content = host.select(id, connection, ask)?;
        if ask.is_marking() && cancelled(flights, key) {
            host.undelivered(connection, content);
            return Err(ToolError::Gone);
        }
        Ok(content)
    };
    let assign = |id: RequestId| {
        if let Some(flight) = flights.lock().unwrap_or_else(|p| p.into_inner()).get_mut(key) {
            flight.request = Some(id);
        }
    };

    if *ask == Ask::Marks {
        // The box is empty while the screen is locked; asking the gate first keeps that true
        // whatever order the lock's news arrives in.
        if gate.is_locked() {
            return end(None, Outcome::Locked, &[]);
        }
        return match host.marks(connection) {
            Ok(content) => end(None, Outcome::Sent { granted: true, timed: false }, &content),
            // An empty box is no request the user has to know about.
            Err(error) => plain(tools::failure(&error)),
        };
    }

    let id = match gate.admit(connection, ask.is_pick()) {
        Admission::Locked => return end(None, Outcome::Locked, &[]),
        Admission::QueueFull => return end(None, Outcome::QueueFull, &[]),
        Admission::Granted(id) => {
            return match host.prepare(connection, ask) {
                Ok((content, card)) => {
                    host.offer(id, connection, card);
                    end(Some(id), Outcome::Sent { granted: true, timed: true }, &content)
                }
                Err(error) => end(Some(id), Outcome::Failed(error), &[]),
            };
        }
        Admission::Always(id) => {
            assign(id);
            // Preparing comes first for a selection too: it finds a missing permission before the
            // overlay opens.
            let content = host.prepare(connection, ask).and_then(|(content, card)| {
                host.offer(id, connection, card);
                if ask.is_pick() {
                    select(id)
                } else {
                    Ok(content)
                }
            });
            return match content {
                Ok(content) => end(Some(id), Outcome::Sent { granted: true, timed: false }, &content),
                Err(error) => failed(Some(id), error),
            };
        }
        Admission::Queued(id) => id,
    };
    assign(id);
    let content = match host.prepare(connection, ask) {
        Ok((content, card)) => {
            host.offer(id, connection, card);
            content
        }
        Err(error) => {
            gate.withdraw(id);
            return end(Some(id), Outcome::Failed(error), &[]);
        }
    };
    let decision = match gate.open(id) {
        Ok(()) => gate.wait(id),
        Err(decision) => decision,
    };
    match decision {
        Decision::Allow | Decision::AllowTimed => {
            let timed = decision == Decision::AllowTimed;
            if ask.is_pick() {
                match select(id) {
                    Ok(content) => end(Some(id), Outcome::Sent { granted: false, timed }, &content),
                    Err(error) => failed(Some(id), error),
                }
            } else {
                end(Some(id), Outcome::Sent { granted: false, timed }, &content)
            }
        }
        Decision::Deny => end(Some(id), Outcome::Denied, &[]),
        Decision::Timeout => end(Some(id), Outcome::TimedOut, &[]),
        Decision::Locked => end(Some(id), Outcome::Locked, &[]),
        Decision::Gone => end(Some(id), Outcome::Gone, &[]),
    }
}
