/** Convert a host-provided Windows canonical file path into Node's DOS/UNC spelling. */
export function plainHostPath(path) {
  if (process.platform !== "win32" || !path.startsWith("\\\\?\\")) return path;
  const rest = path.slice(4);
  if (/^[A-Za-z]:\\/.test(rest)) return rest;
  if (/^UNC\\/i.test(rest)) return "\\\\" + rest.slice(4);
  throw new Error("The path is not a DOS drive or UNC filesystem path.");
}
