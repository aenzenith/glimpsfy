//! Telling a change worth hearing about from the small restlessness of a screen, for the area
//! watch. It owns the coarse picture frames are compared by ([`Sketch`]) and the two questions
//! asked of it: has something moved ([`Motion`]), and is the area another one than it was
//! ([`Baseline`]). Everything here is plain arithmetic over cells, with no clock and no screen.
//!
//! A picture is compared by the average colour of cells, so dithering, video noise and a redraw
//! that shifts a pixel's shade by a little vanish, while a letter that appears moves its cell's
//! average well past the tolerance. A change is asked of wide cells ([`COARSE`]); movement of
//! narrower ones ([`FINE`]), where a counter's next digit is another picture too. What changed is
//! grouped into spots, and a spot no larger than a text cursor is never a change on its own word:
//!
//! - it may be a cursor that blinks, which goes back and forth between two looks (a soft blink
//!   passes through the shades between them), or
//! - a spinner or a counter, which shows a third look and therefore moves.

use crate::frame::{Frame, PixelFormat};

/// How finely a picture is averaged.
struct Mesh {
    /// The side of a cell, in points.
    cell: f64,
    /// A cell whose average changed by no more than this, of 255, is the same cell. Fewer pixels
    /// average less noise away, so narrow cells are allowed more.
    tolerance: i32,
    /// The largest spot a text cursor covers, in cells: 24 points wide and 40 tall.
    spot: (usize, usize),
}
const COARSE: Mesh = Mesh { cell: 8.0, tolerance: 8, spot: (3, 5) };
const FINE: Mesh = Mesh { cell: 4.0, tolerance: 14, spot: (6, 10) };
/// Looks in a row a small spot has to differ before the area counts as changed. A cursor's blink
/// is over long before, whatever its rhythm.
const SPOT_STAYS: u16 = 10;
/// Looks in a row a larger change has to stand, so that a flash (a bell, a tip that passes under
/// the pointer) is not one.
const CHANGE_STAYS: u16 = 2;
/// Looks in a row a small spot has to hold another look before that is how it rests now: a
/// counter that went one up, which no cursor's blink holds for so long.
const SPOT_RESTS: u16 = 10;
/// How far restlessness is taken to reach, in cells: the digits beside a running second.
const REACH: usize = 2;

/// A picture as the averages of its cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Sketch {
    coarse: Grid,
    fine: Grid,
}

#[derive(Clone, Debug, PartialEq)]
struct Grid {
    columns: usize,
    rows: usize,
    /// The side of a cell in pixels.
    side: usize,
    cells: Vec<[u8; 3]>,
}

impl Sketch {
    pub fn of(frame: &Frame) -> Sketch {
        Sketch { coarse: Grid::of(frame, &COARSE), fine: Grid::of(frame, &FINE) }
    }

    /// Whether anything inside a rectangle of pixels differs from `other`. Another size counts as
    /// different.
    pub fn changed_in(&self, other: &Sketch, x: f64, y: f64, width: f64, height: f64) -> bool {
        self.coarse.changed_in(&other.coarse, x, y, width, height)
    }
}

impl Grid {
    fn of(frame: &Frame, mesh: &Mesh) -> Grid {
        let (width, height) = (frame.size.width as usize, frame.size.height as usize);
        let side = ((mesh.cell * frame.scale.0).round() as usize).max(2);
        let (columns, rows) = (width.div_ceil(side).max(1), height.div_ceil(side).max(1));
        let mut sums = vec![[0u32; 4]; columns];
        let mut cells = Vec::with_capacity(columns * rows);
        for row in 0..rows {
            sums.fill([0; 4]);
            for y in row * side..((row + 1) * side).min(height) {
                let from = y * frame.bytes_per_row;
                let line = &frame.data[from..from + width * 4];
                for (sum, pixels) in sums.iter_mut().zip(line.chunks(side * 4)) {
                    for pixel in pixels.chunks_exact(4) {
                        sum[0] += u32::from(pixel[0]);
                        sum[1] += u32::from(pixel[1]);
                        sum[2] += u32::from(pixel[2]);
                    }
                    sum[3] += (pixels.len() / 4) as u32;
                }
            }
            cells.extend(sums.iter().map(|s| {
                let n = s[3].max(1);
                [(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8]
            }));
        }
        // The order of the channels never matters: only frames of one source are compared.
        debug_assert!(matches!(frame.format, PixelFormat::Bgra8 | PixelFormat::Rgba8));
        Grid { columns, rows, side, cells }
    }

    fn fits(&self, other: &Grid) -> bool {
        self.columns == other.columns && self.rows == other.rows && self.side == other.side
    }

    /// The cells that differ from `other`, which has the same size.
    fn changed(&self, other: &Grid, mesh: &Mesh) -> Vec<bool> {
        self.cells.iter().zip(&other.cells).map(|(a, b)| differ(*a, *b, mesh)).collect()
    }

    fn changed_in(&self, other: &Grid, x: f64, y: f64, width: f64, height: f64) -> bool {
        if !self.fits(other) {
            return true;
        }
        let cell = |at: f64, end: usize| ((at.max(0.0) / self.side as f64) as usize).min(end);
        let (left, right) = (cell(x, self.columns - 1), cell(x + width, self.columns - 1));
        let (top, bottom) = (cell(y, self.rows - 1), cell(y + height, self.rows - 1));
        (top..=bottom).any(|row| {
            (left..=right).any(|column| {
                let at = row * self.columns + column;
                differ(self.cells[at], other.cells[at], &COARSE)
            })
        })
    }
}

fn differ(a: [u8; 3], b: [u8; 3], mesh: &Mesh) -> bool {
    a.iter().zip(b).any(|(a, b)| (i32::from(*a) - i32::from(b)).abs() > mesh.tolerance)
}

/// Changed cells that touch each other.
struct Spot {
    cells: Vec<usize>,
    width: usize,
    height: usize,
}

impl Spot {
    fn is_small(&self, mesh: &Mesh) -> bool {
        self.width <= mesh.spot.0 && self.height <= mesh.spot.1
    }
}

fn spots(changed: &[bool], columns: usize) -> Vec<Spot> {
    let rows = changed.len() / columns;
    let mut left = changed.to_vec();
    let mut found = Vec::new();
    for start in 0..left.len() {
        if !std::mem::take(&mut left[start]) {
            continue;
        }
        let mut cells = vec![start];
        let mut next = 0;
        let (mut x0, mut x1) = (start % columns, start % columns);
        let (y0, mut y1) = (start / columns, start / columns);
        while next < cells.len() {
            let (x, y) = (cells[next] % columns, cells[next] / columns);
            next += 1;
            (x0, x1, y1) = (x0.min(x), x1.max(x), y1.max(y));
            for ny in y.saturating_sub(1)..=(y + 1).min(rows - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(columns - 1) {
                    let at = ny * columns + nx;
                    if std::mem::take(&mut left[at]) {
                        cells.push(at);
                    }
                }
            }
        }
        found.push(Spot { cells, width: x1 - x0 + 1, height: y1 - y0 + 1 });
    }
    found
}

/// What a new picture is beside the last one that counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Nothing, or the known blink of a cursor.
    Same,
    /// A small spot looks as it never did: a first blink, or a short word.
    Spot,
    /// Something moved.
    Moved,
}

/// Watches an area for movement. It keeps the last picture that counted, so a slow change adds up
/// instead of slipping through a little at a time.
#[derive(Default)]
pub struct Motion {
    rest: Option<Grid>,
    /// The other look of cells in small spots, once seen.
    other: Vec<Option<[u8; 3]>>,
    /// Looks in a row each cell has held the look it has now, which is not how it rested.
    held: Vec<u16>,
    last: Option<Grid>,
}

impl Motion {
    /// Looks at the next picture. The first one always moved. Called for every look, also when
    /// the picture is the same.
    pub fn look(&mut self, now: &Sketch) -> Look {
        let now = &now.fine;
        let Some(rest) = self.rest.as_ref().filter(|rest| rest.fits(now)) else {
            self.start(now);
            return Look::Moved;
        };
        let changed = now.changed(rest, &FINE);
        let last = self.last.replace(now.clone()).unwrap_or_else(|| now.clone());
        for (at, held) in self.held.iter_mut().enumerate() {
            let holds = changed[at] && !differ(last.cells[at], now.cells[at], &FINE);
            *held = if holds { held.saturating_add(1) } else { 0 };
        }
        let mut look = Look::Same;
        let mut resting = Vec::new();
        for spot in spots(&changed, now.columns) {
            let known = spot.cells.iter().all(|at| self.other[*at].is_some());
            if !spot.is_small(&FINE) || (known && !self.blinks(&spot, rest, now)) {
                self.start(now);
                return Look::Moved;
            }
            if !known {
                for at in &spot.cells {
                    self.other[*at].get_or_insert(now.cells[*at]);
                }
                look = Look::Spot;
            } else if spot.cells.iter().all(|at| self.held[*at] >= SPOT_RESTS) {
                resting.extend(spot.cells);
            }
        }
        if let Some(rest) = &mut self.rest {
            for at in resting {
                rest.cells[at] = now.cells[at];
                (self.other[at], self.held[at]) = (None, 0);
            }
        }
        look
    }

    fn start(&mut self, now: &Grid) {
        self.rest = Some(now.clone());
        self.other = vec![None; now.cells.len()];
        self.held = vec![0; now.cells.len()];
        self.last = None;
    }

    /// Whether `now` lies on the line between a spot's two known looks, as every step of a blink
    /// does, soft or hard.
    fn blinks(&self, spot: &Spot, rest: &Grid, now: &Grid) -> bool {
        let channel = |at: usize, c: usize| {
            let from = f64::from(rest.cells[at][c]);
            let to = f64::from(self.other[at].unwrap_or(rest.cells[at])[c]);
            (from, to - from, f64::from(now.cells[at][c]) - from)
        };
        let every = || spot.cells.iter().flat_map(|at| (0..3).map(move |c| (*at, c)));
        let (mut along, mut length) = (0.0, 0.0);
        for (at, c) in every() {
            let (_, step, moved) = channel(at, c);
            along += step * moved;
            length += step * step;
        }
        let share = if length > 0.0 { along / length } else { 0.0 };
        every().all(|(at, c)| {
            let (_, step, moved) = channel(at, c);
            (moved - share * step).abs() <= f64::from(FINE.tolerance)
        })
    }
}

/// How an area looked when the watch began, and which parts of it never hold still.
pub struct Baseline {
    first: Grid,
    last: Grid,
    restless: Vec<bool>,
    /// Looks in a row each cell has differed.
    stood: Vec<u16>,
}

impl Baseline {
    pub fn new(first: &Sketch) -> Baseline {
        Baseline::from(first.coarse.clone())
    }

    fn from(first: Grid) -> Baseline {
        let cells = first.cells.len();
        Baseline { last: first.clone(), first, restless: vec![false; cells], stood: vec![0; cells] }
    }

    /// Learns what moves by itself while the watch settles in. Another size starts over.
    pub fn learn(&mut self, now: &Sketch) {
        let now = &now.coarse;
        if !self.first.fits(now) {
            *self = Baseline::from(now.clone());
            return;
        }
        let since_first = now.changed(&self.first, &COARSE);
        let since_last = now.changed(&self.last, &COARSE);
        let moving: Vec<bool> = since_first.iter().zip(&since_last).map(|(a, b)| *a || *b).collect();
        for spot in spots(&moving, now.columns) {
            self.calm_down(&spot);
        }
        self.last = now.clone();
    }

    /// Ends the learning: from now on the area is compared with its last picture. The share of
    /// the area that moves by itself is the answer, from 0 to 1.
    pub fn settle(&mut self) -> f64 {
        self.first = self.last.clone();
        self.stood.fill(0);
        self.restless.iter().filter(|r| **r).count() as f64 / self.restless.len() as f64
    }

    /// Takes the area as it is now for how it was, as when its window lost the keyboard and drew
    /// itself paler. What was restless stays so.
    pub fn accept(&mut self, now: &Sketch) {
        self.take(&now.coarse);
    }

    fn take(&mut self, now: &Grid) {
        if self.first.fits(now) {
            self.first = now.clone();
            self.stood.fill(0);
        } else {
            *self = Baseline::from(now.clone());
        }
    }

    /// Whether the area is another one than it was. Called once for every look, also when the
    /// picture is the same, because a small spot has to stand for a while.
    pub fn changed(&mut self, now: &Sketch) -> bool {
        let now = &now.coarse;
        if !self.first.fits(now) {
            // Its window has another size: nothing says which cell became which.
            self.take(now);
            return false;
        }
        let mut changed = now.changed(&self.first, &COARSE);
        for (changed, restless) in changed.iter_mut().zip(&self.restless) {
            *changed &= !restless;
        }
        for (stood, changed) in self.stood.iter_mut().zip(&changed) {
            *stood = if *changed { stood.saturating_add(1) } else { 0 };
        }
        for spot in spots(&changed, now.columns) {
            let needed = if spot.is_small(&COARSE) { SPOT_STAYS } else { CHANGE_STAYS };
            if spot.is_small(&COARSE) && self.beside_restless(&spot) {
                // The minute beside the seconds, the next step of a spinner.
                self.calm_down(&spot);
            } else if spot.cells.iter().filter(|at| self.stood[**at] >= needed).count() * 2 > spot.cells.len() {
                return true;
            }
        }
        false
    }

    /// Takes a spot and what lies around it out of the comparison, as one rectangle: a video's
    /// quiet corner moves a moment later.
    fn calm_down(&mut self, spot: &Spot) {
        let columns = self.first.columns;
        let (left, right) =
            spot.cells.iter().fold((columns, 0), |(l, r), at| (l.min(at % columns), r.max(at % columns)));
        let (top, bottom) =
            spot.cells.iter().fold((self.first.rows, 0), |(t, b), at| (t.min(at / columns), b.max(at / columns)));
        for y in top.saturating_sub(1)..=(bottom + 1).min(self.first.rows - 1) {
            for x in left.saturating_sub(REACH)..=(right + REACH).min(columns - 1) {
                self.restless[y * columns + x] = true;
            }
        }
    }

    fn beside_restless(&self, spot: &Spot) -> bool {
        let columns = self.first.columns;
        spot.cells.iter().any(|at| {
            let (x, y) = (at % columns, at / columns);
            (y.saturating_sub(1)..=(y + 1).min(self.first.rows - 1))
                .any(|ny| (x.saturating_sub(1)..=(x + 1).min(columns - 1)).any(|nx| self.restless[ny * columns + nx]))
        })
    }
}
