// Whether an upload would cost the user something they cannot get back: the history keeps one hosted
// copy per entry, so a second upload replaces the link and the deletion key of the first, whose copy
// then stays online for good. Every page that uploads a history entry asks before that.

import type { Entry } from "../lib/api/history";
import { t } from "../lib/i18n";

/** The entries whose hosted copy could still be deleted, and could not be after a new upload. */
export function losesDeletion(entries: readonly Entry[], now = Date.now()): Entry[] {
  return entries.filter((e) => e.hosted?.deletion && (e.hosted.expiresAtMs === null || e.hosted.expiresAtMs > now));
}

/** The question's texts; `lost` comes from `losesDeletion` and is not empty. */
export function againText(lost: readonly Entry[], hostName: (provider: string) => string): { title: string; text: string; label: string } {
  const host = [...new Set(lost.map((e) => hostName(e.hosted!.provider)))].join(", ");
  const text = lost.length === 1 ? t("upload.again.text", { host }) : t("upload.again.textMany", { host, n: lost.length });
  return { title: t("upload.again.title"), text, label: t("upload.again.confirm") };
}
