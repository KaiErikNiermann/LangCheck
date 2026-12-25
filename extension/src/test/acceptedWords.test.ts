/** Words that arrive by an edit of a watched wordlist. */
import { describe, expect, it, vi } from 'vitest';
import type * as vscode from 'vscode';

import { ConfigWatchers, type WatcherDeps } from '../config/watchers';
import { DiagnosticStore } from '../diagnostics/store';
import { uriKey } from '../shared/documents';
import { finding, textDocument } from './editedDocument';
import { workspace } from './__mocks__/vscode';

describe('a word added to a watched wordlist', () => {
    /** Runs the watcher's in-place filter over `store`, with `open` as the loaded documents. */
    async function accept(store: DiagnosticStore, open: vscode.TextDocument[]) {
        (workspace.textDocuments as unknown[]).splice(0, Infinity, ...open);
        const watchers = new ConfigWatchers({
            log: { info() {} }, store, core: { initialize: () => Promise.resolve() },
            checker: { check: vi.fn() }, isCheckable: () => false,
        } as unknown as WatcherDeps);
        await (watchers as unknown as { applyAcceptedWords(words: Set<string>): Promise<void> })
            .applyAcceptedWords(new Set(['recieve']));
    }

    it.each([
        ['closed', []],
        ['edited since its check', [textDocument('xWe recieve mail.')]],
    ])('takes its findings off a document that is %s', async (_, open) => {
        const document = textDocument('We recieve mail.');
        const store = new DiagnosticStore();
        store.publishCheck(document.uri, [finding(0, 3, 'recieve'), finding(0, 11, 'mial')], 1);

        await accept(store, open);

        expect(store.get(uriKey(document.uri))?.map(d => d.word)).toEqual(['mial']);
    });
});
