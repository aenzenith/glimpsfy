<script setup lang="ts">
// The trim and export window (`recorder`, design ab6, ab7 and the live ab9): the finished take
// plays in a `<video>` served by `glimpsfy-recording://`, the timeline cuts its start and end, and
// the export panel writes an MP4 or a GIF of the kept part. Save (⌘S) writes into the recordings
// folder, Copy (⌘C) puts the file on the clipboard and Upload (⌘U) goes through the upload area's
// consent first; the core reports a finished save or copy with its own toast. During an export the
// options and handles lock and the footer shows the progress; closing the window loses nothing,
// because the export runs on in the core. Discard (⌘⌫) asks, then moves the take to the Trash and
// closes the window. A new recording (`record://trim`) replaces the one on show.
//
// "Delete the original" (it keeps its last state in Settings) lets a saved MP4 take the
// recording's place: the core moves the recording to the Trash once the file is complete, and the
// window opens the new file. After a save the footer says where the file went, with Show in
// Finder, until the next change; the folder's name in the footer opens the folder.
//
// The Text panel on the left (design row 22, Y1) cuts the recording by its speech. The window owns
// the cuts: it keeps them with the undo stack (⌘Z, ⇧⌘Z), saves them with the transcript, plays
// past them (Space skips what was cut, as the file will) and hands them to the export; the
// recording itself never changes. Below 1280 points of width the panel closes, and a toolbar
// button opens it again.
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { computed, nextTick, onMounted, onUnmounted, reactive, ref, shallowRef, watch } from "vue";

import ConfirmDialog from "../components/ConfirmDialog.vue";
import GIcon from "../components/GIcon.vue";
import TipWrap from "../components/TipWrap.vue";
import { keyLetter } from "../lib/key-letter";
import {
  onRecordExportProgress,
  onRecordQuitAsked,
  onRecordTrim,
  type OpenAt,
  record_export,
  record_export_cancel,
  record_info,
  record_quit_answer,
  record_quit_question,
  record_trash,
  record_trim_current,
  recordingFrameUrl,
  type ExportProgress,
  type ExportPurpose,
  type ExportResult,
  type RecordingInfo,
  type TrimRange,
} from "../lib/api/record";
import { history_get } from "../lib/api/history";
import { output_reveal } from "../lib/api/output";
import { settings_get, settings_set } from "../lib/api/settings";
import { transcript_save_cuts } from "../lib/api/transcript";
import {
  onUploadDone,
  onUploadFailed,
  onUploadProgress,
  upload_file,
  upload_providers,
  type ConsentInfo,
  type ProviderId,
  type UploadDone,
  type UploadFailed,
  type UploadId,
} from "../lib/api/upload";
import { app_open_folder, window_open_settings } from "../lib/api/windows";
import { t, tp } from "../lib/i18n";
import { uploadsAllowed } from "../lib/network";
import { can, isMac } from "../lib/platform";
import type { Settings } from "../lib/settings";
import FirstUploadDialog, { type DialogFile } from "../upload/FirstUploadDialog.vue";
import { againText, losesDeletion } from "../upload/again";
import { prepareUpload } from "../upload/flow";
import { doneText, failureText, issueText } from "../upload/text";
import { exportFormat, exportOptions, initialChoice, keptSources, MIN_KEPT_MS, trimOf, withEdge, type ExportChoice } from "./choice";
import { CutHistory, keptMs as keptOf, playableFrom, sameCuts } from "./cuts";
import { estimateExport } from "./estimate";
import ExportPanel from "./ExportPanel.vue";
import { codeOf, createdAt, errorText, fileSize, tenths, type ErrorPlace } from "./format";
import { clamp } from "./geometry";
import Timeline from "./Timeline.vue";
import Transcript from "./Transcript.vue";

const info = shallowRef<RecordingInfo | null>(null);
const loaded = ref(false);
const settings = shallowRef<Settings | null>(null);

const range = reactive({ startMs: 0, endMs: 0 });
const playMs = ref(0);
const playing = ref(false);
const loop = ref(false);
const muted = ref(false);
const playFailed = ref(false);

/** The parts cut from the text, in source milliseconds, sorted and apart. */
const cuts = shallowRef<TrimRange[]>([]);
const history = new CutHistory();
/** The cut playback goes through instead of skipping: the one "Play from here" started in. */
let exempt: TrimRange | null = null;
/** How far the speech is read while the Text panel reads it, for the timeline. */
const transcribedMs = ref<number | null>(null);
/** The text panel has read the speech and holds words, so the export can write subtitles. */
const textReady = ref(false);
/** The gap whose menu is open, outlined on the timeline. */
const pickedCut = shallowRef<TrimRange | null>(null);
const textPanel = ref<InstanceType<typeof Transcript> | null>(null);

const WIDE = typeof window !== "undefined" ? window.matchMedia("(min-width: 1280px)") : null;
const wide = ref(WIDE?.matches ?? true);
const panelOpen = ref(wide.value);

const choice = reactive<ExportChoice>({
  format: "mp4",
  resolution: "native",
  quality: "medium",
  microphone: true,
  system: true,
  gifFps: 15,
  gifWidth: 640,
  loopForever: true,
  captions: "none",
});

type Job = { token: number; recordingId: string; format: "mp4" | "gif"; fraction: number; remainingMs: number | null; adopted: boolean };
const job = ref<Job | null>(null);
const problem = ref<string | null>(null);
/** Guidance that sends the user to Settings › Upload. */
const note = ref<string | null>(null);
const preparing = ref(false);
const confirming = ref(false);
const trashing = ref(false);
/** A quit waits for the answer whether to wait for the export. */
const quitting = ref(false);
const asking = shallowRef<ConsentInfo | null>(null);
/** The question before an upload that would replace the deletion key of an earlier one. */
const again = shallowRef<ReturnType<typeof againText> | null>(null);
/** Save moves the recording to the Trash and puts the MP4 in its place (Settings keep it). */
const replaceOriginal = ref(false);
/** The last save, said in the footer while the panel and the trim are as they were for it. */
type Saved = { tone: "ok" | "warn"; text: string; path: string; state: string };
const saved = shallowRef<Saved | null>(null);

type UploadView = { id: UploadId | null; name: string; sent: number; total: number; text: string | null };
const upload = ref<UploadView | null>(null);
/** Ends that arrived before `upload_file` answered with the upload's id. */
const ended = new Map<UploadId, UploadDone | UploadFailed>();

const video = ref<HTMLVideoElement | null>(null);
const stageEl = ref<HTMLElement | null>(null);
const stage = reactive({ w: 0, h: 0 });

let token = 0;
let follow = 0;
let adoptTimer = 0;
let localEnded = 0;
const stops: (() => void)[] = [];

// ------------------------------------------------------------------------------ what shows

const result = computed(() => info.value?.result ?? null);
const totalMs = computed(() => result.value?.durationMs ?? 0);
const keptMs = computed(() => keptOf(cuts.value, range));
const locked = computed(() => job.value !== null);
const aspect = computed(() => (result.value ? result.value.size.width / Math.max(1, result.value.size.height) : 16 / 9));

const subtitle = computed(() => {
  const r = result.value;
  return r ? [createdAt(r.createdAtMs), tenths(r.durationMs), `${r.size.width} × ${r.size.height}`].join(" · ") : "";
});

const estimate = computed(() => {
  const i = info.value;
  if (!i) return null;
  return estimateExport({
    format: exportFormat(choice),
    keptMs: keptMs.value,
    totalMs: totalMs.value,
    size: i.result.size,
    fps: i.result.fps,
    fileBytes: i.result.fileBytes,
    audioSources: keptSources(choice, i),
  });
});

const videoBox = computed(() => {
  const r = result.value;
  if (!r || stage.w <= 0 || stage.h <= 0) return {};
  let w = stage.w;
  let h = w / aspect.value;
  if (h > stage.h) {
    h = stage.h;
    w = h * aspect.value;
  }
  return { width: `${Math.floor(w)}px`, height: `${Math.floor(h)}px` };
});

/** What the panel would export now; a saved file's line goes once this changes. */
const exportState = computed(() =>
  JSON.stringify([info.value?.result.id ?? null, { ...choice }, range.startMs, range.endMs, cuts.value]),
);
const savedLine = computed(() => (saved.value?.state === exportState.value ? saved.value : null));

/** The footer's sentence about Save, around the folder's name, which opens the folder. */
const saveHelp = computed(() => {
  const i = info.value;
  if (!i) return null;
  if (choice.format !== "mp4" && replaceOriginal.value) return { before: t("record.export.replaceGif"), after: null };
  // The name goes in as a mark, so each language puts it where its sentence needs it.
  const mark = "\u0001";
  const text =
    choice.format === "mp4" && replaceOriginal.value
      ? tp("record.export.replaceHelp", { folder: mark, size: fileSize(i.result.fileBytes) })
      : t("record.export.saveTo", { folder: mark });
  const at = text.indexOf(mark);
  if (at < 0) return { before: text, after: null };
  return { before: text.slice(0, at), after: text.slice(at + mark.length) };
});

const percent = (fraction: number) => t("record.export.percent", { n: Math.round(clamp(fraction, 0, 1) * 100) });

const left = computed(() => {
  const ms = job.value?.remainingMs;
  if (ms == null) return t("record.export.running");
  if (ms < 2000) return t("record.export.almost");
  const s = Math.ceil(ms / 1000);
  return s < 90 ? t("record.export.leftSeconds", { n: s }) : t("record.export.leftMinutes", { n: Math.round(s / 60) });
});

const uploadLine = computed(() => {
  const u = upload.value;
  if (!u) return null;
  return u.text ?? t("record.upload.sending", { name: u.name, percent: percent(u.total ? u.sent / u.total : 0) });
});

const dialogFile = computed<DialogFile | null>(() => {
  const i = info.value;
  const e = estimate.value;
  if (!i || !e) return null;
  const base = i.result.path.split(/[\\/]/).pop()?.replace(/\.[^.]+$/, "") || t("record.trim.title");
  // The core names a trimmed or cut export this way (`wanted_path` in crates/record/src/export.rs).
  const trimmed = trimOf(range, i.result.durationMs) !== null || cuts.value.length > 0;
  return {
    name: `${base}${trimmed ? " (trimmed)" : ""}.${choice.format}`,
    thumbnail: recordingFrameUrl(i.result.id, range.startMs, 160),
    width: e.width,
    height: e.height,
    format: choice.format.toUpperCase(),
    bytes: null,
  };
});

// ------------------------------------------------------------------------------ the take

/** Where a search result opened the recording, until the video can go there. */
let goTo: number | null = null;
const marks = ref<number[]>([]);

/** The window stands a second before the words, so that they are heard from their start. */
function goToMoment(at: OpenAt): void {
  marks.value = at.marks;
  goTo = clamp(at.atMs - 1000, 0, totalMs.value);
  // The trimmed part keeps its edges: a moment outside of it is shown from the nearest one.
  playMs.value = goTo = clamp(goTo, range.startMs, range.endMs);
  void nextTick(arrive);
}
function arrive(): void {
  const v = video.value;
  if (goTo === null || !v || v.readyState < 1) return;
  v.currentTime = goTo / 1000;
  goTo = null;
}

function open(next: RecordingInfo): void {
  const now = info.value?.result;
  // Another moment of the recording that is open: its cuts and its export stay as they are.
  if (next.openAt && now && now.id === next.result.id && now.fileBytes === next.result.fileBytes && now.durationMs === next.result.durationMs) {
    video.value?.pause();
    goToMoment(next.openAt);
    return;
  }
  video.value?.pause();
  flushSave();
  cuts.value = [];
  history.clear();
  exempt = null;
  transcribedMs.value = null;
  pickedCut.value = null;
  info.value = next;
  loaded.value = true;
  range.startMs = 0;
  range.endMs = next.result.durationMs;
  playMs.value = 0;
  playing.value = false;
  playFailed.value = false;
  Object.assign(choice, initialChoice(next, settings.value));
  problem.value = null;
  note.value = null;
  upload.value = null;
  saved.value = null;
  preparing.value = false;
  asking.value = null;
  again.value = null;
  confirming.value = false;
  if (job.value && job.value.recordingId !== next.result.id) job.value = null;
  goTo = null;
  marks.value = [];
  if (next.openAt) goToMoment(next.openAt);
}

// ---------------------------------------------------------------------------- playback

function seekTo(ms: number): void {
  goTo = null;
  playMs.value = ms;
  const v = video.value;
  if (v) v.currentTime = ms / 1000;
}

/** Playback stays inside the kept part, and starts it again when Loop is on. */
function followPlayback(): void {
  const v = video.value;
  if (!v) return;
  let ms = v.currentTime * 1000;
  if (exempt && (ms < exempt.startMs - 100 || ms >= exempt.endMs)) exempt = null;
  // Playback jumps over what was cut, as the exported file will.
  const past = ms < range.endMs ? playableFrom(cuts.value, ms, exempt) : ms;
  if (past !== ms) {
    ms = past;
    if (ms < range.endMs) v.currentTime = ms / 1000;
  }
  if (ms >= range.endMs) {
    if (loop.value) seekTo(range.startMs);
    else {
      v.pause();
      seekTo(range.endMs);
    }
  } else playMs.value = ms;
  if (!v.paused) follow = requestAnimationFrame(followPlayback);
}

function togglePlay(): void {
  const v = video.value;
  if (!v) return;
  if (!v.paused) {
    v.pause();
    return;
  }
  exempt = null;
  if (playMs.value < range.startMs || playMs.value >= range.endMs - 50) seekTo(range.startMs);
  const from = playableFrom(cuts.value, playMs.value);
  if (from !== playMs.value) seekTo(from >= range.endMs - 50 ? range.startMs : from);
  v.play().catch(playRefused);
}

/** "Play from here" in the Text panel: from a word, or from inside a cut, which then plays too. */
function playFrom(ms: number, through: TrimRange | null): void {
  const v = video.value;
  if (!v) return;
  seekTo(clamp(ms, range.startMs, range.endMs));
  exempt = through;
  v.play().catch(playRefused);
}

/** A pause during loading rejects `play()` too; only a file the webview cannot play counts. */
function playRefused(error: unknown): void {
  if (error instanceof DOMException && error.name === "AbortError") return;
  playFailed.value = true;
}

function onPlay(): void {
  playing.value = true;
  cancelAnimationFrame(follow);
  follow = requestAnimationFrame(followPlayback);
}

function onPause(): void {
  playing.value = false;
  cancelAnimationFrame(follow);
}

function onEnded(): void {
  if (loop.value) {
    seekTo(range.startMs);
    void video.value?.play().catch(playRefused);
    return;
  }
  playing.value = false;
  playMs.value = range.endMs;
}

function step(direction: -1 | 1): void {
  const r = result.value;
  if (!r) return;
  video.value?.pause();
  seekTo(clamp(playMs.value + (direction * 1000) / Math.max(1, r.fps), range.startMs, range.endMs));
}

function toggleMute(): void {
  muted.value = !muted.value;
}

function setRange(startMs: number, endMs: number): void {
  if (locked.value) return;
  range.startMs = startMs;
  range.endMs = endMs;
}

function edgeAtPlayhead(edge: "start" | "end"): void {
  if (locked.value) return;
  const next = withEdge(range, edge, playMs.value, totalMs.value);
  setRange(next.startMs, next.endMs);
}

watch(
  () => [range.startMs, range.endMs],
  () => {
    const inside = clamp(playMs.value, range.startMs, range.endMs);
    if (inside !== playMs.value) seekTo(inside);
  },
);

// --------------------------------------------------------------------------------- cuts

let saveTimer = 0;
let pendingSave: { id: string; cuts: TrimRange[] } | null = null;

/** One edit of the Text panel, as one step of the undo stack. A cut that would leave less than
 * half a second has nothing left to export, so it is not made. */
function commit(next: TrimRange[]): void {
  if (locked.value || sameCuts(next, cuts.value)) return;
  if (keptOf(next, range) < Math.min(MIN_KEPT_MS, keptMs.value)) return;
  history.push(cuts.value);
  cuts.value = next;
  scheduleSave();
}

function undo(): void {
  const before = locked.value ? null : history.undo(cuts.value);
  if (!before) return;
  cuts.value = before;
  scheduleSave();
}

function redo(): void {
  const after = locked.value ? null : history.redo(cuts.value);
  if (!after) return;
  cuts.value = after;
  scheduleSave();
}

/** The cuts are saved with the transcript a moment after the last change, so the recording opens
 * with them again. */
function scheduleSave(): void {
  const i = info.value;
  if (!i) return;
  pendingSave = { id: i.result.id, cuts: cuts.value };
  window.clearTimeout(saveTimer);
  saveTimer = window.setTimeout(flushSave, 600);
}

function flushSave(): void {
  window.clearTimeout(saveTimer);
  const p = pendingSave;
  pendingSave = null;
  if (p) transcript_save_cuts(p.id, p.cuts).catch((error) => console.warn("The cuts were not saved.", error));
}

/** A transcript arrived: a recording opens with its saved cuts, and cuts made before the speech
 * was read again are kept and saved with the new transcript. */
function transcriptLoaded(id: string, saved: TrimRange[]): void {
  if (info.value?.result.id !== id) return;
  if (!cuts.value.length) {
    cuts.value = saved;
    history.clear();
  } else if (!sameCuts(saved, cuts.value)) scheduleSave();
}

function openSearch(): void {
  panelOpen.value = true;
  void nextTick(() => textPanel.value?.openSearch());
}

function onWidth(event: MediaQueryListEvent): void {
  wide.value = event.matches;
  panelOpen.value = event.matches;
}

// ------------------------------------------------------------------------------- export

function fail(error: unknown, place: ErrorPlace): void {
  if (codeOf(error) === "cancelled") return;
  console.error(error);
  problem.value = errorText(error, place);
}

async function runExport(purpose: ExportPurpose): Promise<ExportResult | null> {
  const i = info.value;
  if (!i || job.value) return null;
  problem.value = null;
  note.value = null;
  upload.value = null;
  saved.value = null;
  video.value?.pause();
  const mine = ++token;
  job.value = { token: mine, recordingId: i.result.id, format: choice.format, fraction: 0, remainingMs: null, adopted: false };
  try {
    return await record_export(
      i.result.id,
      exportOptions(choice, i, range, purpose, cuts.value, textReady.value, replaceOriginal.value),
    );
  } catch (error) {
    if (info.value === i) fail(error, "export");
    return null;
  } finally {
    if (job.value?.token === mine) job.value = null;
    localEnded = Date.now();
  }
}

function onProgress(p: ExportProgress): void {
  if (p.recordingId !== info.value?.result.id) return;
  // An export this page did not start (the window opened again while one ran) shows too, and
  // goes away when it ends or stops reporting. The last report of this page's own export can
  // arrive after `record_export` answered, and starts nothing.
  if (!job.value && (p.fraction >= 1 || Date.now() - localEnded < 1500)) return;
  if (!job.value) job.value = { token: 0, recordingId: p.recordingId, format: p.format, fraction: 0, remainingMs: null, adopted: true };
  job.value.fraction = p.fraction;
  job.value.remainingMs = p.remainingMs;
  job.value.format = p.format;
  if (job.value.adopted) {
    window.clearTimeout(adoptTimer);
    adoptTimer = window.setTimeout(() => {
      if (job.value?.adopted) job.value = null;
    }, p.fraction >= 1 ? 600 : 5000);
  }
}

function cancelExport(): void {
  const id = job.value?.recordingId;
  if (id) record_export_cancel(id).catch((error) => fail(error, "export"));
}

async function save(): Promise<void> {
  const i = info.value;
  const done = await runExport("save");
  if (!i || !done || info.value?.result.id !== i.result.id) return;
  // The recording went to the Trash and the file took its place: the window shows the new file.
  if (done.original.kind === "replaced") {
    try {
      const replacement = await record_info(done.original.reopenAs);
      if (info.value?.result.id !== i.result.id) return;
      open(replacement);
    } catch (error) {
      if (info.value === i) fail(error, "export");
      return;
    }
  }
  const size = fileSize(done.fileBytes);
  const folder = done.path.split(/[\\/]/).slice(-2, -1)[0] ?? i.folderName;
  const line: Record<typeof done.original.kind, Omit<Saved, "path" | "state">> = {
    kept: { tone: "ok", text: t("record.export.saved", { size, folder }) },
    replaced: { tone: "ok", text: tp("record.export.savedReplacing", { size }) },
    stayed: { tone: "warn", text: tp("record.export.savedStayed", { size }) },
  };
  saved.value = { ...line[done.original.kind], path: done.path, state: exportState.value };
}

function reveal(path: string): void {
  output_reveal(path).catch((error) => fail(error, "export"));
}

function openFolder(): void {
  app_open_folder("recordings").catch((error) => fail(error, "export"));
}

/** The "Delete the original" box, kept in Settings › Recording; the settings are read fresh first
 * so a change another window made in the meantime is kept. */
async function setReplace(on: boolean): Promise<void> {
  replaceOriginal.value = on;
  try {
    const now = await settings_get();
    settings.value = (await settings_set({ ...now, recording: { ...now.recording, replaceOriginal: on } })).settings;
  } catch (error) {
    console.warn("The Delete the original choice was not saved.", error);
  }
}

function copy(): void {
  void runExport("copy");
}

// ------------------------------------------------------------------------------- upload

/** Upload checks the host first, as every Upload does: no host or a broken one sends the user to
 * Settings › Upload before anything is encoded, and a host not confirmed yet asks first. */
async function startUpload(replace = false): Promise<void> {
  // ⌘U does nothing while Settings keep uploads off and the button is hidden.
  const i = info.value;
  if (!uploadsAllowed.value || !i || job.value || preparing.value || asking.value || again.value) return;
  problem.value = null;
  note.value = null;
  preparing.value = true;
  try {
    if (!replace && i.entryId) {
      // Without its entry nothing can be lost, so an entry that cannot be read asks nothing.
      const entry = await history_get(i.entryId).catch(() => null);
      const lost = entry ? losesDeletion([entry]) : [];
      if (lost.length) {
        const names = new Map((await upload_providers().catch(() => [])).map((p) => [p.id, p.name]));
        if (info.value === i) again.value = againText(lost, (id) => names.get(id) ?? id);
        return;
      }
    }
    const ready = await prepareUpload(null);
    // A new take can open in this window while the provider or the encoder is busy.
    if (info.value !== i || !uploadsAllowed.value) return;
    if (ready.kind === "noProvider") note.value = t("record.upload.noProvider");
    else if (ready.kind === "blocked") note.value = t("record.upload.blocked", { problem: issueText(ready.issues[0]!) });
    else if (ready.kind === "needsConsent") asking.value = ready.preflight.consent;
    else await sendUpload(ready.preflight.provider, ready.preflight.consent.name);
  } catch (error) {
    if (info.value === i) fail(error, "upload");
  } finally {
    if (info.value === i) preparing.value = false;
  }
}

async function sendUpload(provider: ProviderId, name: string): Promise<void> {
  const i = info.value;
  if (!i || !uploadsAllowed.value) return;
  const exported = await runExport("upload");
  if (!exported || info.value !== i || !uploadsAllowed.value) return;
  upload.value = { id: null, name, sent: 0, total: exported.fileBytes, text: null };
  const pending = upload.value;
  try {
    const started = await upload_file(exported.path, provider, i.entryId);
    if (upload.value !== pending) return;
    pending.id = started.uploadId;
    pending.total = started.totalBytes;
    const early = ended.get(started.uploadId);
    if (early) finishUpload(early);
  } catch (error) {
    if (upload.value !== pending) return;
    upload.value = null;
    fail(error, "upload");
  }
}

function finishUpload(end: UploadDone | UploadFailed): void {
  const u = upload.value;
  if (!u) return;
  if ("kind" in end && end.kind === "cancelled") upload.value = null;
  else u.text = "result" in end ? doneText(end) : failureText(end, u.name);
}

function rememberEnd(id: UploadId, end: UploadDone | UploadFailed): void {
  if (upload.value?.id === id) return finishUpload(end);
  ended.set(id, end);
  if (ended.size > 16) ended.delete(ended.keys().next().value as UploadId);
}

function consentGiven(consent: ConsentInfo): void {
  if (asking.value?.consentKey !== consent.consentKey) return;
  asking.value = null;
  void sendUpload(consent.provider, consent.name);
}

function consentStale(): void {
  asking.value = null;
  void startUpload(true);
}

function uploadAgain(): void {
  again.value = null;
  void startUpload(true);
}

function anotherHost(): void {
  asking.value = null;
  openUploadSettings();
}

function openUploadSettings(): void {
  window_open_settings("upload").catch((error) => fail(error, "upload"));
}

// ------------------------------------------------------------------------------- discard

function askDiscard(): void {
  if (info.value && !job.value) confirming.value = true;
}

async function trash(): Promise<void> {
  const i = info.value;
  if (!i) return;
  trashing.value = true;
  video.value?.pause();
  try {
    await record_trash(i.result.id);
    if (info.value !== i) return;
    confirming.value = false;
    await getCurrentWebviewWindow().close();
  } catch (error) {
    if (info.value !== i) return;
    confirming.value = false;
    fail(error, "trash");
  } finally {
    trashing.value = false;
  }
}

// ------------------------------------------------------------------------------ keyboard

/** A quit met a running export (`record://quit-asked`); a window made for the question asks the core
 * once it is mounted. */
async function askQuit(): Promise<void> {
  if (await record_quit_question().catch(() => false)) quitting.value = true;
}

function answerQuit(answer: "now" | "whenDone" | "stay"): void {
  quitting.value = false;
  record_quit_answer(answer).catch((error) => fail(error, "export"));
}

/** Esc leaves the question without quitting at all; the dialog alone would take it as its default. */
function onQuitKey(event: KeyboardEvent): void {
  if (!quitting.value || event.key !== "Escape") return;
  event.preventDefault();
  event.stopPropagation();
  answerQuit("stay");
}

function onKeyDown(event: KeyboardEvent): void {
  if (event.defaultPrevented || confirming.value || asking.value || again.value || quitting.value || !info.value) return;
  const target = event.target as Element | null;
  // ⌘ on macOS, where ⌃ has always worked too; Ctrl elsewhere, where the Windows key is the system's.
  const mod = isMac() ? event.metaKey || event.ctrlKey : event.ctrlKey;
  const inField = !!target?.closest("input, select, textarea");
  // ⇧⌘Z puts back the cut ⌘Z took away; inside a field both belong to the field's own text.
  if (mod && !event.altKey && event.shiftKey && keyLetter(event) === "z" && !inField) {
    event.preventDefault();
    redo();
    return;
  }
  if (mod && !event.altKey && !event.shiftKey) {
    const key = keyLetter(event);
    // ⌘C copies the words selected in the Text panel while the panel has the focus.
    if (key === "c" && textPanel.value?.copySelection(target)) {
      event.preventDefault();
      return;
    }
    // A file on the clipboard needs the system's support (`copyFile`), so Copy is left out without it.
    const run: Record<string, () => void> = { s: save, u: () => void startUpload(), backspace: askDiscard, f: openSearch };
    if (!inField) run.z = undo;
    if (can("copyFile")) run.c = copy;
    const action = run[key];
    if (!action) return;
    // ⌘C copies text the user selected in a field instead of the recording.
    if (key === "c" && window.getSelection()?.toString()) return;
    event.preventDefault();
    action();
    return;
  }
  if (mod || event.altKey || inField) return;
  const onButton = !!target?.closest("button");
  const ownsArrows = !!target?.closest('[role="slider"], [role="radiogroup"]');
  switch (event.key) {
    case " ":
      if (onButton) return;
      togglePlay();
      break;
    case "l":
    case "L":
      loop.value = !loop.value;
      break;
    case "i":
    case "I":
      edgeAtPlayhead("start");
      break;
    case "o":
    case "O":
      edgeAtPlayhead("end");
      break;
    case "ArrowLeft":
      if (ownsArrows) return;
      step(-1);
      break;
    case "ArrowRight":
      if (ownsArrows) return;
      step(1);
      break;
    case "Backspace":
    case "Delete":
      // ⌫ cuts the words selected in the Text panel.
      if (!textPanel.value?.cutSelection()) return;
      break;
    case "Enter":
      // ↩ opens the words selected in the Text panel for a correction.
      if (onButton || !textPanel.value?.fixSelection()) return;
      break;
    case "Escape":
      if (!textPanel.value?.escape()) return;
      break;
    default:
      return;
  }
  event.preventDefault();
}

// ----------------------------------------------------------------------------- lifecycle

const stageObserver = new ResizeObserver(() => {
  const el = stageEl.value;
  if (!el) return;
  stage.w = el.clientWidth - 40;
  stage.h = el.clientHeight - 20;
});

watch(stageEl, (el, old) => {
  if (old) stageObserver.unobserve(old);
  if (el) stageObserver.observe(el);
});

onMounted(async () => {
  window.addEventListener("keydown", onKeyDown);
  window.addEventListener("keydown", onQuitKey, true);
  window.addEventListener("pagehide", flushSave);
  WIDE?.addEventListener("change", onWidth);
  let heard = false;
  try {
    stops.push(
      await onRecordTrim((next) => {
        heard = true;
        open(next);
      }),
    );
    stops.push(await onRecordExportProgress(onProgress));
    stops.push(await onRecordQuitAsked(() => void askQuit()));
    void askQuit();
    stops.push(
      await onUploadProgress((p) => {
        const u = upload.value;
        if (u && u.id === p.uploadId && u.text === null) {
          u.sent = p.sentBytes;
          u.total = p.totalBytes;
        }
      }),
    );
    stops.push(await onUploadDone((done) => rememberEnd(done.result.uploadId, done)));
    stops.push(await onUploadFailed((failed) => rememberEnd(failed.uploadId, failed)));
    settings.value = await settings_get().catch(() => null);
    replaceOriginal.value = settings.value?.recording.replaceOriginal ?? false;
    const first = await record_trim_current();
    if (!heard && first) open(first);
  } catch (error) {
    fail(error, "export");
  } finally {
    loaded.value = true;
  }
});

onUnmounted(() => {
  window.removeEventListener("keydown", onKeyDown);
  window.removeEventListener("keydown", onQuitKey, true);
  window.removeEventListener("pagehide", flushSave);
  WIDE?.removeEventListener("change", onWidth);
  flushSave();
  cancelAnimationFrame(follow);
  window.clearTimeout(adoptTimer);
  stageObserver.disconnect();
  stops.forEach((stop) => stop());
});
</script>

<template>
  <div class="r-trimwin">
    <header class="g-toolbar">
      <TipWrap v-if="info && !wide" :tip="panelOpen ? t('record.transcript.hide') : t('record.transcript.show')" side="below" align="start">
        <button
          type="button"
          class="g-btn"
          :aria-label="panelOpen ? t('record.transcript.hide') : t('record.transcript.show')"
          :aria-pressed="panelOpen"
          @click="panelOpen = !panelOpen"
        >
          <GIcon name="sidebar" />
        </button>
      </TipWrap>
      <h1 class="g-window-title">{{ t("record.trim.title") }}</h1>
      <span class="r-subtitle">{{ subtitle }}</span>
      <span class="g-spacer" />
      <TipWrap :tip="tp('record.trim.discardTip')" :caps="['⌘', '⌫']" side="below" align="end">
        <button type="button" class="g-button" data-variant="destructive" :disabled="!info || locked" @click="askDiscard">
          <GIcon name="trash" :size="16" />{{ t("record.trim.discard") }}
        </button>
      </TipWrap>
    </header>

    <div v-if="info && result && estimate" class="r-body">
      <Transcript
        v-show="panelOpen"
        ref="textPanel"
        :info="info"
        :cuts="cuts"
        :play-ms="playMs"
        :kept-ms="keptMs"
        :settings="settings"
        :locked="locked"
        @edit="commit"
        @loaded="transcriptLoaded"
        @seek="(ms) => seekTo(clamp(ms, range.startMs, range.endMs))"
        @play="playFrom"
        @transcribed="(ms) => (transcribedMs = ms)"
        @ready="(ready) => (textReady = ready)"
        @pick="(cut) => (pickedCut = cut)"
        @settings="(next) => (settings = next)"
      />
      <div class="r-stagecol">
        <div ref="stageEl" class="r-player">
          <div class="r-video" :style="videoBox">
            <video
              ref="video"
              :src="info.url"
              preload="auto"
              playsinline
              :muted="muted"
              @loadedmetadata="arrive"
              @play="onPlay"
              @pause="onPause"
              @ended="onEnded"
              @error="playFailed = true"
            />
            <p v-if="playFailed" class="r-video-error" role="alert">{{ t("record.trim.playFailed") }}</p>
          </div>
        </div>
        <div class="r-transport">
          <span class="r-time"
            ><b>{{ tenths(playMs) }}</b><span> / {{ tenths(totalMs) }}</span></span
          >
          <div class="r-transport-play">
            <TipWrap :tip="t('record.trim.prev')" :caps="['←']">
              <button type="button" class="g-btn" :aria-label="t('record.trim.prev')" @click="step(-1)"><GIcon name="chevron-left" /></button>
            </TipWrap>
            <TipWrap :tip="playing ? t('record.trim.pause') : t('record.trim.play')" :caps="['Space']">
              <button type="button" class="g-btn" :aria-label="playing ? t('record.trim.pause') : t('record.trim.play')" @click="togglePlay">
                <GIcon :name="playing ? 'pause' : 'play'" />
              </button>
            </TipWrap>
            <TipWrap :tip="t('record.trim.next')" :caps="['→']">
              <button type="button" class="g-btn" :aria-label="t('record.trim.next')" @click="step(1)"><GIcon name="chevron-right" /></button>
            </TipWrap>
          </div>
          <div class="r-transport-end">
            <TipWrap :tip="t('record.trim.loop')" :caps="['L']">
              <button type="button" class="g-btn" :aria-label="t('record.trim.loop')" :aria-pressed="loop" @click="loop = !loop">
                <GIcon name="repeat" />
              </button>
            </TipWrap>
            <TipWrap :tip="t('record.trim.mute')" align="end">
              <button type="button" class="g-btn" :aria-label="t('record.trim.mute')" :aria-pressed="muted" @click="toggleMute">
                <GIcon :name="muted ? 'speaker-off' : 'speaker'" />
              </button>
            </TipWrap>
          </div>
        </div>
        <Timeline
          :recording-id="result.id"
          :total-ms="totalMs"
          :start-ms="range.startMs"
          :end-ms="range.endMs"
          :play-ms="playMs"
          :aspect="aspect"
          :locked="locked"
          :encoded="job?.fraction ?? 0"
          :cuts="cuts"
          :transcribed-ms="transcribedMs"
          :picked="pickedCut"
          :marks="marks"
          @range="setRange"
          @seek="seekTo"
          @cutmenu="(cut, x, y) => textPanel?.cutMenu(cut, x, y)"
        />
      </div>

      <ExportPanel :info="info" :choice="choice" :kept-ms="keptMs" :estimate="estimate" :locked="locked" :text-ready="textReady">
        <template #foot>
          <div v-if="job" class="r-export-foot">
            <div class="r-progress-head">
              <span>{{ job.format === "gif" ? t("record.export.encodingGif") : t("record.export.encodingMp4") }}</span>
              <span>{{ percent(job.fraction) }}</span>
            </div>
            <div
              class="g-progress"
              role="progressbar"
              :aria-label="t('record.export.encoding')"
              aria-valuemin="0"
              aria-valuemax="100"
              :aria-valuenow="Math.round(job.fraction * 100)"
              :style="{ '--progress': Math.round(job.fraction * 100) }"
            />
            <p class="g-help">{{ left }}</p>
            <div class="r-actions">
              <span class="g-spacer" />
              <button type="button" class="g-button" @click="cancelExport">{{ t("record.export.cancel") }}</button>
            </div>
          </div>
          <div v-else class="r-export-foot">
            <label class="g-choice">
              <input
                type="checkbox"
                class="g-checkbox"
                :checked="choice.format === 'mp4' && replaceOriginal"
                :disabled="choice.format !== 'mp4'"
                @change="setReplace(($event.target as HTMLInputElement).checked)"
              />{{ t("record.export.replace") }}
            </label>
            <p v-if="result.stoppedBecause === 'diskFull'" class="g-help" data-tone="warn">
              <GIcon name="warning" :size="14" />{{ t("record.trim.diskFull") }}
            </p>
            <p v-if="problem" class="g-help" data-tone="danger" role="alert"><GIcon name="bang" :size="14" />{{ problem }}</p>
            <p v-else-if="note" class="g-help" data-tone="warn" role="alert">
              {{ note }}
              <button type="button" class="g-link r-link" @click="openUploadSettings">{{ t("record.upload.openSettings") }}</button>
            </p>
            <p v-else-if="uploadLine" class="g-help" role="status">{{ uploadLine }}</p>
            <p v-else-if="savedLine" class="g-help" :data-tone="savedLine.tone" role="status">
              <GIcon :name="savedLine.tone === 'ok' ? 'check' : 'warning'" :size="14" />{{ savedLine.text }}
              <button type="button" class="g-link r-link" @click="reveal(savedLine.path)">{{ tp("toast.showInFinder") }}</button>
            </p>
            <p v-else-if="saveHelp" class="g-help">
              {{ saveHelp.before
              }}<template v-if="saveHelp.after !== null"
                ><button type="button" class="g-link r-link r-folder" :title="tp('toast.showInFinder')" @click="openFolder">{{ info.folderName }}</button
                >{{ saveHelp.after }}</template
              >
            </p>
            <div class="r-outputs">
              <TipWrap v-if="uploadsAllowed" :tip="t('record.export.uploadTip')" :caps="['⌘', 'U']" align="start">
                <button type="button" class="g-button" :disabled="preparing" @click="startUpload()">
                  <GIcon name="upload" :size="16" />{{ t("record.export.upload") }}
                </button>
              </TipWrap>
              <TipWrap v-if="can('copyFile')" :tip="t('record.export.copyTip')" :caps="['⌘', 'C']" align="end">
                <button type="button" class="g-button" @click="copy"><GIcon name="copy" :size="16" />{{ t("record.export.copy") }}</button>
              </TipWrap>
              <TipWrap :tip="t('record.export.saveTip')" :caps="['⌘', 'S']" align="end">
                <button type="button" class="g-button" data-variant="primary" @click="save">
                  <GIcon name="save" :size="16" />{{ t("record.export.save") }}
                </button>
              </TipWrap>
            </div>
          </div>
        </template>
      </ExportPanel>
    </div>

    <div v-else-if="loaded" class="g-empty r-empty">
      <div class="g-empty-icon"><GIcon name="film" :size="32" /></div>
      <h2 class="g-empty-title">{{ t("record.trim.emptyTitle") }}</h2>
      <p class="g-empty-text">{{ t("record.trim.emptyText") }}</p>
      <p v-if="problem" class="g-help" data-tone="danger" role="alert">{{ problem }}</p>
    </div>

    <ConfirmDialog
      v-if="confirming"
      :title="tp('record.trim.trashTitle')"
      :text="tp('record.trim.trashText')"
      icon="trash"
      tone="danger"
      :confirm-label="tp('record.trim.trashConfirm')"
      :cancel-label="t('record.cancel')"
      destructive
      :busy="trashing"
      @confirm="trash"
      @cancel="confirming = false"
    />
    <ConfirmDialog
      v-if="again"
      :title="again.title"
      :text="again.text"
      icon="cloud"
      tone="warn"
      :confirm-label="again.label"
      :cancel-label="t('record.cancel')"
      @confirm="uploadAgain"
      @cancel="again = null"
    />
    <ConfirmDialog
      v-if="quitting"
      :title="t('record.export.quit.title')"
      :text="t('record.export.quit.text')"
      tone="warn"
      :confirm-label="t('record.export.quit.now')"
      :cancel-label="t('record.export.quit.whenDone')"
      @confirm="answerQuit('now')"
      @cancel="answerQuit('whenDone')"
    />
    <FirstUploadDialog
      v-if="asking"
      :consent="asking"
      :file="dialogFile"
      @confirmed="consentGiven"
      @cancel="asking = null"
      @stale="consentStale"
      @another-host="anotherHost"
    />
  </div>
</template>

<style>
.r-trimwin { position: absolute; inset: 0; display: flex; flex-direction: column; overflow: hidden; color: var(--win-text); background: var(--win-content); }
.r-trimwin > .g-toolbar { gap: var(--space-8); }
.r-trimwin .g-window-title { margin: 0; }
.r-body { display: flex; flex: 1; min-height: 0; }
.r-stagecol { display: flex; flex-direction: column; flex: 1; min-width: 0; background: var(--win-ground); }
.r-player { flex: 1; min-height: 0; display: grid; place-items: center; padding: var(--space-20) var(--space-20) 0; }
.r-video { position: relative; overflow: hidden; border-radius: var(--radius-thumb); background: var(--win-sunken);
  box-shadow: 0 0 0 var(--hairline) var(--win-line), var(--win-shadow-lift); }
.r-video > video { display: block; width: 100%; height: 100%; object-fit: contain; }
.r-video-error { position: absolute; inset: auto 12px 12px; margin: 0; padding: var(--space-8) var(--space-12); border-radius: var(--radius-field);
  background: var(--win-raised); color: var(--win-text); font: var(--type-body); box-shadow: var(--win-shadow-lift); }
/* Two equal side columns keep the play controls in the middle of the stage, whatever the clock's
   width; a clock wider than its column pushes them aside instead of running under them. */
.r-transport { position: relative; display: grid; grid-template-columns: 1fr auto 1fr; align-items: center; gap: var(--space-8); flex: none; height: 52px; padding: 0 var(--space-16); }
.r-transport-play, .r-transport-end { display: flex; align-items: center; gap: var(--space-4); }
.r-transport-end { justify-content: flex-end; }
.r-time { justify-self: start; margin-left: var(--space-8); font: var(--type-timecode); font-variant-numeric: tabular-nums; color: var(--win-text); white-space: nowrap; }
.r-time > b { font-weight: inherit; }
.r-time > span { color: var(--win-text-3); font-weight: 500; }
.r-export-foot { display: flex; flex-direction: column; gap: var(--space-12); padding: var(--space-16) var(--space-20) var(--space-20); box-shadow: inset 0 var(--hairline) 0 var(--win-line); }
.r-export-foot > .g-help { margin: 0; }
/* In a short window the options scroll and the actions stay in reach. */
.r-export > .r-export-foot { position: sticky; bottom: 0; z-index: 1; background: var(--win-content); }
.r-actions { display: flex; align-items: center; gap: var(--space-8); }
/* The panel is 300 points wide, and Upload, Copy and Save in one row outgrow it in most languages:
   the two secondary actions share a row and Save takes the full width under them. */
.r-outputs { display: grid; grid-template-columns: 1fr 1fr; gap: var(--space-8); }
.r-outputs > .g-tipwrap:last-child { grid-column: 1 / -1; }
.r-outputs .g-button { width: 100%; min-width: 0; }
.r-progress-head { display: flex; justify-content: space-between; font: var(--type-title); color: var(--win-text); }
.r-progress-head > span:last-child { font: var(--type-num); color: var(--win-text-2); }
.r-link { display: inline; padding: 0; margin-left: 2px; font: inherit; }
.r-link.r-folder { margin-left: 0; }
.r-empty { flex: 1; justify-content: center; }
</style>
