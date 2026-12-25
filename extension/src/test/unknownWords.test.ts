import { describe, expect, it } from 'vitest';
import type * as vscode from 'vscode';

import type { ExtendedDiagnostic } from '../diagnostics/diagnostic';
import { isLikelyTypo, unknownWords } from '../diagnostics/unknownWords';
import type { UriKey } from '../shared/documents';
import { locate } from '../ui/webviews/words';
import { Position, Range } from './__mocks__/vscode';

/** A finding over `word` at column `at` of the first line. */
function finding(word: string, at: number, more: Partial<ExtendedDiagnostic> = {}): ExtendedDiagnostic {
    return {
        range: new Range(new Position(0, at), new Position(0, at + word.length)),
        message: '', severity: 1, code: 'harper.Spelling', word, ...more,
    } as unknown as ExtendedDiagnostic;
}

const key = (uri: string) => uri as UriKey;
const inOne = (...findings: ExtendedDiagnostic[]) => unknownWords([[key('file:///a.md'), findings]]);

describe('unknownWords', () => {
    it('counts over every document, most frequent first and alphabetical after that', () => {
        const words = unknownWords([
            [key('file:///a.md'), [finding('zeta', 0), finding('snorfle', 10)]],
            [key('file:///b.typ'), [finding('snorfle', 0), finding('alpha', 20)]],
        ]);
        expect(words.map(w => [w.word, w.uses.length, w.uris])).toEqual([
            ['snorfle', 2, ['file:///a.md', 'file:///b.typ']],
            ['alpha', 1, ['file:///b.typ']],
            ['zeta', 1, ['file:///a.md']],
        ]);
    });

    it('takes spellings that differ in case as one word, shown as it is written most', () => {
        const [word, ...others] = inOne(finding('Größenmaß', 0), finding('größenmaß', 20), finding('größenmaß', 40));
        expect(others).toEqual([]);
        expect([word?.key, word?.word, word?.uses.length]).toEqual(['größenmaß', 'größenmaß', 3]);
    });

    it('counts a place two engines report once, as the longest of them', () => {
        const words = inOne(
            finding('functor', 6), finding('quasi-functor', 0), finding('quasi-functor', 0), finding('quasi', 0));
        expect(words.map(w => [w.word, w.uses.length])).toEqual([['quasi-functor', 1]]);
    });

    it('leaves out what the dictionary cannot hold, and what is no spelling finding', () => {
        expect(inOne(
            finding('two words', 0),
            finding('#hash', 20),
            { ...finding('style', 40), code: 'harper.Style' } as ExtendedDiagnostic,
        )).toEqual([]);
    });

    it('gives the best suggestion and the languages the word was checked in', () => {
        const [word] = inOne(
            finding('recieve', 0, { suggestions: ['receive', 'relieve'], checkedAs: 'en-US' }),
            finding('recieve', 20, { checkedAs: 'de-DE' }));
        expect([word?.suggestion, word?.languages, word?.likelyTypo]).toEqual(['receive', ['en-US', 'de-DE'], true]);
    });
});

describe('isLikelyTypo', () => {
    it.each([
        ['recieve', 1, ['receive'], true],
        ['Verien', 2, ['Verein'], true],
        // Often enough to be meant.
        ['Verien', 3, ['Verein'], false],
        ['snorfle', 1, ['snorkeling'], false],
        ['snorfle', 1, [], false],
        // Two edits away from a word of four letters is another word.
        ['blor', 1, ['blue'], false],
        ['wrod', 1, ['wood'], true],
    ])('%s, used %i times, with %j: %s', (word, count, suggestions, expected) => {
        expect(isLikelyTypo(word, count, suggestions)).toBe(expected);
    });
});

describe('locate', () => {
    /** A one-line document: an offset is its column. */
    const document = (text: string) => ({
        getText: (range?: vscode.Range) => range ? text.slice(range.start.character, range.end.character) : text,
        offsetAt: (position: vscode.Position) => position.character,
        positionAt: (offset: number) => new Position(0, offset),
    }) as unknown as vscode.TextDocument;
    const at = (start: number, end: number) => new Range(new Position(0, start), new Position(0, end)) as unknown as vscode.Range;

    it('is the range itself while the word is still there', () => {
        expect(locate(document('a Snorfle b'), at(2, 9), 'snorfle')).toEqual(at(2, 9));
    });

    it('is the nearest use when the text has moved', () => {
        expect(locate(document('snorfle and then the snorfle'), at(17, 24), 'snorfle')).toEqual(at(21, 28));
    });

    it('is nothing when the word is gone', () => {
        expect(locate(document('all fixed now'), at(2, 9), 'snorfle')).toBeUndefined();
    });
});
