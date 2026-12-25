// The words the area watch's places share: its tag, its row in the menu bar panel and its notice
// all say how long it ran and what it waits for.

import type { WatchState } from "./api/capture";
import { t } from "./i18n";

/** "12 s", "4 min 12 s", "3 h 5 min". */
export function ranFor(seconds: number): string {
  const all = Math.max(0, Math.floor(seconds));
  const [h, m, s] = [Math.floor(all / 3600), Math.floor((all % 3600) / 60), all % 60];
  if (h) return t("watch.time.hm", { h, m });
  return m ? t("watch.time.ms", { m, s }) : t("watch.time.s", { s });
}

/** “Finished” is waited for, or a change, or an end of the movement. */
export function waitsFor(state: Pick<WatchState, "condition" | "text">): string {
  if (state.condition === "text") return t("watch.wait.text", { text: state.text });
  return t(state.condition === "change" ? "watch.wait.change" : "watch.wait.still");
}
