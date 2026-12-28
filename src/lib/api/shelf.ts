// The capture shelf: captures taken one after another, gathered in a panel at the screen's edge.
// Mirrors src-tauri/src/commands/shelf.rs. The strip of recent captures in the popover, which its
// page calls a shelf too, is something else and has no commands here.
//
// `ids` name images on the shelf; an empty list means all of them.

import type { CaptureId } from "./capture";
import { call, on, onWindow } from "./core";
import type { ShelfSide } from "../settings";

/** The shelf's images or its state changed. Payload: `ShelfView`. */
export const SHELF_CHANGED = "shelf://changed";
/** To the history window: combine what `shelf_take_combine` answers. No payload. */
export const SHELF_COMBINE_REQUESTED = "shelf://combine-requested";

export type ShelfItem = {
  id: number;
  /** The image's size in pixels. */
  width: number;
  height: number;
  name: string;
  /** The history keeps the image, so Combine can use it. */
  inHistory: boolean;
};

export type ShelfView = {
  open: boolean;
  collapsed: boolean;
  /** In the user's order. */
  items: ShelfItem[];
  historyOn: boolean;
  /** The shelf holds as many images as it may. */
  full: boolean;
  /** The tallest the shelf may grow, in points. */
  maxHeight: number;
  side: ShelfSide;
};

/** What a toast of the shelf counts. */
export type ShelfToast = {
  count: number;
  /** The whole shelf was emptied. */
  all: boolean;
  /** Some of the images exist nowhere else and are deleted soon. */
  temporary: boolean;
  /** The history keeps every one of them. */
  inHistory: boolean;
  /** What `shelf_restore` puts back. */
  token: number | null;
};

export const shelf_state = () => call<ShelfView>("shelf_state");
/** The small picture of an image, as bytes. */
export const shelf_image = (id: number) => call<ArrayBuffer>("shelf_image", { id });
/** Opens the shelf, even an empty one, which then takes in the captures that follow. */
export const shelf_open = () => call<void>("shelf_open");
/** Puts the capture a toast reports on the shelf, and opens it. A toast says why it failed. */
export const shelf_add = (captureId: CaptureId, displayId: number | null) => call<void>("shelf_add", { captureId, displayId });
/** Puts a screenshot of the history on the shelf, and opens it. A toast says why it failed. */
export const shelf_add_entry = (entryId: string) => call<void>("shelf_add_entry", { entryId });
/** The page measured its glass; the window takes that size. */
export const shelf_fit = (width: number, height: number, radius: number) => call<void>("shelf_fit", { width, height, radius });
export const shelf_collapse = (collapsed: boolean) => call<void>("shelf_collapse", { collapsed });
/** Closes an empty shelf; one that holds images folds up instead. */
export const shelf_close = () => call<void>("shelf_close");
/** Moves an image before another one, or to the end. */
export const shelf_move = (id: number, before: number | null) => call<void>("shelf_move", { id, before });
/** Takes images off; `told` shows the toast with its Undo. */
export const shelf_remove = (ids: number[], told: boolean) => call<void>("shelf_remove", { ids, told });
/** Puts back what a removal took off; `false` when it is too late. */
export const shelf_restore = (token: number) => call<boolean>("shelf_restore", { token });
export const shelf_copy = (ids: number[]) => call<void>("shelf_copy", { ids });
/** Saves into the save folder of Settings › Output, never over a file. */
export const shelf_save = (ids: number[]) => call<void>("shelf_save", { ids });
export const shelf_drag_out = (ids: number[]) => call<void>("shelf_drag_out", { ids });
/** Opens the history window's Combine sheet on images, in the shelf's order. */
export const shelf_combine = (ids: number[]) => call<void>("shelf_combine", { ids });
/** The entries `shelf_combine` asked for, once; the history page calls it. */
export const shelf_take_combine = () => call<string[] | null>("shelf_take_combine");
/** The user took the shelf by its header; `false` where only the system can move a window. */
export const shelf_grab = () => call<boolean>("shelf_grab");
export const shelf_pull = () => call<void>("shelf_pull");
export const shelf_drop = () => call<void>("shelf_drop");
/** Gives the keyboard back to the app in front. */
export const shelf_release = () => call<void>("shelf_release");

export const onShelfChanged = (handler: (view: ShelfView) => void) => onWindow<ShelfView>(SHELF_CHANGED, handler);
export const onShelfCombineRequested = (handler: () => void) => on<unknown>(SHELF_COMBINE_REQUESTED, () => handler());
