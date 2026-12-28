// What the history window's components share: the state they read and the actions they call.
// App.vue provides it once; the cards, rows and the inspector inject it instead of passing a
// dozen events up through the virtual grid.

import type { InjectionKey, Ref } from "vue";

import type { EntryId, SeriesExportFormat } from "../lib/api/history";
import type { Unread } from "../lib/api/transcript";
import type { Language } from "../lib/i18n";
import type { Selection } from "./model";

export type UploadState =
  | { state: "uploading"; uploadId: string | null; sent: number; total: number; host: string }
  | { state: "failed"; reason: string };

/** What the search needs to look into recordings: the speech model, and the recordings whose
 * speech was not read yet. */
export type SpeechState = {
  /** `null` while it is asked, `unavailable` on a system that cannot read speech. */
  model: "ready" | "missing" | "unavailable" | null;
  /** The size of the model's download. */
  modelBytes: number;
  unread: Unread;
};

export type Actions = {
  /** A click or a key on an item: one, ⌘ toggle or ⇧ range. */
  pick(id: EntryId, mode: "one" | "toggle" | "range"): void;
  open(id: EntryId): void;
  /** Opens the older version of a retake, which the filter or the search may leave out. */
  openPrevious(id: EntryId): void;
  copy(id: EntryId): void;
  copyLink(id: EntryId): void;
  /** Copies the path of the entry's file, quoted for a shell (⌥⌘C). */
  copyPath(id: EntryId): void;
  /** Opens the Send menu at a point: Copy path, the targets of Settings › Output, Edit targets…. */
  sendMenu(id: EntryId, at: { x: number; y: number }): void;
  upload(ids: EntryId[]): void;
  cancelUpload(id: EntryId): void;
  menu(id: EntryId, at: { x: number; y: number }): void;
  /** The pointer left a card with the button down: the system drag of the file starts. */
  dragOut(id: EntryId): void;
  /** Asks for the text of a text copy, which pages leave out, for its card. */
  wantPreview(id: EntryId): void;
  copyText(id: EntryId): void;
  saveAs(id: EntryId): void;
  pinToScreen(id: EntryId): void;
  /** Puts a screenshot on the capture shelf; the shelf says it when that fails. */
  addToShelf(id: EntryId): void;
  /** Captures a screenshot's window again and carries its drawings over. */
  retake(id: EntryId): void;
  reveal(id: EntryId): void;
  /** Opens the delete sheet for these entries. */
  remove(ids: EntryId[]): void;
  openLink(id: EntryId): void;
  deleteHosted(id: EntryId): void;
  setPinned(id: EntryId, pinned: boolean): void;
  rename(id: EntryId, name: string): void;
  /** Opens a recording in the trim window, set to export an MP4 (⌘T) or a GIF (⇧⌘E). */
  trim(id: EntryId, format: "mp4" | "gif"): void;
  /** Chooses the `i`th moment a search found in a recording, or opens the recording at it. */
  pickMoment(id: EntryId, i: number): void;
  openMoment(id: EntryId, i: number): void;
  /** Shows every moment of a recording in its row, not the first three only. */
  showMoments(id: EntryId): void;
  /** Reads the speech of the recordings that have no text yet, or of this one. */
  readSpeech(id: EntryId | null): void;
  stopSpeech(): void;
  /** Opens Settings › Recording, where the speech model is downloaded. */
  speechSettings(): void;
  /** Opens a series' frame band under its card, or closes it when it is open. */
  toggleSeries(id: EntryId): void;
  /** The export menu of a series: its folder, a timelapse MP4 or GIF, and deleting it. */
  seriesMenu(id: EntryId, at: { x: number; y: number }): void;
  /** Writes a timelapse of a series beside its folder. */
  exportSeries(id: EntryId, format: SeriesExportFormat): void;
  /** Shows a file or a folder in the file manager, such as one frame of a series. */
  revealPath(path: string): void;
};

export type HistoryContext = {
  lang: Ref<Language>;
  /** The search as the store ran it, for marking matches. */
  query: Ref<string>;
  selection: Ref<Selection>;
  focusId: Ref<EntryId | null>;
  uploads: Ref<ReadonlyMap<EntryId, UploadState>>;
  previews: Ref<ReadonlyMap<EntryId, string>>;
  now: Ref<number>;
  act: Actions;
  /** The chosen moment of the selected recording during a search. */
  moment: Ref<number>;
  /** The recordings whose rows show every moment. */
  openMoments: Ref<ReadonlySet<EntryId>>;
  speech: Ref<SpeechState>;
  /** The series whose frame band is open in the grid. */
  openSeries: Ref<EntryId | null>;
  /** A host's product name ("ImgBB") for its provider id, or the id while the names load. */
  hostName(provider: string): string;
};

export const HISTORY: InjectionKey<HistoryContext> = Symbol("history");
