import * as vscode from 'vscode';
import { describe, expect, it } from 'vitest';

import type { ExtendedDiagnostic } from '../diagnostics/diagnostic';
import { DiagnosticStore } from '../diagnostics/store';

const URI = vscode.Uri.parse('file:/doc.md');
const finding = (message: string) => ({ message }) as unknown as ExtendedDiagnostic;
const documentAt = (version: number) => ({ uri: URI, version }) as unknown as vscode.TextDocument;

describe('DiagnosticStore.resolve', () => {
    function published(version = 3) {
        const store = new DiagnosticStore();
        store.publishCheck(URI, [finding('a'), finding('b')], version);
        return store;
    }
    const key = URI.toString() as Parameters<DiagnosticStore['idOf']>[0];

    it('finds a finding by the id it was handed out under, while the text is the one checked', () => {
        const store = published();
        expect(store.resolve(store.idOf(key, 1), documentAt(3))?.diagnostic.message).toBe('b');
    });

    it('refuses once the document has changed since the check', () => {
        const store = published();
        expect(store.isCurrent(documentAt(4))).toBe(false);
        expect(store.resolve(store.idOf(key, 0), documentAt(4))).toBeUndefined();
    });

    it('refuses an id from a list since replaced, though its index exists in the new one', () => {
        // The SpeedFix race: the panel still shows the old list, whose
        // index 0 is now a different finding.
        const store = published();
        const old = store.idOf(key, 0);
        store.write(key, URI, [finding('b')]);
        expect(store.resolve(old, documentAt(3))).toBeUndefined();
        expect(store.resolve(store.idOf(key, 0), documentAt(3))?.diagnostic.message).toBe('b');
    });

    it('follows an id over what actions remove and move, until a check finds something else', () => {
        // SpeedFix goes on to the next finding at once: a second key names it
        // by the list that the first one's action is about to replace.
        const store = new DiagnosticStore();
        const [a, b, c] = [finding('a'), finding('b'), finding('c')];
        store.publishCheck(URI, [a, b, c], 3);
        const ids = [0, 1, 2].map((i) => store.idOf(key, i));
        store.write(key, URI, [b, c]);
        const moved = finding('c, moved');
        store.write(key, URI, [b, moved], { version: 4, from: [b, c] });
        const resolved = ids.map((id) => store.resolve(id, documentAt(4)));
        expect(resolved.map((r) => r?.diagnostic.message)).toEqual([undefined, 'b', 'c, moved']);
        expect(store.holds(key, resolved[2]?.generation ?? -1)).toBe(true);
        expect(resolved[2]?.index).toBe(1);

        store.publishCheck(URI, [finding('b'), finding('c, moved')], 4);
        expect(store.resolve(ids[2]!, documentAt(4))?.index).toBe(1);
        store.publishCheck(URI, [finding('c, moved')], 4);
        expect(store.resolve(ids[2]!, documentAt(4))).toBeUndefined();
    });

    it('refuses an id from before a clear, and an index out of range', () => {
        const store = published();
        const before = store.idOf(key, 0);
        store.clear();
        store.publishCheck(URI, [finding('a')], 3);
        expect(store.resolve(before, documentAt(3))).toBeUndefined();
        expect(store.resolve(store.idOf(key, 5), documentAt(3))).toBeUndefined();
    });

    it('keeps the ids over a check that finds the same again in the same text', () => {
        // A key pressed as the re-check after an ignore lands: its id is from the list before.
        const at = (character: number, suggestion: string) =>
            ({ message: 'a', range: new vscode.Range(0, character, 0, character + 1), suggestions: [suggestion] }) as unknown as ExtendedDiagnostic;
        const store = new DiagnosticStore();
        store.publishCheck(URI, [at(1, 'x')], 3);
        const id = store.idOf(key, 0);
        store.publishCheck(URI, [at(1, 'x')], 3);
        expect(store.resolve(id, documentAt(3))?.index).toBe(0);
        for (const [other, version] of [[at(2, 'x'), 3], [at(1, 'y'), 3], [at(1, 'x'), 4]] as const) {
            store.publishCheck(URI, [at(1, 'x')], 3);
            const before = store.idOf(key, 0);
            store.publishCheck(URI, [other], version);
            expect(store.resolve(before, documentAt(version))).toBeUndefined();
        }
    });

    it('refuses what is not an id', () => {
        const store = published();
        expect(store.resolve('diag-0', documentAt(3))).toBeUndefined();
        expect(store.resolve('', documentAt(3))).toBeUndefined();
    });

    it('says whether the list a finding came from is still the store\'s, for a write after an await', () => {
        const store = published();
        const found = store.resolve(store.idOf(key, 0), documentAt(3));
        expect(found && store.holds(key, found.generation)).toBe(true);
        // A check lands while the action awaits.
        store.publishCheck(URI, [finding('b')], 3);
        expect(found && store.holds(key, found.generation)).toBe(false);
    });
});

