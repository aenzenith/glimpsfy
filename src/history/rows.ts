// What a card and a recording's row of the grid share: the drag of their file and the line an
// upload writes under the name.

import { onBeforeUnmount } from "vue";

import type { Entry } from "../lib/api/history";
import { t, type Language } from "../lib/i18n";
import type { HistoryContext, UploadState } from "./context";
import { formatBytes } from "./model";

/** The drag of the file starts once the pointer moves 4 px with the button down. */
export function useDragOut(ctx: HistoryContext, entry: () => Entry): (event: MouseEvent) => void {
  let start: { x: number; y: number } | null = null;
  function down(event: MouseEvent): void {
    if (event.button !== 0 || (event.target as HTMLElement).closest("button")) return;
    // ⇧ would otherwise extend the page's text selection across the cards.
    if (event.shiftKey) event.preventDefault();
    start = { x: event.clientX, y: event.clientY };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up, { once: true });
  }
  function move(event: MouseEvent): void {
    if (!start || event.buttons !== 1) return up();
    if (Math.hypot(event.clientX - start.x, event.clientY - start.y) < 4) return;
    up();
    // A series is a folder of frames, which its own menu shows in the file manager instead.
    const { kind, id } = entry();
    if (kind !== "textCopy" && kind !== "series") ctx.act.dragOut(id);
  }
  function up(): void {
    start = null;
    window.removeEventListener("mousemove", move);
  }
  onBeforeUnmount(up);
  return down;
}

export function uploadLine(upload: UploadState, lang: Language): string {
  if (upload.state === "failed") return t("history.upload.failedLine", { reason: upload.reason });
  return t("history.upload.progressLine", { host: upload.host, sent: formatBytes(upload.sent, lang), total: formatBytes(upload.total, lang) });
}
