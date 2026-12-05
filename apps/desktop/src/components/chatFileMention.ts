/**
 * Which Markdown destinations may be offered to the host as the name of a chat file (ADR-074).
 *
 * A destination in an answer is text the model wrote: nothing here opens or reads it. Only a bare
 * file name or a project-relative path is worth asking the host about, and the host decides whether
 * such a file exists and is inside the chat's scope. Anything that names a place of its own (a URL
 * scheme, a drive, an absolute or UNC path, `..`) is never forwarded, so an invented or injected path
 * stays plain text for the reader to copy.
 */

// Keep the host's MAX_NAME_BYTES contract after decoding and normalizing the destination.
const MAX_NAME_BYTES = 512;
const UTF8 = new TextEncoder();
// eslint-disable-next-line no-control-regex
const CONTROL = /[\u0000-\u001f\u007f]/u;

/** The name to ask the host for, or `undefined` when the destination must stay text. */
export function chatFileMention(href: string): string | undefined {
  const trimmed = href.trim();
  // Only encoded query and fragment characters can be part of a filename.
  if (trimmed === '' || trimmed.includes('?') || trimmed.includes('#')) return undefined;
  let value = trimmed;
  try {
    // `%20` and `%D0%...` in a destination are the file's own characters; a name with a stray `%` stays as written.
    value = decodeURIComponent(trimmed);
  } catch {
    value = trimmed;
  }
  value = value.replaceAll('\\', '/');
  // A scheme or a drive letter (`file:`, `sandbox:`, `C:`), an absolute path and a UNC share name a place, not a project file.
  if (CONTROL.test(value) || value.includes(':') || value.startsWith('/')) return undefined;
  const parts = value.split('/').filter((part) => part !== '' && part !== '.');
  if (parts.length === 0 || parts.includes('..')) return undefined;
  const name = parts.join('/');
  return UTF8.encode(name).length <= MAX_NAME_BYTES ? name : undefined;
}
