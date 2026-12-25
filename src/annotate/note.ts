// Where a voice note goes: its numbered disc where the pointer was, and its text beside the disc,
// both inside the exported part of the image. Everything is in image pixels.

import type { Point, Rect } from "../lib/annotate";
import { clamp } from "./geometry";
import { LINE_HEIGHT, TEXT_PAD } from "./style";

/** Points: from the disc to its text, from either to the image's edge, the widest text, and the
 * narrowest column a text is squeezed into before it goes under the disc. */
const GAP = 4;
const MARGIN = 4;
const WIDEST = 340;
const NARROWEST = 110;

type Size = { width: number; height: number };
export type NotePlace = { center: Point; origin: Point; maxWidth: number | null };

/**
 * @param p where the pointer was
 * @param diameter the disc's
 * @param area the exported part of the image
 * @param scale pixels per point
 * @param fontSize the text's
 * @param measure the text block's size, wrapped at a width or on one line (`null`)
 */
export function placeNote(p: Point, diameter: number, area: Rect, scale: number, fontSize: number, measure: (maxWidth: number | null) => Size): NotePlace {
  const gap = GAP * scale;
  const margin = MARGIN * scale;
  const r = diameter / 2;
  const right = area.x + area.width - margin;
  const bottom = area.y + area.height - margin;
  const left = area.x + margin;
  const top = area.y + margin;
  // An area smaller than the disc keeps it in the middle.
  const within = (v: number, a: number, b: number) => (a > b ? (a + b) / 2 : clamp(v, a, b));
  const center = { x: within(p.x, left + r, right - r), y: within(p.y, top + r, bottom - r) };

  const line = measure(null);
  const fit = (room: number): { size: Size; maxWidth: number | null } => {
    const width = Math.min(WIDEST * scale, room);
    return line.width <= width ? { size: line, maxWidth: null } : { size: measure(width), maxWidth: width };
  };
  const roomRight = right - (center.x + r + gap);
  const roomLeft = center.x - r - gap - left;
  const enough = Math.min(line.width, NARROWEST * scale);
  // The first line stands level with the number.
  const lift = TEXT_PAD.top * fontSize + (LINE_HEIGHT * fontSize) / 2;

  // Right of the disc on one line, else left of it on one line, else wrapped on the wider side.
  const oneLine = Math.min(line.width, WIDEST * scale);
  const side = roomRight >= oneLine ? "right" : roomLeft >= oneLine ? "left" : roomRight >= roomLeft ? "right" : "left";
  if ((side === "right" ? roomRight : roomLeft) >= enough) {
    const { size, maxWidth } = fit(side === "right" ? roomRight : roomLeft);
    const x = side === "right" ? center.x + r + gap : center.x - r - gap - size.width;
    return { center, origin: { x, y: within(center.y - lift, top, bottom - size.height) }, maxWidth };
  }
  // Too narrow on both sides: under the disc, or over it when the bottom has no room.
  const { size, maxWidth } = fit(Math.max(scale, right - left));
  const under = center.y + r + gap;
  const over = center.y - r - gap - size.height;
  const y = under + size.height <= bottom || over < top ? under : over;
  return { center, origin: { x: within(center.x - size.width / 2, left, right - size.width), y }, maxWidth };
}
