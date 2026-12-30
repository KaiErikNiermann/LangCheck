/** Adding words to the user's dictionary, one or many at a time. */
import * as vscode from 'vscode';

import type { Checker } from '../checking/checker';
import type { CoreHandle } from '../core/transport';
import type { DiagnosticStore, Suppression } from './store';
import { errorMessage } from '../shared/errors';

export interface DictionaryDeps {
    readonly core: CoreHandle;
    readonly store: DiagnosticStore;
    readonly suppression: Suppression;
    readonly checker: Pick<Checker, 'check'>;
}

export interface RefusedWord {
    readonly word: string;
    readonly reason: string;
}

export interface AddedWords {
    readonly added: readonly string[];
    readonly refused: readonly RefusedWord[];
    /** How many findings went away with them. */
    readonly resolved: number;
}

/** Take the findings about `words`, in lower case, off every document. Returns how many there were. */
export function dropFindings(store: DiagnosticStore, words: ReadonlySet<string>): number {
    let dropped = 0;
    for (const [uri, diagnostics] of store) {
        const remaining = diagnostics.filter(d => d.word === undefined || !words.has(d.word.toLowerCase()));
        if (remaining.length === diagnostics.length) continue;
        dropped += diagnostics.length - remaining.length;
        store.write(uri, vscode.Uri.parse(uri), remaining);
    }
    if (dropped > 0) store.notify();
    return dropped;
}

/**
 * Add `words` where `dictionaries.add_to` says, and take their findings away.
 *
 * The findings go at once, and `documents` are checked again after the last
 * word, once: a dictionary entry can also cover other forms of its word. Until
 * then the words stay suppressed, for a check already under way has the old
 * dictionary. A word the core refuses does not keep the others from it.
 */
export async function addWords(
    deps: DictionaryDeps,
    words: readonly string[],
    documents: Iterable<vscode.TextDocument>,
): Promise<AddedWords> {
    const { core, store, suppression, checker } = deps;
    const added: string[] = [];
    const refused: RefusedWord[] = [];
    for (const word of words) {
        try {
            if (!core.client) throw new Error(vscode.l10n.t('Language server is not running.'));
            const response = await core.client.sendRequest({ addDictionaryWord: { word } });
            if (response.ok) added.push(word);
            else refused.push({ word, reason: response.error?.message ?? '' });
        } catch (err) {
            refused.push({ word, reason: errorMessage(err) });
        }
    }

    const keys = new Set(added.map(word => word.toLowerCase()));
    if (keys.size === 0) return { added, refused, resolved: 0 };
    for (const key of keys) suppression.words.add(key);
    try {
        const resolved = dropFindings(store, keys);
        await Promise.all([...new Set(documents)].map(document => checker.check(document)));
        return { added, refused, resolved };
    } finally {
        for (const key of keys) suppression.words.delete(key);
    }
}
