/**
 * The words no dictionary knows, counted over every document checked so far.
 *
 * The command line's `dictionary unknown` lists the same thing
 * (rust-core/src/unknown_words.rs), and the counting rules are its rules.
 */
import { distance } from 'fastest-levenshtein';
import type * as vscode from 'vscode';

import type { UriKey } from '../shared/documents';
import { isSpelling, type ExtendedDiagnostic } from './diagnostic';

/** One place a word is used. */
export interface WordUse {
    readonly uri: UriKey;
    readonly range: vscode.Range;
}

export interface UnknownWord {
    /** The word in lower case, as the dictionary compares: what a word is known by. */
    readonly key: string;
    /** As it is written most often. */
    readonly word: string;
    readonly uses: readonly WordUse[];
    /** The documents it is in, in the order they were checked. */
    readonly uris: readonly UriKey[];
    /** The languages it was checked in. */
    readonly languages: readonly string[];
    /** The best suggestion, when an engine made one. */
    readonly suggestion: string | undefined;
    /** Rare, and close to a suggestion. A guess: it sorts the word and never hides it. */
    readonly likelyTypo: boolean;
}

/** A word used more often than this is taken as meant. */
const RARE = 2;
/** From this length on, two edits are still close. */
const LONG_WORD = 5;

/**
 * Whether `word` is probably a slip for one of `suggestions`.
 *
 * Two letters swapped are two edits. In a short word two edits reach an
 * unrelated one.
 */
export function isLikelyTypo(word: string, count: number, suggestions: readonly string[]): boolean {
    if (count > RARE) return false;
    const written = word.toLowerCase();
    const near = [...written].length >= LONG_WORD ? 2 : 1;
    return suggestions.some(s => distance(written, s.toLowerCase()) <= near);
}

/** Whether the dictionary can hold `text`, as `is_one_word` in rust-core/src/dictionary.rs decides it. */
const isOneWord = (text: string): boolean => text !== '' && !text.startsWith('#') && !/[\s\p{Cc}]/u.test(text);

interface Entry {
    spellings: Map<string, number>;
    uses: WordUse[];
    uris: Set<UriKey>;
    languages: Set<string>;
    suggestions: string[];
}

/** The first of the spellings used most. */
function commonest(spellings: ReadonlyMap<string, number>): string {
    let best = '';
    let most = 0;
    for (const [spelling, times] of spellings) {
        if (times > most) [best, most] = [spelling, times];
    }
    return best;
}

/**
 * The spelling findings that count, one for each place.
 *
 * Two engines can report one place, and one of them only a part of what the
 * other reports (Harper splits `quasi-functor`): the longest counts, once. A
 * finding over several words is left out, as no dictionary entry silences it.
 */
function counted(diagnostics: readonly ExtendedDiagnostic[]): (ExtendedDiagnostic & { word: string })[] {
    const found = diagnostics
        .filter((d): d is ExtendedDiagnostic & { word: string } =>
            isSpelling(d) && d.word !== undefined && isOneWord(d.word))
        .sort((a, b) => a.range.start.compareTo(b.range.start) || b.range.end.compareTo(a.range.end));
    const kept: typeof found = [];
    for (const d of found) {
        const last = kept.at(-1);
        if (last === undefined || d.range.end.isAfter(last.range.end)) kept.push(d);
    }
    return kept;
}

/** The unknown words of `documents`, most frequent first and alphabetical where that is equal. */
export function unknownWords(documents: Iterable<readonly [UriKey, readonly ExtendedDiagnostic[]]>): UnknownWord[] {
    const entries = new Map<string, Entry>();
    for (const [uri, diagnostics] of documents) {
        for (const d of counted(diagnostics)) {
            const key = d.word.toLowerCase();
            let entry = entries.get(key);
            if (entry === undefined) {
                entry = { spellings: new Map(), uses: [], uris: new Set(), languages: new Set(), suggestions: [] };
                entries.set(key, entry);
            }
            entry.spellings.set(d.word, (entry.spellings.get(d.word) ?? 0) + 1);
            entry.uses.push({ uri, range: d.range });
            entry.uris.add(uri);
            if (d.checkedAs) entry.languages.add(d.checkedAs);
            if (entry.suggestions.length === 0) entry.suggestions = d.suggestions ?? [];
        }
    }
    return [...entries]
        .map(([key, entry]): UnknownWord => {
            const word = commonest(entry.spellings);
            return {
                key,
                word,
                uses: entry.uses,
                uris: [...entry.uris],
                languages: [...entry.languages],
                suggestion: entry.suggestions[0],
                likelyTypo: isLikelyTypo(word, entry.uses.length, entry.suggestions),
            };
        })
        .sort((a, b) => b.uses.length - a.uses.length || a.key.localeCompare(b.key));
}
