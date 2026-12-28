// Event names, mirroring src-tauri/src/events.rs. A name changes in both files or in neither.
// Events that one area owns alone (upload, history, record) are declared in that area's wrapper
// in `src/lib/api/`.

export const CAPTURE_STARTED = "capture://started";
export const CAPTURE_CLOSED = "capture://closed";
/** Sent by an overlay page to the others and the core when a selection starts on its display. */
export const OVERLAY_SELECTION_STARTED = "overlay://selection-started";
/** Sent by an overlay page to the others and the core when its display's selection is gone. */
export const OVERLAY_SELECTION_ENDED = "overlay://selection-ended";
/** Sent by an overlay page to the others when its selection starts or stops holding marks. */
export const OVERLAY_MARKS_HELD = "overlay://marks-held";
/** Sent by an overlay page to the others when the user changes a choice that holds for the whole
 * capture and not for one display (`src/overlay/shared.ts`). */
export const OVERLAY_CHOICES_CHANGED = "overlay://choices-changed";

export const OUTPUT_COPIED = "output://copied";
export const OUTPUT_SAVED = "output://saved";
export const OUTPUT_FAILED = "output://failed";

export const TOAST_SHOW = "toast://show";

export const PERMISSIONS_CHANGED = "permissions://changed";
export const SETTINGS_CHANGED = "settings://changed";
export const DISPLAYS_CHANGED = "displays://changed";
export const SHORTCUT_FAILED = "shortcut://failed";
