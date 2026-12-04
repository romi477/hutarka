/**
 * Nothing to read: empty, or only whitespace and invisible characters
 * (zero-width spaces and joiners, direction marks, the byte order mark).
 * Mirrors `is_blank` in the translator's Rust code.
 */
export function isBlank(text: string): boolean {
  return !/[^\s\p{Cc}\p{Cf}]/u.test(text);
}
