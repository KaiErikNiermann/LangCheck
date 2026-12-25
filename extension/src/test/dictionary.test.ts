import { describe, expect, it } from 'vitest';
import type * as vscode from 'vscode';

import type { ExtendedDiagnostic } from '../diagnostics/diagnostic';
import { addWords, type DictionaryDeps } from '../diagnostics/dictionary';
import { DiagnosticStore, Suppression } from '../diagnostics/store';
import type { UriKey } from '../shared/documents';
import { Uri } from './__mocks__/vscode';

const finding = (word?: string) => ({ message: '', word }) as unknown as ExtendedDiagnostic;

/** A core that refuses the words in `refusing`, over two documents. */
function harness(refusing: readonly string[] = []) {
    const store = new DiagnosticStore();
    const uris = ['file:///a.md', 'file:///b.md'] as UriKey[];
    store.write(uris[0]!, Uri.parse(uris[0]!) as unknown as vscode.Uri, [finding('Größe'), finding('teh'), finding()]);
    store.write(uris[1]!, Uri.parse(uris[1]!) as unknown as vscode.Uri, [finding('größe'), finding('blorp')]);
    const suppression = new Suppression();
    const checks: { document: vscode.TextDocument; suppressed: string[] }[] = [];
    const deps = {
        store, suppression,
        core: {
            client: {
                sendRequest: ({ addDictionaryWord: { word } }: { addDictionaryWord: { word: string } }) => {
                    if (word === 'lost') return Promise.reject(new Error('timed out'));
                    return Promise.resolve(refusing.includes(word) ? { error: { message: 'read-only' } } : { ok: {} });
                },
            },
        },
        checker: {
            check: (document: vscode.TextDocument) => {
                checks.push({ document, suppressed: [...suppression.words] });
                return Promise.resolve(0);
            },
        },
    } as unknown as DictionaryDeps;
    const left = () => uris.map(uri => store.get(uri)?.map(d => d.word));
    return { deps, checks, suppression, left };
}

describe('addWords', () => {
    const document = {} as vscode.TextDocument;

    it('takes the findings off every document, and checks each given one once, at the end', async () => {
        const { deps, checks, suppression, left } = harness();
        expect(await addWords(deps, ['größe', 'blorp'], [document, document]))
            .toEqual({ added: ['größe', 'blorp'], refused: [], resolved: 3 });
        expect(left()).toEqual([['teh', undefined], []]);
        // Suppressed while the check runs, and no longer.
        expect(checks).toEqual([{ document, suppressed: ['größe', 'blorp'] }]);
        expect(suppression.words.size).toBe(0);
    });

    it('adds the others when one is refused or its answer is lost, and says why', async () => {
        const { deps, left } = harness(['teh']);
        expect(await addWords(deps, ['teh', 'lost', 'blorp'], [document])).toEqual({
            added: ['blorp'],
            refused: [{ word: 'teh', reason: 'read-only' }, { word: 'lost', reason: 'timed out' }],
            resolved: 1,
        });
        expect(left()).toEqual([['Größe', 'teh', undefined], ['größe']]);
    });

    it('checks nothing when nothing was added', async () => {
        const { deps, checks } = harness(['teh']);
        await addWords(deps, ['teh'], [document]);
        expect(checks).toEqual([]);
    });
});
