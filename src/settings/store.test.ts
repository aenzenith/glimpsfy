// A save that waits behind another must not undo what the core made of the earlier one: a request
// URL the core refused would come back with the next save and take that save's own change down
// with it, and parameters a moved query added would be erased, by a later address or a parameter
// added while the query moved. A change runs once on the screen and once on the file's settings,
// so it must not land twice in what is saved, and after a failed save it must change what it named
// or nothing, and never stall the saves behind it. All of these are silent. The core is a stand-in
// that answers each save as the test says, or refuses it.

import { beforeEach, describe, expect, it, vi } from "vitest";

import { freshId, withDuplicatedPreset } from "../annotate/beautify";
import type { SettingsSaved } from "../lib/api/settings";
import { changeSendTargets, sendTargetEdits, type SendTarget, type Settings } from "../lib/settings";
import { addName } from "./upload/names";

const core = vi.hoisted(() => ({
  file: null as unknown,
  answers: [] as ((sent: unknown) => unknown)[],
  sent: [] as unknown[],
}));

vi.mock("../lib/api/settings", () => ({
  settings_get: async () => structuredClone(core.file),
  settings_set: (sent: unknown) => {
    core.sent.push(structuredClone(sent));
    const answer = core.answers.shift() ?? ((s: unknown) => s);
    return new Promise((resolve, reject) =>
      setTimeout(() => {
        try {
          resolve(saved(answer(structuredClone(sent)) as Settings));
        } catch (error) {
          reject(error);
        }
      }, 0),
    );
  },
}));
vi.mock("../lib/api/core", () => ({ on: async () => () => undefined }));
vi.mock("./text", () => ({ describeError: (error: unknown) => String(error) }));

function saved(settings: Settings): SettingsSaved {
  return { settings, shortcutProblems: [], clearedShortcuts: [], queryNote: null };
}

type Entry = { requestUrl?: string; urlTemplate?: string; parameters?: string[] };
const custom = (s: unknown) => (s as { upload: { providers: { custom: Entry } } }).upload.providers.custom;
const file = (entry: Entry) => ({ upload: { providers: { custom: entry }, confirmedProviders: [] } });

async function store() {
  vi.resetModules();
  const module = await import("./store");
  await module.start();
  return module;
}

beforeEach(() => {
  core.answers = [];
  core.sent = [];
});

describe("queued settings saves", () => {
  it("keep a later change when the core refused the request URL of the save before", async () => {
    core.file = file({ requestUrl: "https://share.example.dev/up", urlTemplate: "{json:url}" });
    // The core keeps the entry the file holds, the refused address and all.
    core.answers.push(() => structuredClone(core.file));
    const { update, settings } = await store();

    const refused = update((s) => (custom(s).requestUrl = "https://alice:pw@share.example.dev/up"));
    const template = update((s) => (custom(s).urlTemplate = "{json:link}"));
    await Promise.all([refused, template]);

    expect(custom(core.sent[1])).toEqual({ requestUrl: "https://share.example.dev/up", urlTemplate: "{json:link}" });
    expect(custom(settings.value)).toEqual({ requestUrl: "https://share.example.dev/up", urlTemplate: "{json:link}" });
  });

  it("keep the parameters a moved query added when a later save changes the address", async () => {
    core.file = file({ requestUrl: "https://share.example.dev/up", parameters: [] });
    core.answers.push(() => file({ requestUrl: "https://share.example.dev/up", parameters: ["token"] }));
    const { update } = await store();

    const moved = update((s) => (custom(s).requestUrl = "https://share.example.dev/up?token=abc"));
    const edited = update((s) => (custom(s).requestUrl = "https://share.example.dev/v2/up"));
    await Promise.all([moved, edited]);

    expect(custom(core.sent[1])).toEqual({ requestUrl: "https://share.example.dev/v2/up", parameters: ["token"] });
  });

  it("add a parameter on top of the names a query moved while it was on its way", async () => {
    core.file = file({ requestUrl: "https://share.example.dev/up", parameters: [] });
    core.answers.push(() => file({ requestUrl: "https://share.example.dev/up", parameters: ["token"] }));
    const { update } = await store();

    const moved = update((s) => (custom(s).requestUrl = "https://share.example.dev/up?token=abc"));
    const added = update((s) => (custom(s).parameters = addName("folder", null)(custom(s).parameters ?? [])));
    await Promise.all([moved, added]);

    expect(custom(core.sent[1]).parameters).toEqual(["token", "folder"]);
  });

  it("save one copy of a duplicated preset, under the id the page picked", async () => {
    core.file = { ...file({}), beautify: { auto: false, preset: "a", presets: [{ id: "a", name: "A" }] } };
    const { update, settings } = await store();

    const id = freshId(settings.value!.beautify.presets);
    await update((s) => (s.beautify = withDuplicatedPreset(s, "a", id, "A copy").beautify));

    const ids = (s: unknown) => (s as Settings).beautify.presets.map((p) => (p as { id: string }).id);
    expect(ids(core.sent[0])).toEqual(["a", id]);
    expect(ids(settings.value)).toEqual(["a", id]);
  });

  const refuse = () => {
    throw new Error("refused");
  };
  const A: SendTarget = { bundleId: "app.a", name: "A", paste: "image" };
  const B: SendTarget = { bundleId: "app.b", name: "B", paste: "image" };
  const targets = (s: unknown) => (s as Settings).output.sendTargets;
  const send = (edit: (list: SendTarget[]) => void) => (s: Settings) => (s.output.sendTargets = changeSendTargets(s.output.sendTargets, edit));

  it("drop a change that throws on the file's settings, and go on saving", async () => {
    core.file = { ...file({}), output: { sendTargets: [] } };
    core.answers.push(refuse);
    const { update, settings, banner } = await store();

    const added = update(send(sendTargetEdits.add(A)));
    // A change that finds its target by its place on screen, which the file's list lacks once the add failed.
    const pasted = update((s) => ((s.output.sendTargets as SendTarget[])[0].paste = "path"));
    await Promise.allSettled([added, pasted]);
    expect(core.sent).toHaveLength(1);
    expect(banner.value?.tone).toBe("danger");
    expect(targets(settings.value)).toEqual([]);

    await update(send(sendTargetEdits.add(B)));
    expect(core.sent).toHaveLength(2);
    expect(targets(settings.value)).toEqual([B]);
  });

  it("change the target a change named when a removal before it failed", async () => {
    core.file = { ...file({}), output: { sendTargets: [A, B] } };
    core.answers.push(refuse);
    const { update } = await store();

    const removed = update(send(sendTargetEdits.remove("app.a")));
    // On screen B is first now, yet the change names B, and the file's list still holds A first.
    const pasted = update(send(sendTargetEdits.paste("app.b", "path")));
    await Promise.allSettled([removed, pasted]);

    expect(targets(core.sent[1])).toEqual([A, { ...B, paste: "path" }]);
  });
});
