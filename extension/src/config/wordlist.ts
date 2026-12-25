/** Reading a wordlist that somebody may be writing at that moment. */
import { wordsAdded } from './parsing';

/** Longer than a program takes between emptying a small file and writing it. */
export const REWRITE_MS = 250;

/**
 * A changed wordlist's text, given what it held `before`.
 *
 * Most programs save a file by emptying it and then writing it, and a change
 * event can be answered in between. The list then seems to have lost its words,
 * and losing one makes every finding go and come back. So a list with words
 * missing is read once more, a moment later.
 */
export async function readChangedWordlist(
    read: () => Promise<string>,
    before: () => string,
): Promise<string> {
    const text = await read();
    if (wordsAdded(before(), text) !== null) return text;
    await new Promise(resolve => { setTimeout(resolve, REWRITE_MS); });
    return read();
}
