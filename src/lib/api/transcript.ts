// Cutting a recording by its text: the speech model, the transcript of a recording and the cuts
// kept with it. Mirrors src-tauri/src/commands/transcript.rs and crates/speech/src/transcript.rs.
//
// The speech runs on this machine. The model is downloaded once, and only when the user presses
// a Download button (the trim window's panel, Settings › Recording or a voice note's card). A transcript is kept next
// to the app's data with the recording's fingerprint, so a recording opened again is not
// transcribed again; cuts never change the recording, they are applied to the exported file only.

import { call, on } from "./core";
import type { EntryId } from "./history";
import type { RecordingId, TrimRange } from "./record";

/** A model download made progress. Payload: `SpeechModelProgress`. */
export const TRANSCRIPT_MODEL_PROGRESS = "transcript://model-progress";
/** A transcription made progress, with the words found since the last event. Payload: `TranscriptProgress`. */
export const TRANSCRIPT_PROGRESS = "transcript://progress";

/** The reading of the recordings without a text went on, began or ended. Payload: `Unread`. */
export const TRANSCRIPT_UNREAD = "transcript://unread";

/** The recordings the search cannot look into yet: how many are left, whether they are being read
 * now, and how many could not be read since the reading began. */
export type Unread = { left: number; reading: boolean; failed: number };

/** The reading of recordings for on-screen text went on, began or ended. Payload: `ScreenTextState`. */
export const SCREEN_TEXT_STATE = "screentext://state";

/** The recordings whose pictures were never read for text: how many are left, whether they are
 * being read now, and how many could not be read since the reading began. */
export type ScreenTextState = Unread;

/** The speech model of the reviewed table and where it stands on this machine. */
export type SpeechModelInfo = {
  id: string;
  /** A product name, shown as it is. */
  title: string;
  /** The download's size in bytes. */
  bytes: number;
  installed: boolean;
  /** The folder that holds the model, for Settings › Recording. */
  folder: string;
};

export type SpeechModelProgress = { received: number; total: number; remainingMs: number | null };

/** `sound` is a hesitation sound (ııı, eee, um); `word` is a filler word (şey, yani, hani, like). */
export type FillerKind = "sound" | "word";

export type TranscriptWord = {
  /** The word as spoken, with the punctuation the model gave it. */
  text: string;
  startMs: number;
  endMs: number;
  /** Set when the word is a filler that "Cut all" removes. */
  filler?: FillerKind;
  /** The model's confidence, from 0 to 1. */
  probability: number;
  /** The user's correction, which replaces `text` in the panel and the subtitles; an empty one
   * hides the word. */
  edited?: string;
};

/** A correction of the word at `index`; `null` gives it back the model's text. */
export type WordEdit = { index: number; text: string | null };

/** A stretch without speech, found from the sound's level, at least half a second long. */
export type TranscriptSilence = { startMs: number; endMs: number };

export type TranscriptFingerprint = { bytes: number; durationMs: number; modifiedMs: number };

export type Transcript = {
  version: number;
  fingerprint: TranscriptFingerprint;
  /** The language the speech was read in, as the model's code ("tr", "en"). */
  language: string;
  /** Whether the language was detected rather than chosen. */
  languageAuto: boolean;
  /** How sure the detection was, from 0 to 1, when the language was detected. */
  languageProbability: number | null;
  model: string;
  durationMs: number;
  words: TranscriptWord[];
  silences: TranscriptSilence[];
  /** The removed parts of the recording, sorted and apart; the export skips them. */
  cuts: TrimRange[];
  createdAtMs: number;
};

export type TranscriptProgress = {
  recordingId: RecordingId;
  /** How far the speech is read, in milliseconds of the recording. */
  doneMs: number;
  totalMs: number;
  remainingMs: number | null;
  /** The words read since the last event, in order. */
  words: TranscriptWord[];
};

/** What the trim window shows for a recording: the saved transcript, or the job that is reading it. */
export type TranscriptState = {
  transcript: Transcript | null;
  /** Set while this recording is being transcribed. */
  running: TranscriptProgress | null;
};

/** `"auto"` lets the model detect the language. */
export type TranscriptLanguage = "auto" | string;

/** The speech model and whether it is downloaded. */
export function transcript_model(): Promise<SpeechModelInfo> {
  return call("transcript_model");
}

/** Downloads the speech model after the user asked for it; progress arrives as `transcript://model-progress`. Cancel with `transcript_cancel(job)`. */
export function transcript_model_download(job: string | null = null): Promise<SpeechModelInfo> {
  return call("transcript_model_download", { job });
}

/** Deletes the downloaded speech model. */
export function transcript_model_remove(): Promise<void> {
  return call("transcript_model_remove");
}

/** The saved transcript of a recording (when its fingerprint still matches) and the running job. */
export function transcript_get(recordingId: RecordingId): Promise<TranscriptState> {
  return call("transcript_get", { recordingId });
}

/** Transcribes a recording on this machine and saves the transcript; a second job while one runs fails with `busy`. */
export function transcript_start(recordingId: RecordingId, language: TranscriptLanguage): Promise<Transcript> {
  return call("transcript_start", { recordingId, language });
}

/** How many recordings of the history have no text yet, and whether they are being read. */
export function transcript_unread(): Promise<Unread> {
  return call("transcript_unread");
}

/** Reads the speech of those recordings, or of the one named; progress arrives as
 * `transcript://unread`. Fails with `not_found` when the speech model is not downloaded. */
export function transcript_read_unread(entryId: EntryId | null = null): Promise<Unread> {
  return call("transcript_read_unread", { entryId });
}

/** Stops that reading; a transcription started in the trim window goes on. */
export function transcript_stop_unread(): Promise<void> {
  return call("transcript_stop_unread");
}

export function onTranscriptUnread(handler: (unread: Unread) => void) {
  return on<Unread>(TRANSCRIPT_UNREAD, handler);
}

/** How many recordings were never read for on-screen text. */
export function transcript_screen_state(): Promise<ScreenTextState> {
  return call("transcript_screen_state");
}

/** Reads the pictures of those recordings; progress arrives as `screentext://state`. */
export function transcript_screen_read(): Promise<ScreenTextState> {
  return call("transcript_screen_read");
}

export function transcript_screen_stop(): Promise<void> {
  return call("transcript_screen_stop");
}

/** Stops the transcription or the model download started under `job`, or every transcription when `job` is null. */
export function transcript_cancel(job: string | null = null): Promise<void> {
  return call("transcript_cancel", { job });
}

/** Saves the cuts with the transcript, so the recording opens with them again. */
export function transcript_save_cuts(recordingId: RecordingId, cuts: TrimRange[]): Promise<void> {
  return call("transcript_save_cuts", { recordingId, cuts });
}

/** Saves corrections of words with the transcript and answers its words as saved. */
export function transcript_save_edits(recordingId: RecordingId, edits: WordEdit[]): Promise<TranscriptWord[]> {
  return call("transcript_save_edits", { recordingId, edits });
}
