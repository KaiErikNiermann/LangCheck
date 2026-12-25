import { afterEach, beforeEach, expect, test, vi } from 'vitest';

import { wordsAdded } from '../config/parsing';
import { readChangedWordlist, REWRITE_MS } from '../config/wordlist';

const BEFORE = 'alpha\nbeta\n';

/** Reads the file as it is at that moment, which the test changes. */
function file(text: string) {
    const state = { text, reads: 0 };
    return { state, read: () => { state.reads += 1; return Promise.resolve(state.text); } };
}

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { vi.useRealTimers(); });

test.each([
    ['emptied', ''],
    ['half written', 'alpha\nbe'],
])('a list read while it is %s has lost no words', async (_, torn) => {
    const { state, read } = file(torn);
    const reading = readChangedWordlist(read, () => BEFORE);
    await vi.advanceTimersByTimeAsync(REWRITE_MS / 2);
    state.text = `${BEFORE}gamma\n`;
    await vi.advanceTimersByTimeAsync(REWRITE_MS);
    expect(wordsAdded(BEFORE, await reading)).toEqual(new Set(['gamma']));
});

test('a word that was taken away is still gone after the second read', async () => {
    const { read } = file('alpha\n');
    const reading = readChangedWordlist(read, () => BEFORE);
    await vi.advanceTimersByTimeAsync(REWRITE_MS);
    expect(wordsAdded(BEFORE, await reading)).toBeNull();
});

test('a list that only gained words is read once, without waiting', async () => {
    const { state, read } = file(`${BEFORE}gamma\n`);
    await expect(readChangedWordlist(read, () => BEFORE)).resolves.toBe(state.text);
    expect(state.reads).toBe(1);
});
