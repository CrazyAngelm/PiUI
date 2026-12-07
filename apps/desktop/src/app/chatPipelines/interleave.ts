/**
 * Places extra rows (a chat's pipeline runs) among transcript items by time.
 * Items without a readable time keep their order and never move a row; rows
 * later than every item or without a readable time go last. A run never
 * comes before a message with the same timestamp.
 */
export interface TimedInsert {
  readonly id: string;
  /** ISO 8601 (or epoch milliseconds as text). */
  readonly at: string;
}

export type InterleavedRow<T> = { readonly type: 'item'; readonly item: T } | { readonly type: 'insert'; readonly id: string };

export function timeOf(value: string | undefined): number {
  if (!value) return Number.NaN;
  return /^\d{10,}$/u.test(value) ? Number(value) : Date.parse(value);
}

export function interleave<T>(items: readonly T[], time: (item: T) => number, inserts: readonly TimedInsert[]): InterleavedRow<T>[] {
  const insertTime = (entry: TimedInsert): number => {
    const at = timeOf(entry.at);
    return Number.isFinite(at) ? at : Number.POSITIVE_INFINITY;
  };
  const pending = [...inserts].sort((a, b) => insertTime(a) - insertTime(b));
  const rows: InterleavedRow<T>[] = [];
  for (const item of items) {
    const at = time(item);
    if (Number.isFinite(at)) {
      while (pending.length && insertTime(pending[0]!) < at) rows.push({ type: 'insert', id: pending.shift()!.id });
    }
    rows.push({ type: 'item', item });
  }
  for (const insert of pending) rows.push({ type: 'insert', id: insert.id });
  return rows;
}
