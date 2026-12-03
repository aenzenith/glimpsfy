// The letter a key press stands for in the pages' one-letter shortcuts and command chords.

/** The Latin letter the layout types, in lower case. A layout that types no Latin letter there
 * (Cyrillic, Greek) is read by the key's place; any other key is its own `key`, in lower case. */
export function keyLetter(e: Pick<KeyboardEvent, "key" | "code">): string {
  const typed = e.key.toLowerCase();
  // Punctuation and digits are what the layout types: only a letter of another script moves.
  if (!/^\p{L}$/u.test(e.key) || /^\p{Script=Latin}$/u.test(e.key)) return typed;
  return /^Key([A-Z])$/.exec(e.code)?.[1]?.toLowerCase() ?? typed;
}
