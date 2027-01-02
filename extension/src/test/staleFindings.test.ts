/** SpeedFix, and the actions it asks for, over a document edited since its check. */
import { describe, expect, it, vi } from 'vitest';
import type * as vscode from 'vscode';

import { CheckResults } from '../checking/results';
import { DiagnosticActions, type DiagnosticActionDeps } from '../diagnostics/actions';
import { isStillThere, type ExtendedDiagnostic } from '../diagnostics/diagnostic';
import { FixTarget } from '../diagnostics/fixTarget';
import { DiagnosticStore } from '../diagnostics/store';
import { uriKey } from '../shared/documents';
import type { SpeedFixDiagnostic } from '../ui/webviews/protocol';
import { SpeedFixPanel } from '../ui/webviews/speedFix';
import { finding, textDocument } from './editedDocument';
import { Uri, window } from './__mocks__/vscode';

/** SpeedFix opened over `document`, and what it was sent last. */
function speedFix(document: vscode.TextDocument, diagnostic: ExtendedDiagnostic) {
    const store = new DiagnosticStore();
    store.publishCheck(document.uri, [diagnostic], 1);
    const sent: { type: string; payload: unknown }[] = [];
    (window as unknown as { createWebviewPanel: () => unknown }).createWebviewPanel = () => ({
        webview: { html: '', cspSource: '', onDidReceiveMessage: () => ({ dispose() {} }), asWebviewUri: (u: unknown) => u, postMessage: (m: { type: string; payload: unknown }) => sent.push(m) },
        onDidDispose: () => ({ dispose() {} }), reveal() {}, dispose() {},
    });
    window.activeTextEditor = { document };
    const fixTarget = new FixTarget(store);
    fixTarget.findEditor = () => ({ document }) as unknown as vscode.TextEditor;
    const panel = new SpeedFixPanel({
        context: { extensionPath: '/ext', extension: { packageJSON: {} } } as unknown as vscode.ExtensionContext,
        store, fixTarget,
        results: new CheckResults(),
            actions: { applyFix: () => Promise.resolve(), ignore: () => Promise.resolve(), check: () => Promise.resolve(0) },
    });
    store.onChange(() => panel.update());
    panel.open();
    return {
        store, panel,
        shown: () => {
            let latest: unknown;
            for (const message of sent) if (message.type === 'setDiagnostics') latest = message.payload;
            return latest as SpeedFixDiagnostic[];
        },
    };
}

describe('SpeedFix over a document edited since its check', () => {
    it('shows, and offers to the dictionary, only the text the finding was made on', () => {
        const { panel, shown } = speedFix(textDocument('xWe recieve mail.'), finding(0, 3, 'recieve'));
        panel.update();
        expect(shown().map(d => [d.text, d.displayText, d.context])).toEqual([['recieve', 'recieve', 'recieve']]);
    });

    it('does not throw when the lines under a finding are gone', () => {
        const { store, shown } = speedFix(textDocument('We.'), finding(0, 0, 'We'));
        store.publishCheck(Uri.file('/w/a.md') as unknown as vscode.Uri, [finding(4, 0, 'recieve')], 1);
        expect(() => store.notify()).not.toThrow();
        expect(shown().map(d => [d.text, d.context, d.lineNumber])).toEqual([['recieve', 'recieve', 5]]);
    });
});

describe('a finding whose text an edit has joined to more of a word', () => {
    const there = (line: string, start: number, insideWord: readonly [boolean, boolean]) =>
        isStillThere(textDocument(line), { ...finding(0, start, 'ee'), insideWord } as ExtendedDiagnostic);

    it('is gone, so that no fix is offered for the part', () => {
        expect(there('The ee sat.', 4, [false, false])).toBe(true);
        // "ee" fixed to "eek", and a letter typed in front of it.
        expect(there('The eek sat.', 4, [false, false])).toBe(false);
        expect(there('The bee sat.', 5, [false, false])).toBe(false);
        expect(there('ee', 0, [false, false])).toBe(true);
        expect(there('The ee, sat.', 4, [false, false])).toBe(true);
    });

    it('is still there when it was a part to begin with', () => {
        expect(there('The meetEek sat.', 5, [true, true])).toBe(true);
    });
});

describe('ignoring a finding when the request fails', () => {
    it('leaves SpeedFix no longer loading', async () => {
        const document = textDocument('We recieve mail.');
        const store = new DiagnosticStore();
        store.publishCheck(document.uri, [finding(0, 3, 'recieve')], document.version);
        const loading = vi.fn();
        const actions = new DiagnosticActions({
            core: { client: { sendRequest: () => Promise.reject(new Error('gone')) } },
            checker: { check: vi.fn() }, log: { debug() {} }, inspectorLog: { push() {} }, store,
            fixTarget: { findEditor: () => ({ document }) },
            speedFix: { sendLoading: loading, reveal() {} },
        } as unknown as DiagnosticActionDeps);

        await expect(actions.ignore(store.idOf(uriKey(document.uri), 0))).rejects.toThrow('gone');

        expect(loading.mock.calls).toEqual([[true], [false]]);
    });
});
