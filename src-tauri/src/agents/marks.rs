//! The marks a user draws for an agent: numbered boxes with notes, the text under each box, and
//! the one set that waits for an agent to collect it. Nothing here touches the disk or the app's
//! state, so what an agent may get, once and for how long is decided in one place.

use std::sync::Arc;
use std::time::{Duration, Instant};

use glimpsfy_capture::Frame;
use glimpsfy_mcp::tools::{Content, ToolError};
use glimpsfy_ocr::{Bounds, OcrResult};
use serde::{Deserialize, Serialize};

/// How long marks wait to be collected.
pub const WAITS: Duration = Duration::from_secs(10 * 60);
/// The most boxes one set takes, and the longest note, in characters. The page stops earlier.
const MAX_MARKS: usize = 200;
const MAX_NOTE: usize = 4000;

/// A box as the page sends it, in pixels of the image it drew.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawnMark {
    pub number: u32,
    pub note: String,
    pub rect: Bounds,
    /// Where the box's number is drawn, so the digit is not read as text of the screen.
    #[serde(default)]
    pub badge: Option<Bounds>,
}

/// A whole-pixel rectangle of the sent image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// A box as the agent reads it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    pub number: u32,
    pub note: String,
    pub rect: MarkRect,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ImageSize {
    width: u32,
    height: u32,
}

/// What a set says besides its image; the JSON an agent gets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Notes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    question: Option<String>,
    image: ImageSize,
    marks: Vec<Mark>,
}

/// One drawn image with its notes.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkSet {
    png: Vec<u8>,
    notes: Notes,
    /// A small picture of the image for the toasts, which no agent gets.
    pub thumbnail: Option<String>,
}

impl MarkSet {
    /// Makes the set from the drawn image alone: its PNG goes to the agent, and the text under the
    /// boxes is read from the very same pixels, so what the user blurred or covered is in neither.
    pub fn of_drawn(
        question: Option<String>,
        drawn: Frame,
        marks: &[DrawnMark],
        png: impl FnOnce(&Frame) -> Result<(Vec<u8>, (u32, u32)), ToolError>,
        read: impl FnOnce(Arc<Frame>) -> Option<OcrResult>,
    ) -> Result<MarkSet, ToolError> {
        let size = (drawn.size.width, drawn.size.height);
        let (png, sent) = png(&drawn)?;
        let text = read(Arc::new(drawn));
        MarkSet::new(question, png, sent, size, marks, text.as_ref())
    }

    /// `png` may be smaller (`sent`) than the image the boxes were drawn on (`drawn`).
    fn new(
        question: Option<String>,
        png: Vec<u8>,
        sent: (u32, u32),
        drawn: (u32, u32),
        marks: &[DrawnMark],
        text: Option<&OcrResult>,
    ) -> Result<MarkSet, ToolError> {
        if marks.is_empty() || marks.len() > MAX_MARKS {
            return Err(ToolError::Failed(format!("a set holds 1 to {MAX_MARKS} marks")));
        }
        let badges: Vec<Bounds> = marks.iter().filter_map(|m| m.badge).collect();
        let marks = marks
            .iter()
            .map(|mark| Mark {
                number: mark.number,
                note: clean(&mark.note),
                rect: scaled(mark.rect, drawn, sent),
                text: text.map(|text| text_in(text, mark.rect, &badges)).unwrap_or_default(),
            })
            .collect();
        Ok(MarkSet {
            png,
            notes: Notes { question, image: ImageSize { width: sent.0, height: sent.1 }, marks },
            thumbnail: None,
        })
    }

    /// What `content` made: the set again, when an answer found no agent at the other end.
    pub fn from_content(content: &[Content]) -> Option<MarkSet> {
        let [Content::Png(png), Content::Text(json)] = content else {
            return None;
        };
        Some(MarkSet { png: png.clone(), notes: serde_json::from_str(json).ok()?, thumbnail: None })
    }

    /// What the agent gets: the image, then the notes as JSON.
    pub fn content(&self) -> Vec<Content> {
        let json = serde_json::to_string(&self.notes).unwrap_or_default();
        vec![Content::Png(self.png.clone()), Content::Text(json)]
    }

    pub fn count(&self) -> u32 {
        self.notes.marks.len() as u32
    }

    pub fn png(&self) -> &[u8] {
        &self.png
    }

    pub fn size(&self) -> (u32, u32) {
        (self.notes.image.width, self.notes.image.height)
    }

    /// The set as text a person pastes into an agent, after `path`, the image's file: the numbers
    /// as they are drawn, each note, the text under the box and its rectangle.
    pub fn as_text(&self, path: Option<&str>) -> String {
        let mut out = String::new();
        for line in path.into_iter().chain(self.notes.question.as_deref()) {
            out.push_str(line);
            out.push('\n');
        }
        for mark in &self.notes.marks {
            let MarkRect { x, y, width, height } = mark.rect;
            out.push_str(format!("{}. {}", mark.number, mark.note.replace('\n', "\n   ")).trim_end());
            out.push('\n');
            if !mark.text.is_empty() {
                out.push_str(&format!("   \"{}\"\n", mark.text.replace('\n', " / ")));
            }
            out.push_str(&format!("   {x}, {y} · {width} × {height} px\n"));
        }
        out
    }
}

/// A note without control characters other than its own line breaks.
fn clean(note: &str) -> String {
    note.trim().chars().filter(|c| *c == '\n' || !c.is_control()).take(MAX_NOTE).collect()
}

/// `rect` of the drawn image in whole pixels of the sent one, kept inside it.
fn scaled(rect: Bounds, drawn: (u32, u32), sent: (u32, u32)) -> MarkRect {
    let axis = |from: f64, length: f64, drawn: u32, sent: u32| {
        let scale = sent as f64 / drawn.max(1) as f64;
        // A `NaN` becomes 0 in the conversion, so no input makes a rectangle outside the image.
        let start = ((from * scale).round().max(0.0) as u32).min(sent.saturating_sub(1));
        let end = (((from + length) * scale).round().max(0.0) as u32).clamp(start + 1, sent.max(start + 1));
        (start, end - start)
    };
    let (x, width) = axis(rect.x, rect.width, drawn.0, sent.0);
    let (y, height) = axis(rect.y, rect.height, drawn.1, sent.1);
    MarkRect { x, y, width, height }
}

/// The words whose centre lies in `rect` and under no number, line by line.
fn text_in(result: &OcrResult, rect: Bounds, badges: &[Bounds]) -> String {
    let holds = |area: &Bounds, b: &Bounds| {
        let (x, y) = (b.x + b.width / 2.0, b.y + b.height / 2.0);
        x >= area.x && x <= area.x + area.width && y >= area.y && y <= area.y + area.height
    };
    let wanted = |b: &Bounds| holds(&rect, b) && !badges.iter().any(|badge| holds(badge, b));
    let mut lines = Vec::new();
    for line in &result.lines {
        let words: Vec<&str> = line.words.iter().filter(|w| wanted(&w.bounds)).map(|w| w.text.as_str()).collect();
        if words.is_empty() {
            continue;
        }
        // A whole line keeps its own spacing, which some scripts write without spaces.
        lines.push(if words.len() == line.words.len() { line.text.trim().to_string() } else { words.join(" ") });
    }
    lines.join("\n")
}

/// The marks no agent has collected yet: one set, in memory only.
#[derive(Default)]
pub struct Waiting {
    held: Option<Held>,
}

struct Held {
    set: MarkSet,
    /// The agent whose question they answer; `None` lets any agent collect them.
    agent: Option<String>,
    until: Instant,
}

impl Waiting {
    /// Keeps `set` in place of an older one and answers when it expires.
    pub fn put(&mut self, set: MarkSet, agent: Option<String>, now: Instant) -> Instant {
        let until = now + WAITS;
        self.held = Some(Held { set, agent, until });
        until
    }

    /// Hands the set out, once, to the agent it was made for.
    pub fn take(&mut self, agent: Option<&str>, now: Instant) -> Option<MarkSet> {
        self.expire(now);
        let held = self.held.as_ref()?;
        if held.agent.is_some() && held.agent.as_deref() != agent {
            return None;
        }
        self.held.take().map(|held| held.set)
    }

    /// The waiting set with the time it has left, for the user's own eyes and clipboard.
    pub fn peek(&self, now: Instant) -> Option<(&MarkSet, Duration)> {
        self.held.as_ref().filter(|held| held.until > now).map(|held| (&held.set, held.until - now))
    }

    pub fn expire(&mut self, now: Instant) {
        if self.held.as_ref().is_some_and(|held| held.until <= now) {
            self.held = None;
        }
    }

    pub fn clear(&mut self) {
        self.held = None;
    }
}

/// How the user pressed Send, as the input watch saw it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub struct Press {
    /// The hardware made it; a click or a key another process posts does not count.
    pub hardware: bool,
    pub age: Duration,
    /// It went to the overlay that asks, and not to another window of the app.
    pub own_window: bool,
    pub act: Act,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub enum Act {
    /// A finished click at a point of the window, from its top-left corner.
    Click { x: f64, y: f64 },
    Key {
        /// Return or the keypad's Enter.
        enter: bool,
        command: bool,
    },
}

/// Whether `press` is the user's own Send: a click on the button, whose place in the window the
/// page measured, or ⌘↩. A press through Accessibility reaches the page without either, and
/// whatever the user did last (drew a box, typed a letter) is then no proof of a Send.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn is_send(press: Press, button: Bounds, fresh: Duration) -> bool {
    press.hardware
        && press.own_window
        && press.age <= fresh
        && match press.act {
            Act::Key { enter, command } => enter && command,
            Act::Click { x, y } => {
                x >= button.x && x <= button.x + button.width && y >= button.y && y <= button.y + button.height
            }
        }
}

#[cfg(test)]
mod tests {
    use glimpsfy_capture::{ColorInfo, ColorSpace, PhysicalSize, PixelFormat, ScaleFactor};
    use glimpsfy_ocr::{BlockKind, EngineId, OcrLine, OcrWord};

    use super::*;

    fn word(text: &str, x: f64) -> OcrWord {
        OcrWord { text: text.into(), bounds: Bounds::new(x, 20.0, 60.0, 20.0), confidence: 1.0 }
    }

    fn set() -> MarkSet {
        let words = vec![word("Total", 20.0), word("1", 100.0), word("due", 300.0)];
        let line = OcrLine {
            text: "Total 1 due".into(),
            bounds: Bounds::new(20.0, 20.0, 340.0, 20.0),
            confidence: 1.0,
            words,
            block: 0,
            kind: BlockKind::Prose,
        };
        let read = OcrResult {
            engine: EngineId::Vision,
            text: line.text.clone(),
            lines: vec![line],
            language: None,
            image_size: PhysicalSize::new(400, 200),
        };
        let drawn = DrawnMark {
            number: 1,
            note: "Make it bold".into(),
            rect: Bounds::new(10.0, 10.0, 120.0, 40.0),
            badge: Some(Bounds::new(100.0, 10.0, 60.0, 40.0)),
        };
        MarkSet::new(None, vec![1, 2, 3], (200, 100), (400, 200), &[drawn], Some(&read)).unwrap()
    }

    /// The agent reads the words under the box alone: not the box's own number, not what lies
    /// beside it, and with the rectangle in the pixels of the image it got.
    #[test]
    fn a_mark_holds_only_what_lies_under_its_box() {
        let set = set();
        assert_eq!(set.notes.marks[0].text, "Total");
        assert_eq!(set.notes.marks[0].rect, MarkRect { x: 5, y: 5, width: 60, height: 20 });
        assert_eq!(MarkSet::from_content(&set.content()).as_ref(), Some(&set), "an undelivered answer is kept whole");
    }

    /// A recognition that reads whatever the pixels still say: a redacted box says nothing.
    #[test]
    fn a_redacted_text_reaches_neither_the_image_nor_the_notes() {
        const SECRET: &[u8] = b"4111 1111 1111 1111 ";
        let frame = |row: &[u8]| {
            let (size, color) = (PhysicalSize::new(5, 1), ColorInfo::for_space(ColorSpace::Srgb));
            Frame::new(size, 20, PixelFormat::Rgba8, color, ScaleFactor::ONE, row.to_vec()).unwrap()
        };
        let reply = |drawn: Frame| {
            let mark = DrawnMark { number: 1, note: "This".into(), rect: Bounds::new(0.0, 0.0, 5.0, 1.0), badge: None };
            let png = |frame: &Frame| Ok((frame.data.to_vec(), (frame.size.width, frame.size.height)));
            let read = |frame: Arc<Frame>| {
                let text = String::from_utf8_lossy(&frame.data).into_owned();
                let word = OcrWord { text: text.clone(), bounds: Bounds::new(0.0, 0.0, 5.0, 1.0), confidence: 1.0 };
                let line = OcrLine {
                    text: text.clone(),
                    bounds: word.bounds,
                    confidence: 1.0,
                    words: vec![word],
                    block: 0,
                    kind: BlockKind::Prose,
                };
                let engine = EngineId::Vision;
                Some(OcrResult { engine, text, lines: vec![line], language: None, image_size: frame.size })
            };
            let set = MarkSet::of_drawn(None, drawn, &[mark], png, read).unwrap();
            let image = String::from_utf8_lossy(set.png()).into_owned();
            format!("{image} {:?} {}", set.content(), set.as_text(None))
        };
        let secret = "4111 1111";
        assert!(reply(frame(SECRET)).contains(secret), "the text under a box goes along");
        assert!(!reply(frame(&[0x2E; 20])).contains(secret), "a redacted one does not");
    }

    #[test]
    fn waiting_marks_go_once_to_their_agent_and_expire() {
        let start = Instant::now();
        let mut waiting = Waiting::default();
        waiting.put(set(), Some("Claude Code".into()), start);
        assert!(waiting.take(Some("Cursor"), start).is_none(), "another agent's marks stay");
        assert!(waiting.take(None, start).is_none());
        assert!(waiting.take(Some("Claude Code"), start).is_some());
        assert!(waiting.take(Some("Claude Code"), start).is_none(), "they go once");

        waiting.put(set(), None, start);
        assert!(waiting.peek(start + WAITS - Duration::from_secs(1)).is_some());
        assert!(waiting.peek(start + WAITS).is_none());
        assert!(waiting.take(Some("Cursor"), start + WAITS).is_none(), "they expire after 10 minutes");
        assert!(waiting.held.is_none(), "and leave the memory");

        waiting.put(set(), None, start);
        waiting.clear();
        assert!(waiting.take(None, start).is_none());
    }

    #[test]
    fn only_a_real_click_on_send_or_command_return_sends() {
        let button = Bounds::new(500.0, 300.0, 120.0, 30.0);
        let fresh = Duration::from_secs(2);
        let click = Press {
            hardware: true,
            age: Duration::from_millis(30),
            own_window: true,
            act: Act::Click { x: 510.0, y: 310.0 },
        };
        let key = |enter, command| Press { act: Act::Key { enter, command }, ..click };
        assert!(is_send(click, button, fresh));
        assert!(is_send(key(true, true), button, fresh));
        for refused in [
            Press { hardware: false, ..click },
            Press { hardware: false, ..key(true, true) },
            Press { own_window: false, ..click },
            Press { age: Duration::from_secs(3), ..click },
            // The click that drew the last box, and the keys that typed the last note.
            Press { act: Act::Click { x: 100.0, y: 100.0 }, ..click },
            key(false, false),
            key(true, false),
            key(false, true),
        ] {
            assert!(!is_send(refused, button, fresh), "{refused:?}");
        }
    }
}
