import { SvelteSet } from 'svelte/reactivity';

/**
 * Which rows of a list are ticked, and the range a further click extends.
 *
 * As in a file manager, except that a plain click keeps the other ticks: it
 * starts a range, and a click with Shift ends it. Another one from the same
 * start moves that end, and rows no longer in the range go back to what they
 * were. Rows are known by key, so ticks outlive a filter that hides them.
 */
export class Ticks {
  private readonly keys = new SvelteSet<string>();
  /** Where the range starts and now ends, what it does to its rows, and what was ticked before it. */
  private range: { start: string; end: string; on: boolean; before: ReadonlySet<string> } | undefined;

  has(key: string): boolean {
    return this.keys.has(key);
  }

  /** Tick or untick several rows at once. */
  setAll(keys: Iterable<string>, on: boolean): void {
    for (const key of keys) this.put(key, on);
    this.range = undefined;
  }

  /** Tick or untick one row, and start a range there. */
  set(key: string, on: boolean): void {
    this.put(key, on);
    this.range = { start: key, end: key, on, before: new Set(this.keys) };
  }

  /** End the range at `key`. `shown` is every row in view, in order. */
  extendTo(key: string, shown: readonly string[]): void {
    const { range } = this;
    const from = range ? shown.indexOf(range.start) : -1;
    const to = shown.indexOf(key);
    if (!range || from === -1) {
      this.set(key, !this.has(key));
      return;
    }
    const [first, last] = from < to ? [from, to] : [to, from];
    for (const [i, row] of shown.entries()) {
      this.put(row, i >= first && i <= last ? range.on : range.before.has(row));
    }
    range.end = key;
  }

  /** Move the end of the range from the row at `from` to `key`, ticking from there when no range ends at it. */
  extendFrom(from: string, key: string, shown: readonly string[]): void {
    if (this.range?.end !== from) this.set(from, true);
    this.extendTo(key, shown);
  }

  private put(key: string, on: boolean): void {
    if (on) this.keys.add(key);
    else this.keys.delete(key);
  }
}
