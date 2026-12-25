//! The three conditions of the area watch, decided from pictures and recognised text alone. It
//! owns what "it happened" means: no clock, no screen and no engine is asked here, so a drawn
//! sequence of pictures plays any case.
//!
//! - **A text appears.** The text is folded as the history's search folds it, and a part of what
//!   is on the screen suffices. A short word has to be there letter for letter and as a word of
//!   its own; a long one may have one letter read wrong. A text that is there when the watch
//!   begins has to go first, and it is gone only when its place looks different: a reading that
//!   merely missed it says nothing.
//! - **The area changes.** The first two seconds teach what moves by itself
//!   ([`Baseline`]); after that a change has to be larger than a cursor or stand for a while.
//! - **The movement stops.** Nothing but a blinking cursor moved for the chosen time,
//!   all of it seen: time in which the area could not be looked at starts the count again.

use std::time::Duration;

use glimpsfy_capture::compare::{Baseline, Look, Motion, Sketch};
use glimpsfy_history::fold::{fold_for_sorting, fold_mapped, is_cjk};
use glimpsfy_ocr::{Bounds, OcrResult};

/// How long the area is learned before a change counts.
const LEARN: Duration = Duration::from_secs(2);
/// More of the area than this moving by itself leaves no change to wait for.
const TOO_RESTLESS: f64 = 0.6;
/// A picture that changed too little to be read for is read after this long all the same.
const READ_ANYWAY: Duration = Duration::from_secs(30);
/// Words of at least this many letters may have one letter read wrong.
const LONG_WORD: usize = 7;
/// A word of at most this many letters or digits counts only as a word of its own, so "ok" is not
/// found in "token".
const SHORT_WORD: usize = 3;

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Wait,
    /// It happened; the places of the text that appeared, in pixels of the picture.
    Met(Vec<Bounds>),
    /// The area moves by itself nearly everywhere, so a change could not be told.
    Restless,
}

/// One look at the area.
pub struct Seen<'a> {
    pub sketch: &'a Sketch,
    /// The pixels are not the ones of the last look.
    pub fresh: bool,
    /// The picture is known to be the area's own now, not only its last one.
    pub sure: bool,
    /// The time the watch has run, pauses included.
    pub at: Duration,
}

pub enum Judge {
    Text(TextWait),
    Change(ChangeWait),
    Still(StillWait),
}

impl Judge {
    /// Whether `seen` has to be read before [`Judge::look`] can say anything about it.
    pub fn wants_text(&mut self, seen: &Seen) -> bool {
        match self {
            Judge::Text(wait) => wait.wants_text(seen),
            _ => false,
        }
    }

    /// Decides about one look; `read` is the picture's text when it was asked for.
    pub fn look(&mut self, seen: &Seen, read: Option<&OcrResult>) -> Verdict {
        match self {
            Judge::Text(wait) => read.map_or(Verdict::Wait, |read| wait.read(seen, read)),
            Judge::Change(wait) => wait.look(seen),
            Judge::Still(wait) => wait.look(seen),
        }
    }

    /// The area could not be looked at for a while.
    pub fn interrupted(&mut self) {
        match self {
            Judge::Still(wait) => wait.since = None,
            Judge::Change(ChangeWait { stage: Stage::Learning { since, .. }, .. }) => *since = None,
            _ => {}
        }
    }

    /// The window turned active or inactive and drew itself anew.
    pub fn repainted(&mut self) {
        if let Judge::Change(wait) = self {
            wait.accept = 2;
        }
    }

    /// The text waited for is on the screen and has to go first.
    pub fn text_is_there(&self) -> bool {
        matches!(self, Judge::Text(TextWait { stage: TextStage::There { .. }, .. }))
    }
}

// ---------------------------------------------------------------------------------- the text

pub struct TextWait {
    needle: Needle,
    motion: Motion,
    stage: TextStage,
    /// Pixels changed since the last reading, which was at `read_at`.
    unread: bool,
    /// The change is one to read for; it stays so until it was read.
    due: bool,
    read_at: Duration,
}

enum TextStage {
    /// Nothing was read yet.
    Unknown,
    /// The text is on the screen since the start, at `place`.
    There { place: Vec<Bounds>, sketch: Sketch },
    /// It is not on the screen: the next time it is, it appeared.
    Waiting,
}

impl TextWait {
    /// `None` for a text with nothing to look for in it.
    pub fn new(text: &str) -> Option<TextWait> {
        Some(TextWait {
            needle: Needle::of(text)?,
            motion: Motion::default(),
            stage: TextStage::Unknown,
            unread: false,
            due: false,
            read_at: Duration::ZERO,
        })
    }

    fn wants_text(&mut self, seen: &Seen) -> bool {
        self.unread |= seen.fresh;
        self.due |= self.motion.look(seen.sketch) != Look::Same;
        self.due || (self.unread && seen.at.saturating_sub(self.read_at) >= READ_ANYWAY)
    }

    fn read(&mut self, seen: &Seen, read: &OcrResult) -> Verdict {
        self.unread = false;
        self.due = false;
        self.read_at = seen.at;
        let place = self.needle.find(read);
        match (&mut self.stage, place) {
            (TextStage::Waiting, Some(place)) => return Verdict::Met(place),
            (stage, Some(place)) => *stage = TextStage::There { place, sketch: seen.sketch.clone() },
            (TextStage::There { place, sketch }, None) => {
                let gone = place.iter().any(|p| seen.sketch.changed_in(sketch, p.x, p.y, p.width, p.height));
                if gone {
                    self.stage = TextStage::Waiting;
                }
            }
            (stage, None) => *stage = TextStage::Waiting,
        }
        Verdict::Wait
    }
}

/// The text waited for, as folded words.
struct Needle {
    words: Vec<Vec<char>>,
}

/// Quotes and dashes come out of an engine in whichever shape it likes.
fn plain(c: char) -> char {
    match c {
        '“' | '”' | '„' | '«' | '»' | '″' => '"',
        '‘' | '’' | '‚' | '′' | '`' => '\'',
        '–' | '—' | '−' | '‐' | '‑' => '-',
        other => other,
    }
}

impl Needle {
    fn of(text: &str) -> Option<Needle> {
        let folded = fold_for_sorting(text);
        let words: Vec<Vec<char>> = folded
            .split_whitespace()
            .map(|word| word.chars().map(plain).collect())
            .filter(|word: &Vec<char>| !word.is_empty())
            .collect();
        (!words.is_empty()).then_some(Needle { words })
    }

    /// Where the text is in `read`, or `None`. Lines are read as one run, so a text that wraps is
    /// found too.
    fn find(&self, read: &OcrResult) -> Option<Vec<Bounds>> {
        let mut run = Run::default();
        for line in &read.lines {
            if line.words.is_empty() {
                line.text.split_whitespace().for_each(|word| run.word(word, line.bounds));
            }
            line.words.iter().for_each(|word| run.word(&word.text, word.bounds));
        }
        let (from, to) = (0..run.chars.len()).find_map(|at| Some((at, self.at(&run.chars, at)?)))?;
        let mut places: Vec<Bounds> = Vec::new();
        for (char, place) in run.chars[from..to].iter().zip(&run.places[from..to]) {
            if *char == ' ' {
                continue;
            }
            // Words of one line are marked together, a wrapped text line by line.
            match places.last_mut() {
                Some(last) if (last.center_y() - place.center_y()).abs() < last.height.max(place.height) / 2.0 => {
                    *last = last.union(place);
                }
                _ => places.push(*place),
            }
        }
        Some(places)
    }

    /// The end of the text when it begins at `at`.
    fn at(&self, chars: &[char], at: usize) -> Option<usize> {
        let mut end = at;
        for (i, word) in self.words.iter().enumerate() {
            if i > 0 {
                // A space between ideographs is the reader's guess, so it may be missing.
                match chars.get(end) {
                    Some(' ') => end += 1,
                    Some(next) if is_cjk(*next) && end > 0 && is_cjk(chars[end - 1]) => {}
                    _ => return None,
                }
            }
            end = word_at(word, chars, end)?;
        }
        Some(end)
    }
}

/// The end of `word` in `chars` when it begins at `at`: letter for letter, or, for a long word,
/// with one letter replaced, missing or too many. Digits are never forgiven.
fn word_at(word: &[char], chars: &[char], at: usize) -> Option<usize> {
    let rest = &chars[at.min(chars.len())..];
    let bounded = |end: usize| {
        let inside = |a: Option<&char>, b: Option<&char>| matches!((a, b), (Some(a), Some(b)) if a.is_alphanumeric() && b.is_alphanumeric() && !is_cjk(*a) && !is_cjk(*b));
        !inside(at.checked_sub(1).and_then(|i| chars.get(i)), word.first()) && !inside(word.last(), chars.get(end))
    };
    if rest.starts_with(word) {
        let end = at + word.len();
        let short = word.iter().filter(|c| c.is_alphanumeric()).count() <= SHORT_WORD;
        return (!short || bounded(end)).then_some(end);
    }
    if word.iter().filter(|c| c.is_alphabetic()).count() < LONG_WORD {
        return None;
    }
    let split = word.iter().zip(rest).take_while(|(a, b)| a == b).count();
    let (left, seen) = (&word[split..], &rest[split..]);
    let letter = |c: Option<&char>| c.is_some_and(|c| c.is_alphabetic());
    // Replaced, missing, too many; a wrong first letter is as likely as any other.
    if letter(left.first()) && letter(seen.first()) && seen[1..].starts_with(&left[1..]) {
        return Some(at + word.len());
    }
    if letter(left.first()) && !left[1..].is_empty() && seen.starts_with(&left[1..]) {
        return Some(at + word.len() - 1);
    }
    if !left.is_empty() && letter(seen.first()) && seen[1..].starts_with(left) {
        return Some(at + word.len() + 1);
    }
    None
}

/// The words of a picture as one folded run, each letter with the place of its word.
#[derive(Default)]
struct Run {
    chars: Vec<char>,
    places: Vec<Bounds>,
}

impl Run {
    fn word(&mut self, text: &str, place: Bounds) {
        // An engine may box several words together.
        for part in text.split_whitespace() {
            let (chars, _) = fold_mapped(part);
            if chars.is_empty() {
                continue;
            }
            let joined = self.chars.last().is_some_and(|c| is_cjk(*c)) && is_cjk(chars[0]);
            if !self.chars.is_empty() && !joined {
                self.chars.push(' ');
                self.places.push(place);
            }
            self.places.extend(std::iter::repeat_n(place, chars.len()));
            self.chars.extend(chars.into_iter().map(plain));
        }
    }
}

// -------------------------------------------------------------------------------- the change

#[derive(Default)]
pub struct ChangeWait {
    stage: Stage,
    /// Looks that are taken as they are, after the window drew itself anew.
    accept: u8,
}

#[derive(Default)]
enum Stage {
    #[default]
    First,
    Learning {
        baseline: Baseline,
        since: Option<Duration>,
    },
    Watching(Baseline),
}

impl ChangeWait {
    fn look(&mut self, seen: &Seen) -> Verdict {
        match &mut self.stage {
            Stage::First => {
                self.stage = Stage::Learning { baseline: Baseline::new(seen.sketch), since: Some(seen.at) };
            }
            Stage::Learning { baseline, since } => {
                baseline.learn(seen.sketch);
                let started = *since.get_or_insert(seen.at);
                if seen.at.saturating_sub(started) >= LEARN {
                    if baseline.settle() > TOO_RESTLESS {
                        return Verdict::Restless;
                    }
                    if let Stage::Learning { baseline, .. } = std::mem::take(&mut self.stage) {
                        self.stage = Stage::Watching(baseline);
                    }
                }
            }
            Stage::Watching(baseline) if self.accept > 0 => {
                self.accept -= 1;
                baseline.accept(seen.sketch);
            }
            Stage::Watching(baseline) => {
                if baseline.changed(seen.sketch) {
                    return Verdict::Met(Vec::new());
                }
            }
        }
        Verdict::Wait
    }
}

// ----------------------------------------------------------------------------- the stillness

pub struct StillWait {
    motion: Motion,
    for_: Duration,
    since: Option<Duration>,
}

impl StillWait {
    pub fn new(for_: Duration) -> StillWait {
        StillWait { motion: Motion::default(), for_, since: None }
    }

    fn look(&mut self, seen: &Seen) -> Verdict {
        // The first blink of a cursor counts as well: what blinks and what counts up slowly look
        // the same until the next look, and it costs the wait no more than a second.
        if self.motion.look(seen.sketch) != Look::Same {
            self.since = Some(seen.at);
        }
        if !seen.sure {
            // The last picture of a window that is not drawn stands still by itself.
            self.since = None;
            return Verdict::Wait;
        }
        let since = *self.since.get_or_insert(seen.at);
        if seen.at.saturating_sub(since) >= self.for_ {
            return Verdict::Met(Vec::new());
        }
        Verdict::Wait
    }
}
