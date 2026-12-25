//! The mark around the text a watch found: a rounded outline as a drawing of the editor, which
//! can be moved or deleted there, and the same outline in the flat image the history shows.

use glimpsfy_annotate::{Color, Document, ImageSize, Ink, Object, ObjectId, Rect, Shape, Stroke};
use glimpsfy_capture::{Frame, PixelFormat};
use glimpsfy_ocr::Bounds;

/// The room between the text and the outline, the outline's width and its corners, in points.
const ROOM: f64 = 4.0;
const WIDTH: f64 = 2.0;
/// `--ink-red` of the kit, which [`Ink::Red`] names.
const RED: [u8; 3] = [0xFF, 0x3B, 0x30];

pub struct Marked {
    pub image: Frame,
    pub document: String,
}

/// `base` with every one of `places` outlined; `factor` takes the places to its pixels. `None`
/// when there is nothing to mark.
pub fn marked(base: &Frame, places: &[Bounds], factor: f64) -> Option<Marked> {
    let scale = base.scale.0.max(1.0);
    let whole = Rect { x: 0.0, y: 0.0, width: base.size.width as f64, height: base.size.height as f64 };
    let (room, width) = (ROOM * scale, WIDTH * scale);
    let rects: Vec<Rect> = places
        .iter()
        .filter_map(|p| {
            let rect = Rect {
                x: p.x * factor - room,
                y: p.y * factor - room,
                width: p.width * factor + 2.0 * room,
                height: p.height * factor + 2.0 * room,
            };
            rect.intersection(&whole)
        })
        .collect();
    if rects.is_empty() {
        return None;
    }
    let mut document = Document::new(ImageSize { width: base.size.width, height: base.size.height }, base.scale.0);
    let mut image = base.clone();
    for (i, rect) in rects.into_iter().enumerate() {
        outline(&mut image, rect, width);
        document.objects.push(Object {
            id: ObjectId(format!("found-{}", i + 1)),
            hidden: false,
            locked: false,
            shape: Shape::Rectangle {
                rect,
                stroke: Stroke { color: Color::Ink { name: Ink::Red }, width },
                fill: None,
            },
        });
    }
    let document = document.to_json().ok()?;
    Some(Marked { image, document })
}

/// Draws the outline of `rect`, half of its width to each side, with soft edges.
fn outline(image: &mut Frame, rect: Rect, width: f64) {
    let half = width / 2.0;
    let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
    let radius = (2.0 * width).min(rect.width / 2.0).min(rect.height / 2.0);
    let (middle_x, middle_y) = (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    let ink = if image.format == PixelFormat::Bgra8 { [RED[2], RED[1], RED[0]] } else { RED };
    let from = |at: f64| (at - width).floor().max(0.0) as u32;
    for y in from(rect.y)..((bottom + width).ceil().max(0.0) as u32).min(image.size.height) {
        for x in from(rect.x)..((right + width).ceil().max(0.0) as u32).min(image.size.width) {
            // The distance to the outline of a rounded rectangle.
            let dx = (f64::from(x) + 0.5 - middle_x).abs() - (rect.width / 2.0 - radius);
            let dy = (f64::from(y) + 0.5 - middle_y).abs() - (rect.height / 2.0 - radius);
            let away = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
            let cover = (half + 0.5 - away.abs()).clamp(0.0, 1.0);
            if cover > 0.0 {
                let at = y as usize * image.bytes_per_row + x as usize * 4;
                for (pixel, ink) in image.data[at..at + 3].iter_mut().zip(ink) {
                    *pixel = (f64::from(*pixel) * (1.0 - cover) + f64::from(ink) * cover).round() as u8;
                }
            }
        }
    }
}
