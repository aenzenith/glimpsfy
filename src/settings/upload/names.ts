// Changes of a saved list of names: a `pairs` row whose values live in the keychain. The row sends
// what it did to the list, not the list it shows. A save on its way may add names (a query the core
// moved out of the request URL), and the change runs again on the list that save returned
// (`settings/store.ts`), where a whole list built from the rows on screen would drop them.

export type NamesEdit = (names: string[]) => string[];

/** Adds `name` before `before`, or at the end when `before` is not in the list. */
export const addName =
  (name: string, before: string | null): NamesEdit =>
  (names) => {
    if (names.includes(name)) return names;
    const at = before === null ? -1 : names.indexOf(before);
    return at < 0 ? [...names, name] : [...names.slice(0, at), name, ...names.slice(at)];
  };

export const removeName =
  (name: string): NamesEdit =>
  (names) =>
    names.filter((n) => n !== name);

/** Renames `old` in its place. A list without `old` gets `name` at the end, since the core saves the
 * new name itself before the page's save arrives (`upload_rename_pair`). */
export const renameName =
  (old: string, name: string): NamesEdit =>
  (names) =>
    names.includes(old) ? names.filter((n) => n !== name).map((n) => (n === old ? name : n)) : addName(name, null)(names);
